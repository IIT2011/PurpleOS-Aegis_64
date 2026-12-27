//! AegisFS v4 Per-Block Data Checksum Engine (Fix #2):
//! - Computes and verifies IEEE CRC32 checksums on unencrypted file data blocks
//! - Defeats silent disk bit-rot and out-of-band raw-sector tampering
//! - Serializes/deserializes to chained on-disk 4 KiB metadata blocks (`AF4CSUM1`)
//!   linked from v4 superblock offset `0x148`.

extern crate alloc;

use alloc::vec::Vec;
use crate::sync::Spinlock;

pub const CSUM_MAGIC: [u8; 8] = *b"AF4CSUM1";
/// Superblock offset for the 24-byte data checksum directory pointer:
/// `[0..8] magic "AF4CSUM1", [8..16] root_block u64, [16..20] entry_count u32, [20..24] hdr_crc32 u32`.
pub const PFS4_SB_CSUM_OFFSET: usize = 0x148;
/// Header size of each on-disk 4 KiB checksum block:
/// `[0..8] magic, [8..12] count u32, [12..20] next_block u64, [20..24] block_crc32 u32`.
pub const CSUM_BLOCK_HDR_SIZE: usize = 24;
/// Each entry is 12 bytes: `(block_num: u64, crc32: u32)`.
pub const CSUM_ENTRY_SIZE: usize = 12;
pub const CSUM_ENTRIES_PER_BLOCK: usize = (4096 - CSUM_BLOCK_HDR_SIZE) / CSUM_ENTRY_SIZE;

struct CsumStore {
    vol_tag: u64,
    entries: Vec<(u64, u32)>,
    verified_ok: u64,
    mismatches: u64,
    dirty: bool,
}

impl CsumStore {
    const fn new() -> Self {
        Self {
            vol_tag: 0,
            entries: Vec::new(),
            verified_ok: 0,
            mismatches: 0,
            dirty: false,
        }
    }
}

static CSUM_STORE: Spinlock<CsumStore> = Spinlock::new(CsumStore::new());

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut j = 0;
        while j < 8 {
            if c & 1 != 0 {
                c = (c >> 1) ^ 0xEDB8_8320;
            } else {
                c >>= 1;
            }
            j += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

/// Table-accelerated IEEE CRC32 (matches `aegisfs_v4::crc32`, ~8x faster than bit-loop).
pub fn crc32_bytes(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc = CRC32_TABLE[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

/// Returns `true` when in-memory block checksums have unpersisted changes.
pub fn is_dirty() -> bool {
    CSUM_STORE.lock().dirty
}

/// Marks the in-memory checksum store clean after an on-disk flush.
pub fn clear_dirty() {
    CSUM_STORE.lock().dirty = false;
}

/// Record or update the CRC32 checksum for physical data block `block_num`.
pub fn record_block_checksum(block_num: u64, data: &[u8]) {
    let csum = crc32_bytes(data);
    let mut store = CSUM_STORE.lock();
    match store.entries.binary_search_by_key(&block_num, |&(b, _)| b) {
        Ok(idx) => {
            if store.entries[idx].1 != csum {
                store.entries[idx].1 = csum;
                store.dirty = true;
            }
        }
        Err(idx) => {
            store.entries.insert(idx, (block_num, csum));
            store.dirty = true;
        }
    }
}

/// Verify `data` against the recorded checksum for `block_num` (if present).
/// Returns `Err` immediately on any 1-bit mismatch (bit-rot or disk tampering).
pub fn verify_block_checksum(block_num: u64, data: &[u8]) -> Result<(), &'static str> {
    let mut store = CSUM_STORE.lock();
    if let Ok(idx) = store.entries.binary_search_by_key(&block_num, |&(b, _)| b) {
        let expected = store.entries[idx].1;
        let actual = crc32_bytes(data);
        if actual != expected {
            store.mismatches = store.mismatches.saturating_add(1);
            return Err("Data block checksum mismatch (bit-rot or tampering detected)");
        }
        store.verified_ok = store.verified_ok.saturating_add(1);
    }
    Ok(())
}

/// Remove a checksum entry when a data block is freed/truncated.
pub fn remove_block_checksum(block_num: u64) {
    let mut store = CSUM_STORE.lock();
    if let Ok(idx) = store.entries.binary_search_by_key(&block_num, |&(b, _)| b) {
        store.entries.remove(idx);
        store.dirty = true;
    }
}

/// Clear all tracked checksums (e.g. on remount).
pub fn clear_checksums() {
    let mut store = CSUM_STORE.lock();
    store.entries.clear();
    store.verified_ok = 0;
    store.mismatches = 0;
    store.dirty = false;
}

/// Return `(verified_ok, mismatches, tracked_blocks)`.
pub fn checksum_stats() -> (u64, u64, usize) {
    let store = CSUM_STORE.lock();
    (store.verified_ok, store.mismatches, store.entries.len())
}

/// Snapshot all `(block_num, expected_crc32)` pairs for on-disk persistence or scrub.
pub fn snapshot_entries() -> Vec<(u64, u32)> {
    let store = CSUM_STORE.lock();
    store.entries.clone()
}

/// Load verified `(block_num, crc32)` pairs from disk, replacing current entries.
pub fn load_entries(mut entries: Vec<(u64, u32)>) {
    entries.sort_by_key(|&(b, _)| b);
    entries.dedup_by_key(|e| e.0);
    let mut store = CSUM_STORE.lock();
    store.entries = entries;
    store.dirty = false;
}

/// Switch active volume tag; clears stale checksums only when mounting a different volume.
pub fn set_volume_tag(tag: u64) {
    let mut store = CSUM_STORE.lock();
    if store.vol_tag != tag {
        store.vol_tag = tag;
        store.entries.clear();
        store.verified_ok = 0;
        store.mismatches = 0;
    }
}
