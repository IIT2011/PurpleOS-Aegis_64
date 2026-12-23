//! AArch64 backend for the generic virtual memory manager (`crate::mm::vmm`).
//!
//! Forwards the architecture-neutral VMM surface used by shared kernel code
//! (APDRV/APEXEC loaders, KSYM, filesystems) to the stage-1 page-table
//! manager in [`crate::arch::aarch64::vmm`].

pub use crate::arch::aarch64::vmm::{
    create_pml4, destroy_pml4, free_user_range, get_kernel_pml4, get_mapping, map_mmio_range,
    unmap_page, vm_lock, PageTable, PAGE_CACHE_DISABLE, PAGE_HUGE, PAGE_MMIO, PAGE_NO_EXECUTE,
    PAGE_PRESENT, PAGE_SW_OWNED, PAGE_USER, PAGE_WRITABLE, PAGE_WRITE_THROUGH,
};

pub fn map_page(
    root_table: *mut PageTable,
    virtual_address: u64,
    physical_address: u64,
    flags: u64,
) -> Result<(), &'static str> {
    crate::arch::aarch64::vmm::map_page(root_table, virtual_address, physical_address, flags)
}
