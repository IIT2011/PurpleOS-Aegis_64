//! A small free-list heap for native (Ring 3) applications.
//!
//! APEXEC maps the application heap on request (`api::alloc`, syscall
//! `0x1108`) but provides no allocator, so `alloc::Vec` and friends need
//! a `GlobalAlloc`. [`KernelHeap`] is an address-ordered first-fit
//! allocator with splitting and neighbour coalescing over one region:
//!
//! ```ignore
//! #[global_allocator]
//! static HEAP: KernelHeap = KernelHeap::new();
//!
//! // once, at startup:
//! let base = purple_application_api::alloc(64 << 20)?;
//! unsafe { HEAP.init(base, 64 << 20) };
//! ```
//!
//! It is single-lock spin-protected so a multi-threaded native process
//! cannot corrupt the list. Alignment above 16 bytes is rejected
//! (native code only ever asks for 8/16).

use core::alloc::{GlobalAlloc, Layout};
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

#[repr(C)]
struct Block {
    /// Total block size in bytes, header included.
    size: usize,
    /// Next free block (only meaningful while free).
    next: *mut Block,
}

const HEADER: usize = core::mem::size_of::<Block>();
const MIN_BLOCK: usize = HEADER + 16;
const MAX_ALIGN: usize = 16;

pub struct KernelHeap {
    head: AtomicPtr<Block>,
    locked: AtomicBool,
    region_start: AtomicPtr<u8>,
    region_end: AtomicPtr<u8>,
}

impl KernelHeap {
    pub const fn new() -> Self {
        Self {
            head: AtomicPtr::new(ptr::null_mut()),
            locked: AtomicBool::new(false),
            region_start: AtomicPtr::new(ptr::null_mut()),
            region_end: AtomicPtr::new(ptr::null_mut()),
        }
    }

    /// Hand the allocator a writable region (e.g. from `api::alloc`).
    ///
    /// # Safety
    /// `base` must point to `size` bytes that are exclusively owned by
    /// this allocator for the rest of the process, and `init` must be
    /// called at most once.
    pub unsafe fn init(&self, base: *mut u8, size: usize) {
        assert!(size >= MIN_BLOCK * 4);
        let start = (base as usize + MAX_ALIGN - 1) & !(MAX_ALIGN - 1);
        let end = (base as usize + size) & !(MAX_ALIGN - 1);
        assert!(end > start + MIN_BLOCK);
        self.region_start.store(start as *mut u8, Ordering::SeqCst);
        self.region_end.store(end as *mut u8, Ordering::SeqCst);
        let block = start as *mut Block;
        (*block).size = end - start;
        (*block).next = ptr::null_mut();
        self.head.store(block, Ordering::SeqCst);
    }

    fn lock(&self) {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
    }

    fn unlock(&self) {
        self.locked.store(false, Ordering::Release);
    }

    unsafe fn alloc_locked(&self, need: usize) -> *mut u8 {
        let mut prev: *mut Block = ptr::null_mut();
        let mut cur = self.head.load(Ordering::SeqCst);
        while !cur.is_null() {
            let size = (*cur).size;
            if size >= need {
                let rest = size - need;
                if rest >= MIN_BLOCK {
                    // Split: the tail becomes a free block in place.
                    let tail = (cur as *mut u8).add(need) as *mut Block;
                    (*tail).size = rest;
                    (*tail).next = (*cur).next;
                    if prev.is_null() {
                        self.head.store(tail, Ordering::SeqCst);
                    } else {
                        (*prev).next = tail;
                    }
                    (*cur).size = need;
                } else {
                    if prev.is_null() {
                        self.head.store((*cur).next, Ordering::SeqCst);
                    } else {
                        (*prev).next = (*cur).next;
                    }
                }
                return (cur as *mut u8).add(HEADER);
            }
            prev = cur;
            cur = (*cur).next;
        }
        ptr::null_mut()
    }

    unsafe fn free_locked(&self, block: *mut Block) {
        // Insert address-ordered, then coalesce with neighbours.
        let mut prev: *mut Block = ptr::null_mut();
        let mut cur = self.head.load(Ordering::SeqCst);
        while !cur.is_null() && (cur as usize) < (block as usize) {
            prev = cur;
            cur = (*cur).next;
        }
        (*block).next = cur;
        if prev.is_null() {
            self.head.store(block, Ordering::SeqCst);
        } else {
            (*prev).next = block;
        }
        // Merge with the following block.
        if !cur.is_null() && (block as usize) + (*block).size == cur as usize {
            (*block).size += (*cur).size;
            (*block).next = (*cur).next;
        }
        // Merge with the preceding block.
        if !prev.is_null() && (prev as usize) + (*prev).size == block as usize {
            (*prev).size += (*block).size;
            (*prev).next = (*block).next;
        }
    }
}

unsafe impl GlobalAlloc for KernelHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > MAX_ALIGN {
            return ptr::null_mut();
        }
        let need = match layout.size().checked_add(HEADER + MAX_ALIGN - 1) {
            Some(n) => n & !(MAX_ALIGN - 1),
            None => return ptr::null_mut(),
        };
        self.lock();
        let p = self.alloc_locked(need);
        self.unlock();
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, _layout: Layout) {
        if p.is_null() {
            return;
        }
        let block = p.sub(HEADER) as *mut Block;
        self.lock();
        self.free_locked(block);
        self.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARENA_LEN: usize = 64 * 1024;

    static H: KernelHeap = KernelHeap::new();

    fn heap() -> &'static KernelHeap {
        &H
    }

    #[test]
    fn alloc_free_coalesce() {
        let h = heap();
        // Writable, process-lifetime arena (a plain static lives in
        // read-only memory).
        let arena: &'static mut [u8] = vec![0u8; ARENA_LEN].leak();
        // One-time init per process; guard against other tests running.
        static ONCE: AtomicBool = AtomicBool::new(false);
        if !ONCE.swap(true, Ordering::SeqCst) {
            unsafe { h.init(arena.as_mut_ptr(), ARENA_LEN) };
        }
        unsafe {
            let a = h.alloc(Layout::from_size_align(1000, 8).unwrap());
            let b = h.alloc(Layout::from_size_align(2000, 16).unwrap());
            assert!(!a.is_null() && !b.is_null() && a != b);
            h.dealloc(a, Layout::from_size_align(1000, 8).unwrap());
            // Fits back into the freed hole.
            let c = h.alloc(Layout::from_size_align(900, 8).unwrap());
            assert_eq!(c, a);
            h.dealloc(b, Layout::from_size_align(2000, 16).unwrap());
            h.dealloc(c, Layout::from_size_align(900, 8).unwrap());
            // Everything coalesced again: a full-size allocation succeeds.
            let huge = h.alloc(Layout::from_size_align(ARENA_LEN - 64, 8).unwrap());
            assert!(!huge.is_null());
            h.dealloc(huge, Layout::from_size_align(ARENA_LEN - 64, 8).unwrap());
        }
    }

    #[test]
    fn rejects_excessive_alignment() {
        let h = heap();
        unsafe {
            assert!(h.alloc(Layout::from_size_align(16, 64).unwrap()).is_null());
        }
    }
}
