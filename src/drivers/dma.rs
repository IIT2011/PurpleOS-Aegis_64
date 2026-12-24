//! Coherent DMA buffers.
//!
//! The kernel runs with an identity DMA mapping, so the CPU pointer and the
//! device address are the same physical address.  When VT-d identity
//! translation is active, every buffer is already covered by the shared
//! identity domain, so no per-buffer `map_dma` call is needed.

use crate::drivers::iommu::{self, IDENTITY_DMA_LIMIT};
use crate::mm::pmm::{alloc_frames_below, free_frames, PAGE_SIZE};

pub unsafe fn alloc_coherent(bytes: usize) -> Option<(*mut u8, u64)> {
    if bytes == 0 {
        return None;
    }
    let pages = bytes.checked_add(PAGE_SIZE - 1)? / PAGE_SIZE;
    let span = pages.checked_mul(PAGE_SIZE)?;
    // Keep coherent DMA allocations below 4 GiB for legacy 32-bit DMA devices.
    let paddr = alloc_frames_below(pages, 1 << 32)?;
    // Fail closed: with VT-d translation enforced the whole buffer must lie
    // inside the identity window, otherwise the device would fault on it.
    if iommu::is_enforced() {
        let in_window = (paddr as u64)
            .checked_add(span as u64)
            .map_or(false, |end| end <= IDENTITY_DMA_LIMIT);
        if !in_window {
            let _ = free_frames(paddr, pages);
            crate::drivers::serial::println(
                "DMA: coherent buffer outside the VT-d identity window",
            );
            return None;
        }
    }
    let ptr = paddr as *mut u8;
    core::ptr::write_bytes(ptr, 0, span);
    Some((ptr, paddr as u64))
}

pub unsafe fn free_coherent(ptr: *mut u8, bytes: usize) {
    if !ptr.is_null() && bytes > 0 {
        if let Some(aligned) = bytes.checked_add(PAGE_SIZE - 1) {
            let pages = aligned / PAGE_SIZE;
            let _ = free_frames(ptr as usize, pages);
        }
    }
}
