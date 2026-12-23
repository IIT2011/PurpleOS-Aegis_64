//! AArch64 backend for the generic virtual memory manager (`crate::mm::vmm`).
//!
//! Presents the architecture-neutral VMM surface used by shared kernel code
//! (APDRV/APEXEC loaders, KSYM, filesystems, uaccess) on top of the ARM64
//! stage-1 page-table manager in [`crate::arch::aarch64::vmm`].  The flag
//! values match the x86-64 VMM so shared callers test the same bits; this
//! module translates them to and from ARM descriptors.

use crate::arch::aarch64::vmm as arm;
use crate::sync::Spinlock;

pub const PAGE_PRESENT: u64 = 1 << 0;
pub const PAGE_WRITABLE: u64 = 1 << 1;
pub const PAGE_USER: u64 = 1 << 2;
pub const PAGE_WRITE_THROUGH: u64 = 1 << 3;
pub const PAGE_CACHE_DISABLE: u64 = 1 << 4;
pub const PAGE_HUGE: u64 = 1 << 7;
/// OS-defined bit marking frames owned by user address spaces.
pub const PAGE_SW_OWNED: u64 = 1 << 9;
pub const PAGE_NO_EXECUTE: u64 = 1 << 63;
pub const PAGE_MMIO: u64 =
    PAGE_PRESENT | PAGE_WRITABLE | PAGE_CACHE_DISABLE | PAGE_WRITE_THROUGH | PAGE_NO_EXECUTE;
/// Selects the framebuffer attribute set (normal non-shared memory on ARM).
pub const PAGE_FRAMEBUFFER: u64 =
    PAGE_PRESENT | PAGE_WRITABLE | PAGE_WRITE_THROUGH | PAGE_NO_EXECUTE;
pub const ENTRY_ADDR_MASK: u64 = arm::ADDR_MASK;

/// Page-table frame.  Opaque to callers; the ARM backend walks raw entries.
#[repr(C, align(4096))]
pub struct PageTable {
    entries: [u64; 512],
}

impl PageTable {
    pub const fn new() -> Self {
        Self { entries: [0; 512] }
    }
}

static VMM_LOCK: Spinlock<()> = Spinlock::new(());

/// Serializes page-table mutations across cores.
pub fn vm_lock() -> crate::sync::SpinlockGuard<'static, ()> {
    VMM_LOCK.lock()
}

/// Translate the neutral flag set into ARM mapping flags.
fn to_arm_flags(flags: u64) -> u64 {
    let mut arm_flags = 0;
    if flags & PAGE_WRITABLE != 0 {
        arm_flags |= arm::MAP_WRITE;
    }
    if flags & PAGE_USER != 0 {
        arm_flags |= arm::MAP_USER;
    }
    if flags & PAGE_NO_EXECUTE == 0 {
        arm_flags |= arm::MAP_EXEC;
    }
    if flags & (PAGE_CACHE_DISABLE | PAGE_WRITE_THROUGH) != 0 && flags & PAGE_USER == 0 {
        arm_flags |= arm::MAP_DEVICE;
    }
    if flags & PAGE_SW_OWNED != 0 {
        arm_flags |= arm::MAP_OWNED;
    }
    arm_flags
}

/// Reconstruct the neutral flag set from ARM mapping flags.
fn from_arm_flags(arm_flags: u64) -> u64 {
    let mut flags = PAGE_PRESENT;
    if arm_flags & arm::MAP_WRITE != 0 {
        flags |= PAGE_WRITABLE;
    }
    if arm_flags & arm::MAP_USER != 0 {
        flags |= PAGE_USER;
    }
    if arm_flags & arm::MAP_EXEC == 0 {
        flags |= PAGE_NO_EXECUTE;
    }
    if arm_flags & arm::MAP_DEVICE != 0 {
        flags |= PAGE_CACHE_DISABLE | PAGE_WRITE_THROUGH;
    }
    if arm_flags & arm::MAP_OWNED != 0 {
        flags |= PAGE_SW_OWNED;
    }
    flags
}

pub fn init() {
    let _guard = VMM_LOCK.lock();
    arm::init();
    crate::drivers::serial::println("VMM Initialized: AegisARM64 stage-1 tables (48-bit VA, 4 KiB granule)");
}

/// No PAT equivalent on ARM; attribute selection is per-descriptor.
pub fn init_pat() {}

/// The kernel's top-level translation table.
pub fn get_kernel_pml4() -> *mut PageTable {
    arm::kernel_root() as *mut PageTable
}

pub fn is_canonical(vaddr: u64) -> bool {
    vaddr < arm::VA_LIMIT
}

/// Map a page, replacing any existing mapping at that address.
pub fn map_page(
    pml4: *mut PageTable,
    vaddr: u64,
    paddr: u64,
    flags: u64,
) -> Result<(), &'static str> {
    if pml4.is_null() {
        return Err("Null PML4");
    }
    if !is_canonical(vaddr) {
        return Err("Non-canonical address");
    }
    if (vaddr & 0xFFF) != 0 || (paddr & 0xFFF) != 0 {
        return Err("Unaligned address");
    }
    let _guard = VMM_LOCK.lock();
    arm::remap(pml4 as usize, vaddr, paddr, to_arm_flags(flags))
}

pub fn unmap_page(pml4: *mut PageTable, vaddr: u64) -> Result<(), &'static str> {
    if pml4.is_null() {
        return Err("Null PML4");
    }
    let _guard = VMM_LOCK.lock();
    arm::unmap(pml4 as usize, vaddr).map(|_| ())
}

pub fn get_mapping(pml4: *mut PageTable, vaddr: u64) -> Option<(u64, u64)> {
    if pml4.is_null() || !is_canonical(vaddr) {
        return None;
    }
    let _guard = VMM_LOCK.lock();
    arm::translate(pml4 as usize, vaddr).map(|(paddr, flags)| (paddr, from_arm_flags(flags)))
}

/// Mapping lookup for callers already holding [`vm_lock`].
pub fn get_mapping_assume_locked(pml4: *mut PageTable, vaddr: u64) -> Option<(u64, u64)> {
    if pml4.is_null() || !is_canonical(vaddr) {
        return None;
    }
    arm::translate(pml4 as usize, vaddr).map(|(paddr, flags)| (paddr, from_arm_flags(flags)))
}

pub fn create_pml4() -> Option<*mut PageTable> {
    let _guard = VMM_LOCK.lock();
    arm::create_root().map(|root| root as *mut PageTable)
}

pub fn switch_pml4(pml4: *mut PageTable) {
    if !pml4.is_null() {
        arm::switch_root(pml4 as usize);
    }
}

/// Identity-map a physical MMIO aperture as device memory.
pub fn map_mmio_range(paddr: u64, size: usize) -> Result<(), &'static str> {
    map_identity_range(paddr, size, PAGE_MMIO)
}

/// Identity-map a linear framebuffer aperture.
pub fn map_framebuffer_range(paddr: u64, size: usize) -> Result<(), &'static str> {
    map_identity_range(paddr, size, PAGE_FRAMEBUFFER)
}

fn map_identity_range(paddr: u64, size: usize, flags: u64) -> Result<(), &'static str> {
    if size == 0 {
        return Ok(());
    }
    let root = get_kernel_pml4();
    if root.is_null() {
        return Err("VMM not initialized");
    }
    let _guard = VMM_LOCK.lock();
    let mut current = paddr & !0xFFF;
    let end = (paddr.saturating_add(size as u64).saturating_add(0xFFF)) & !0xFFF;
    while current < end {
        // Already covered by the identity map: re-attribute the page.
        arm::remap(root as usize, current, current, to_arm_flags(flags))?;
        current += arm::PAGE_SIZE;
    }
    Ok(())
}

/// Split a 2 MiB block covering `vaddr` into 4 KiB pages.
pub fn split_huge_page(pml4: *mut PageTable, vaddr: u64) -> Result<(), &'static str> {
    if pml4.is_null() {
        return Err("Null PML4");
    }
    if arm::translate(pml4 as usize, vaddr).is_none() {
        return Err("address is not mapped");
    }
    // ARM64 page-table splits happen on demand inside the mapper; a mapped
    // address is already addressable at 4 KiB granularity after a remap.
    let _guard = VMM_LOCK.lock();
    arm::remap(pml4 as usize, vaddr & !0xFFF, vaddr & !0xFFF, arm::MAP_WRITE)
}

/// Map a 2 MiB region page by page (the ARM backend uses 4 KiB pages only).
pub fn map_huge_page_2m(
    pml4: *mut PageTable,
    vaddr: u64,
    paddr: u64,
    flags: u64,
) -> Result<(), &'static str> {
    const HUGE_2M_MASK: u64 = 0x1F_FFFF;
    if pml4.is_null() {
        return Err("Invalid address or PML4");
    }
    if (vaddr & HUGE_2M_MASK) != 0 || (paddr & HUGE_2M_MASK) != 0 {
        return Err("2 MiB huge page address must be 2 MiB aligned");
    }
    let _guard = VMM_LOCK.lock();
    for offset in (0..HUGE_2M_MASK + 1).step_by(arm::PAGE_SIZE as usize) {
        arm::remap(
            pml4 as usize,
            vaddr + offset,
            paddr + offset,
            to_arm_flags(flags),
        )?;
    }
    Ok(())
}

/// Deep-copy the private, owned pages in `[start, end)` from `src` into `dst`.
pub fn clone_user_range(
    src_pml4: *mut PageTable,
    dst_pml4: *mut PageTable,
    start: u64,
    end: u64,
) -> Result<(), &'static str> {
    if src_pml4.is_null() || dst_pml4.is_null() {
        return Err("Null PML4 pointer in clone_user_range");
    }
    let _guard = VMM_LOCK.lock();
    let page_start = start & !0xFFF;
    let page_end = end.saturating_add(0xFFF) & !0xFFF;
    let mut current = page_start;
    while current < page_end {
        if let Some((paddr, flags)) = arm::translate(src_pml4 as usize, current) {
            let flags = from_arm_flags(flags);
            if flags & PAGE_PRESENT != 0 && flags & PAGE_SW_OWNED != 0 {
                let Some(frame) = crate::mm::pmm::alloc_frame() else {
                    free_user_range(dst_pml4, page_start, current);
                    return Err("Out of memory cloning user frame");
                };
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        paddr as *const u8,
                        frame as *mut u8,
                        arm::PAGE_SIZE as usize,
                    )
                };
                let child_flags = (flags & !PAGE_HUGE) | PAGE_SW_OWNED;
                if let Err(error) = arm::remap(
                    dst_pml4 as usize,
                    current,
                    frame as u64,
                    to_arm_flags(child_flags),
                ) {
                    let _ = crate::mm::pmm::free_frame(frame);
                    free_user_range(dst_pml4, page_start, current);
                    return Err(error);
                }
            }
        }
        current = match current.checked_add(arm::PAGE_SIZE) {
            Some(next) => next,
            None => break,
        };
    }
    Ok(())
}

/// Unmap and free the private frames in `[start, end)`.
pub fn free_user_range(pml4: *mut PageTable, start: u64, end: u64) {
    if pml4.is_null() {
        return;
    }
    let _guard = VMM_LOCK.lock();
    let page_start = start & !0xFFF;
    let page_end = end.saturating_add(0xFFF) & !0xFFF;
    let mut current = page_start;
    while current < page_end {
        if let Some((paddr, flags)) = arm::translate(pml4 as usize, current) {
            let flags = from_arm_flags(flags);
            if flags & PAGE_PRESENT != 0 && flags & (PAGE_USER | PAGE_SW_OWNED) != 0 {
                if arm::unmap(pml4 as usize, current).is_ok() && flags & PAGE_SW_OWNED != 0 {
                    let _ = crate::mm::pmm::free_frame(paddr as usize);
                }
            }
        }
        current = match current.checked_add(arm::PAGE_SIZE) {
            Some(next) => next,
            None => break,
        };
    }
}

pub fn destroy_pml4(pml4: *mut PageTable) {
    if pml4.is_null() {
        return;
    }
    let _guard = VMM_LOCK.lock();
    arm::destroy_root(pml4 as usize);
}

pub fn clone_pml4(src_pml4: *mut PageTable) -> Result<*mut PageTable, &'static str> {
    if src_pml4.is_null() {
        return Err("Null PML4 pointer in clone_pml4");
    }
    let _guard = VMM_LOCK.lock();
    arm::clone_root(src_pml4 as usize)
        .map(|root| root as *mut PageTable)
        .ok_or("Out of memory cloning page tables")
}

/// Page-table self-test: maps a private frame into a fresh address space,
/// switches to it, round-trips data, then tears it down; also exercises the
/// 2 MiB block split on one identity-mapped frame.
pub fn run_vmm_ownership_tests() -> bool {
    let mut passed = true;

    // 1. Private address space lifecycle.
    let root = create_pml4();
    let frame = crate::mm::pmm::alloc_zeroed_frame();
    match (root, frame) {
        (Some(root), Some(frame)) => {
            const PROBE_VA: u64 = 0x0000_0080_0000_0000;
            let flags = PAGE_PRESENT | PAGE_WRITABLE | PAGE_NO_EXECUTE;
            if map_page(root, PROBE_VA, frame as u64, flags | PAGE_SW_OWNED).is_err() {
                crate::drivers::serial::println("VMM/ARM64: FAIL private map");
                passed = false;
            } else {
                let kernel_root = get_kernel_pml4();
                switch_pml4(root);
                unsafe {
                    let probe = PROBE_VA as *mut u64;
                    probe.write_volatile(0xA5A5_5A5A_C3C3_3C3C);
                    if probe.read_volatile() != 0xA5A5_5A5A_C3C3_3C3C {
                        crate::drivers::serial::println("VMM/ARM64: FAIL private round-trip");
                        passed = false;
                    }
                }
                switch_pml4(kernel_root);
                destroy_pml4(root);
            }
        }
        _ => {
            crate::drivers::serial::println("VMM/ARM64: FAIL private address space setup");
            passed = false;
        }
    }

    // 2. Split one identity-mapped 2 MiB block and set per-page attributes.
    if let Some(probe) = crate::mm::pmm::alloc_frame() {
        let root = get_kernel_pml4();
        let ok = map_page(root, probe as u64, probe as u64, PAGE_PRESENT | PAGE_WRITABLE).is_ok()
            && get_mapping(root, probe as u64).is_some()
            && map_page(
                root,
                probe as u64,
                probe as u64,
                PAGE_PRESENT | PAGE_WRITABLE | PAGE_NO_EXECUTE,
            )
            .is_ok();
        if !ok {
            crate::drivers::serial::println("VMM/ARM64: FAIL identity split");
            passed = false;
        }
        let _ = crate::mm::pmm::free_frame(probe);
    }

    let (roots, pages) = arm::stats();
    crate::drivers::serial::print("VMM/ARM64: self-test ");
    crate::drivers::serial::println(if passed { "PASS" } else { "FAIL" });
    crate::drivers::serial::print("VMM/ARM64: roots=");
    crate::drivers::serial::print_u64(roots);
    crate::drivers::serial::print(" pages=");
    crate::drivers::serial::print_u64(pages);
    crate::drivers::serial::println("");
    passed && arm::is_ready()
}
