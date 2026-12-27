//! Self-contained User Data Vault (`APDATA01`) for `.apapplication` bundles.
//!
//! A mutable `APDATA01` vault may be appended strictly **after** the immutable
//! Ed25519-signed `APAPP200` core (`bytes[core_end..]`). Because signature
//! verification covers only `bytes[..core_end]`, applications can store their
//! configuration, preferences, and user data inside the single `.apapplication`
//! file without invalidating publisher signatures.
//!
//! Any trailing bytes after `core_end` that do not form a valid, CRC-checked
//! `APDATA01` vault with a matching footer are rejected (fail-closed).

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::str;

pub const HEADER_MAGIC: &[u8; 8] = b"APDATA01";
pub const FOOTER_MAGIC: &[u8; 8] = b"ENDDATA1";
pub const FORMAT_VERSION: u32 = 1;
pub const HEADER_SIZE: usize = 32;
pub const FOOTER_SIZE: usize = 16;
pub const MAX_ENTRIES: usize = 128;
pub const MAX_KEY_LEN: usize = 128;
pub const MAX_DATA_BYTES: usize = 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Truncated,
    BadMagic,
    UnsupportedVersion,
    BadFlags,
    BadFooter,
    OffsetMismatch,
    TooManyEntries,
    TooLarge,
    BadKey,
    BadChecksum,
    TrailingGarbage,
}

/// Pure IEEE 802.3 CRC-32 checksum over `bytes`.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
        }
    }
    !crc
}

/// Validate a vault key: 1..=128 UTF-8 bytes, no NUL/control characters,
/// no leading `/`, and no `..` path traversal segment.
pub fn valid_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_KEY_LEN {
        return false;
    }
    if bytes[0] == b'/' || bytes.iter().any(|&b| b == 0 || b < 0x20 || b == 0x7f) {
        return false;
    }
    if key.split('/').any(|seg| seg == "..") {
        return false;
    }
    true
}

fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let slice = buf.get(off..off + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let slice = buf.get(off..off + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Split a raw `.apapplication` file into its immutable signed core and an
/// optional validated `APDATA01` vault slice.
///
/// - If `core_end == bytes.len()`, returns `Ok((bytes, None))`.
/// - If trailing bytes exist, they must form a complete, CRC-verified
///   `APDATA01` vault whose footer `core_end` equals `core_end` and whose
///   `vault_total_len` equals `bytes.len() - core_end`.
pub fn split_signed_core(bytes: &[u8], core_end: usize) -> Result<(&[u8], Option<&[u8]>), Error> {
    if core_end > bytes.len() {
        return Err(Error::Truncated);
    }
    let core = &bytes[..core_end];
    if core_end == bytes.len() {
        return Ok((core, None));
    }
    let tail = &bytes[core_end..];
    validate_vault_slice(tail, core_end)?;
    Ok((core, Some(tail)))
}

/// Validate raw `APDATA01` bytes including header, CRC-32, bounded entry
/// framing, and footer consistency against `expected_core_end`.
pub fn validate_vault_slice(tail: &[u8], expected_core_end: usize) -> Result<(), Error> {
    if tail.len() < HEADER_SIZE + FOOTER_SIZE {
        return Err(Error::Truncated);
    }
    if &tail[0..8] != HEADER_MAGIC {
        return Err(Error::BadMagic);
    }
    let version = read_u32_le(tail, 8).ok_or(Error::Truncated)?;
    if version != FORMAT_VERSION {
        return Err(Error::UnsupportedVersion);
    }
    let entry_count = read_u32_le(tail, 12).ok_or(Error::Truncated)? as usize;
    if entry_count > MAX_ENTRIES {
        return Err(Error::TooManyEntries);
    }
    let flags = read_u32_le(tail, 16).ok_or(Error::Truncated)?;
    let reserved = read_u32_le(tail, 28).ok_or(Error::Truncated)?;
    if flags != 0 || reserved != 0 {
        return Err(Error::BadFlags);
    }
    let data_bytes = read_u32_le(tail, 20).ok_or(Error::Truncated)? as usize;
    if data_bytes > MAX_DATA_BYTES {
        return Err(Error::TooLarge);
    }
    let expected_crc = read_u32_le(tail, 24).ok_or(Error::Truncated)?;
    let total_len = HEADER_SIZE
        .checked_add(data_bytes)
        .and_then(|v| v.checked_add(FOOTER_SIZE))
        .ok_or(Error::TooLarge)?;
    if tail.len() != total_len {
        return Err(Error::TrailingGarbage);
    }

    let footer_off = HEADER_SIZE + data_bytes;
    let footer = &tail[footer_off..footer_off + FOOTER_SIZE];
    if &footer[8..16] != FOOTER_MAGIC {
        return Err(Error::BadFooter);
    }
    let footer_core_end = read_u32_le(footer, 0).ok_or(Error::BadFooter)? as usize;
    let footer_total_len = read_u32_le(footer, 4).ok_or(Error::BadFooter)? as usize;
    if footer_core_end != expected_core_end || footer_total_len != total_len {
        return Err(Error::OffsetMismatch);
    }

    let payload = &tail[HEADER_SIZE..footer_off];
    if crc32(payload) != expected_crc {
        return Err(Error::BadChecksum);
    }

    // Verify exact entry framing without allocating.
    let mut cursor = 0usize;
    for _ in 0..entry_count {
        let key_len = read_u16_le(payload, cursor).ok_or(Error::Truncated)? as usize;
        let val_len = read_u32_le(payload, cursor + 2).ok_or(Error::Truncated)? as usize;
        cursor = cursor.checked_add(6).ok_or(Error::TooLarge)?;
        let key_end = cursor.checked_add(key_len).ok_or(Error::TooLarge)?;
        let key_bytes = payload.get(cursor..key_end).ok_or(Error::Truncated)?;
        let key = str::from_utf8(key_bytes).map_err(|_| Error::BadKey)?;
        if !valid_key(key) {
            return Err(Error::BadKey);
        }
        let val_end = key_end.checked_add(val_len).ok_or(Error::TooLarge)?;
        if val_end > payload.len() {
            return Err(Error::Truncated);
        }
        cursor = val_end;
    }
    if cursor != payload.len() {
        return Err(Error::TrailingGarbage);
    }
    Ok(())
}

/// In-memory key-value view of an application's `APDATA01` user data vault.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Vault {
    entries: Vec<(String, Vec<u8>)>,
}

impl Vault {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn keys(&self) -> impl Iterator<Item = (&str, usize)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v.len()))
    }

    pub fn get(&self, key: &str) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_slice())
    }

    pub fn set(&mut self, key: &str, value: &[u8]) -> Result<(), Error> {
        if !valid_key(key) {
            return Err(Error::BadKey);
        }
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == key) {
            let cur_len = self.entries[pos].1.len();
            let new_total = self
                .encoded_payload_len()
                .saturating_sub(cur_len)
                .checked_add(value.len())
                .ok_or(Error::TooLarge)?;
            if new_total > MAX_DATA_BYTES {
                return Err(Error::TooLarge);
            }
            self.entries[pos].1.clear();
            self.entries[pos].1.extend_from_slice(value);
            return Ok(());
        }
        if self.entries.len() >= MAX_ENTRIES {
            return Err(Error::TooManyEntries);
        }
        let add = 6usize
            .checked_add(key.len())
            .and_then(|v| v.checked_add(value.len()))
            .ok_or(Error::TooLarge)?;
        let new_total = self
            .encoded_payload_len()
            .checked_add(add)
            .ok_or(Error::TooLarge)?;
        if new_total > MAX_DATA_BYTES {
            return Err(Error::TooLarge);
        }
        self.entries.push((key.to_string(), value.to_vec()));
        Ok(())
    }

    pub fn delete(&mut self, key: &str) -> bool {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == key) {
            self.entries.remove(pos);
            true
        } else {
            false
        }
    }

    /// Copy entries from `other` into `self` for any keys not already present
    /// in `self`. Used during upgrades to preserve existing user data.
    pub fn merge_missing_from(&mut self, other: &Vault) -> Result<(), Error> {
        for (k, v) in &other.entries {
            if self.get(k).is_none() {
                self.set(k, v)?;
            }
        }
        Ok(())
    }

    fn encoded_payload_len(&self) -> usize {
        self.entries
            .iter()
            .fold(0usize, |acc, (k, v)| acc.saturating_add(6 + k.len() + v.len()))
    }

    /// Decode a previously validated `APDATA01` vault slice.
    pub fn decode(tail: &[u8], expected_core_end: usize) -> Result<Self, Error> {
        if tail.is_empty() {
            return Ok(Self::new());
        }
        validate_vault_slice(tail, expected_core_end)?;
        let entry_count = read_u32_le(tail, 12).ok_or(Error::Truncated)? as usize;
        let data_bytes = read_u32_le(tail, 20).ok_or(Error::Truncated)? as usize;
        let payload = &tail[HEADER_SIZE..HEADER_SIZE + data_bytes];
        let mut cursor = 0usize;
        let mut entries = Vec::with_capacity(entry_count);
        for _ in 0..entry_count {
            let key_len = read_u16_le(payload, cursor).ok_or(Error::Truncated)? as usize;
            let val_len = read_u32_le(payload, cursor + 2).ok_or(Error::Truncated)? as usize;
            cursor += 6;
            let key = str::from_utf8(&payload[cursor..cursor + key_len])
                .map_err(|_| Error::BadKey)?
                .to_string();
            cursor += key_len;
            let val = payload[cursor..cursor + val_len].to_vec();
            cursor += val_len;
            entries.push((key, val));
        }
        Ok(Self { entries })
    }

    /// Encode this vault for attachment immediately after `core_end`.
    /// An empty vault encodes to zero bytes (no trailing overhead).
    pub fn encode(&self, core_end: usize) -> Result<Vec<u8>, Error> {
        if self.entries.is_empty() {
            return Ok(Vec::new());
        }
        if self.entries.len() > MAX_ENTRIES {
            return Err(Error::TooManyEntries);
        }
        let core_end_u32 = u32::try_from(core_end).map_err(|_| Error::TooLarge)?;
        let mut payload = Vec::new();
        for (k, v) in &self.entries {
            if !valid_key(k) {
                return Err(Error::BadKey);
            }
            let key_len = u16::try_from(k.len()).map_err(|_| Error::BadKey)?;
            let val_len = u32::try_from(v.len()).map_err(|_| Error::TooLarge)?;
            payload.extend_from_slice(&key_len.to_le_bytes());
            payload.extend_from_slice(&val_len.to_le_bytes());
            payload.extend_from_slice(k.as_bytes());
            payload.extend_from_slice(v);
        }
        if payload.len() > MAX_DATA_BYTES {
            return Err(Error::TooLarge);
        }
        let total_len = HEADER_SIZE
            .checked_add(payload.len())
            .and_then(|v| v.checked_add(FOOTER_SIZE))
            .ok_or(Error::TooLarge)?;
        let total_len_u32 = u32::try_from(total_len).map_err(|_| Error::TooLarge)?;
        let checksum = crc32(&payload);

        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(HEADER_MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // flags
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&checksum.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // reserved
        out.extend_from_slice(&payload);
        out.extend_from_slice(&core_end_u32.to_le_bytes());
        out.extend_from_slice(&total_len_u32.to_le_bytes());
        out.extend_from_slice(FOOTER_MAGIC);
        Ok(out)
    }

    /// Return a complete `.apapplication` byte vector combining the immutable
    /// signed core `bundle_bytes[..core_end]` with this encoded vault.
    pub fn apply_to_bundle(&self, bundle_bytes: &[u8], core_end: usize) -> Result<Vec<u8>, Error> {
        let core = bundle_bytes.get(..core_end).ok_or(Error::Truncated)?;
        let encoded = self.encode(core_end)?;
        let mut out = Vec::with_capacity(core.len() + encoded.len());
        out.extend_from_slice(core);
        out.extend_from_slice(&encoded);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_split() {
        let core = b"fake-signed-apapp200-core-bytes";
        let mut v = Vault::new();
        v.set("zyrix.installed_version", b"1.2.3").unwrap();
        v.set("prefs/theme.cfg", b"dark=1\n").unwrap();
        let combined = v.apply_to_bundle(core, core.len()).unwrap();
        let (split_core, tail) = split_signed_core(&combined, core.len()).unwrap();
        assert_eq!(split_core, core);
        let decoded = Vault::decode(tail.unwrap(), core.len()).unwrap();
        assert_eq!(decoded.get("zyrix.installed_version"), Some(&b"1.2.3"[..]));
        assert_eq!(decoded.get("prefs/theme.cfg"), Some(&b"dark=1\n"[..]));
        assert!(decoded.get("missing").is_none());
    }

    #[test]
    fn rejects_corruption_and_traversal() {
        let core = b"core";
        let mut v = Vault::new();
        assert_eq!(v.set("../escape", b"x"), Err(Error::BadKey));
        assert_eq!(v.set("/abs", b"x"), Err(Error::BadKey));
        v.set("ok", b"hello").unwrap();
        let mut combined = v.apply_to_bundle(core, core.len()).unwrap();
        let last_payload = combined.len() - FOOTER_SIZE - 1;
        combined[last_payload] ^= 0x01;
        assert_eq!(
            split_signed_core(&combined, core.len()),
            Err(Error::BadChecksum)
        );
    }

    #[test]
    fn rejects_trailing_garbage() {
        let bytes = b"core-garbage";
        assert_eq!(split_signed_core(bytes, 4), Err(Error::Truncated));
    }

    #[test]
    fn merge_preserves_user_keys() {
        let mut old_v = Vault::new();
        old_v.set("user.notes", b"keep me").unwrap();
        old_v.set("zyrix.installed_version", b"1.0.0").unwrap();
        let mut new_v = Vault::new();
        new_v.set("zyrix.installed_version", b"2.0.0").unwrap();
        new_v.merge_missing_from(&old_v).unwrap();
        assert_eq!(new_v.get("zyrix.installed_version"), Some(&b"2.0.0"[..]));
        assert_eq!(new_v.get("user.notes"), Some(&b"keep me"[..]));
    }
}
