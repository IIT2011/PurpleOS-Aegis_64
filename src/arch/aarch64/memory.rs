//! AegisARM64 early physical memory manager.
//!
//! A bitmap over the DTB memory range, with the kernel image, primary and
//! secondary stacks and the DTB carved out.  Allocation and release are
//! serialized by one bitmap lock so bring-up code and AP cores can allocate
//! frames concurrently.  The dynamic kernel heap itself lives in
//! [`crate::mm::heap`], which draws its frames from this manager.

use core::sync::atomic::{AtomicUsize, Ordering};

use crate::sync::Spinlock;

const FRAME_SIZE: usize = 4096;
const MAX_FRAMES: usize = 64 * 1024; // 256 MiB addressable
const BITMAP_WORDS: usize = MAX_FRAMES / 64;

static BITMAP: Spinlock<[u64; BITMAP_WORDS]> = Spinlock::new([u64::MAX; BITMAP_WORDS]);
static BASE: AtomicUsize = AtomicUsize::new(0);
static FRAMES: AtomicUsize = AtomicUsize::new(0);
static FREE_FRAMES: AtomicUsize = AtomicUsize::new(0);
static RESERVED_FRAMES: AtomicUsize = AtomicUsize::new(0);
static ALLOCATED_FRAMES: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" {
    static __bss_end: u8;
}

fn bit_used(bitmap: &[u64; BITMAP_WORDS], index: usize) -> bool {
    bitmap[index / 64] & (1u64 << (index % 64)) != 0
}

fn bit_set(bitmap: &mut [u64; BITMAP_WORDS], index: usize, used: bool) {
    let word = index / 64;
    let bit = 1u64 << (index % 64);
    if used {
        bitmap[word] |= bit;
    } else {
        bitmap[word] &= !bit;
    }
}

/// Reserve `count` contiguous free frames. Returns the frame index.
fn reserve_run(bitmap: &mut [u64; BITMAP_WORDS], frames: usize, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let mut run = 0usize;
    let mut start = 0usize;
    for index in 0..frames {
        if bit_used(bitmap, index) {
            run = 0;
            continue;
        }
        if run == 0 {
            start = index;
        }
        run += 1;
        if run == count {
            for reserved in start..start + count {
                bit_set(bitmap, reserved, true);
            }
            return Some(start);
        }
    }
    None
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
        *bitmap = [u64::MAX; BITMAP_WORDS];
        for index in 0..frames {
            bit_set(&mut bitmap, index, false);
        }
        // Boot core: kernel image, primary stack and the low identity window.
        let reserve = |bitmap: &mut [u64; BITMAP_WORDS], address: usize, length: usize| {
            let first = address.saturating_sub(base) / FRAME_SIZE;
            let end = (address.saturating_add(length).saturating_sub(base) / FRAME_SIZE) + 1;
            for index in first..end.min(frames) {
                bit_set(bitmap, index, true);
            }
        };
        reserve(&mut bitmap, base, 2 * 1024 * 1024);
        let bss_end = unsafe { &__bss_end as *const u8 as usize };
        if bss_end > base + 2 * 1024 * 1024 {
            reserve(&mut bitmap, base + 2 * 1024 * 1024, bss_end - (base + 2 * 1024 * 1024));
        }
        // Device tree handed over by the loader.
        if dtb_address != 0 {
            reserve(&mut bitmap, dtb_address, dtb_size.max(FRAME_SIZE));
        }
        let used = (0..frames).filter(|&index| bit_used(&bitmap, index)).count();
        RESERVED_FRAMES.store(used, Ordering::Relaxed);
        FREE_FRAMES.store(frames - used, Ordering::Relaxed);
    }
    ALLOCATED_FRAMES.store(0, Ordering::Relaxed);
    crate::kprintln!(
        "AegisARM64 memory: {} MiB RAM at 0x{:x}, {} free frames",
        size / (1024 * 1024),
        base,
        FREE_FRAMES.load(Ordering::Relaxed)
    );
}

/// Physical address of the first managed frame.
pub fn physical_base() -> usize {
    BASE.load(Ordering::Relaxed)
}

/// Claim one free frame.
pub fn alloc_frame() -> Option<usize> {
    let base = BASE.load(Ordering::Relaxed);
    let frames = FRAMES.load(Ordering::Relaxed);
    let mut bitmap = BITMAP.lock();
    let index = reserve_run(&mut bitmap, frames, 1)?;
    FREE_FRAMES.fetch_sub(1, Ordering::Relaxed);
    ALLOCATED_FRAMES.fetch_add(1, Ordering::Relaxed);
    Some(base + index * FRAME_SIZE)
}

/// Claim one free frame and zero it (page tables must start clean).
pub fn alloc_zeroed_frame() -> Option<usize> {
    let frame = alloc_frame()?;
    unsafe { core::ptr::write_bytes(frame as *mut u8, 0, FRAME_SIZE) };
    Some(frame)
}

/// Allocate `count` physically contiguous frames.
pub fn alloc_frames(count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let base = BASE.load(Ordering::Relaxed);
    let frames = FRAMES.load(Ordering::Relaxed);
    let mut bitmap = BITMAP.lock();
    let index = reserve_run(&mut bitmap, frames, count)?;
    FREE_FRAMES.fetch_sub(count, Ordering::Relaxed);
    ALLOCATED_FRAMES.fetch_add(count, Ordering::Relaxed);
    Some(base + index * FRAME_SIZE)
}

/// Return one frame allocated with [`alloc_frame`].
pub fn free_frame(address: usize) -> Result<(), &'static str> {
    free_frames(address, 1)
}

/// Return frames allocated with [`alloc_frames`].
pub fn free_frames(address: usize, count: usize) -> Result<(), &'static str> {
    if count == 0 {
        return Ok(());
    }
    let base = BASE.load(Ordering::Relaxed);
    if address < base {
        return Err("frame address below the managed range");
    }
    let start = (address - base) / FRAME_SIZE;
    let total = FRAMES.load(Ordering::Relaxed);
    if start + count > total {
        return Err("frame range exceeds the managed range");
    }
    let mut bitmap = BITMAP.lock();
    let mut released = 0usize;
    for index in start..start + count {
        if bit_used(&bitmap, index) {
            bit_set(&mut bitmap, index, false);
            released += 1;
        }
    }
    drop(bitmap);
    if released == 0 {
        return Err("frame range was already free");
    }
    FREE_FRAMES.fetch_add(released, Ordering::Relaxed);
    ALLOCATED_FRAMES.fetch_sub(released.min(ALLOCATED_FRAMES.load(Ordering::Relaxed)), Ordering::Relaxed);
    Ok(())
}

/// Free bytes across the whole managed range.
pub fn free_bytes() -> usize {
    FREE_FRAMES.load(Ordering::Relaxed) * FRAME_SIZE
}

/// Total frames managed by the bitmap.
pub fn total_frames_count() -> usize {
    FRAMES.load(Ordering::Relaxed)
}

/// Frames currently free.
pub fn free_frames_count() -> usize {
    FREE_FRAMES.load(Ordering::Relaxed)
}

/// Frames allocated after initialisation.
pub fn allocated_frames_count() -> usize {
    ALLOCATED_FRAMES.load(Ordering::Relaxed)
}

/// Frames reserved at initialisation (kernel image, stacks, DTB).
pub fn reserved_frames_count() -> usize {
    RESERVED_FRAMES.load(Ordering::Relaxed)
}
