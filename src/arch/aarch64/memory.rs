//! AegisARM64 early physical memory manager and kernel heap.
//!
//! A bitmap over the DTB memory range, with the kernel image, primary and
//! secondary stacks, the DTB and a reserved heap carved out.  The heap is a
//! bump allocator over a contiguous reserved run - enough to bring up the
//! alloc-based kernel subsystems; a reclaiming allocator replaces it later.

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicUsize, Ordering};

use crate::sync::Spinlock;

const FRAME_SIZE: usize = 4096;
const MAX_FRAMES: usize = 64 * 1024; // 256 MiB addressable
const HEAP_FRAMES: usize = 8 * 1024; // 32 MiB heap

static BITMAP: Spinlock<[u64; MAX_FRAMES / 64]> = Spinlock::new([u64::MAX; MAX_FRAMES / 64]);
static BASE: AtomicUsize = AtomicUsize::new(0);
static FRAMES: AtomicUsize = AtomicUsize::new(0);
static FREE_FRAMES: AtomicUsize = AtomicUsize::new(0);
static HEAP_CURSOR: AtomicUsize = AtomicUsize::new(0);
static HEAP_END: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" {
    static __bss_end: u8;
}

fn set_used(index: usize, used: bool) {
    let mut bitmap = BITMAP.lock();
    let word = index / 64;
    let bit = 1u64 << (index % 64);
    if used {
        bitmap[word] |= bit;
    } else {
        bitmap[word] &= !bit;
    }
}

fn is_used(index: usize) -> bool {
    BITMAP.lock()[index / 64] & (1u64 << (index % 64)) != 0
}

fn reserve_range(address: usize, size: usize) {
    let base = BASE.load(Ordering::Relaxed);
    let frames = FRAMES.load(Ordering::Relaxed);
    let first = address.saturating_sub(base) / FRAME_SIZE;
    let end = address.saturating_add(size).saturating_sub(base) / FRAME_SIZE + 1;
    for index in first..end.min(frames) {
        if !is_used(index) {
            set_used(index, true);
            FREE_FRAMES.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// Initialise the frame bitmap from the DTB memory node.
pub fn init(dtb_address: usize, dtb_size: usize) {
    let Some((base, size)) = crate::arch::aarch64::dtb::memory() else {
        crate::kprintln!("AegisARM64 memory: no DTB memory node, heap unavailable");
        return;
    };
    let frames = (size / FRAME_SIZE).min(MAX_FRAMES);
    BASE.store(base, Ordering::Relaxed);
    FRAMES.store(frames, Ordering::Relaxed);
    {
        // Start fully reserved, then release the usable RAM.
        let mut bitmap = BITMAP.lock();
        *bitmap = [u64::MAX; MAX_FRAMES / 64];
        for index in 0..frames {
            bitmap[index / 64] &= !(1u64 << (index % 64));
        }
    }
    FREE_FRAMES.store(frames, Ordering::Relaxed);

    // Boot core: kernel image, primary stack and the low identity window.
    reserve_range(base, 2 * 1024 * 1024);
    let bss_end = unsafe { &__bss_end as *const u8 as usize };
    if bss_end > base + 2 * 1024 * 1024 {
        reserve_range(base + 2 * 1024 * 1024, bss_end - (base + 2 * 1024 * 1024));
    }
    // Device tree handed over by the loader.
    if dtb_address != 0 {
        reserve_range(dtb_address, dtb_size.max(FRAME_SIZE));
    }
    crate::kprintln!(
        "AegisARM64 memory: {} MiB RAM at 0x{:x}, {} free frames",
        size / (1024 * 1024),
        base,
        FREE_FRAMES.load(Ordering::Relaxed)
    );
}

/// Claim one free frame.
pub fn alloc_frame() -> Option<usize> {
    let base = BASE.load(Ordering::Relaxed);
    let total = FRAMES.load(Ordering::Relaxed);
    for index in 0..total {
        if !is_used(index) {
            set_used(index, true);
            FREE_FRAMES.fetch_sub(1, Ordering::Relaxed);
            return Some(base + index * FRAME_SIZE);
        }
    }
    None
}

/// Claim one free frame and zero it (page tables must start clean).
pub fn alloc_zeroed_frame() -> Option<usize> {
    let frame = alloc_frame()?;
    unsafe { core::ptr::write_bytes(frame as *mut u8, 0, FRAME_SIZE) };
    Some(frame)
}

/// Reserve a contiguous run and return its base address.
fn reserve_contiguous(frames: usize) -> Option<usize> {
    let base = BASE.load(Ordering::Relaxed);
    let total = FRAMES.load(Ordering::Relaxed);
    let mut run = 0usize;
    let mut start = 0usize;
    for index in 0..total {
        if is_used(index) {
            run = 0;
            continue;
        }
        if run == 0 {
            start = index;
        }
        run += 1;
        if run == frames {
            for reserved in start..start + frames {
                set_used(reserved, true);
            }
            FREE_FRAMES.fetch_sub(frames, Ordering::Relaxed);
            return Some(base + start * FRAME_SIZE);
        }
    }
    None
}

/// Carve the kernel heap out of the frame map.
pub fn init_heap() {
    let Some(start) = reserve_contiguous(HEAP_FRAMES) else {
        crate::kprintln!("AegisARM64 memory: no contiguous heap run available");
        return;
    };
    HEAP_CURSOR.store(start, Ordering::Relaxed);
    HEAP_END.store(start + HEAP_FRAMES * FRAME_SIZE, Ordering::Relaxed);
    crate::kprintln!(
        "AegisARM64 memory: {} MiB kernel heap at 0x{:x}",
        HEAP_FRAMES * FRAME_SIZE / (1024 * 1024),
        start
    );
}

pub fn free_bytes() -> usize {
    FREE_FRAMES.load(Ordering::Relaxed) * FRAME_SIZE
}

pub fn heap_used_bytes() -> usize {
    HEAP_CURSOR.load(Ordering::Relaxed) - (HEAP_END.load(Ordering::Relaxed) - HEAP_FRAMES * FRAME_SIZE)
}

/// Bump allocator: deallocation is a no-op until a reclaiming allocator lands.
pub struct BumpHeap;

unsafe impl GlobalAlloc for BumpHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let align = layout.align().max(16);
        loop {
            let cursor = HEAP_CURSOR.load(Ordering::Relaxed);
            let start = match cursor.checked_add(align - 1) {
                Some(value) => value & !(align - 1),
                None => return core::ptr::null_mut(),
            };
            let end = match start.checked_add(layout.size()) {
                Some(value) => value,
                None => return core::ptr::null_mut(),
            };
            if end > HEAP_END.load(Ordering::Relaxed) {
                return core::ptr::null_mut();
            }
            if HEAP_CURSOR
                .compare_exchange(cursor, end, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                return start as *mut u8;
            }
        }
    }

    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {}
}

#[global_allocator]
static GLOBAL_HEAP: BumpHeap = BumpHeap;
