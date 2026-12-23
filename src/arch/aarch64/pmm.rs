//! AArch64 backend for the kernel physical memory manager (`crate::mm::pmm`).
//!
//! The frame bitmap lives in [`crate::arch::aarch64::memory`]; this module
//! exposes the architecture-neutral PMM surface (frames, statistics and the
//! identity-mapped [`PageBuffer`]) that shared kernel/filesystem code uses.

pub use crate::arch::aarch64::memory::{
    alloc_frame, alloc_frames, alloc_zeroed_frame, allocated_frames_count, free_frame, free_frames,
    free_frames_count, reserved_frames_count, total_frames_count,
};

pub const PAGE_SIZE: usize = 4096;

/// A temporary, identity-mapped buffer that bypasses the small kernel heap.
pub struct PageBuffer {
    address: usize,
    length: usize,
}

impl PageBuffer {
    pub fn new(length: usize) -> Option<Self> {
        if length == 0 {
            return None;
        }
        let address = alloc_frames(length.div_ceil(PAGE_SIZE))?;
        unsafe { (address as *mut u8).write_bytes(0, length) };
        Some(Self { address, length })
    }
}

impl core::ops::Deref for PageBuffer {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.address as *const u8, self.length) }
    }
}

impl core::ops::DerefMut for PageBuffer {
    fn deref_mut(&mut self) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.address as *mut u8, self.length) }
    }
}

impl Drop for PageBuffer {
    fn drop(&mut self) {
        let _ = free_frames(self.address, self.length.div_ceil(PAGE_SIZE));
    }
}
