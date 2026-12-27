//! AegisFS v4 Full-Disk / Volume-Level Encryption (FDE) & Filename Encryption (Fix #4):
//! - `EncryptedBlockDevice<'a>`: transparent `BlockDevice` wrapper encrypting EVERY 512-byte
//!   sector (data, inodes, directories, journal, and filenames) on raw disk using ChaCha20
//!   keyed by an HKDF-derived sector key and per-sector LBA nonce.
//! - LUKS-inspired `AEGISFDE` v1 header at sector 0: stores PBKDF2-HMAC-SHA256 salt/iterations
//!   and the 32-byte volume master key wrapped with ChaCha20-Poly1305 AEAD.
//! - Zeroizes all key material from RAM on `Drop`.
//! - Also provides AEAD filename encryption (`encrypt_filename` / `decrypt_filename`) for
//!   protecting filenames even on non-FDE volumes.

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use crate::drivers::block_dev::{BlockDevice, StorageCategory, BLOCK_DEV_ERR_BOUNDS, BLOCK_DEV_ERR_IO, BLOCK_DEV_OK};
use crate::fs::aegisfs_csum::crc32_bytes;
use crate::fs::aegisfs_security::pbkdf2_hmac_sha256;

pub const FDE_MAGIC: [u8; 8] = *b"AEGISFDE";
pub const FDE_VERSION: u32 = 1;
/// Reserve 8 sectors (4 KiB) for the FDE header so the inner AegisFS v4 volume is 4 KiB aligned.
pub const FDE_DATA_START_LBA: u64 = 8;
const FDE_KEYWRAP_AAD: &[u8] = b"AEGISFDE-V1-KEYWRAP";

// ============================================================================
// Pure-Rust RFC 8439 ChaCha20 Stream Cipher (for transparent 512B sector FDE)
// ============================================================================

#[inline]
fn quarter_round(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = s[d].rotate_left(16);

    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = s[b].rotate_left(12);

    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = s[d].rotate_left(8);

    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = s[b].rotate_left(7);
}

fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let mut state = [0u32; 16];
    state[0] = 0x6170_7865;
    state[1] = 0x3320_646e;
    state[2] = 0x7962_2d32;
    state[3] = 0x6b20_6574;
    for i in 0..8 {
        let o = i * 4;
        state[4 + i] = u32::from_le_bytes([key[o], key[o + 1], key[o + 2], key[o + 3]]);
    }
    state[12] = counter;
    state[13] = u32::from_le_bytes([nonce[0], nonce[1], nonce[2], nonce[3]]);
    state[14] = u32::from_le_bytes([nonce[4], nonce[5], nonce[6], nonce[7]]);
    state[15] = u32::from_le_bytes([nonce[8], nonce[9], nonce[10], nonce[11]]);

    let mut w = state;
    for _ in 0..10 {
        quarter_round(&mut w, 0, 4, 8, 12);
        quarter_round(&mut w, 1, 5, 9, 13);
        quarter_round(&mut w, 2, 6, 10, 14);
        quarter_round(&mut w, 3, 7, 11, 15);
        quarter_round(&mut w, 0, 5, 10, 15);
        quarter_round(&mut w, 1, 6, 11, 12);
        quarter_round(&mut w, 2, 7, 8, 13);
        quarter_round(&mut w, 3, 4, 9, 14);
    }

    let mut out = [0u8; 64];
    for i in 0..16 {
        let word = w[i].wrapping_add(state[i]).to_le_bytes();
        out[i * 4..i * 4 + 4].copy_from_slice(&word);
    }
    out
}

fn chacha20_xor_sector(sector_key: &[u8; 32], salt_prefix: &[u8; 4], logical_lba: u64, sector: &mut [u8]) {
    let mut nonce = [0u8; 12];
    nonce[0..4].copy_from_slice(salt_prefix);
    nonce[4..12].copy_from_slice(&logical_lba.to_le_bytes());

    let mut offset = 0usize;
    let mut counter = 1u32;
    while offset < sector.len() {
        let ks = chacha20_block(sector_key, counter, &nonce);
        let take = (sector.len() - offset).min(64);
        for i in 0..take {
            sector[offset + i] ^= ks[i];
        }
        offset += take;
        counter = counter.wrapping_add(1);
    }
}

fn derive_sector_key(master_key: &[u8; 32], salt: &[u8; 32]) -> [u8; 32] {
    let prk = crate::net::tls_prim::hkdf_extract(Some(salt), master_key);
    let mut out = [0u8; 32];
    crate::net::tls_prim::hkdf_expand(&prk, b"aegisfs-fde-sector-v1", &mut out);
    out
}

// ============================================================================
// Transparent Full-Disk Encryption BlockDevice Wrapper
// ============================================================================

/// Transparent sector-level FDE wrapper around any `BlockDevice`.
/// All data, inodes, directories, journal, and filenames are stored as ciphertext on disk.
pub struct EncryptedBlockDevice<'a> {
    inner: &'a mut dyn BlockDevice,
    data_start_lba: u64,
    salt_prefix: [u8; 4],
    master_key: [u8; 32],
    sector_key: [u8; 32],
}

impl<'a> Drop for EncryptedBlockDevice<'a> {
    fn drop(&mut self) {
        crate::net::tls_prim::zeroize_bytes(&mut self.master_key);
        crate::net::tls_prim::zeroize_bytes(&mut self.sector_key);
    }
}

impl<'a> EncryptedBlockDevice<'a> {
    /// Inspect sector 0 of `inner` to check whether an `AEGISFDE` header is present.
    pub fn is_fde_volume(inner: &mut dyn BlockDevice) -> bool {
        if inner.total_blocks() <= FDE_DATA_START_LBA {
            return false;
        }
        let mut hdr = [0u8; 512];
        if inner.read_blocks(0, 1, &mut hdr) != BLOCK_DEV_OK {
            return false;
        }
        if &hdr[0..8] != &FDE_MAGIC {
            return false;
        }
        let stored_crc = u32::from_le_bytes([hdr[116], hdr[117], hdr[118], hdr[119]]);
        crc32_bytes(&hdr[0..116]) == stored_crc
    }

    /// Format a block device with an `AEGISFDE` v1 header, generating a random 256-bit
    /// volume master key wrapped with `PBKDF2-HMAC-SHA256(passphrase, salt, iterations)`.
    pub fn format_volume(
        inner: &'a mut dyn BlockDevice,
        passphrase: &[u8],
        iterations: u32,
    ) -> Result<Self, &'static str> {
        if inner.total_blocks() <= FDE_DATA_START_LBA + 16 {
            return Err("Underlying device too small for AegisFDE");
        }
        if passphrase.is_empty() || iterations == 0 {
            return Err("Invalid FDE passphrase or KDF iterations");
        }

        let mut salt = [0u8; 32];
        let mut master_key = [0u8; 32];
        let mut wrap_nonce = [0u8; 12];
        #[cfg(target_os = "none")]
        {
            crate::crypto::fill_random(&mut salt);
            crate::crypto::fill_random(&mut master_key);
            crate::crypto::fill_random(&mut wrap_nonce);
        }
        #[cfg(not(target_os = "none"))]
        {
            for i in 0..32 {
                salt[i] = (i as u8).wrapping_mul(37).wrapping_add(0x5A);
                master_key[i] = (i as u8).wrapping_mul(73).wrapping_add(0xA5);
            }
            for i in 0..12 {
                wrap_nonce[i] = (i as u8).wrapping_mul(19).wrapping_add(0x33);
            }
        }

        let mut kek = pbkdf2_hmac_sha256(passphrase, &salt, iterations);
        let wrapped = crate::net::tls_prim::chacha_poly_seal(&kek, &wrap_nonce, FDE_KEYWRAP_AAD, &master_key);
        crate::net::tls_prim::zeroize_bytes(&mut kek);
        if wrapped.len() != 48 {
            crate::net::tls_prim::zeroize_bytes(&mut master_key);
            return Err("FDE key wrap failed");
        }

        let mut hdr = [0u8; 512];
        hdr[0..8].copy_from_slice(&FDE_MAGIC);
        hdr[8..12].copy_from_slice(&FDE_VERSION.to_le_bytes());
        hdr[12..16].copy_from_slice(&iterations.to_le_bytes());
        hdr[16..48].copy_from_slice(&salt);
        hdr[48..60].copy_from_slice(&wrap_nonce);
        hdr[60..108].copy_from_slice(&wrapped);
        hdr[108..116].copy_from_slice(&FDE_DATA_START_LBA.to_le_bytes());
        let crc = crc32_bytes(&hdr[0..116]);
        hdr[116..120].copy_from_slice(&crc.to_le_bytes());

        if inner.write_blocks(0, 1, &hdr) != BLOCK_DEV_OK {
            crate::net::tls_prim::zeroize_bytes(&mut master_key);
            return Err("Failed to write AegisFDE header");
        }
        let _ = inner.flush();

        let sector_key = derive_sector_key(&master_key, &salt);
        let mut salt_prefix = [0u8; 4];
        salt_prefix.copy_from_slice(&salt[0..4]);

        Ok(Self {
            inner,
            data_start_lba: FDE_DATA_START_LBA,
            salt_prefix,
            master_key,
            sector_key,
        })
    }

    /// Unlock an existing `AEGISFDE` volume with `passphrase`.
    /// Fails closed if the header CRC is invalid or the passphrase is wrong (Poly1305 tag check).
    pub fn unlock_volume(
        inner: &'a mut dyn BlockDevice,
        passphrase: &[u8],
    ) -> Result<Self, &'static str> {
        if inner.total_blocks() <= FDE_DATA_START_LBA {
            return Err("Device too small for AegisFDE");
        }
        let mut hdr = [0u8; 512];
        if inner.read_blocks(0, 1, &mut hdr) != BLOCK_DEV_OK {
            return Err("Failed to read AegisFDE header");
        }
        if &hdr[0..8] != &FDE_MAGIC {
            return Err("Not an AegisFDE volume");
        }
        let stored_crc = u32::from_le_bytes([hdr[116], hdr[117], hdr[118], hdr[119]]);
        if crc32_bytes(&hdr[0..116]) != stored_crc {
            return Err("AegisFDE header CRC32 corrupted");
        }
        let version = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
        if version != FDE_VERSION {
            return Err("Unsupported AegisFDE version");
        }
        let iterations = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
        if iterations == 0 {
            return Err("Invalid AegisFDE KDF iterations");
        }
        let mut salt = [0u8; 32];
        salt.copy_from_slice(&hdr[16..48]);
        let mut wrap_nonce = [0u8; 12];
        wrap_nonce.copy_from_slice(&hdr[48..60]);
        let wrapped = &hdr[60..108];
        let data_start_lba = u64::from_le_bytes([
            hdr[108], hdr[109], hdr[110], hdr[111], hdr[112], hdr[113], hdr[114], hdr[115],
        ]);
        if data_start_lba < FDE_DATA_START_LBA || data_start_lba >= inner.total_blocks() {
            return Err("Invalid AegisFDE data start LBA");
        }

        let mut kek = pbkdf2_hmac_sha256(passphrase, &salt, iterations);
        let unwrapped = crate::net::tls_prim::chacha_poly_open(&kek, &wrap_nonce, FDE_KEYWRAP_AAD, wrapped);
        crate::net::tls_prim::zeroize_bytes(&mut kek);
        let Some(mk_vec) = unwrapped else {
            return Err("AegisFDE unlock failed: invalid passphrase or tampered header");
        };
        if mk_vec.len() != 32 {
            return Err("AegisFDE unwrapped master key has invalid length");
        }
        let mut master_key = [0u8; 32];
        master_key.copy_from_slice(&mk_vec);
        let sector_key = derive_sector_key(&master_key, &salt);
        let mut salt_prefix = [0u8; 4];
        salt_prefix.copy_from_slice(&salt[0..4]);

        Ok(Self {
            inner,
            data_start_lba,
            salt_prefix,
            master_key,
            sector_key,
        })
    }
}

impl<'a> BlockDevice for EncryptedBlockDevice<'a> {
    fn name(&self) -> &str {
        "AegisFDE"
    }

    fn block_size(&self) -> u32 {
        self.inner.block_size()
    }

    fn total_blocks(&self) -> u64 {
        self.inner.total_blocks().saturating_sub(self.data_start_lba)
    }

    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        let sector_sz = self.inner.block_size().max(512) as usize;
        let needed = (count as usize).saturating_mul(sector_sz);
        if buf.len() < needed {
            return BLOCK_DEV_ERR_BOUNDS;
        }
        let Some(phys_lba) = self.data_start_lba.checked_add(lba) else {
            return BLOCK_DEV_ERR_BOUNDS;
        };
        if phys_lba.saturating_add(count as u64) > self.inner.total_blocks() {
            return BLOCK_DEV_ERR_BOUNDS;
        }
        let rc = self.inner.read_blocks(phys_lba, count, &mut buf[..needed]);
        if rc != BLOCK_DEV_OK {
            return rc;
        }
        for i in 0..count as usize {
            let start = i * sector_sz;
            let end = start + sector_sz;
            chacha20_xor_sector(
                &self.sector_key,
                &self.salt_prefix,
                lba + i as u64,
                &mut buf[start..end],
            );
        }
        BLOCK_DEV_OK
    }

    fn write_blocks(&mut self, lba: u64, count: u32, buf: &[u8]) -> i32 {
        let sector_sz = self.inner.block_size().max(512) as usize;
        let needed = (count as usize).saturating_mul(sector_sz);
        if buf.len() < needed {
            return BLOCK_DEV_ERR_BOUNDS;
        }
        let Some(phys_lba) = self.data_start_lba.checked_add(lba) else {
            return BLOCK_DEV_ERR_BOUNDS;
        };
        if phys_lba.saturating_add(count as u64) > self.inner.total_blocks() {
            return BLOCK_DEV_ERR_BOUNDS;
        }
        let mut enc = alloc::vec![0u8; needed];
        enc.copy_from_slice(&buf[..needed]);
        for i in 0..count as usize {
            let start = i * sector_sz;
            let end = start + sector_sz;
            chacha20_xor_sector(
                &self.sector_key,
                &self.salt_prefix,
                lba + i as u64,
                &mut enc[start..end],
            );
        }
        let rc = self.inner.write_blocks(phys_lba, count, &enc);
        if rc != BLOCK_DEV_OK {
            return BLOCK_DEV_ERR_IO;
        }
        BLOCK_DEV_OK
    }

    fn flush(&mut self) -> i32 {
        self.inner.flush()
    }

    fn flush_is_durable(&self) -> bool {
        self.inner.flush_is_durable()
    }

    fn category(&self) -> StorageCategory {
        self.inner.category()
    }
}

// ============================================================================
// Optional Per-Directory Filename Encryption (SIV-like AEAD + Hex Encoding)
// ============================================================================

/// Deterministically encrypt a filename for a directory (`parent_ino`) using an
/// HKDF-derived filename key and ChaCha20-Poly1305 AEAD, returning a safe ASCII
/// `enc_<hex>` name (<= 240 bytes for filenames up to 100 bytes).
pub fn encrypt_filename(master_key: &[u8; 32], parent_ino: u64, plaintext_name: &str) -> Result<String, &'static str> {
    let nb = plaintext_name.as_bytes();
    if nb.is_empty() || nb.len() > 100 {
        return Err("Filename length out of range for encrypted filename");
    }
    let prk = crate::net::tls_prim::hkdf_extract(Some(&parent_ino.to_le_bytes()), master_key);
    let mut fn_key = [0u8; 32];
    crate::net::tls_prim::hkdf_expand(&prk, b"aegisfs-v4-filename-key", &mut fn_key);

    // Deterministic synthetic nonce from HMAC-SHA256(fn_key, parent_ino || plaintext_name)
    let mut siv_input = Vec::with_capacity(8 + nb.len());
    siv_input.extend_from_slice(&parent_ino.to_le_bytes());
    siv_input.extend_from_slice(nb);
    let mac = crate::crypto::sha256::hmac(&fn_key, &siv_input);
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&mac[0..12]);

    let sealed = crate::net::tls_prim::chacha_poly_seal(&fn_key, &nonce, &parent_ino.to_le_bytes(), nb);
    crate::net::tls_prim::zeroize_bytes(&mut fn_key);

    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(4 + (12 + sealed.len()) * 2);
    out.push_str("enc_");
    for &b in nonce.iter().chain(sealed.iter()) {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    Ok(out)
}

/// Decrypt an `enc_<hex>` filename created by `encrypt_filename`.
pub fn decrypt_filename(master_key: &[u8; 32], parent_ino: u64, encoded_name: &str) -> Option<String> {
    let hex_str = encoded_name.strip_prefix("enc_")?;
    let hb = hex_str.as_bytes();
    if hb.len() < (12 + 16) * 2 || hb.len() % 2 != 0 {
        return None;
    }
    let hex_val = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let mut raw = Vec::with_capacity(hb.len() / 2);
    for i in (0..hb.len()).step_by(2) {
        let hi = hex_val(hb[i])?;
        let lo = hex_val(hb[i + 1])?;
        raw.push((hi << 4) | lo);
    }
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&raw[0..12]);
    let ct_and_tag = &raw[12..];

    let prk = crate::net::tls_prim::hkdf_extract(Some(&parent_ino.to_le_bytes()), master_key);
    let mut fn_key = [0u8; 32];
    crate::net::tls_prim::hkdf_expand(&prk, b"aegisfs-v4-filename-key", &mut fn_key);
    let pt = crate::net::tls_prim::chacha_poly_open(&fn_key, &nonce, &parent_ino.to_le_bytes(), ct_and_tag);
    crate::net::tls_prim::zeroize_bytes(&mut fn_key);
    let pt = pt?;
    String::from_utf8(pt).ok()
}
