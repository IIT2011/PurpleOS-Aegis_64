//! Aegis64 User Memory Access & Validation Primitives (x86_64)
//!
//! Enforces strict separation of user space and kernel space memory.
//! Validates canonical ranges, page table presence, PAGE_USER and PAGE_WRITABLE flags
//! before copying data between kernel buffers and userspace virtual addresses.
//! Zero unchecked raw user pointer dereferencing.

use crate::arch::x86_64::cpu::{clac, lfence, read_cr3, stac};

/// SMAP guard (K-01): AC is set only for the validated copy itself and
/// cleared on every exit path, so no other ring-0 code runs with
/// supervisor user-access enabled. No-op on CPUs without SMAP.
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static UACCESS_ACTIVE: [AtomicBool; crate::kernel::task::MAX_CPUS] = [const { AtomicBool::new(false) }; crate::kernel::task::MAX_CPUS];
static UACCESS_PF_COUNT: AtomicU64 = AtomicU64::new(0);

/// Called by the IDT #PF handler: returns `true` if the fault occurred inside an active uaccess copy.
pub fn check_and_record_uaccess_pf() -> bool {
    let cpu = crate::kernel::smp::get_cpu_id().min(crate::kernel::task::MAX_CPUS - 1);
    if UACCESS_ACTIVE[cpu].load(Ordering::Acquire) {
        UACCESS_PF_COUNT.fetch_add(1, Ordering::Relaxed);
        true
    } else {
        false
    }
}

pub fn uaccess_pf_count() -> u64 {
    UACCESS_PF_COUNT.load(Ordering::Relaxed)
}

struct AcGuard {
    cpu: usize,
}

impl AcGuard {
    fn new() -> Self {
        let cpu = crate::kernel::smp::get_cpu_id().min(crate::kernel::task::MAX_CPUS - 1);
        UACCESS_ACTIVE[cpu].store(true, Ordering::Release);
        stac();
        AcGuard { cpu }
    }
}

impl Drop for AcGuard {
    fn drop(&mut self) {
        clac();
        UACCESS_ACTIVE[self.cpu].store(false, Ordering::Release);
    }
}
use crate::kernel::posix::{EFAULT, ENAMETOOLONG};
use crate::mm::vmm::{self, PageTable, PAGE_PRESENT, PAGE_USER, PAGE_WRITABLE};

pub const USER_SPACE_MIN: u64 = 0x0001_0000; // Prevent null page and low 64 KiB attacks
pub const USER_SPACE_MAX: u64 = 0x0000_7FFF_FFFF_F000; // Canonical x86_64 user virtual address upper limit

/// Returns the currently active PML4 from CR3, or falls back to kernel PML4 if uninitialized.
#[inline]
pub fn get_active_pml4() -> *mut PageTable {
    let cr3 = read_cr3();
    let paddr = cr3 & vmm::ENTRY_ADDR_MASK;
    if paddr != 0 {
        paddr as *mut PageTable
    } else {
        vmm::get_kernel_pml4()
    }
}

/// Validates whether a virtual memory range [start, start + len) resides completely
/// within canonical user space and that all spanned pages are mapped with PAGE_USER,
/// and optionally PAGE_WRITABLE when `write` is true.
pub fn validate_user_range(start: u64, len: usize, write: bool) -> Result<(), i64> {
    validate_user_range_inner(start, len, write, false)
}

/// Like validate_user_range, but the caller must hold vmm::vm_lock();
/// page walks use the lockless mapping getter to avoid self-deadlock.
fn validate_user_range_locked(start: u64, len: usize, write: bool) -> Result<(), i64> {
    validate_user_range_inner(start, len, write, true)
}

fn validate_user_range_inner(
    start: u64,
    len: usize,
    write: bool,
    assume_locked: bool,
) -> Result<(), i64> {
    if len == 0 {
        if start < USER_SPACE_MIN || start >= USER_SPACE_MAX {
            return Err(-EFAULT);
        }
        return Ok(());
    }

    let end = match start.checked_add(len as u64) {
        Some(e) => e,
        None => return Err(-EFAULT),
    };

    if start < USER_SPACE_MIN || end > USER_SPACE_MAX {
        return Err(-EFAULT);
    }

    let pml4 = get_active_pml4();
    if pml4.is_null() {
        return Err(-EFAULT);
    }

    let page_start = start & !0xFFF;
    let page_end = (end.saturating_add(0xFFF)) & !0xFFF;
    let mut curr_page = page_start;

    while curr_page < page_end {
        let mapping = if assume_locked {
            vmm::get_mapping_assume_locked(pml4, curr_page)
        } else {
            vmm::get_mapping(pml4, curr_page)
        };
        match mapping {
            Some((_paddr, flags)) => {
                if (flags & PAGE_PRESENT) == 0 || (flags & PAGE_USER) == 0 {
                    return Err(-EFAULT);
                }
                if write && (flags & PAGE_WRITABLE) == 0 {
                    return Err(-EFAULT);
                }
            }
            None => return Err(-EFAULT),
        }

        curr_page = match curr_page.checked_add(4096) {
            Some(next) => next,
            None => break,
        };
    }

    Ok(())
}

/// Safely copies `kernel_dst.len()` bytes from user address `user_src` to `kernel_dst`.
pub fn copy_from_user(user_src: u64, kernel_dst: &mut [u8]) -> Result<(), i64> {
    if kernel_dst.is_empty() {
        return Ok(());
    }
    // Hold VMM_LOCK across validate+copy: prevents another core from
    // unmapping/remapping the validated pages mid-copy (SMP TOCTOU).
    //
    // Deadlock analysis: VMM_LOCK disables interrupts, so no IRQ handler
    // can re-enter it on this CPU. The only way the copy itself faults is
    // a kernel bug: every spanned page was just walked and is present
    // with PAGE_USER (and PAGE_WRITABLE for stores), there is no demand
    // paging or swapping, SMAP is handled by AcGuard's STAC/CLAC, and
    // SMEP/NX do not apply to data accesses. This kernel has no exception
    // fixup table, so a ring-0 #PF goes straight to the panic path
    // (idt::interrupt_dispatch), which never takes VMM_LOCK. A fault
    // therefore cannot deadlock against this lock; if fixup/demand paging
    // is ever added, revisit this (the lock would have to be dropped
    // around the copy, with the fault-safe copy returning EFAULT).
    let _vm_guard = vmm::vm_lock();
    validate_user_range_locked(user_src, kernel_dst.len(), false)?;
    lfence(); // Spectre v1 bounds-check bypass barrier
    let _ac = AcGuard::new();
    unsafe {
        core::ptr::copy_nonoverlapping(
            user_src as *const u8,
            kernel_dst.as_mut_ptr(),
            kernel_dst.len(),
        );
    }
    Ok(())
}

/// Safely copies `kernel_src.len()` bytes from `kernel_src` to user address `user_dst`.
pub fn copy_to_user(kernel_src: &[u8], user_dst: u64) -> Result<(), i64> {
    if kernel_src.is_empty() {
        return Ok(());
    }
    // Same lock/TOCTOU/fault analysis as copy_from_user.
    let _vm_guard = vmm::vm_lock();
    validate_user_range_locked(user_dst, kernel_src.len(), true)?;
    lfence(); // Spectre v1 bounds-check bypass barrier
    let _ac = AcGuard::new();
    unsafe {
        core::ptr::copy_nonoverlapping(kernel_src.as_ptr(), user_dst as *mut u8, kernel_src.len());
    }
    Ok(())
}

/// Safely copies a null-terminated string from user space `user_src` into `kernel_dst`.
/// Returns the length of the string in bytes (excluding the null terminator).
pub fn copy_str_from_user(user_src: u64, kernel_dst: &mut [u8]) -> Result<usize, i64> {
    if kernel_dst.is_empty() || user_src < USER_SPACE_MIN || user_src >= USER_SPACE_MAX {
        return Err(-EFAULT);
    }

    let pml4 = get_active_pml4();
    if pml4.is_null() {
        return Err(-EFAULT);
    }
    // Hold VMM_LOCK for the whole byte-wise copy (see copy_from_user).
    let _vm_guard = vmm::vm_lock();
    let _ac = AcGuard::new();

    let mut copied = 0usize;
    let max_len = kernel_dst.len();
    let mut curr_ptr = user_src;

    while copied < max_len {
        if curr_ptr < USER_SPACE_MIN || curr_ptr >= USER_SPACE_MAX {
            return Err(-EFAULT);
        }
        if copied == 0 || (curr_ptr & 0xFFF) == 0 {
            let page = curr_ptr & !0xFFF;
            match vmm::get_mapping_assume_locked(pml4, page) {
                Some((_paddr, flags)) => {
                    if (flags & PAGE_PRESENT) == 0 || (flags & PAGE_USER) == 0 {
                        return Err(-EFAULT);
                    }
                }
                None => return Err(-EFAULT),
            }
        }

        let b = unsafe { core::ptr::read_volatile(curr_ptr as *const u8) };
        if b == 0 {
            kernel_dst[copied] = 0;
            return Ok(copied);
        }
        kernel_dst[copied] = b;
        copied += 1;
        curr_ptr = match curr_ptr.checked_add(1) {
            Some(next) if next <= USER_SPACE_MAX => next,
            _ => return Err(-EFAULT),
        };
    }

    // String was not null-terminated within max_len
    Err(-ENAMETOOLONG)
}
