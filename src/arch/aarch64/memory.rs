//! AegisARM64 early physical memory manager and kernel heap.
//!
//! A bitmap over the DTB memory range, with the kernel image, primary and
//! secondary stacks, the DTB and a reserved heap carved out.  The heap is a
//! coalescing first-fit free-list allocator over a contiguous reserved run -
//! enough to bring up the alloc-based kernel subsystems (VFS, AegisFS,
//! APDRV loader).

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicUsize, Ordering};

use crate::sync::Spinlock;

const FRAME_SIZE: usize = 4096;
const MAX_FRAMES: usize = 64 * 1024; // 256 MiB addressable
const HEAP_FRAMES: usize = 16 * 1024; // 64 MiB heap

static BITMAP: Spinlock<[u64; MAX_FRAMES / 64]> = Spinlock::new([u64::MAX; MAX_FRAMES / 64]);
/// Frames owned by firmware/kernel/heap reservations: never returned to the
/// free pool by a `free_frame` call.
static RESERVED: Spinlock<[u64; MAX_FRAMES / 64]> = Spinlock::new([0; MAX_FRAMES / 64]);
static BASE: AtomicUsize = AtomicUsize::new(0);
static FRAMES: AtomicUsize = AtomicUsize::new(0);
static FREE_FRAMES: AtomicUsize = AtomicUsize::new(0);
static RESERVED_FRAMES: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" {
    static __bss_end: u8;
}

fn bitmap_test(bitmap: &[u64; MAX_FRAMES / 64], index: usize) -> bool {
    bitmap[index / 64] & (1u64 << (index % 64)) != 0
}

fn bitmap_set(bitmap: &mut [u64; MAX_FRAMES / 64], index: usize) {
    bitmap[index / 64] |= 1u64 << (index % 64);
}

fn bitmap_clear(bitmap: &mut [u64; MAX_FRAMES / 64], index: usize) {
    bitmap[index / 64] &= !(1u64 << (index % 64));
}

fn reserve_range(address: usize, size: usize) {
    let base = BASE.load(Ordering::Relaxed);
    let frames = FRAMES.load(Ordering::Relaxed);
    if frames == 0 {
        return;
    }
    let first = address.saturating_sub(base) / FRAME_SIZE;
    let end = address.saturating_add(size).saturating_sub(base) / FRAME_SIZE + 1;
    let mut bitmap = BITMAP.lock();
    let mut reserved = RESERVED.lock();
    for index in first..end.min(frames) {
        if !bitmap_test(&reserved, index) {
            bitmap_set(&mut reserved, index);
            RESERVED_FRAMES.fetch_add(1, Ordering::Relaxed);
        }
        if !bitmap_test(&bitmap, index) {
            bitmap_set(&mut bitmap, index);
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
            bitmap_clear(&mut bitmap, index);
        }
    }
    FREE_FRAMES.store(frames, Ordering::Relaxed);
    RESERVED_FRAMES.store(0, Ordering::Relaxed);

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
    alloc_frames(1)
}

/// Claim `count` contiguous free frames and return the base address.
pub fn alloc_frames(count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let base = BASE.load(Ordering::Relaxed);
    let total = FRAMES.load(Ordering::Relaxed);
    if total == 0 {
        return None;
    }
    let mut bitmap = BITMAP.lock();
    let mut run = 0usize;
    let mut start = 0usize;
    for index in 0..total {
        if bitmap_test(&bitmap, index) {
            run = 0;
            continue;
        }
        if run == 0 {
            start = index;
        }
        run += 1;
        if run == count {
            for frame in start..start + count {
                bitmap_set(&mut bitmap, frame);
            }
            FREE_FRAMES.fetch_sub(count, Ordering::Relaxed);
            return Some(base + start * FRAME_SIZE);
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

/// Return one frame to the pool. Reserved frames are rejected like the x86 PMM.
pub fn free_frame(address: usize) -> Result<(), &'static str> {
    let base = BASE.load(Ordering::Relaxed);
    let total = FRAMES.load(Ordering::Relaxed);
    if address % FRAME_SIZE != 0 {
        return Err("Unaligned physical address");
    }
    if address < base {
        return Err("Out of bounds physical address");
    }
    let index = (address - base) / FRAME_SIZE;
    if index >= total {
        return Err("Out of bounds physical address");
    }
    let reserved = RESERVED.lock();
    if bitmap_test(&reserved, index) {
        return Err("Cannot free reserved frame");
    }
    drop(reserved);
    let mut bitmap = BITMAP.lock();
    if !bitmap_test(&bitmap, index) {
        return Err("Double free on frame");
    }
    bitmap_clear(&mut bitmap, index);
    FREE_FRAMES.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

pub fn free_frames(address: usize, count: usize) -> Result<(), &'static str> {
    for index in 0..count {
        free_frame(address + index * FRAME_SIZE)?;
    }
    Ok(())
}

/// Reserve a contiguous run and return its base address.
fn reserve_contiguous(frames: usize) -> Option<usize> {
    let base = BASE.load(Ordering::Relaxed);
    let total = FRAMES.load(Ordering::Relaxed);
    let mut bitmap = BITMAP.lock();
    let mut reserved = RESERVED.lock();
    let mut run = 0usize;
    let mut start = 0usize;
    for index in 0..total {
        if bitmap_test(&bitmap, index) {
            run = 0;
            continue;
        }
        if run == 0 {
            start = index;
        }
        run += 1;
        if run == frames {
            for frame in start..start + frames {
                bitmap_set(&mut bitmap, frame);
                bitmap_set(&mut reserved, frame);
            }
            RESERVED_FRAMES.fetch_add(frames, Ordering::Relaxed);
            FREE_FRAMES.fetch_sub(frames, Ordering::Relaxed);
            return Some(base + start * FRAME_SIZE);
        }
    }
    None
}

// ---- Kernel heap: coalescing first-fit free list ------------------------
//
// Every allocation is prefixed by a 16-byte header recording the whole
// block (start + size) so deallocation and coalescing never lose the
// alignment padding in front of the returned pointer.

const HEADER: usize = 2 * core::mem::size_of::<usize>();
const MIN_FREE: usize = HEADER + 16;

#[repr(C)]
struct BlockHeader {
    start: usize,
    size: usize,
}

#[repr(C)]
struct FreeBlock {
    size: usize,
    next: usize,
}

struct HeapState {
    head: usize,
    free: usize,
    used: usize,
}

static HEAP: Spinlock<HeapState> = Spinlock::new(HeapState {
    head: 0,
    free: 0,
    used: 0,
});

/// Carve the kernel heap out of the frame map.
pub fn init_heap() {
    let Some(start) = reserve_contiguous(HEAP_FRAMES) else {
        crate::kprintln!("AegisARM64 memory: no contiguous heap run available");
        return;
    };
    let size = HEAP_FRAMES * FRAME_SIZE;
    let mut heap = HEAP.lock();
    heap.head = start;
    heap.free = size;
    heap.used = 0;
    unsafe {
        let block = start as *mut FreeBlock;
        (*block).size = size;
        (*block).next = 0;
    }
    crate::kprintln!(
        "AegisARM64 memory: {} MiB kernel heap at 0x{:x} (free list)",
        size / (1024 * 1024),
        start
    );
}

pub fn free_bytes() -> usize {
    FREE_FRAMES.load(Ordering::Relaxed) * FRAME_SIZE
}

pub fn heap_used_bytes() -> usize {
    HEAP.lock().used
}

pub fn heap_free_bytes() -> usize {
    HEAP.lock().free
}

/// Insert `start..start+size` into the address-ordered free list, coalescing
/// with both neighbours.
unsafe fn list_insert(heap: &mut HeapState, start: usize, size: usize) {
    let mut prev: usize = 0;
    let mut current = heap.head;
    while current != 0 && current < start {
        prev = current;
        current = (*(current as *mut FreeBlock)).next;
    }
    let block = start as *mut FreeBlock;
    (*block).size = size;
    (*block).next = current;
    if prev == 0 {
        heap.head = start;
    } else {
        (*(prev as *mut FreeBlock)).next = start;
    }
    // Coalesce with the following block.
    if current != 0 && start + size == current {
        (*block).size += (*(current as *mut FreeBlock)).size;
        (*block).next = (*(current as *mut FreeBlock)).next;
    }
    // Coalesce with the preceding block.
    if prev != 0 && prev + (*(prev as *mut FreeBlock)).size == start {
        (*(prev as *mut FreeBlock)).size += (*block).size;
        (*(prev as *mut FreeBlock)).next = (*block).next;
    }
}

pub struct FreeListHeap;

unsafe impl GlobalAlloc for FreeListHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let align = layout.align().max(16);
        let size = layout.size().max(1);
        let mut heap = HEAP.lock();
        let mut prev: usize = 0;
        let mut current = heap.head;
        while current != 0 {
            let block = current as *mut FreeBlock;
            let block_size = (*block).size;
            let next = (*block).next;
            // Header sits directly below the aligned user pointer.
            let user = ((current + HEADER + align - 1) & !(align - 1)).max(current + HEADER);
            let header = user - HEADER;
            let padding = header - current;
            if padding + HEADER + size <= block_size {
                let remaining = block_size - (padding + HEADER + size);
                let record = header as *mut BlockHeader;
                (*record).start = current;
                if remaining >= MIN_FREE {
                    // Split: the tail stays on the free list.
                    let tail = (header + HEADER + size) as *mut FreeBlock;
                    (*tail).size = remaining;
                    (*tail).next = next;
                    if prev == 0 {
                        heap.head = tail as usize;
                    } else {
                        (*(prev as *mut FreeBlock)).next = tail as usize;
                    }
                    (*record).size = padding + HEADER + size;
                } else {
                    // Consume the whole block; the header records all of it so
                    // dealloc returns the alignment padding too.
                    if prev == 0 {
                        heap.head = next;
                    } else {
                        (*(prev as *mut FreeBlock)).next = next;
                    }
                    (*record).size = block_size;
                }
                heap.free -= (*record).size;
                heap.used += (*record).size;
                return user as *mut u8;
            }
            prev = current;
            current = next;
        }
        core::ptr::null_mut()
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        if ptr.is_null() {
            return;
        }
        let header = (ptr as usize).checked_sub(HEADER).unwrap_or(0);
        if header == 0 {
            return;
        }
        let record = header as *const BlockHeader;
        let start = (*record).start;
        let size = (*record).size;
        let mut heap = HEAP.lock();
        list_insert(&mut heap, start, size);
        heap.free += size;
        heap.used = heap.used.saturating_sub(size);
    }
}

#[global_allocator]
static GLOBAL_HEAP: FreeListHeap = FreeListHeap;

// ---- Frame statistics ---------------------------------------------------

pub fn free_frames_count() -> usize {
    FREE_FRAMES.load(Ordering::Relaxed)
}

pub fn total_frames_count() -> usize {
    FRAMES.load(Ordering::Relaxed)
}

pub fn allocated_frames_count() -> usize {
    FRAMES
        .load(Ordering::Relaxed)
        .saturating_sub(FREE_FRAMES.load(Ordering::Relaxed))
        .saturating_sub(RESERVED_FRAMES.load(Ordering::Relaxed))
}

pub fn reserved_frames_count() -> usize {
    RESERVED_FRAMES.load(Ordering::Relaxed)
}
