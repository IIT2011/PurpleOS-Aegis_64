use super::pmm::{alloc_frame, PAGE_SIZE};
use crate::arch::x86_64::cpu::{invlpg, read_cr0, read_cr3, write_cr0, write_cr3};
use crate::sync::Spinlock;

pub const PAGE_PRESENT: u64 = 1 << 0;
pub const PAGE_WRITABLE: u64 = 1 << 1;
pub const PAGE_USER: u64 = 1 << 2;
pub const PAGE_WRITE_THROUGH: u64 = 1 << 3;
pub const PAGE_CACHE_DISABLE: u64 = 1 << 4;
pub const PAGE_HUGE: u64 = 1 << 7;
/// OS-defined PTE bit (bit 9, ignored by x86-64 MMU) marking frames owned by user address spaces.
pub const PAGE_SW_OWNED: u64 = 1 << 9;
pub const PAGE_NO_EXECUTE: u64 = 1 << 63;
pub const PAGE_MMIO: u64 =
    PAGE_PRESENT | PAGE_WRITABLE | PAGE_CACHE_DISABLE | PAGE_WRITE_THROUGH | PAGE_NO_EXECUTE;
/// Selects PAT1 (Write-Combining once `init_pat()` configures IA32_PAT PA1 = 0x01)
pub const PAGE_FRAMEBUFFER: u64 =
    PAGE_PRESENT | PAGE_WRITABLE | PAGE_WRITE_THROUGH | PAGE_NO_EXECUTE;
pub const ENTRY_ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;
const IA32_PAT_MSR: u32 = 0x277;

#[repr(C, align(4096))]
pub struct PageTable {
    pub entries: [u64; 512],
}

impl PageTable {
    pub const fn new() -> Self {
        Self { entries: [0; 512] }
    }
}

static VMM_LOCK: Spinlock<()> = Spinlock::new(());
static mut KERNEL_PML4: *mut PageTable = core::ptr::null_mut();

#[inline]
pub fn is_canonical(vaddr: u64) -> bool {
    let sign = (vaddr as i64) >> 47;
    sign == 0 || sign == -1
}

#[inline]
fn pml4_index(vaddr: u64) -> usize {
    ((vaddr >> 39) & 0x1FF) as usize
}

#[inline]
fn pdpt_index(vaddr: u64) -> usize {
    ((vaddr >> 30) & 0x1FF) as usize
}

#[inline]
fn pd_index(vaddr: u64) -> usize {
    ((vaddr >> 21) & 0x1FF) as usize
}

#[inline]
fn pt_index(vaddr: u64) -> usize {
    ((vaddr >> 12) & 0x1FF) as usize
}

/// Program IA32_PAT entry 1 (PWT=1, PCD=0, PAT=0) to Write-Combining (0x01)
/// so linear framebuffers mapped with `PAGE_FRAMEBUFFER` burst-write cleanly.
pub fn init_pat() {
    if (crate::arch::x86_64::cpu::cpuid(1, 0).edx & (1 << 16)) == 0 {
        return;
    }
    let pat = crate::arch::x86_64::cpu::rdmsr(IA32_PAT_MSR);
    let updated = (pat & !(0xFF << 8)) | (0x01 << 8);
    if updated != pat {
        crate::arch::x86_64::cpu::wrmsr(IA32_PAT_MSR, updated);
    }
}

pub fn init() {
    let _guard = VMM_LOCK.lock();
    let cr3 = read_cr3();
    unsafe {
        KERNEL_PML4 = (cr3 & ENTRY_ADDR_MASK) as *mut PageTable;
    }

    // Enforce Write Protect (CR0.WP, bit 16)
    let cr0 = read_cr0();
    write_cr0(cr0 | (1 << 16));
    init_pat();

    crate::drivers::serial::print("VMM Initialized: Kernel PML4 at 0x");
    crate::drivers::serial::print_hex(cr3 & ENTRY_ADDR_MASK);
    crate::drivers::serial::println(", CR0.WP + PAT WC enforced");
}

pub fn get_kernel_pml4() -> *mut PageTable {
    unsafe { KERNEL_PML4 }
}

#[inline]
unsafe fn kernel_table_addrs(pml4_i: usize, pdpt_i: usize, pd_i: usize) -> (u64, u64, u64) {
    if KERNEL_PML4.is_null() {
        return (0, 0, 0);
    }
    let k_pml4_e = (*KERNEL_PML4).entries[pml4_i];
    if (k_pml4_e & PAGE_PRESENT) == 0 {
        return (0, 0, 0);
    }
    let k_pdpt_addr = k_pml4_e & ENTRY_ADDR_MASK;
    let k_pdpt = k_pdpt_addr as *const PageTable;
    let k_pdpt_e = (*k_pdpt).entries[pdpt_i];
    if (k_pdpt_e & PAGE_PRESENT) == 0 || (k_pdpt_e & PAGE_HUGE) != 0 {
        return (k_pdpt_addr, 0, 0);
    }
    let k_pd_addr = k_pdpt_e & ENTRY_ADDR_MASK;
    let k_pd = k_pd_addr as *const PageTable;
    let k_pd_e = (*k_pd).entries[pd_i];
    if (k_pd_e & PAGE_PRESENT) == 0 || (k_pd_e & PAGE_HUGE) != 0 {
        return (k_pdpt_addr, k_pd_addr, 0);
    }
    (k_pdpt_addr, k_pd_addr, k_pd_e & ENTRY_ADDR_MASK)
}

#[inline]
unsafe fn is_table_empty(table: *const PageTable) -> bool {
    (*table).entries.iter().all(|&e| e == 0)
}

pub fn split_huge_page(pml4: *mut PageTable, vaddr: u64) -> Result<(), &'static str> {
    let _guard = VMM_LOCK.lock();
    split_huge_page_locked(pml4, vaddr)
}

fn split_huge_page_locked(pml4: *mut PageTable, vaddr: u64) -> Result<(), &'static str> {
    if !is_canonical(vaddr) {
        return Err("Non-canonical address");
    }
    if pml4.is_null() {
        return Err("Null PML4");
    }

    let pml4_i = pml4_index(vaddr);
    let pdpt_i = pdpt_index(vaddr);
    let pd_i = pd_index(vaddr);

    unsafe {
        let pml4_entry = (*pml4).entries[pml4_i];
        if (pml4_entry & PAGE_PRESENT) == 0 {
            return Err("PML4 entry not present");
        }
        let pdpt = (pml4_entry & ENTRY_ADDR_MASK) as *mut PageTable;

        let pdpt_entry = (*pdpt).entries[pdpt_i];
        if (pdpt_entry & PAGE_PRESENT) == 0 {
            return Err("PDPT entry not present");
        }
        let pd = (pdpt_entry & ENTRY_ADDR_MASK) as *mut PageTable;

        let pd_entry = (*pd).entries[pd_i];
        if (pd_entry & PAGE_PRESENT) == 0 {
            return Err("PD entry not present");
        }

        // If not huge (already 4 KiB), split is not needed
        if (pd_entry & PAGE_HUGE) == 0 {
            return Ok(());
        }

        let new_pt_frame = alloc_frame().ok_or("Out of memory splitting huge page")?;
        let new_pt = new_pt_frame as *mut PageTable;
        (*new_pt).entries.fill(0);

        let huge_phys_base = pd_entry & 0x000F_FFFF_FFE0_0000;
        let common_flags = (pd_entry & 0xFFF) & !PAGE_HUGE;
        let nx_flag = pd_entry & PAGE_NO_EXECUTE;

        for i in 0..512 {
            (*new_pt).entries[i] =
                (huge_phys_base + (i * PAGE_SIZE) as u64) | common_flags | nx_flag;
        }

        (*pd).entries[pd_i] =
            (new_pt_frame as u64) | PAGE_PRESENT | PAGE_WRITABLE | (pd_entry & PAGE_USER);
        write_cr3(read_cr3());
    }

    Ok(())
}

pub fn map_page(
    pml4: *mut PageTable,
    vaddr: u64,
    paddr: u64,
    flags: u64,
) -> Result<(), &'static str> {
    if !is_canonical(vaddr) {
        return Err("Non-canonical address");
    }
    if (vaddr & 0xFFF) != 0 || (paddr & 0xFFF) != 0 {
        return Err("Unaligned address");
    }
    if pml4.is_null() {
        return Err("Null PML4");
    }

    if (flags & PAGE_USER) != 0 && vaddr >= 0xFFFF_8000_0000_0000 {
        return Err("Cannot map user page in kernel space");
    }

    let _guard = VMM_LOCK.lock();

    let pml4_i = pml4_index(vaddr);
    let pdpt_i = pdpt_index(vaddr);
    let pd_i = pd_index(vaddr);
    let pt_i = pt_index(vaddr);

    unsafe {
        let is_user_pml4 = !KERNEL_PML4.is_null() && pml4 != KERNEL_PML4;
        let (k_pdpt_addr, k_pd_addr, k_pt_addr) = kernel_table_addrs(pml4_i, pdpt_i, pd_i);
        let user_bit = flags & PAGE_USER;

        let prev_pml4_entry = (*pml4).entries[pml4_i];
        let mut alloc_pdpt: Option<usize> = None;
        let pdpt: *mut PageTable;
        if (prev_pml4_entry & PAGE_PRESENT) == 0 {
            let frame = alloc_frame().ok_or("Out of memory for PDPT")?;
            pdpt = frame as *mut PageTable;
            (*pdpt).entries.fill(0);
            (*pml4).entries[pml4_i] = (frame as u64) | PAGE_PRESENT | PAGE_WRITABLE | user_bit;
            alloc_pdpt = Some(frame);
        } else {
            let curr_pdpt_addr = prev_pml4_entry & ENTRY_ADDR_MASK;
            if is_user_pml4 && k_pdpt_addr != 0 && curr_pdpt_addr == k_pdpt_addr {
                let frame = alloc_frame().ok_or("Out of memory cloning PDPT")?;
                let new_pdpt = frame as *mut PageTable;
                core::ptr::copy_nonoverlapping(
                    curr_pdpt_addr as *const u8,
                    new_pdpt as *mut u8,
                    PAGE_SIZE,
                );
                (*pml4).entries[pml4_i] = (frame as u64) | PAGE_PRESENT | PAGE_WRITABLE | user_bit;
                pdpt = new_pdpt;
                alloc_pdpt = Some(frame);
            } else {
                pdpt = curr_pdpt_addr as *mut PageTable;
                if user_bit != 0 {
                    (*pml4).entries[pml4_i] |= PAGE_USER;
                }
            }
        }

        let prev_pdpt_entry = (*pdpt).entries[pdpt_i];
        let mut alloc_pd: Option<usize> = None;
        let pd: *mut PageTable = if (prev_pdpt_entry & PAGE_PRESENT) == 0 {
            match alloc_frame() {
                Some(frame) => {
                    let p = frame as *mut PageTable;
                    (*p).entries.fill(0);
                    (*pdpt).entries[pdpt_i] = (frame as u64) | PAGE_PRESENT | PAGE_WRITABLE | user_bit;
                    alloc_pd = Some(frame);
                    p
                }
                None => {
                    if let Some(f) = alloc_pdpt {
                        (*pml4).entries[pml4_i] = prev_pml4_entry;
                        let _ = super::pmm::free_frame(f);
                    }
                    return Err("Out of memory for PD");
                }
            }
        } else {
            let curr_pd_addr = prev_pdpt_entry & ENTRY_ADDR_MASK;
            if is_user_pml4 && k_pd_addr != 0 && curr_pd_addr == k_pd_addr {
                match alloc_frame() {
                    Some(frame) => {
                        let new_pd = frame as *mut PageTable;
                        core::ptr::copy_nonoverlapping(
                            curr_pd_addr as *const u8,
                            new_pd as *mut u8,
                            PAGE_SIZE,
                        );
                        (*pdpt).entries[pdpt_i] =
                            (frame as u64) | PAGE_PRESENT | PAGE_WRITABLE | user_bit;
                        alloc_pd = Some(frame);
                        new_pd
                    }
                    None => {
                        if let Some(f) = alloc_pdpt {
                            (*pml4).entries[pml4_i] = prev_pml4_entry;
                            let _ = super::pmm::free_frame(f);
                        }
                        return Err("Out of memory cloning PD");
                    }
                }
            } else {
                let p = curr_pd_addr as *mut PageTable;
                if user_bit != 0 {
                    (*pdpt).entries[pdpt_i] |= PAGE_USER;
                }
                p
            }
        };

        if ((*pd).entries[pd_i] & PAGE_HUGE) != 0 {
            if let Err(e) = split_huge_page_locked(pml4, vaddr) {
                if let Some(f) = alloc_pd {
                    (*pdpt).entries[pdpt_i] = prev_pdpt_entry;
                    let _ = super::pmm::free_frame(f);
                }
                if let Some(f) = alloc_pdpt {
                    (*pml4).entries[pml4_i] = prev_pml4_entry;
                    let _ = super::pmm::free_frame(f);
                }
                return Err(e);
            }
        }

        let prev_pd_entry = (*pd).entries[pd_i];
        let pt: *mut PageTable = if (prev_pd_entry & PAGE_PRESENT) == 0 {
            match alloc_frame() {
                Some(frame) => {
                    let p = frame as *mut PageTable;
                    (*p).entries.fill(0);
                    (*pd).entries[pd_i] = (frame as u64) | PAGE_PRESENT | PAGE_WRITABLE | user_bit;
                    p
                }
                None => {
                    if let Some(f) = alloc_pd {
                        (*pdpt).entries[pdpt_i] = prev_pdpt_entry;
                        let _ = super::pmm::free_frame(f);
                    }
                    if let Some(f) = alloc_pdpt {
                        (*pml4).entries[pml4_i] = prev_pml4_entry;
                        let _ = super::pmm::free_frame(f);
                    }
                    return Err("Out of memory for PT");
                }
            }
        } else {
            let curr_pt_addr = prev_pd_entry & ENTRY_ADDR_MASK;
            if is_user_pml4 && k_pt_addr != 0 && curr_pt_addr == k_pt_addr {
                match alloc_frame() {
                    Some(frame) => {
                        let new_pt = frame as *mut PageTable;
                        core::ptr::copy_nonoverlapping(
                            curr_pt_addr as *const u8,
                            new_pt as *mut u8,
                            PAGE_SIZE,
                        );
                        (*pd).entries[pd_i] =
                            (frame as u64) | PAGE_PRESENT | PAGE_WRITABLE | user_bit;
                        new_pt
                    }
                    None => {
                        if let Some(f) = alloc_pd {
                            (*pdpt).entries[pdpt_i] = prev_pdpt_entry;
                            let _ = super::pmm::free_frame(f);
                        }
                        if let Some(f) = alloc_pdpt {
                            (*pml4).entries[pml4_i] = prev_pml4_entry;
                            let _ = super::pmm::free_frame(f);
                        }
                        return Err("Out of memory cloning PT");
                    }
                }
            } else {
                let p = curr_pt_addr as *mut PageTable;
                if user_bit != 0 {
                    (*pd).entries[pd_i] |= PAGE_USER;
                }
                p
            }
        };

        (*pt).entries[pt_i] = (paddr & ENTRY_ADDR_MASK) | flags | PAGE_PRESENT;
        invlpg(vaddr);
    }

    Ok(())
}

pub fn unmap_page(pml4: *mut PageTable, vaddr: u64) -> Result<(), &'static str> {
    if !is_canonical(vaddr) || pml4.is_null() {
        return Err("Invalid address or PML4");
    }

    let _guard = VMM_LOCK.lock();

    let pml4_i = pml4_index(vaddr);
    let pdpt_i = pdpt_index(vaddr);
    let pd_i = pd_index(vaddr);
    let pt_i = pt_index(vaddr);

    unsafe {
        let pdpt_addr = (*pml4).entries[pml4_i] & ENTRY_ADDR_MASK;
        if ((*pml4).entries[pml4_i] & PAGE_PRESENT) == 0 {
            return Err("Not mapped");
        }
        let pdpt = pdpt_addr as *mut PageTable;

        if ((*pdpt).entries[pdpt_i] & PAGE_PRESENT) == 0 {
            return Err("Not mapped");
        }
        let pd_addr = (*pdpt).entries[pdpt_i] & ENTRY_ADDR_MASK;
        let pd = pd_addr as *mut PageTable;

        if ((*pd).entries[pd_i] & PAGE_PRESENT) == 0 {
            return Err("Not mapped");
        }

        if ((*pd).entries[pd_i] & PAGE_HUGE) != 0 {
            split_huge_page_locked(pml4, vaddr)?;
        }

        let pt_addr = (*pd).entries[pd_i] & ENTRY_ADDR_MASK;
        let pt = pt_addr as *mut PageTable;

        if ((*pt).entries[pt_i] & PAGE_PRESENT) == 0 {
            return Err("Not mapped");
        }

        (*pt).entries[pt_i] = 0;
        invlpg(vaddr);

        if !KERNEL_PML4.is_null() && pml4 != KERNEL_PML4 && pml4_i < 256 {
            let (k_pdpt_addr, k_pd_addr, k_pt_addr) = kernel_table_addrs(pml4_i, pdpt_i, pd_i);
            if pt_addr != k_pt_addr && is_table_empty(pt) {
                (*pd).entries[pd_i] = 0;
                let _ = super::pmm::free_frame(pt_addr as usize);
                if pd_addr != k_pd_addr && is_table_empty(pd) {
                    (*pdpt).entries[pdpt_i] = 0;
                    let _ = super::pmm::free_frame(pd_addr as usize);
                    if pdpt_addr != k_pdpt_addr && is_table_empty(pdpt) {
                        (*pml4).entries[pml4_i] = 0;
                        let _ = super::pmm::free_frame(pdpt_addr as usize);
                    }
                }
            }
        }
    }

    Ok(())
}

pub fn get_mapping(pml4: *mut PageTable, vaddr: u64) -> Option<(u64, u64)> {
    if !is_canonical(vaddr) || pml4.is_null() {
        return None;
    }

    let _guard = VMM_LOCK.lock();

    let pml4_i = pml4_index(vaddr);
    let pdpt_i = pdpt_index(vaddr);
    let pd_i = pd_index(vaddr);
    let pt_i = pt_index(vaddr);

    unsafe {
        if ((*pml4).entries[pml4_i] & PAGE_PRESENT) == 0 {
            return None;
        }
        let pdpt = ((*pml4).entries[pml4_i] & ENTRY_ADDR_MASK) as *mut PageTable;

        if ((*pdpt).entries[pdpt_i] & PAGE_PRESENT) == 0 {
            return None;
        }
        let pd = ((*pdpt).entries[pdpt_i] & ENTRY_ADDR_MASK) as *mut PageTable;

        if ((*pd).entries[pd_i] & PAGE_PRESENT) == 0 {
            return None;
        }

        if ((*pd).entries[pd_i] & PAGE_HUGE) != 0 {
            let paddr = ((*pd).entries[pd_i] & 0x000F_FFFF_FFE0_0000) + (vaddr & 0x1F_FFFF);
            let flags = (*pd).entries[pd_i] & (0xFFF | PAGE_NO_EXECUTE);
            return Some((paddr, flags));
        }

        let pt = ((*pd).entries[pd_i] & ENTRY_ADDR_MASK) as *mut PageTable;

        if ((*pt).entries[pt_i] & PAGE_PRESENT) == 0 {
            return None;
        }

        let paddr = ((*pt).entries[pt_i] & ENTRY_ADDR_MASK) + (vaddr & 0xFFF);
        let flags = (*pt).entries[pt_i] & (0xFFF | PAGE_NO_EXECUTE);
        Some((paddr, flags))
    }
}

pub fn create_pml4() -> Option<*mut PageTable> {
    let frame = alloc_frame()?;
    let pml4 = frame as *mut PageTable;
    unsafe {
        (*pml4).entries.fill(0);
        if !KERNEL_PML4.is_null() {
            // Copy higher-half kernel space (entries 256..511)
            for i in 256..512 {
                (*pml4).entries[i] = (*KERNEL_PML4).entries[i];
            }
            // Keep lower 512 GiB identity mapping
            (*pml4).entries[0] = (*KERNEL_PML4).entries[0];
        }
    }
    Some(pml4)
}

pub fn switch_pml4(pml4: *mut PageTable) {
    if !pml4.is_null() {
        write_cr3(pml4 as u64);
    }
}

/// Identity-maps a physical MMIO aperture with Cache-Disable and Write-Through attributes
pub fn map_mmio_range(paddr: u64, size: usize) -> Result<(), &'static str> {
    map_identity_range(paddr, size, PAGE_MMIO)
}

/// Identity-maps a GPU linear framebuffer aperture with Write-Combining (`PAGE_FRAMEBUFFER`)
pub fn map_framebuffer_range(paddr: u64, size: usize) -> Result<(), &'static str> {
    map_identity_range(paddr, size, PAGE_FRAMEBUFFER)
}

fn map_identity_range(paddr: u64, size: usize, flags: u64) -> Result<(), &'static str> {
    if size == 0 {
        return Ok(());
    }
    unsafe {
        let pml4 = KERNEL_PML4;
        if pml4.is_null() {
            return Err("VMM not initialized");
        }
        let mut curr = paddr & !0xFFF;
        let end = (paddr.saturating_add(size as u64).saturating_add(0xFFF)) & !0xFFF;
        while curr < end {
            map_page(pml4, curr, curr, flags)?;
            curr += PAGE_SIZE as u64;
        }
        Ok(())
    }
}

/// Clones all user-mapped pages within the virtual address range [start, end)
/// from src_pml4 into dst_pml4 by allocating fresh physical frames and copying data.
pub fn clone_user_range(
    src_pml4: *mut PageTable,
    dst_pml4: *mut PageTable,
    start: u64,
    end: u64,
) -> Result<(), &'static str> {
    if src_pml4.is_null() || dst_pml4.is_null() {
        return Err("Null PML4 pointer in clone_user_range");
    }
    let page_start = start & !0xFFF;
    let page_end = (end.saturating_add(0xFFF)) & !0xFFF;
    let mut curr = page_start;

    while curr < page_end {
        if let Some((paddr, flags)) = get_mapping(src_pml4, curr) {
            if (flags & PAGE_PRESENT) != 0 && (flags & (PAGE_USER | PAGE_SW_OWNED)) != 0 {
                let frame = match alloc_frame() {
                    Some(f) => f,
                    None => {
                        free_user_range(dst_pml4, page_start, curr);
                        return Err("Out of memory cloning user frame");
                    }
                };
                unsafe {
                    core::ptr::copy_nonoverlapping(paddr as *const u8, frame as *mut u8, PAGE_SIZE);
                }
                if let Err(e) = map_page(dst_pml4, curr, frame as u64, flags) {
                    let _ = super::pmm::free_frame(frame);
                    free_user_range(dst_pml4, page_start, curr);
                    return Err(e);
                }
            }
        }
        curr = match curr.checked_add(PAGE_SIZE as u64) {
            Some(next) => next,
            None => break,
        };
    }
    Ok(())
}

/// Unmaps and frees physical frames for all user pages in [start, end).
pub fn free_user_range(pml4: *mut PageTable, start: u64, end: u64) {
    if pml4.is_null() {
        return;
    }
    let page_start = start & !0xFFF;
    let page_end = (end.saturating_add(0xFFF)) & !0xFFF;
    let mut curr = page_start;

    while curr < page_end {
        if let Some((paddr, flags)) = get_mapping(pml4, curr) {
            if (flags & PAGE_PRESENT) != 0 && (flags & (PAGE_USER | PAGE_SW_OWNED)) != 0 {
                let _ = unmap_page(pml4, curr);
                let _ = super::pmm::free_frame(paddr as usize);
            }
        }
        curr = match curr.checked_add(PAGE_SIZE as u64) {
            Some(next) => next,
            None => break,
        };
    }
}

/// Safely dismantles a user process's PML4 and frees all private page tables (PT, PD, PDPT)
/// and the top-level PML4 frame back to the Physical Memory Manager.
pub fn destroy_pml4(pml4: *mut PageTable) {
    if pml4.is_null() || pml4 == unsafe { KERNEL_PML4 } {
        return;
    }

    let _guard = VMM_LOCK.lock();

    unsafe {
        // Only inspect user PML4 entries (0..256)
        for pml4_i in 0..256 {
            let pml4_entry = (*pml4).entries[pml4_i];
            if (pml4_entry & PAGE_PRESENT) == 0 {
                continue;
            }

            let pdpt_addr = pml4_entry & ENTRY_ADDR_MASK;
            if pdpt_addr == 0 {
                continue;
            }

            // If entry points to kernel's master PDPT, do not free it
            if !KERNEL_PML4.is_null()
                && pdpt_addr == ((*KERNEL_PML4).entries[pml4_i] & ENTRY_ADDR_MASK)
            {
                continue;
            }

            let pdpt = pdpt_addr as *mut PageTable;

            for pdpt_i in 0..512 {
                let pdpt_entry = (*pdpt).entries[pdpt_i];
                if (pdpt_entry & PAGE_PRESENT) == 0 || (pdpt_entry & PAGE_HUGE) != 0 {
                    continue;
                }

                let pd_addr = pdpt_entry & ENTRY_ADDR_MASK;
                if pd_addr == 0 {
                    continue;
                }

                let k_pd_addr = if !KERNEL_PML4.is_null()
                    && ((*KERNEL_PML4).entries[pml4_i] & PAGE_PRESENT) != 0
                {
                    let k_pdpt =
                        ((*KERNEL_PML4).entries[pml4_i] & ENTRY_ADDR_MASK) as *const PageTable;
                    (*k_pdpt).entries[pdpt_i] & ENTRY_ADDR_MASK
                } else {
                    0
                };

                // If pointing to kernel's master PD, do not free it
                if pd_addr == k_pd_addr {
                    continue;
                }

                let pd = pd_addr as *mut PageTable;

                for pd_i in 0..512 {
                    let pd_entry = (*pd).entries[pd_i];
                    if (pd_entry & PAGE_PRESENT) == 0 || (pd_entry & PAGE_HUGE) != 0 {
                        continue;
                    }

                    let pt_addr = pd_entry & ENTRY_ADDR_MASK;
                    let (_, _, k_pt_addr) = kernel_table_addrs(pml4_i, pdpt_i, pd_i);
                    if pt_addr != 0 && pt_addr != k_pt_addr {
                        let pt = pt_addr as *mut PageTable;
                        for pt_i in 0..512 {
                            let pt_entry = (*pt).entries[pt_i];
                            if (pt_entry & PAGE_PRESENT) != 0
                                && (pt_entry & (PAGE_USER | PAGE_SW_OWNED)) != 0
                            {
                                let user_frame = pt_entry & ENTRY_ADDR_MASK;
                                if user_frame != 0 {
                                    let _ = super::pmm::free_frame(user_frame as usize);
                                }
                            }
                        }
                        let _ = super::pmm::free_frame(pt_addr as usize);
                    }
                }

                let _ = super::pmm::free_frame(pd_addr as usize);
            }

            let _ = super::pmm::free_frame(pdpt_addr as usize);
        }

        // Free the PML4 frame itself
        let pml4_addr = (pml4 as usize) & !(PAGE_SIZE - 1);
        let _ = super::pmm::free_frame(pml4_addr);
    }
}
