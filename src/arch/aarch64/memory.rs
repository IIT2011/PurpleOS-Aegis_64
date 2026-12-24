//! AegisARM64 early physical memory manager.
//!
//! A bitmap over the DTB memory range, with the kernel image, boot stacks and
//! the DTB carved out.  Allocation and release are serialized by one bitmap
//! lock so bring-up code and AP cores can allocate frames concurrently.  The
//! dynamic kernel heap itself lives in [`crate::mm::heap`], which draws its
//! frames from this manager.
//!
//! Ownership model: a frame is in exactly one of three states - free,
//! reserved (kernel image / DTB / stacks: pinned forever) or allocated (handed
//! out by this manager).  Reserved frames are tracked in a separate pin bitmap
//! so [`free_frames`] can never release them, and release validates the whole
//! range before touching the bitmap (no partial frees, no double frees).

use core::sync::atomic::{AtomicUsize, Ordering};

use crate::sync::Spinlock;

const FRAME_SIZE: usize = 4096;
const MAX_FRAMES: usize = 64 * 1024; // 256 MiB addressable
const BITMAP_WORDS: usize = MAX_FRAMES / 64;

/// Frame state bits.  `used` covers reserved + allocated frames; `pinned`
/// marks the reserved subset that may never be released.
struct FrameMap {
    used: [u64; BITMAP_WORDS],
    pinned: [u64; BITMAP_WORDS],
}

static FRAME_MAP: Spinlock<FrameMap> = Spinlock::new(FrameMap {
    used: [u64::MAX; BITMAP_WORDS],
    pinned: [u64::MAX; BITMAP_WORDS],
});
static BASE: AtomicUsize = AtomicUsize::new(0);
static FRAMES: AtomicUsize = AtomicUsize::new(0);
static FREE_FRAMES: AtomicUsize = AtomicUsize::new(0);
static RESERVED_FRAMES: AtomicUsize = AtomicUsize::new(0);
static ALLOCATED_FRAMES: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" {
    static __kernel_start: u8;
    static __kernel_end: u8;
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
///
/// Fails closed (leaves the PMM uninitialised and reports why) when the
/// kernel image, the DTB or the device tree memory node cannot be reconciled
/// with the managed range: handing out those frames later would corrupt the
/// running kernel.
pub fn init(dtb_address: usize, dtb_size: usize) {
    let Some((base, size)) = crate::arch::aarch64::dtb::memory() else {
        crate::kprintln!("AegisARM64 memory: FATAL: no DTB memory node, refusing to continue");
        return;
    };
    let frames = (size / FRAME_SIZE).min(MAX_FRAMES);
    if frames == 0 {
        crate::kprintln!("AegisARM64 memory: FATAL: DTB memory node is smaller than one frame");
        return;
    }
    if base % FRAME_SIZE != 0 {
        crate::kprintln!("AegisARM64 memory: FATAL: RAM base 0x{:x} is not frame aligned", base);
        return;
    }
    let Some(managed_end) = base.checked_add(frames * FRAME_SIZE) else {
        crate::kprintln!("AegisARM64 memory: FATAL: managed range overflows the address space");
        return;
    };
    let kernel_start = unsafe { &__kernel_start as *const u8 as usize };
    let kernel_end = unsafe { &__kernel_end as *const u8 as usize };
    if kernel_start < base || kernel_end > managed_end {
        crate::kprintln!(
            "AegisARM64 memory: FATAL: kernel image 0x{:x}..0x{:x} outside managed 0x{:x}..0x{:x}",
            kernel_start,
            kernel_end,
            base,
            managed_end
        );
        return;
    }
    if dtb_address != 0
        && (dtb_address < base || dtb_address.saturating_add(dtb_size) > managed_end)
    {
        crate::kprintln!(
            "AegisARM64 memory: FATAL: DTB 0x{:x}+0x{:x} outside managed 0x{:x}..0x{:x}",
            dtb_address,
            dtb_size,
            base,
            managed_end
        );
        return;
    }

    BASE.store(base, Ordering::Relaxed);
    FRAMES.store(frames, Ordering::Relaxed);
    let mut reserved = 0usize;
    {
        // Start fully reserved, then release the usable RAM.
        let mut map = FRAME_MAP.lock();
        map.used = [u64::MAX; BITMAP_WORDS];
        map.pinned = [u64::MAX; BITMAP_WORDS];
        for index in 0..frames {
            bit_set(&mut map.used, index, false);
            bit_set(&mut map.pinned, index, false);
        }
        // Reserve [address, address + length) and pin it: the free path must
        // never release these frames.
        let mut reserve = |map: &mut FrameMap, address: usize, length: usize| {
            if length == 0 {
                return;
            }
            let first = address.saturating_sub(base) / FRAME_SIZE;
            let end = (address.saturating_add(length).saturating_sub(base) / FRAME_SIZE) + 1;
            for index in first..end.min(frames) {
                bit_set(&mut map.used, index, true);
                bit_set(&mut map.pinned, index, true);
            }
        };
        // Kernel image: .text/.rodata/.data/.bss, including the boot stack
        // and its guard page (linker symbols, not a hardcoded size).
        reserve(&mut map, kernel_start, kernel_end - kernel_start);
        // Device tree handed over by the loader.
        if dtb_address != 0 {
            reserve(&mut map, dtb_address, dtb_size.max(FRAME_SIZE));
        }
        reserved = (0..frames).filter(|&index| bit_used(&map.pinned, index)).count();
    }
    RESERVED_FRAMES.store(reserved, Ordering::Relaxed);
    FREE_FRAMES.store(frames - reserved, Ordering::Relaxed);
    ALLOCATED_FRAMES.store(0, Ordering::Relaxed);
    crate::kprintln!(
        "AegisARM64 memory: {} MiB RAM at 0x{:x}, {} reserved, {} free frames",
        size / (1024 * 1024),
        base,
        reserved,
        FREE_FRAMES.load(Ordering::Relaxed)
    );
}

/// Whether the bitmap has been initialised.
pub fn is_ready() -> bool {
    FRAMES.load(Ordering::Relaxed) != 0
}

/// Physical address of the first managed frame.
pub fn physical_base() -> usize {
    BASE.load(Ordering::Relaxed)
}

/// Claim one free frame.
pub fn alloc_frame() -> Option<usize> {
    let base = BASE.load(Ordering::Relaxed);
    let frames = FRAMES.load(Ordering::Relaxed);
    let mut map = FRAME_MAP.lock();
    let index = reserve_run(&mut map.used, frames, 1)?;
    drop(map);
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
    let mut map = FRAME_MAP.lock();
    let index = reserve_run(&mut map.used, frames, count)?;
    drop(map);
    FREE_FRAMES.fetch_sub(count, Ordering::Relaxed);
    ALLOCATED_FRAMES.fetch_add(count, Ordering::Relaxed);
    Some(base + index * FRAME_SIZE)
}

/// Return one frame allocated with [`alloc_frame`].
pub fn free_frame(address: usize) -> Result<(), &'static str> {
    free_frames(address, 1)
}

/// Return frames allocated with [`alloc_frames`].
///
/// The whole range is validated first: unaligned addresses, out-of-range
/// ranges, reserved frames and double frees are rejected without modifying
/// the bitmap.
pub fn free_frames(address: usize, count: usize) -> Result<(), &'static str> {
    if count == 0 {
        return Ok(());
    }
    if address % FRAME_SIZE != 0 {
        return Err("unaligned frame address");
    }
    let base = BASE.load(Ordering::Relaxed);
    if base == 0 {
        return Err("physical memory manager is not initialised");
    }
    if address < base {
        return Err("frame address below the managed range");
    }
    let start = (address - base) / FRAME_SIZE;
    let total = FRAMES.load(Ordering::Relaxed);
    if start >= total {
        return Err("frame address outside the managed range");
    }
    if count > total - start {
        return Err("frame range exceeds the managed range");
    }
    {
        let mut map = FRAME_MAP.lock();
        for index in start..start + count {
            if bit_used(&map.pinned, index) {
                return Err("frame is reserved (kernel image, DTB or stack)");
            }
            if !bit_used(&map.used, index) {
                return Err("frame was already free");
            }
        }
        for index in start..start + count {
            bit_set(&mut map.used, index, false);
        }
    }
    FREE_FRAMES.fetch_add(count, Ordering::Relaxed);
    ALLOCATED_FRAMES.fetch_sub(count, Ordering::Relaxed);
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
