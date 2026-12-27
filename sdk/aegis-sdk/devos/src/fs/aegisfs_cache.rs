//! AegisFS v4 Block Read Cache & SSD TRIM/Discard Tracker.
//!
//! Zero-`unsafe`, zero-`unwrap` 64-entry LRU cache (256 KiB) for 4 KiB AegisFS
//! blocks, plus a bounded TRIM/discard log for freed blocks so NVMe/AHCI/VirtIO
//! storage drivers can reclaim unused flash pages.

extern crate alloc;

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::sync::Spinlock;

pub const CACHE_BLOCK_SIZE: usize = 4096;
pub const CACHE_CAPACITY: usize = 256;
pub const MAX_CACHE_CAPACITY: usize = 1024;
pub const MAX_PENDING_TRIMS: usize = 4096;
static DYNAMIC_CACHE_CAP: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(CACHE_CAPACITY);

/// Dynamically resize the AegisFS block cache (clamped to 16..=MAX_CACHE_CAPACITY blocks).
pub fn set_cache_capacity(entries: usize) -> usize {
    let clamped = entries.clamp(16, MAX_CACHE_CAPACITY);
    DYNAMIC_CACHE_CAP.store(clamped, Ordering::Relaxed);
    let mut st = BLOCK_CACHE.lock();
    if st.slots.len() > clamped {
        st.slots.truncate(clamped);
    }
    clamped
}

/// Current dynamic block cache capacity (in 4 KiB blocks).
pub fn cache_capacity() -> usize {
    DYNAMIC_CACHE_CAP.load(Ordering::Relaxed)
}

struct CacheSlot {
    valid: bool,
    block_idx: u64,
    last_used: u64,
    data: Box<[u8; CACHE_BLOCK_SIZE]>,
}

struct BlockCacheState {
    slots: Vec<CacheSlot>,
    clock: u64,
    pending_trims: Vec<u64>,
}

impl BlockCacheState {
    const fn new() -> Self {
        Self {
            slots: Vec::new(),
            clock: 0,
            pending_trims: Vec::new(),
        }
    }
}

static BLOCK_CACHE: Spinlock<BlockCacheState> = Spinlock::new(BlockCacheState::new());
static CACHE_HITS: AtomicU64 = AtomicU64::new(0);
static CACHE_MISSES: AtomicU64 = AtomicU64::new(0);
static TRIMMED_BLOCKS: AtomicU64 = AtomicU64::new(0);

#[derive(Copy, Clone, Debug, Default)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub trimmed_blocks: u64,
    pub cached_entries: usize,
    pub pending_trims: usize,
}

/// Look up a 4 KiB block in the LRU cache. Returns `true` on hit and fills `out`.
pub fn lookup_block(block_idx: u64, out: &mut [u8; CACHE_BLOCK_SIZE]) -> bool {
    let mut st = BLOCK_CACHE.lock();
    st.clock = st.clock.saturating_add(1);
    let now = st.clock;
    for slot in st.slots.iter_mut() {
        if slot.valid && slot.block_idx == block_idx {
            slot.last_used = now;
            out.copy_from_slice(&*slot.data);
            CACHE_HITS.fetch_add(1, Ordering::Relaxed);
            return true;
        }
    }
    CACHE_MISSES.fetch_add(1, Ordering::Relaxed);
    false
}

/// Insert or update a 4 KiB block in the LRU cache.
pub fn insert_block(block_idx: u64, data: &[u8; CACHE_BLOCK_SIZE]) {
    let mut st = BLOCK_CACHE.lock();
    st.clock = st.clock.saturating_add(1);
    let now = st.clock;

    for slot in st.slots.iter_mut() {
        if slot.valid && slot.block_idx == block_idx {
            slot.last_used = now;
            slot.data.copy_from_slice(data);
            return;
        }
    }

    if st.slots.len() < DYNAMIC_CACHE_CAP.load(Ordering::Relaxed) {
        let mut boxed = Box::new([0u8; CACHE_BLOCK_SIZE]);
        boxed.copy_from_slice(data);
        st.slots.push(CacheSlot {
            valid: true,
            block_idx,
            last_used: now,
            data: boxed,
        });
        return;
    }

    // Evict least-recently-used slot.
    let mut victim = 0usize;
    let mut oldest = u64::MAX;
    for (i, slot) in st.slots.iter().enumerate() {
        if !slot.valid {
            victim = i;
            break;
        }
        if slot.last_used < oldest {
            oldest = slot.last_used;
            victim = i;
        }
    }
    if let Some(slot) = st.slots.get_mut(victim) {
        slot.valid = true;
        slot.block_idx = block_idx;
        slot.last_used = now;
        slot.data.copy_from_slice(data);
    }
}

/// Invalidate a single block (called on write or free).
pub fn invalidate_block(block_idx: u64) {
    let mut st = BLOCK_CACHE.lock();
    for slot in st.slots.iter_mut() {
        if slot.valid && slot.block_idx == block_idx {
            slot.valid = false;
        }
    }
}

/// Invalidate all cached blocks (called on mount/unmount/snapshot restore).
pub fn invalidate_all() {
    let mut st = BLOCK_CACHE.lock();
    for slot in st.slots.iter_mut() {
        slot.valid = false;
    }
}

/// Record a freed 4 KiB block for SSD TRIM/discard coalescing.
pub fn record_trim_block(block_idx: u64) {
    let mut st = BLOCK_CACHE.lock();
    for slot in st.slots.iter_mut() {
        if slot.valid && slot.block_idx == block_idx {
            slot.valid = false;
        }
    }
    if st.pending_trims.len() < MAX_PENDING_TRIMS {
        st.pending_trims.push(block_idx);
    }
    TRIMMED_BLOCKS.fetch_add(1, Ordering::Relaxed);
}

/// Drain pending TRIM block indices for a storage driver's discard queue.
pub fn drain_pending_trims() -> Vec<u64> {
    let mut st = BLOCK_CACHE.lock();
    core::mem::take(&mut st.pending_trims)
}

/// Returns live cache and TRIM telemetry.
pub fn stats() -> CacheStats {
    let st = BLOCK_CACHE.lock();
    CacheStats {
        hits: CACHE_HITS.load(Ordering::Relaxed),
        misses: CACHE_MISSES.load(Ordering::Relaxed),
        trimmed_blocks: TRIMMED_BLOCKS.load(Ordering::Relaxed),
        cached_entries: st.slots.iter().filter(|s| s.valid).count(),
        pending_trims: st.pending_trims.len(),
    }
}
