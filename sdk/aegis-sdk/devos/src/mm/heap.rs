//! Aegis64 Kernel Dynamic Memory Heap Allocator
//!
//! Provides a thread-safe, lock-protected Address-Ordered Free-List Heap Allocator
//! with immediate neighbor coalescing and exact block header accounting,
//! implementing `core::alloc::GlobalAlloc`. Unlocks standard dynamic data structures:
//! `Vec`, `String`, `Box`, `BTreeMap`, and heap-allocated driver structures.

use crate::sync::Spinlock;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::null_mut;

/// Minimum block allocation size (must fit free list node)
const MIN_ALLOC_SIZE: usize = 32;

#[repr(C, align(16))]
struct FreeListNode {
    size: usize,
    next: *mut FreeListNode,
}

const ALLOC_MAGIC: usize = 0xAE61_54EA_D000_BEEF;
const FREED_MAGIC: usize = 0xDEAD_F2EE_AE61_5000;
const POISON_BYTE: u8 = 0xDE;

static DOUBLE_FREE_BLOCKED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static CORRUPT_HEADER_BLOCKED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static POISONED_BYTES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Returns `(double_free_blocked, corrupt_header_blocked, poisoned_bytes)`.
pub fn security_counters() -> (u64, u64, u64) {
    use core::sync::atomic::Ordering;
    (
        DOUBLE_FREE_BLOCKED.load(Ordering::Relaxed),
        CORRUPT_HEADER_BLOCKED.load(Ordering::Relaxed),
        POISONED_BYTES.load(Ordering::Relaxed),
    )
}

#[repr(C, align(16))]
struct AllocHeader {
    magic: usize,
    block_start: usize,
    total_size: usize,
    _pad: usize,
}

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MemoryPressure {
    Normal = 0,
    Elevated = 1,
    Critical = 2,
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct HeapDiagnostics {
    pub total_bytes: usize,
    pub allocated_bytes: usize,
    pub peak_allocated_bytes: usize,
    pub free_blocks: usize,
    pub largest_free_block: usize,
    pub alloc_count: u64,
    pub free_count: u64,
    pub failed_alloc_count: u64,
    pub fragmentation_pct: u8,
    pub pressure: u8,
}

pub struct Heap {
    head: *mut FreeListNode,
    heap_start: usize,
    heap_end: usize,
    pub total_bytes: usize,
    pub allocated_bytes: usize,
    pub peak_allocated_bytes: usize,
    pub alloc_count: u64,
    pub free_count: u64,
    pub failed_alloc_count: u64,
}

unsafe impl Send for Heap {}

impl Heap {
    pub const fn empty() -> Self {
        Self {
            head: null_mut(),
            heap_start: 0,
            heap_end: 0,
            total_bytes: 0,
            allocated_bytes: 0,
            peak_allocated_bytes: 0,
            alloc_count: 0,
            free_count: 0,
            failed_alloc_count: 0,
        }
    }

    /// Initializes heap with a memory region [start, start + size)
    pub unsafe fn init(&mut self, start: usize, size: usize) {
        // Align start address to 16 bytes
        let Some(aligned_start) = start.checked_add(15).map(|v| v & !15) else {
            return;
        };
        let end = start.saturating_add(size);
        let aligned_size = end.saturating_sub(aligned_start);

        if aligned_size >= core::mem::size_of::<FreeListNode>() {
            let node = aligned_start as *mut FreeListNode;
            (*node).size = aligned_size;
            (*node).next = null_mut();
            self.head = node;
            self.heap_start = aligned_start;
            self.heap_end = aligned_start.saturating_add(aligned_size);
            self.total_bytes = aligned_size;
            self.allocated_bytes = 0;
        }
    }

    pub fn alloc(&mut self, layout: Layout) -> *mut u8 {
        let align = layout.align().max(16);
        // The split remainder becomes a FreeListNode and must stay aligned.
        let node_align = core::mem::align_of::<FreeListNode>();
        let Some(rounded_size) = layout
            .size()
            .max(MIN_ALLOC_SIZE)
            .checked_add(node_align - 1)
        else {
            return null_mut();
        };
        let size = rounded_size & !(node_align - 1);
        let header_size = core::mem::size_of::<AllocHeader>();

        let mut prev: *mut FreeListNode = null_mut();
        let mut curr = self.head;

        while !curr.is_null() {
            unsafe {
                let curr_addr = curr as usize;
                let Some(hdr_end) = curr_addr.checked_add(header_size) else {
                    break;
                };
                let Some(align_up) = hdr_end.checked_add(align - 1) else {
                    break;
                };
                let payload_start = align_up & !(align - 1);
                let Some(needed_size) = (payload_start - curr_addr).checked_add(size) else {
                    break;
                };

                if (*curr).size >= needed_size {
                    let total_block_size = (*curr).size;
                    let remaining = total_block_size - needed_size;

                    if remaining >= MIN_ALLOC_SIZE + header_size {
                        // Split block: remainder placed at curr_addr + needed_size
                        let next_block = (curr_addr + needed_size) as *mut FreeListNode;
                        (*next_block).size = remaining;
                        (*next_block).next = (*curr).next;

                        if prev.is_null() {
                            self.head = next_block;
                        } else {
                            (*prev).next = next_block;
                        }

                        let actual_carved = needed_size;
                        let hdr = (payload_start - header_size) as *mut AllocHeader;
                        (*hdr).magic = ALLOC_MAGIC;
                        (*hdr).block_start = curr_addr;
                        (*hdr).total_size = actual_carved;
                        (*hdr)._pad = 0;
                        self.allocated_bytes += actual_carved;
                    } else {
                        // Consume whole block
                        if prev.is_null() {
                            self.head = (*curr).next;
                        } else {
                            (*prev).next = (*curr).next;
                        }

                        let actual_carved = total_block_size;
                        let hdr = (payload_start - header_size) as *mut AllocHeader;
                        (*hdr).magic = ALLOC_MAGIC;
                        (*hdr).block_start = curr_addr;
                        (*hdr).total_size = actual_carved;
                        (*hdr)._pad = 0;
                        self.allocated_bytes += actual_carved;
                    }

                    self.alloc_count = self.alloc_count.saturating_add(1);
                    if self.allocated_bytes > self.peak_allocated_bytes {
                        self.peak_allocated_bytes = self.allocated_bytes;
                    }
                    return payload_start as *mut u8;
                }

                prev = curr;
                curr = (*curr).next;
            }
        }

        self.failed_alloc_count = self.failed_alloc_count.saturating_add(1);
        null_mut()
    }

    pub fn dealloc(&mut self, ptr: *mut u8, _layout: Layout) {
        if ptr.is_null() {
            return;
        }

        unsafe {
            let header_size = core::mem::size_of::<AllocHeader>();
            let ptr_addr = ptr as usize;
            if ptr_addr < self.heap_start.saturating_add(header_size) || ptr_addr >= self.heap_end {
                return;
            }
            let hdr = (ptr_addr - header_size) as *mut AllocHeader;
            if (*hdr).magic != ALLOC_MAGIC {
                if (*hdr).magic == FREED_MAGIC {
                    DOUBLE_FREE_BLOCKED.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                } else {
                    CORRUPT_HEADER_BLOCKED.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                }
                return;
            }
            let block_start = (*hdr).block_start;
            let block_size = (*hdr).total_size;
            if block_start < self.heap_start
                || block_size < MIN_ALLOC_SIZE
                || block_start.saturating_add(block_size) > self.heap_end
            {
                CORRUPT_HEADER_BLOCKED.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                return;
            }
            (*hdr).magic = FREED_MAGIC;

            // Deterministic poison-on-free: scrub freed payload after FreeListNode header
            // to kill UAF information leaks and make stale reads immediately obvious.
            let node_sz = core::mem::size_of::<FreeListNode>();
            if block_size > node_sz {
                let scrub_len = block_size - node_sz;
                core::ptr::write_bytes((block_start + node_sz) as *mut u8, POISON_BYTE, scrub_len);
                POISONED_BYTES.fetch_add(scrub_len as u64, core::sync::atomic::Ordering::Relaxed);
            }

            self.allocated_bytes = self.allocated_bytes.saturating_sub(block_size);
            self.free_count = self.free_count.saturating_add(1);

            let freed_node = block_start as *mut FreeListNode;
            (*freed_node).size = block_size;
            (*freed_node).next = null_mut();

            // Insert into address-ordered free list
            if self.head.is_null() || (block_start < self.head as usize) {
                (*freed_node).next = self.head;
                self.head = freed_node;
            } else {
                let mut curr = self.head;
                while !(*curr).next.is_null() && (((*curr).next as usize) < block_start) {
                    curr = (*curr).next;
                }
                (*freed_node).next = (*curr).next;
                (*curr).next = freed_node;
            }

            // Neighbor coalescing pass: merge contiguous adjacent blocks
            let mut curr = self.head;
            while !curr.is_null() && !(*curr).next.is_null() {
                let curr_end = (curr as usize) + (*curr).size;
                let next = (*curr).next;
                if curr_end == (next as usize) {
                    (*curr).size += (*next).size;
                    (*curr).next = (*next).next;
                } else {
                    curr = (*curr).next;
                }
            }
        }
    }
}

pub struct LockedHeap(Spinlock<Heap>);

impl LockedHeap {
    pub const fn empty() -> Self {
        Self(Spinlock::new(Heap::empty()))
    }

    pub fn lock(&self) -> crate::sync::SpinlockGuard<'_, Heap> {
        self.0.lock()
    }
}

unsafe impl GlobalAlloc for LockedHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.0.lock().alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        self.0.lock().dealloc(ptr, layout)
    }
}

#[global_allocator]
pub static GLOBAL_ALLOCATOR: LockedHeap = LockedHeap::empty();

/// Initializes the Kernel Dynamic Heap from PMM.
///
/// Tries 32 MiB first (the desktop UI, driver modules and filesystem caches
/// all allocate here), then falls back to 16, 8 and 2 MiB on machines with
/// less free memory. The heap never shrinks, so a large image is not wasted:
/// it is only the upper bound of kernel heap allocations.
pub fn init() {
    let mut frames = None;
    let mut label = "0 MiB";
    for (count, name) in [(8192, "32 MiB"), (4096, "16 MiB"), (2048, "8 MiB"), (512, "2 MiB")] {
        if let Some(phys) = crate::mm::pmm::alloc_frames(count) {
            frames = Some((phys, count));
            label = name;
            break;
        }
    }
    if let Some((heap_phys, count)) = frames {
        let heap_size = count * 4096;
        unsafe {
            GLOBAL_ALLOCATOR.lock().init(heap_phys as usize, heap_size);
        }
        crate::drivers::serial::print("Heap: Initialized ");
        crate::drivers::serial::print(label);
        crate::drivers::serial::print(" Kernel Dynamic Heap at 0x");
        crate::drivers::serial::print_hex(heap_phys as u64);
        crate::drivers::serial::println(" (Address-Ordered Free-List with Coalescing)");
    } else {
        crate::drivers::serial::println("Heap: FAILED to allocate frames for dynamic heap!");
    }
}

pub fn free_block_count() -> usize {
    let h = GLOBAL_ALLOCATOR.lock();
    let mut count = 0usize;
    let mut curr = h.head;
    while !curr.is_null() && count < 65536 {
        count += 1;
        curr = unsafe { (*curr).next };
    }
    count
}

pub fn get_status() -> (usize, usize) {
    let h = GLOBAL_ALLOCATOR.lock();
    (h.allocated_bytes, h.total_bytes)
}

pub fn pressure_level() -> MemoryPressure {
    let h = GLOBAL_ALLOCATOR.lock();
    if h.total_bytes == 0 {
        return MemoryPressure::Critical;
    }
    let pct = (h.allocated_bytes.saturating_mul(100)) / h.total_bytes;
    if pct >= 90 {
        MemoryPressure::Critical
    } else if pct >= 75 {
        MemoryPressure::Elevated
    } else {
        MemoryPressure::Normal
    }
}

pub fn diagnostics() -> HeapDiagnostics {
    let h = GLOBAL_ALLOCATOR.lock();
    let mut free_blocks = 0usize;
    let mut largest_free_block = 0usize;
    let mut total_free = 0usize;
    let mut curr = h.head;
    while !curr.is_null() && free_blocks < 65536 {
        let sz = unsafe { (*curr).size };
        free_blocks += 1;
        total_free = total_free.saturating_add(sz);
        if sz > largest_free_block {
            largest_free_block = sz;
        }
        curr = unsafe { (*curr).next };
    }
    let fragmentation_pct = if total_free > 0 && free_blocks > 1 {
        let uncontig = total_free.saturating_sub(largest_free_block);
        ((uncontig.saturating_mul(100)) / total_free).min(100) as u8
    } else {
        0
    };
    let pressure = if h.total_bytes == 0 {
        MemoryPressure::Critical as u8
    } else {
        let pct = (h.allocated_bytes.saturating_mul(100)) / h.total_bytes;
        if pct >= 90 {
            MemoryPressure::Critical as u8
        } else if pct >= 75 {
            MemoryPressure::Elevated as u8
        } else {
            MemoryPressure::Normal as u8
        }
    };
    HeapDiagnostics {
        total_bytes: h.total_bytes,
        allocated_bytes: h.allocated_bytes,
        peak_allocated_bytes: h.peak_allocated_bytes,
        free_blocks,
        largest_free_block,
        alloc_count: h.alloc_count,
        free_count: h.free_count,
        failed_alloc_count: h.failed_alloc_count,
        fragmentation_pct,
        pressure,
    }
}
