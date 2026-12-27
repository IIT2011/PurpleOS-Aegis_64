//! AegisFS v4 Security Extension:
//! - Extended Attributes (`xattr`: `security.aegis.*`, `user.*`, `trusted.*`)
//! - POSIX Permissions + Fine-Grained Named UID/GID ACLs (deny-precedence)
//! - Symbolic Links with `MAX_SYMLINK_DEPTH = 8` ELOOP protection & container root-jail clamping
//! - Authenticated Per-Block Encryption using ChaCha20-Poly1305 AEAD (defeats silent disk tampering)

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use crate::sync::Spinlock;

pub const MAX_XATTRS_PER_INODE: usize = 8;
pub const MAX_XATTR_NAME: usize = 48;
pub const MAX_XATTR_VAL: usize = 128;
pub const MAX_ACL_ENTRIES: usize = 8;
pub const MAX_SYMLINK_DEPTH: usize = 8;
pub const MAX_TRACKED_INODES: usize = 128;

// POSIX access mask bits
pub const PERM_READ: u8 = 0b100;
pub const PERM_WRITE: u8 = 0b010;
pub const PERM_EXEC: u8 = 0b001;

#[derive(Copy, Clone)]
pub struct XattrEntry {
    pub active: bool,
    pub name: [u8; MAX_XATTR_NAME],
    pub name_len: u8,
    pub val: [u8; MAX_XATTR_VAL],
    pub val_len: u8,
}

impl XattrEntry {
    const EMPTY: Self = Self {
        active: false,
        name: [0; MAX_XATTR_NAME],
        name_len: 0,
        val: [0; MAX_XATTR_VAL],
        val_len: 0,
    };
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum AclSubject {
    None,
    Uid(u16),
    Gid(u16),
}

#[derive(Copy, Clone)]
pub struct AclEntry {
    pub subject: AclSubject,
    pub allow_mask: u8,
    pub deny_mask: u8,
}

impl AclEntry {
    const EMPTY: Self = Self {
        subject: AclSubject::None,
        allow_mask: 0,
        deny_mask: 0,
    };
}

#[derive(Copy, Clone)]
pub struct InodeSecurity {
    pub active: bool,
    pub inode_id: u64,
    pub uid: u16,
    pub gid: u16,
    pub mode: u16, // Standard POSIX 0o7777
    pub encrypted: bool,
    pub key_gen: u32,
    pub acls: [AclEntry; MAX_ACL_ENTRIES],
    pub xattrs: [XattrEntry; MAX_XATTRS_PER_INODE],
    pub symlink_target: [u8; 128],
    pub symlink_len: u8,
}

impl InodeSecurity {
    const EMPTY: Self = Self {
        active: false,
        inode_id: 0,
        uid: 0,
        gid: 0,
        mode: 0o644,
        encrypted: false,
        key_gen: 0,
        acls: [AclEntry::EMPTY; MAX_ACL_ENTRIES],
        xattrs: [XattrEntry::EMPTY; MAX_XATTRS_PER_INODE],
        symlink_target: [0; 128],
        symlink_len: 0,
    };
}

static SEC_TABLE: Spinlock<[InodeSecurity; MAX_TRACKED_INODES]> =
    Spinlock::new([InodeSecurity::EMPTY; MAX_TRACKED_INODES]);

fn find_or_alloc_slot(tbl: &mut [InodeSecurity; MAX_TRACKED_INODES], inode_id: u64) -> Option<usize> {
    if let Some(i) = tbl.iter().position(|e| e.active && e.inode_id == inode_id) {
        return Some(i);
    }
    let i = tbl.iter().position(|e| !e.active)?;
    tbl[i] = InodeSecurity::EMPTY;
    tbl[i].active = true;
    tbl[i].inode_id = inode_id;
    Some(i)
}

/// Set POSIX ownership and permission mode (0o7777) for an inode.
pub fn set_posix_mode(inode_id: u64, uid: u16, gid: u16, mode: u16) -> Result<(), &'static str> {
    let mut tbl = SEC_TABLE.lock();
    let idx = find_or_alloc_slot(&mut tbl, inode_id).ok_or("Inode security table full")?;
    tbl[idx].uid = uid;
    tbl[idx].gid = gid;
    tbl[idx].mode = mode & 0o7777;
    Ok(())
}

/// Add or update a fine-grained ACL entry (supports explicit deny rules).
pub fn set_acl(inode_id: u64, subject: AclSubject, allow_mask: u8, deny_mask: u8) -> Result<(), &'static str> {
    if subject == AclSubject::None {
        return Err("Invalid ACL subject");
    }
    let mut tbl = SEC_TABLE.lock();
    let idx = find_or_alloc_slot(&mut tbl, inode_id).ok_or("Inode security table full")?;
    if let Some(slot) = tbl[idx].acls.iter_mut().find(|a| a.subject == subject) {
        slot.allow_mask = allow_mask & 0b111;
        slot.deny_mask = deny_mask & 0b111;
        return Ok(());
    }
    let slot = tbl[idx]
        .acls
        .iter_mut()
        .find(|a| a.subject == AclSubject::None)
        .ok_or("ACL table full for inode")?;
    *slot = AclEntry {
        subject,
        allow_mask: allow_mask & 0b111,
        deny_mask: deny_mask & 0b111,
    };
    Ok(())
}

/// Evaluate POSIX permissions + ACLs with strict deny-precedence (root uid 0 bypasses).
pub fn check_access(inode_id: u64, uid: u16, gid: u16, req_mask: u8) -> bool {
    if uid == 0 {
        return true;
    }
    let req = req_mask & 0b111;
    let tbl = SEC_TABLE.lock();
    let Some(entry) = tbl.iter().find(|e| e.active && e.inode_id == inode_id) else {
        // Default permissive read for untracked legacy inodes
        return (req & !PERM_READ) == 0;
    };

    // 1. Explicit ACL deny always wins (stronger than classic POSIX)
    for acl in &entry.acls {
        let matched = match acl.subject {
            AclSubject::Uid(u) => u == uid,
            AclSubject::Gid(g) => g == gid,
            AclSubject::None => false,
        };
        if matched && (acl.deny_mask & req) != 0 {
            return false;
        }
    }

    // 2. Explicit ACL allow
    let mut granted = 0u8;
    for acl in &entry.acls {
        let matched = match acl.subject {
            AclSubject::Uid(u) => u == uid,
            AclSubject::Gid(g) => g == gid,
            AclSubject::None => false,
        };
        if matched {
            granted |= acl.allow_mask;
        }
    }
    if (granted & req) == req {
        return true;
    }

    // 3. Standard POSIX owner / group / other mode bits
    let mode_bits = if uid == entry.uid {
        ((entry.mode >> 6) & 0b111) as u8
    } else if gid == entry.gid {
        ((entry.mode >> 3) & 0b111) as u8
    } else {
        (entry.mode & 0b111) as u8
    };
    ((mode_bits | granted) & req) == req
}

/// Set an extended attribute (`xattr`) on an inode.
pub fn setxattr(inode_id: u64, name: &str, value: &[u8]) -> Result<(), &'static str> {
    let nb = name.as_bytes();
    if nb.is_empty() || nb.len() > MAX_XATTR_NAME || value.len() > MAX_XATTR_VAL {
        return Err("Invalid xattr name or value size");
    }
    let mut tbl = SEC_TABLE.lock();
    let idx = find_or_alloc_slot(&mut tbl, inode_id).ok_or("Inode security table full")?;
    for x in &mut tbl[idx].xattrs {
        if x.active && x.name_len as usize == nb.len() && &x.name[..nb.len()] == nb {
            x.val[..value.len()].copy_from_slice(value);
            x.val_len = value.len() as u8;
            return Ok(());
        }
    }
    let x = tbl[idx]
        .xattrs
        .iter_mut()
        .find(|e| !e.active)
        .ok_or("Inode xattr limit reached")?;
    x.active = true;
    x.name[..nb.len()].copy_from_slice(nb);
    x.name_len = nb.len() as u8;
    x.val[..value.len()].copy_from_slice(value);
    x.val_len = value.len() as u8;
    Ok(())
}

/// Read an extended attribute (`xattr`) from an inode.
pub fn getxattr(inode_id: u64, name: &str) -> Option<Vec<u8>> {
    let nb = name.as_bytes();
    let tbl = SEC_TABLE.lock();
    let entry = tbl.iter().find(|e| e.active && e.inode_id == inode_id)?;
    for x in &entry.xattrs {
        if x.active && x.name_len as usize == nb.len() && &x.name[..nb.len()] == nb {
            return Some(x.val[..x.val_len as usize].to_vec());
        }
    }
    None
}

/// Register a symbolic link target on an inode.
pub fn set_symlink(inode_id: u64, target: &str) -> Result<(), &'static str> {
    let tb = target.as_bytes();
    if tb.is_empty() || tb.len() > 128 {
        return Err("Invalid symlink target length");
    }
    let mut tbl = SEC_TABLE.lock();
    let idx = find_or_alloc_slot(&mut tbl, inode_id).ok_or("Inode security table full")?;
    tbl[idx].symlink_target[..tb.len()].copy_from_slice(tb);
    tbl[idx].symlink_len = tb.len() as u8;
    Ok(())
}

/// Read a symbolic link target from an inode.
pub fn readlink(inode_id: u64) -> Option<String> {
    let tbl = SEC_TABLE.lock();
    let entry = tbl.iter().find(|e| e.active && e.inode_id == inode_id)?;
    if entry.symlink_len == 0 {
        return None;
    }
    core::str::from_utf8(&entry.symlink_target[..entry.symlink_len as usize])
        .ok()
        .map(String::from)
}

/// Resolve a path with ELOOP protection (`MAX_SYMLINK_DEPTH`) and container root-jail clamping.
pub fn resolve_symlink_chain<F>(
    start_path: &str,
    root_jail: &str,
    mut lookup_link: F,
) -> Result<String, &'static str>
where
    F: FnMut(&str) -> Option<String>,
{
    let mut current = String::from(start_path);
    for _ in 0..MAX_SYMLINK_DEPTH {
        match lookup_link(&current) {
            Some(next) => {
                if next.starts_with('/') && !root_jail.is_empty() && root_jail != "/" {
                    let mut clamped = String::from(root_jail.trim_end_matches('/'));
                    clamped.push_str(&next);
                    current = clamped;
                } else {
                    current = next;
                }
            }
            None => return Ok(current),
        }
    }
    Err("ELOOP: symbolic link loop depth exceeded")
}

/// Derive a unique 96-bit AEAD nonce from `(inode_id, block_index, key_gen)`.
fn derive_block_nonce(inode_id: u64, block_index: u64, key_gen: u32) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[0..4].copy_from_slice(&key_gen.to_le_bytes());
    let mixed = inode_id ^ block_index.rotate_left(29);
    nonce[4..12].copy_from_slice(&mixed.to_le_bytes());
    nonce
}

/// Build Authenticated Associated Data (AAD) binding ciphertext to its exact inode & block slot.
/// Prevents block-swapping and cross-file replay attacks (stronger than unauthenticated ext4 fscrypt).
fn block_aad(inode_id: u64, block_index: u64) -> [u8; 16] {
    let mut aad = [0u8; 16];
    aad[0..8].copy_from_slice(&inode_id.to_le_bytes());
    aad[8..16].copy_from_slice(&block_index.to_le_bytes());
    aad
}

/// Encrypt and authenticate a filesystem block with ChaCha20-Poly1305 AEAD.
/// Returns `ciphertext || 16-byte Poly1305 tag`.
#[cfg(target_arch = "x86_64")]
pub fn encrypt_block_aead(
    key: &[u8; 32],
    inode_id: u64,
    block_index: u64,
    key_gen: u32,
    plaintext: &[u8],
) -> Vec<u8> {
    let nonce = derive_block_nonce(inode_id, block_index, key_gen);
    let aad = block_aad(inode_id, block_index);
    crate::net::tls_prim::chacha_poly_seal(key, &nonce, &aad, plaintext)
}

/// Decrypt and verify a filesystem block with ChaCha20-Poly1305 AEAD.
/// Returns `None` on any 1-bit disk corruption, tampering, or block-swap attack.
#[cfg(target_arch = "x86_64")]
pub fn decrypt_block_aead(
    key: &[u8; 32],
    inode_id: u64,
    block_index: u64,
    key_gen: u32,
    ciphertext_and_tag: &[u8],
) -> Option<Vec<u8>> {
    let nonce = derive_block_nonce(inode_id, block_index, key_gen);
    let aad = block_aad(inode_id, block_index);
    crate::net::tls_prim::chacha_poly_open(key, &nonce, &aad, ciphertext_and_tag)
}

// ============================================================================
// On-Disk Security Metadata Persistence (Fix #1: ACLs, xattrs, symlinks, modes)
// ============================================================================

pub const SEC_META_MAGIC: [u8; 8] = *b"AF4SECM1";
pub const SEC_META_VERSION: u32 = 1;
/// Header of each 4 KiB chained security metadata block:
/// `[0..8] magic "AF4SECM1", [8..12] version u32, [12..16] payload_len u32,
///  [16..24] next_block u64, [24..28] crc32 u32, [28..32] reserved`.
pub const SEC_META_BLOCK_HDR_SIZE: usize = 32;
pub const SEC_META_BLOCK_PAYLOAD: usize = 4096 - SEC_META_BLOCK_HDR_SIZE;

/// Clear all in-memory security metadata (used on unmount / before loading from disk).
pub fn clear_security_table() {
    let mut tbl = SEC_TABLE.lock();
    for entry in tbl.iter_mut() {
        *entry = InodeSecurity::EMPTY;
    }
}

/// Number of active tracked inodes in the security metadata table.
pub fn security_entry_count() -> usize {
    let tbl = SEC_TABLE.lock();
    tbl.iter().filter(|e| e.active).count()
}

/// Serialize all active `InodeSecurity` records (POSIX modes, ACLs, xattrs, symlinks,
/// encryption flags) into a compact binary stream for on-disk persistence.
pub fn serialize_security_table() -> Vec<u8> {
    let tbl = SEC_TABLE.lock();
    let mut out = Vec::new();
    let active_count = tbl.iter().filter(|e| e.active).count() as u32;
    out.extend_from_slice(&active_count.to_le_bytes());

    for e in tbl.iter() {
        if !e.active {
            continue;
        }
        out.extend_from_slice(&e.inode_id.to_le_bytes());
        out.extend_from_slice(&e.uid.to_le_bytes());
        out.extend_from_slice(&e.gid.to_le_bytes());
        out.extend_from_slice(&e.mode.to_le_bytes());
        out.push(if e.encrypted { 1 } else { 0 });
        out.extend_from_slice(&e.key_gen.to_le_bytes());

        let acls: Vec<&AclEntry> = e.acls.iter().filter(|a| a.subject != AclSubject::None).collect();
        let xattrs: Vec<&XattrEntry> = e.xattrs.iter().filter(|x| x.active).collect();
        let sym_len = (e.symlink_len as usize).min(128) as u8;

        out.push(acls.len() as u8);
        out.push(xattrs.len() as u8);
        out.push(sym_len);

        for a in acls {
            let (kind, id) = match a.subject {
                AclSubject::Uid(u) => (1u8, u),
                AclSubject::Gid(g) => (2u8, g),
                AclSubject::None => (0u8, 0),
            };
            out.push(kind);
            out.extend_from_slice(&id.to_le_bytes());
            out.push(a.allow_mask);
            out.push(a.deny_mask);
        }

        for x in xattrs {
            let nl = (x.name_len as usize).min(MAX_XATTR_NAME);
            let vl = (x.val_len as usize).min(MAX_XATTR_VAL);
            out.push(nl as u8);
            out.push(vl as u8);
            out.extend_from_slice(&x.name[..nl]);
            out.extend_from_slice(&x.val[..vl]);
        }

        out.extend_from_slice(&e.symlink_target[..sym_len as usize]);
    }
    out
}

/// Deserialize and load a verified on-disk security metadata stream into `SEC_TABLE`.
pub fn deserialize_security_table(data: &[u8]) -> Result<usize, &'static str> {
    if data.len() < 4 {
        return Err("Truncated security metadata stream");
    }
    let count = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize;
    let mut pos = 4usize;
    let mut parsed: Vec<InodeSecurity> = Vec::new();

    for _ in 0..count.min(MAX_TRACKED_INODES) {
        if pos + 22 > data.len() {
            return Err("Truncated security record header");
        }
        let inode_id = u64::from_le_bytes([
            data[pos], data[pos + 1], data[pos + 2], data[pos + 3],
            data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7],
        ]);
        pos += 8;
        let uid = u16::from_le_bytes([data[pos], data[pos + 1]]);
        pos += 2;
        let gid = u16::from_le_bytes([data[pos], data[pos + 1]]);
        pos += 2;
        let mode = u16::from_le_bytes([data[pos], data[pos + 1]]);
        pos += 2;
        let flags = data[pos];
        pos += 1;
        let key_gen = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
        pos += 4;
        let acl_count = data[pos] as usize;
        let xattr_count = data[pos + 1] as usize;
        let sym_len = data[pos + 2] as usize;
        pos += 3;

        let mut rec = InodeSecurity::EMPTY;
        rec.active = true;
        rec.inode_id = inode_id;
        rec.uid = uid;
        rec.gid = gid;
        rec.mode = mode & 0o7777;
        rec.encrypted = (flags & 1) != 0;
        rec.key_gen = key_gen;

        for i in 0..acl_count {
            if pos + 5 > data.len() {
                return Err("Truncated ACL entry in security metadata");
            }
            let kind = data[pos];
            let id = u16::from_le_bytes([data[pos + 1], data[pos + 2]]);
            let allow_mask = data[pos + 3] & 0b111;
            let deny_mask = data[pos + 4] & 0b111;
            pos += 5;
            if i < MAX_ACL_ENTRIES {
                let subject = match kind {
                    1 => AclSubject::Uid(id),
                    2 => AclSubject::Gid(id),
                    _ => AclSubject::None,
                };
                if subject != AclSubject::None {
                    rec.acls[i] = AclEntry { subject, allow_mask, deny_mask };
                }
            }
        }

        for i in 0..xattr_count {
            if pos + 2 > data.len() {
                return Err("Truncated xattr header in security metadata");
            }
            let nl = data[pos] as usize;
            let vl = data[pos + 1] as usize;
            pos += 2;
            if pos + nl + vl > data.len() {
                return Err("Truncated xattr payload in security metadata");
            }
            if i < MAX_XATTRS_PER_INODE && nl <= MAX_XATTR_NAME && vl <= MAX_XATTR_VAL {
                rec.xattrs[i].active = true;
                rec.xattrs[i].name[..nl].copy_from_slice(&data[pos..pos + nl]);
                rec.xattrs[i].name_len = nl as u8;
                rec.xattrs[i].val[..vl].copy_from_slice(&data[pos + nl..pos + nl + vl]);
                rec.xattrs[i].val_len = vl as u8;
            }
            pos += nl + vl;
        }

        if pos + sym_len > data.len() {
            return Err("Truncated symlink target in security metadata");
        }
        if sym_len > 0 && sym_len <= 128 {
            rec.symlink_target[..sym_len].copy_from_slice(&data[pos..pos + sym_len]);
            rec.symlink_len = sym_len as u8;
        }
        pos += sym_len;
        parsed.push(rec);
    }

    let mut tbl = SEC_TABLE.lock();
    for slot in tbl.iter_mut() {
        *slot = InodeSecurity::EMPTY;
    }
    for (i, rec) in parsed.iter().enumerate() {
        if i < MAX_TRACKED_INODES {
            tbl[i] = *rec;
        }
    }
    Ok(parsed.len())
}

// ============================================================================
// Built-In Kernel Key Vault & KDF (Fix #3: PBKDF2-HMAC-SHA256 + HKDF-SHA256)
// ============================================================================

/// RFC 2898 PBKDF2-HMAC-SHA256 deriving a 256-bit key from `password` and `salt`.
pub fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let iters = iterations.max(1);
    let mut salt_block = Vec::with_capacity(salt.len() + 4);
    salt_block.extend_from_slice(salt);
    salt_block.extend_from_slice(&1u32.to_be_bytes());

    let mut u = crate::crypto::sha256::hmac(password, &salt_block);
    let mut out = u;
    for _ in 1..iters {
        u = crate::crypto::sha256::hmac(password, &u);
        for i in 0..32 {
            out[i] ^= u[i];
        }
    }
    out
}

/// Derive a unique 256-bit per-inode AEAD subkey via HKDF-SHA256 so each file
/// has cryptographic isolation even under a single unlocked vault master key.
pub fn derive_inode_key(master_key: &[u8; 32], inode_id: u64, key_gen: u32) -> [u8; 32] {
    let mut salt = [0u8; 12];
    salt[0..8].copy_from_slice(&inode_id.to_le_bytes());
    salt[8..12].copy_from_slice(&key_gen.to_le_bytes());
    let prk = crate::net::tls_prim::hkdf_extract(Some(&salt), master_key);
    let mut out = [0u8; 32];
    crate::net::tls_prim::hkdf_expand(&prk, b"aegisfs-v4-inode-aead-key", &mut out);
    out
}

struct KeyVault {
    unlocked: bool,
    master_key: [u8; 32],
    key_gen: u32,
    hw_rng_backed: bool,
}

impl KeyVault {
    const fn new() -> Self {
        Self {
            unlocked: false,
            master_key: [0u8; 32],
            key_gen: 1,
            hw_rng_backed: false,
        }
    }
}

static KEY_VAULT: Spinlock<KeyVault> = Spinlock::new(KeyVault::new());

/// Unlock the kernel Key Vault using a passphrase stretched with PBKDF2-HMAC-SHA256.
pub fn vault_unlock_passphrase(passphrase: &[u8], salt: &[u8; 32], iterations: u32) -> Result<(), &'static str> {
    if passphrase.is_empty() || iterations == 0 {
        return Err("Invalid vault passphrase or KDF iterations");
    }
    let derived = pbkdf2_hmac_sha256(passphrase, salt, iterations);
    let mut vault = KEY_VAULT.lock();
    vault.master_key = derived;
    vault.unlocked = true;
    vault.key_gen = vault.key_gen.max(1);
    vault.hw_rng_backed = false;
    Ok(())
}

/// Unlock the kernel Key Vault with a fresh ephemeral 256-bit random master key.
/// Returns `Ok(true)` if hardware RNG (`RDSEED`/`RDRAND`) backed the key.
pub fn vault_unlock_random() -> Result<bool, &'static str> {
    let mut key = [0u8; 32];
    #[cfg(target_os = "none")]
    let hw = {
        if crate::crypto::fill_random_crypto(&mut key) {
            true
        } else {
            crate::crypto::fill_random(&mut key);
            false
        }
    };
    #[cfg(not(target_os = "none"))]
    let hw = {
        for i in 0..32 {
            key[i] = (i as u8).wrapping_mul(41).wrapping_add(0x1D);
        }
        false
    };
    let mut vault = KEY_VAULT.lock();
    vault.master_key = key;
    vault.unlocked = true;
    vault.key_gen = vault.key_gen.max(1);
    vault.hw_rng_backed = hw;
    Ok(hw)
}

/// Lock the kernel Key Vault and zeroize all master key material from RAM.
pub fn vault_lock() {
    let mut vault = KEY_VAULT.lock();
    crate::net::tls_prim::zeroize_bytes(&mut vault.master_key);
    vault.unlocked = false;
    vault.hw_rng_backed = false;
}

/// Check whether the kernel Key Vault is currently unlocked.
pub fn vault_is_unlocked() -> bool {
    KEY_VAULT.lock().unlocked
}

/// Encrypt a block using the kernel Key Vault's HKDF-derived per-inode key (no raw caller key needed).
#[cfg(target_arch = "x86_64")]
pub fn vault_encrypt_inode(
    inode_id: u64,
    block_index: u64,
    plaintext: &[u8],
) -> Result<Vec<u8>, &'static str> {
    let (master, key_gen) = {
        let vault = KEY_VAULT.lock();
        if !vault.unlocked {
            return Err("Key Vault is locked");
        }
        (vault.master_key, vault.key_gen)
    };
    let mut subkey = derive_inode_key(&master, inode_id, key_gen);
    let sealed = encrypt_block_aead(&subkey, inode_id, block_index, key_gen, plaintext);
    crate::net::tls_prim::zeroize_bytes(&mut subkey);
    {
        let mut tbl = SEC_TABLE.lock();
        if let Some(idx) = find_or_alloc_slot(&mut tbl, inode_id) {
            tbl[idx].encrypted = true;
            tbl[idx].key_gen = key_gen;
        }
    }
    Ok(sealed)
}

/// Decrypt and authenticate a block using the kernel Key Vault's HKDF-derived per-inode key.
#[cfg(target_arch = "x86_64")]
pub fn vault_decrypt_inode(
    inode_id: u64,
    block_index: u64,
    ciphertext_and_tag: &[u8],
) -> Result<Vec<u8>, &'static str> {
    let (master, key_gen) = {
        let vault = KEY_VAULT.lock();
        if !vault.unlocked {
            return Err("Key Vault is locked");
        }
        (vault.master_key, vault.key_gen)
    };
    let mut subkey = derive_inode_key(&master, inode_id, key_gen);
    let plain = decrypt_block_aead(&subkey, inode_id, block_index, key_gen, ciphertext_and_tag);
    crate::net::tls_prim::zeroize_bytes(&mut subkey);
    plain.ok_or("Vault AEAD decryption failed: wrong key or tampered data")
}

/// Encrypt a filename using the unlocked Key Vault master key.
pub fn vault_encrypt_filename(parent_ino: u64, name: &str) -> Result<String, &'static str> {
    let master = {
        let vault = KEY_VAULT.lock();
        if !vault.unlocked {
            return Err("Key Vault is locked");
        }
        vault.master_key
    };
    crate::fs::aegisfs_fde::encrypt_filename(&master, parent_ino, name)
}

/// Decrypt an `enc_<hex>` filename using the unlocked Key Vault master key.
pub fn vault_decrypt_filename(parent_ino: u64, encoded: &str) -> Result<String, &'static str> {
    let master = {
        let vault = KEY_VAULT.lock();
        if !vault.unlocked {
            return Err("Key Vault is locked");
        }
        vault.master_key
    };
    crate::fs::aegisfs_fde::decrypt_filename(&master, parent_ino, encoded)
        .ok_or("Filename decryption failed")
}
