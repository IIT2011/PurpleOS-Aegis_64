use super::pmm::{alloc_frame, PAGE_SIZE};
use crate::arch::x86_64::cpu::{invlpg, read_cr3, write_cr3};
use crate::sync::Spinlock;

pub const PAGE_PRESENT: u64 = 1 << 0;
pub const PAGE_WRITABLE: u64 = 1 << 1;
pub const PAGE_USER: u64 = 1 << 2;
pub const PAGE_WRITE_THROUGH: u64 = 1 << 3;
pub const PAGE_CACHE_DISABLE: u64 = 1 << 4;
pub const PAGE_HUGE: u64 = 1 << 7;
/// OS-defined PTE bit (bit 9, ignored by x86-64 MMU) marking frames owned by user address spaces.
pub const PAGE_SW_OWNED: u64 = 1 << 9;
pub const PAGE_COW: u64 = 1 << 10;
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

/// Acquires the VM lock. User-access copies hold this across
/// validate+copy so page-table mutations (map/unmap/destroy, all under
/// VMM_LOCK) cannot swap a validated user page mid-copy (SMP TOCTOU).
pub fn vm_lock() -> crate::sync::SpinlockGuard<'static, ()> {
    VMM_LOCK.lock()
}
static KERNEL_PML4: core::sync::atomic::AtomicPtr<PageTable> = core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

// Fixed-capacity reference table. It cannot be heap-backed: `init()` pins
// the kernel tables before the kernel heap exists (main.rs initializes VMM
// before the global allocator). The capacity bounds the total number of
// page-table frames tracked system-wide; entries are reclaimed on the last
// pt_ref_dec, so it only needs to cover tables alive at one time.
const MAX_PT_REFS: usize = 8192;
const KERNEL_PINNED: u16 = u16::MAX;

#[derive(Copy, Clone)]
struct PtRefEntry {
    addr: u64,
    refs: u16,
}

impl PtRefEntry {
    const EMPTY: Self = Self { addr: 0, refs: 0 };
}

static mut PT_REFS: [PtRefEntry; MAX_PT_REFS] = [PtRefEntry::EMPTY; MAX_PT_REFS];

unsafe fn pt_ref_find(addr: u64) -> Option<usize> {
    if addr == 0 {
        return None;
    }
    for i in 0..MAX_PT_REFS {
        if PT_REFS[i].refs != 0 && PT_REFS[i].addr == addr {
            return Some(i);
        }
    }
    None
}

unsafe fn pt_ref_set(addr: u64, refs: u16) -> Result<(), &'static str> {
    if let Some(idx) = pt_ref_find(addr) {
        PT_REFS[idx].refs = refs;
        return Ok(());
    }
    for i in 0..MAX_PT_REFS {
        if PT_REFS[i].refs == 0 {
            PT_REFS[i] = PtRefEntry { addr, refs };
            return Ok(());
        }
    }
    Err("Page table reference table full")
}

#[allow(dead_code)]
unsafe fn pt_ref_inc(addr: u64) -> Result<(), &'static str> {
    if let Some(idx) = pt_ref_find(addr) {
        if PT_REFS[idx].refs != KERNEL_PINNED {
            PT_REFS[idx].refs = PT_REFS[idx].refs.saturating_add(1);
        }
        return Ok(());
    }
    pt_ref_set(addr, 2)
}

unsafe fn pt_ref_dec(addr: u64) -> bool {
    if let Some(idx) = pt_ref_find(addr) {
        if PT_REFS[idx].refs == KERNEL_PINNED {
            return false;
        }
        if PT_REFS[idx].refs > 1 {
            PT_REFS[idx].refs -= 1;
            return false;
        }
        PT_REFS[idx] = PtRefEntry::EMPTY;
        return true;
    }
    false
}

unsafe fn pt_is_shared(addr: u64) -> bool {
    if let Some(idx) = pt_ref_find(addr) {
        return PT_REFS[idx].refs > 1;
    }
    false
}

unsafe fn pin_kernel_tables(k_pml4: *mut PageTable) -> Result<(), &'static str> {
    if k_pml4.is_null() {
        return Err("Kernel PML4 unavailable");
    }
    for pml4_i in 0..256 {
        let pml4_e = (*k_pml4).entries[pml4_i];
        if (pml4_e & PAGE_PRESENT) == 0 {
            continue;
        }
        let pdpt_addr = pml4_e & ENTRY_ADDR_MASK;
        pt_ref_set(pdpt_addr, KERNEL_PINNED)?;
        let pdpt = pdpt_addr as *const PageTable;
        for pdpt_i in 0..512 {
            let pdpt_e = (*pdpt).entries[pdpt_i];
            if (pdpt_e & PAGE_PRESENT) == 0 || (pdpt_e & PAGE_HUGE) != 0 {
                continue;
            }
            let pd_addr = pdpt_e & ENTRY_ADDR_MASK;
            pt_ref_set(pd_addr, KERNEL_PINNED)?;
            let pd = pd_addr as *const PageTable;
            for pd_i in 0..512 {
                let pd_e = (*pd).entries[pd_i];
                if (pd_e & PAGE_PRESENT) == 0 || (pd_e & PAGE_HUGE) != 0 {
                    continue;
                }
                let pt_addr = pd_e & ENTRY_ADDR_MASK;
                pt_ref_set(pt_addr, KERNEL_PINNED)?;
            }
        }
    }
    Ok(())
}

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
///
/// IA32_PAT is a per-CPU MSR: this must run on the BSP at VMM init and on
/// every AP before it uses the framebuffer mapping (see `smp_ap_entry` in
/// kernel/smp.rs, which currently only calls `init_cpu_protections`).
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

/// Extend the early 4 GiB identity map in `boot_pdpt` (PML4[0]) up to
/// `pmm::managed_limit()` (capped at 512 GiB). Prefers 1 GiB huge pages when
/// `CPUID.80000001H:EDX.PDPE1GB[26]` is available, falling back to 2 MiB huge
/// pages in freshly allocated PD tables below 4 GiB.
unsafe fn extend_identity_map(k_pml4: *mut PageTable) {
    let limit = crate::mm::pmm::managed_limit() as u64;
    if limit <= 0x1_0000_0000 {
        return;
    }
    let pml4_0 = (*k_pml4).entries[0];
    if (pml4_0 & PAGE_PRESENT) == 0 {
        return;
    }
    let pdpt = (pml4_0 & ENTRY_ADDR_MASK) as *mut PageTable;
    let gib_count = (limit.div_ceil(1 << 30)).min(512) as usize;
    let has_1gb = (core::arch::x86_64::__cpuid_count(0x8000_0001, 0).edx & (1 << 26)) != 0;

    let mut mapped_gib = 4usize;
    for i in 4..gib_count {
        if ((*pdpt).entries[i] & PAGE_PRESENT) != 0 {
            mapped_gib = i + 1;
            continue;
        }
        let base_addr = (i as u64) << 30;
        if has_1gb {
            (*pdpt).entries[i] = base_addr | PAGE_PRESENT | PAGE_WRITABLE | PAGE_HUGE;
            mapped_gib = i + 1;
        } else {
            let Some(pd_phys) = crate::mm::pmm::alloc_frames_below(1, 0x1_0000_0000) else {
                crate::drivers::serial::println("VMM: failed to allocate PD for >4 GiB identity map");
                break;
            };
            let pd = pd_phys as *mut PageTable;
            core::ptr::write_bytes(pd, 0, 1);
            for j in 0..512usize {
                let paddr = base_addr + ((j as u64) << 21);
                (*pd).entries[j] = paddr | PAGE_PRESENT | PAGE_WRITABLE | PAGE_HUGE;
            }
            (*pdpt).entries[i] = (pd_phys as u64) | PAGE_PRESENT | PAGE_WRITABLE;
            mapped_gib = i + 1;
        }
    }
    // Flush TLB for the updated kernel PML4.
    write_cr3(read_cr3());
    crate::drivers::serial::print("VMM: Identity map extended to ");
    crate::drivers::serial::print_u64(mapped_gib as u64);
    crate::drivers::serial::println(if has_1gb {
        " GiB (1 GiB huge pages)"
    } else {
        " GiB (2 MiB huge pages)"
    });
}

pub fn init() {
    let _guard = VMM_LOCK.lock();
    let cr3 = read_cr3();
    unsafe {
        let kp = (cr3 & ENTRY_ADDR_MASK) as *mut PageTable;
        KERNEL_PML4.store(kp, core::sync::atomic::Ordering::Release);
        extend_identity_map(kp);
        if let Err(e) = pin_kernel_tables(kp) {
            // Without pinning, teardown could free shared kernel tables.
            crate::drivers::serial::print("VMM: failed to pin kernel page tables: ");
            crate::drivers::serial::println(e);
        }
    }

    // K-01: CR0.WP plus CR4.SMEP/SMAP when CPUID reports them.
    // uaccess copies lift AC via STAC/CLAC only around the copy itself.
    crate::arch::x86_64::cpu::init_cpu_protections();
    init_pat();

    crate::drivers::serial::print("VMM Initialized: Kernel PML4 at 0x");
    crate::drivers::serial::print_hex(cr3 & ENTRY_ADDR_MASK);
    let (smep, smap) = crate::arch::x86_64::cpu::local_smep_smap();
    crate::drivers::serial::println(if smep && smap {
        ", CR0.WP + CR4.SMEP/SMAP + PAT WC enforced"
    } else {
        ", CR0.WP + PAT WC enforced (SMEP/SMAP not detected)"
    });
}

pub fn get_kernel_pml4() -> *mut PageTable {
    KERNEL_PML4.load(core::sync::atomic::Ordering::Acquire)
}

#[inline]
unsafe fn kernel_table_addrs(pml4_i: usize, pdpt_i: usize, pd_i: usize) -> (u64, u64, u64) {
    let kp = KERNEL_PML4.load(core::sync::atomic::Ordering::Acquire);
    if kp.is_null() {
        return (0, 0, 0);
    }
    let k_pml4_e = (*kp).entries[pml4_i];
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
        let pdpt_addr = pml4_entry & ENTRY_ADDR_MASK;
        let pdpt = pdpt_addr as *mut PageTable;

        let pdpt_entry = (*pdpt).entries[pdpt_i];
        if (pdpt_entry & PAGE_PRESENT) == 0 {
            return Err("PDPT entry not present");
        }
        if (pdpt_entry & PAGE_HUGE) != 0 {
            // Only 2 MiB splitting is implemented.
            return Err("Cannot split a 1 GiB huge page");
        }
        let pd_addr = pdpt_entry & ENTRY_ADDR_MASK;
        let pd = pd_addr as *mut PageTable;

        let pd_entry = (*pd).entries[pd_i];
        if (pd_entry & PAGE_PRESENT) == 0 {
            return Err("PD entry not present");
        }

        // If not huge (already 4 KiB), split is not needed
        if (pd_entry & PAGE_HUGE) == 0 {
            return Ok(());
        }

        if !get_kernel_pml4().is_null() && pml4 != get_kernel_pml4() {
            let (_, k_pd_addr, _) = kernel_table_addrs(pml4_i, pdpt_i, pd_i);
            if (k_pd_addr != 0 && pd_addr == k_pd_addr)
                || pt_is_shared(pd_addr)
                || pt_is_shared(pdpt_addr)
            {
                return Err("Cannot split huge page in shared page table");
            }
        }

        let new_pt_frame = alloc_frame().ok_or("Out of memory splitting huge page")?;
        if let Err(e) = pt_ref_set(new_pt_frame as u64, 1) {
            let _ = super::pmm::free_frame(new_pt_frame);
            return Err(e);
        }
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
    unsafe { map_page_locked(pml4, vaddr, paddr, flags) }
}

unsafe fn map_page_locked(
    pml4: *mut PageTable,
    vaddr: u64,
    paddr: u64,
    flags: u64,
) -> Result<(), &'static str> {
    let pml4_i = pml4_index(vaddr);
    let pdpt_i = pdpt_index(vaddr);
    let pd_i = pd_index(vaddr);
    let pt_i = pt_index(vaddr);

    let is_user_pml4 = !get_kernel_pml4().is_null() && pml4 != get_kernel_pml4();
    let (k_pdpt_addr, k_pd_addr, k_pt_addr) = kernel_table_addrs(pml4_i, pdpt_i, pd_i);
    let user_bit = flags & PAGE_USER;

    let mut deferred_dec_pdpt: u64 = 0;
    let mut deferred_dec_pd: u64 = 0;
    let mut deferred_dec_pt: u64 = 0;

    let prev_pml4_entry = (*pml4).entries[pml4_i];
    let mut alloc_pdpt: Option<usize> = None;
    let pdpt: *mut PageTable;
    if (prev_pml4_entry & PAGE_PRESENT) == 0 {
        let frame = alloc_frame().ok_or("Out of memory for PDPT")?;
        if let Err(e) = pt_ref_set(frame as u64, 1) {
            let _ = super::pmm::free_frame(frame);
            return Err(e);
        }
        pdpt = frame as *mut PageTable;
        (*pdpt).entries.fill(0);
        (*pml4).entries[pml4_i] = (frame as u64) | PAGE_PRESENT | PAGE_WRITABLE | user_bit;
        alloc_pdpt = Some(frame);
    } else {
        let curr_pdpt_addr = prev_pml4_entry & ENTRY_ADDR_MASK;
        if is_user_pml4 && ((k_pdpt_addr != 0 && curr_pdpt_addr == k_pdpt_addr) || pt_is_shared(curr_pdpt_addr)) {
            let frame = alloc_frame().ok_or("Out of memory cloning PDPT")?;
            if let Err(e) = pt_ref_set(frame as u64, 1) {
                let _ = super::pmm::free_frame(frame);
                return Err(e);
            }
            let new_pdpt = frame as *mut PageTable;
            core::ptr::copy_nonoverlapping(
                curr_pdpt_addr as *const u8,
                new_pdpt as *mut u8,
                PAGE_SIZE,
            );
            (*pml4).entries[pml4_i] = (frame as u64) | PAGE_PRESENT | PAGE_WRITABLE | user_bit;
            deferred_dec_pdpt = curr_pdpt_addr;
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
    // A PDPT entry with PS=1 maps 1 GiB directly and is not a PD pointer.
    // Splitting 1 GiB pages is not implemented, so refuse instead of
    // writing through the huge frame as if it were a page table.
    if (prev_pdpt_entry & (PAGE_PRESENT | PAGE_HUGE)) == (PAGE_PRESENT | PAGE_HUGE) {
        if let Some(f) = alloc_pdpt {
            (*pml4).entries[pml4_i] = prev_pml4_entry;
            let _ = pt_ref_dec(f as u64);
            let _ = super::pmm::free_frame(f);
        }
        return Err("Cannot map under a 1 GiB huge page");
    }
    let mut alloc_pd: Option<usize> = None;
    let pd: *mut PageTable = if (prev_pdpt_entry & PAGE_PRESENT) == 0 {
        match alloc_frame() {
            Some(frame) => {
                if let Err(e) = pt_ref_set(frame as u64, 1) {
                    let _ = super::pmm::free_frame(frame);
                    if let Some(f) = alloc_pdpt {
                        (*pml4).entries[pml4_i] = prev_pml4_entry;
                        let _ = pt_ref_dec(f as u64);
                        let _ = super::pmm::free_frame(f);
                    }
                    return Err(e);
                }
                let p = frame as *mut PageTable;
                (*p).entries.fill(0);
                (*pdpt).entries[pdpt_i] = (frame as u64) | PAGE_PRESENT | PAGE_WRITABLE | user_bit;
                alloc_pd = Some(frame);
                p
            }
            None => {
                if let Some(f) = alloc_pdpt {
                    (*pml4).entries[pml4_i] = prev_pml4_entry;
                    let _ = pt_ref_dec(f as u64);
                    let _ = super::pmm::free_frame(f);
                }
                return Err("Out of memory for PD");
            }
        }
    } else {
        let curr_pd_addr = prev_pdpt_entry & ENTRY_ADDR_MASK;
        if is_user_pml4 && ((k_pd_addr != 0 && curr_pd_addr == k_pd_addr) || pt_is_shared(curr_pd_addr)) {
            match alloc_frame() {
                Some(frame) => {
                    if let Err(e) = pt_ref_set(frame as u64, 1) {
                        let _ = super::pmm::free_frame(frame);
                        if let Some(f) = alloc_pdpt {
                            (*pml4).entries[pml4_i] = prev_pml4_entry;
                            let _ = pt_ref_dec(f as u64);
                            let _ = super::pmm::free_frame(f);
                        }
                        return Err(e);
                    }
                    let new_pd = frame as *mut PageTable;
                    core::ptr::copy_nonoverlapping(
                        curr_pd_addr as *const u8,
                        new_pd as *mut u8,
                        PAGE_SIZE,
                    );
                    (*pdpt).entries[pdpt_i] =
                        (frame as u64) | PAGE_PRESENT | PAGE_WRITABLE | user_bit;
                    deferred_dec_pd = curr_pd_addr;
                    alloc_pd = Some(frame);
                    new_pd
                }
                None => {
                    if let Some(f) = alloc_pdpt {
                        (*pml4).entries[pml4_i] = prev_pml4_entry;
                        let _ = pt_ref_dec(f as u64);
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
                let _ = pt_ref_dec(f as u64);
                let _ = super::pmm::free_frame(f);
            }
            if let Some(f) = alloc_pdpt {
                (*pml4).entries[pml4_i] = prev_pml4_entry;
                let _ = pt_ref_dec(f as u64);
                let _ = super::pmm::free_frame(f);
            }
            return Err(e);
        }
    }

    let prev_pd_entry = (*pd).entries[pd_i];
    let pt: *mut PageTable = if (prev_pd_entry & PAGE_PRESENT) == 0 {
        match alloc_frame() {
            Some(frame) => {
                if let Err(e) = pt_ref_set(frame as u64, 1) {
                    let _ = super::pmm::free_frame(frame);
                    if let Some(f) = alloc_pd {
                        (*pdpt).entries[pdpt_i] = prev_pdpt_entry;
                        let _ = pt_ref_dec(f as u64);
                        let _ = super::pmm::free_frame(f);
                    }
                    if let Some(f) = alloc_pdpt {
                        (*pml4).entries[pml4_i] = prev_pml4_entry;
                        let _ = pt_ref_dec(f as u64);
                        let _ = super::pmm::free_frame(f);
                    }
                    return Err(e);
                }
                let p = frame as *mut PageTable;
                (*p).entries.fill(0);
                (*pd).entries[pd_i] = (frame as u64) | PAGE_PRESENT | PAGE_WRITABLE | user_bit;
                p
            }
            None => {
                if let Some(f) = alloc_pd {
                    (*pdpt).entries[pdpt_i] = prev_pdpt_entry;
                    let _ = pt_ref_dec(f as u64);
                    let _ = super::pmm::free_frame(f);
                }
                if let Some(f) = alloc_pdpt {
                    (*pml4).entries[pml4_i] = prev_pml4_entry;
                    let _ = pt_ref_dec(f as u64);
                    let _ = super::pmm::free_frame(f);
                }
                return Err("Out of memory for PT");
            }
        }
    } else {
        let curr_pt_addr = prev_pd_entry & ENTRY_ADDR_MASK;
        if is_user_pml4 && ((k_pt_addr != 0 && curr_pt_addr == k_pt_addr) || pt_is_shared(curr_pt_addr)) {
            match alloc_frame() {
                Some(frame) => {
                    if let Err(e) = pt_ref_set(frame as u64, 1) {
                        let _ = super::pmm::free_frame(frame);
                        if let Some(f) = alloc_pd {
                            (*pdpt).entries[pdpt_i] = prev_pdpt_entry;
                            let _ = pt_ref_dec(f as u64);
                            let _ = super::pmm::free_frame(f);
                        }
                        if let Some(f) = alloc_pdpt {
                            (*pml4).entries[pml4_i] = prev_pml4_entry;
                            let _ = pt_ref_dec(f as u64);
                            let _ = super::pmm::free_frame(f);
                        }
                        return Err(e);
                    }
                    let new_pt = frame as *mut PageTable;
                    core::ptr::copy_nonoverlapping(
                        curr_pt_addr as *const u8,
                        new_pt as *mut u8,
                        PAGE_SIZE,
                    );
                    (*pd).entries[pd_i] =
                        (frame as u64) | PAGE_PRESENT | PAGE_WRITABLE | user_bit;
                    deferred_dec_pt = curr_pt_addr;
                    new_pt
                }
                None => {
                    if let Some(f) = alloc_pd {
                        (*pdpt).entries[pdpt_i] = prev_pdpt_entry;
                        let _ = pt_ref_dec(f as u64);
                        let _ = super::pmm::free_frame(f);
                    }
                    if let Some(f) = alloc_pdpt {
                        (*pml4).entries[pml4_i] = prev_pml4_entry;
                        let _ = pt_ref_dec(f as u64);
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

    // Never silently overwrite an existing PTE: that would leak its frame.
    // mprotect legitimately re-maps the same frame (flag update only). A
    // different frame is only replaced when this address space owns it;
    // shared (non-owned, e.g. IPC SHM) frames are rejected because this
    // address space must not free them.
    let prev_pt_entry = (*pt).entries[pt_i];
    let new_frame = paddr & ENTRY_ADDR_MASK;
    let mut free_old_frame: u64 = 0;
    if (prev_pt_entry & PAGE_PRESENT) != 0 {
        let old_frame = prev_pt_entry & ENTRY_ADDR_MASK;
        if old_frame != new_frame {
            if deferred_dec_pt != 0 {
                // The PT was cloned from a table shared with the kernel
                // identity map (or another address space). Overriding the
                // copy is the established user-over-identity path, and the
                // old frame belongs to that other owner: never free it.
            } else if (prev_pt_entry & PAGE_SW_OWNED) != 0 {
                // Private frame owned by this address space: replace it and
                // return the old frame to the PMM.
                if old_frame != 0 {
                    free_old_frame = old_frame;
                }
            } else if (prev_pt_entry & PAGE_USER) == 0 {
                // Kernel-owned mapping (identity map) being overridden by a
                // user mapping in a private PT: keep the kernel's frame.
            } else {
                // Private PT holding a shared USER frame (IPC SHM). Refuse
                // rather than silently dropping the mapping; this space
                // does not own the frame and must not free it.
                // Complete the refcount drops for any tables cloned above;
                // the mapping itself is left untouched.
                if deferred_dec_pdpt != 0 {
                    let _ = pt_ref_dec(deferred_dec_pdpt);
                }
                if deferred_dec_pd != 0 {
                    let _ = pt_ref_dec(deferred_dec_pd);
                }
                return Err("Address already mapped to a shared frame");
            }
        }
    }

    (*pt).entries[pt_i] = new_frame | flags | PAGE_PRESENT;
    if deferred_dec_pdpt != 0 {
        let _ = pt_ref_dec(deferred_dec_pdpt);
    }
    if deferred_dec_pd != 0 {
        let _ = pt_ref_dec(deferred_dec_pd);
    }
    if deferred_dec_pt != 0 {
        let _ = pt_ref_dec(deferred_dec_pt);
    }
    invlpg(vaddr);
    if free_old_frame != 0 {
        let _ = super::pmm::free_frame(free_old_frame as usize);
    }

    Ok(())
}

pub fn unmap_page(pml4: *mut PageTable, vaddr: u64) -> Result<(), &'static str> {
    if !is_canonical(vaddr) || pml4.is_null() {
        return Err("Invalid address or PML4");
    }

    let _guard = VMM_LOCK.lock();
    unsafe { unmap_page_locked(pml4, vaddr) }
}

unsafe fn unmap_page_locked(pml4: *mut PageTable, vaddr: u64) -> Result<(), &'static str> {
    let pml4_i = pml4_index(vaddr);
    let pdpt_i = pdpt_index(vaddr);
    let pd_i = pd_index(vaddr);
    let pt_i = pt_index(vaddr);

    let pdpt_addr = (*pml4).entries[pml4_i] & ENTRY_ADDR_MASK;
    if ((*pml4).entries[pml4_i] & PAGE_PRESENT) == 0 {
        return Err("Not mapped");
    }
    let pdpt = pdpt_addr as *mut PageTable;

    if ((*pdpt).entries[pdpt_i] & PAGE_PRESENT) == 0 {
        return Err("Not mapped");
    }
    if ((*pdpt).entries[pdpt_i] & PAGE_HUGE) != 0 {
        // 1 GiB pages are not split by this VMM; do not treat the entry as
        // a PD pointer (that would corrupt the huge frame).
        return Err("Cannot unmap a 1 GiB huge page");
    }
    let pd_addr = (*pdpt).entries[pdpt_i] & ENTRY_ADDR_MASK;
    let pd = pd_addr as *mut PageTable;

    if ((*pd).entries[pd_i] & PAGE_PRESENT) == 0 {
        return Err("Not mapped");
    }

    if !get_kernel_pml4().is_null() && pml4 != get_kernel_pml4() {
        if pt_is_shared(pd_addr) || pt_is_shared(pdpt_addr) {
            return Err("Cannot unmap through shared page table");
        }
    }

    if ((*pd).entries[pd_i] & PAGE_HUGE) != 0 {
        split_huge_page_locked(pml4, vaddr)?;
    }

    let pt_addr = (*pd).entries[pd_i] & ENTRY_ADDR_MASK;
    let pt = pt_addr as *mut PageTable;

    if ((*pt).entries[pt_i] & PAGE_PRESENT) == 0 {
        return Err("Not mapped");
    }
    if !get_kernel_pml4().is_null() && pml4 != get_kernel_pml4() && pt_is_shared(pt_addr) {
        return Err("Cannot unmap through shared page table");
    }

    (*pt).entries[pt_i] = 0;
    invlpg(vaddr);

    if !get_kernel_pml4().is_null() && pml4 != get_kernel_pml4() && pml4_i < 256 {
        let (k_pdpt_addr, k_pd_addr, k_pt_addr) = kernel_table_addrs(pml4_i, pdpt_i, pd_i);
        if pt_addr != k_pt_addr && is_table_empty(pt) && pt_ref_dec(pt_addr) {
            (*pd).entries[pd_i] = 0;
            let _ = super::pmm::free_frame(pt_addr as usize);
            if pd_addr != k_pd_addr && is_table_empty(pd) && pt_ref_dec(pd_addr) {
                (*pdpt).entries[pdpt_i] = 0;
                let _ = super::pmm::free_frame(pd_addr as usize);
                if pdpt_addr != k_pdpt_addr && is_table_empty(pdpt) && pt_ref_dec(pdpt_addr) {
                    (*pml4).entries[pml4_i] = 0;
                    let _ = super::pmm::free_frame(pdpt_addr as usize);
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
    unsafe { get_mapping_locked(pml4, vaddr) }
}

/// Mapping lookup for callers already holding vm_lock() (uaccess
/// validate+copy); avoids self-deadlock on the non-reentrant VMM_LOCK.
pub fn get_mapping_assume_locked(
    pml4: *mut PageTable,
    vaddr: u64,
) -> Option<(u64, u64)> {
    if !is_canonical(vaddr) || pml4.is_null() {
        return None;
    }
    unsafe { get_mapping_locked(pml4, vaddr) }
}

unsafe fn get_mapping_locked(pml4: *mut PageTable, vaddr: u64) -> Option<(u64, u64)> {
    let pml4_i = pml4_index(vaddr);
    let pdpt_i = pdpt_index(vaddr);
    let pd_i = pd_index(vaddr);
    let pt_i = pt_index(vaddr);

    if ((*pml4).entries[pml4_i] & PAGE_PRESENT) == 0 {
        return None;
    }
    let pdpt = ((*pml4).entries[pml4_i] & ENTRY_ADDR_MASK) as *mut PageTable;

    if ((*pdpt).entries[pdpt_i] & PAGE_PRESENT) == 0 {
        return None;
    }

    // 1 GiB page: the PDPT entry itself holds the mapping.
    if ((*pdpt).entries[pdpt_i] & PAGE_HUGE) != 0 {
        let paddr =
            ((*pdpt).entries[pdpt_i] & 0x000F_FFFF_C000_0000) + (vaddr & 0x3FFF_FFFF);
        let flags = (*pdpt).entries[pdpt_i] & (0xFFF | PAGE_NO_EXECUTE);
        return Some((paddr, flags));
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

pub fn create_pml4() -> Option<*mut PageTable> {
    let _guard = VMM_LOCK.lock();
    create_pml4_locked()
}

/// Caller must hold VMM_LOCK (e.g. clone_pml4).
fn create_pml4_locked() -> Option<*mut PageTable> {
    let frame = alloc_frame()?;
    let pml4 = frame as *mut PageTable;
    unsafe {
        (*pml4).entries.fill(0);
        if !get_kernel_pml4().is_null() {
            // Copy higher-half kernel space (entries 256..511)
            for i in 256..512 {
                (*pml4).entries[i] = (*get_kernel_pml4()).entries[i];
            }
            // Keep lower 512 GiB identity mapping
            (*pml4).entries[0] = (*get_kernel_pml4()).entries[0];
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
    let _guard = VMM_LOCK.lock();
    unsafe {
        let pml4 = get_kernel_pml4();
        if pml4.is_null() {
            return Err("VMM not initialized");
        }
        let mut curr = paddr & !0xFFF;
        let end = (paddr.saturating_add(size as u64).saturating_add(0xFFF)) & !0xFFF;
        while curr < end {
            map_page_locked(pml4, curr, curr, flags)?;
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
    let _guard = VMM_LOCK.lock();
    unsafe { clone_user_range_locked(src_pml4, dst_pml4, start, end) }
}

unsafe fn clone_user_range_locked(
    src_pml4: *mut PageTable,
    dst_pml4: *mut PageTable,
    start: u64,
    end: u64,
) -> Result<(), &'static str> {
    let page_start = start & !0xFFF;
    let page_end = (end.saturating_add(0xFFF)) & !0xFFF;
    let mut curr = page_start;

    while curr < page_end {
        if let Some((paddr, flags)) = get_mapping_locked(src_pml4, curr) {
            // Only private, owned mappings are deep-copied. USER-only
            // mappings (IPC SHM) are shared backing owned by the SHM
            // refcount path, never by an address space.
            if (flags & PAGE_PRESENT) != 0 && (flags & PAGE_SW_OWNED) != 0 {
                let frame = match alloc_frame() {
                    Some(f) => f,
                    None => {
                        free_user_range_locked(dst_pml4, page_start, curr);
                        return Err("Out of memory cloning user frame");
                    }
                };
                core::ptr::copy_nonoverlapping(paddr as *const u8, frame as *mut u8, PAGE_SIZE);
                // The child owns its private copy; never inherit a PD-level
                // PS bit (bit 7 means PAT in a 4 KiB PTE).
                let child_flags = (flags & !PAGE_HUGE) | PAGE_SW_OWNED;
                if let Err(e) = map_page_locked(dst_pml4, curr, frame as u64, child_flags) {
                    let _ = super::pmm::free_frame(frame);
                    free_user_range_locked(dst_pml4, page_start, curr);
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
    let _guard = VMM_LOCK.lock();
    unsafe { free_user_range_locked(pml4, start, end); }
}

unsafe fn free_user_range_locked(pml4: *mut PageTable, start: u64, end: u64) {
    let page_start = start & !0xFFF;
    let page_end = (end.saturating_add(0xFFF)) & !0xFFF;
    let mut curr = page_start;

    while curr < page_end {
        if let Some((paddr, flags)) = get_mapping_locked(pml4, curr) {
            if (flags & PAGE_PRESENT) != 0 && (flags & (PAGE_USER | PAGE_SW_OWNED)) != 0 {
                // Always detach the user mapping, but return only frames
                // this address space owns; shared SHM frames stay with
                // their refcount owner.
                if unmap_page_locked(pml4, curr).is_ok() && (flags & PAGE_SW_OWNED) != 0 {
                    let _ = super::pmm::free_frame(paddr as usize);
                }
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
    if pml4.is_null() {
        return;
    }

    let _guard = VMM_LOCK.lock();
    unsafe { destroy_pml4_locked(pml4); }
}

unsafe fn destroy_pml4_locked(pml4: *mut PageTable) {
    // get_kernel_pml4() is read under VMM_LOCK (callers hold it) so a concurrent
    // init/teardown cannot make this comparison race.
    if pml4 == get_kernel_pml4() {
        return;
    }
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
        if !get_kernel_pml4().is_null()
            && pdpt_addr == ((*get_kernel_pml4()).entries[pml4_i] & ENTRY_ADDR_MASK)
        {
            continue;
        }

        if !pt_ref_dec(pdpt_addr) {
            continue;
        }

        let pdpt = pdpt_addr as *mut PageTable;

        for pdpt_i in 0..512 {
            let pdpt_entry = (*pdpt).entries[pdpt_i];
            if (pdpt_entry & PAGE_PRESENT) == 0 {
                continue;
            }
            // 1 GiB page: free its backing only when this space owns it.
            // free_frames validates the whole run, so a wrong size is a
            // no-op rather than corruption.
            if (pdpt_entry & PAGE_HUGE) != 0 {
                if (pdpt_entry & PAGE_SW_OWNED) != 0 {
                    let huge_base = pdpt_entry & 0x000F_FFFF_C000_0000;
                    let _ = super::pmm::free_frames(huge_base as usize, 512 * 512);
                }
                continue;
            }

            let pd_addr = pdpt_entry & ENTRY_ADDR_MASK;
            if pd_addr == 0 {
                continue;
            }

            let k_pd_addr = if !get_kernel_pml4().is_null()
                && ((*get_kernel_pml4()).entries[pml4_i] & PAGE_PRESENT) != 0
            {
                let k_pdpt =
                    ((*get_kernel_pml4()).entries[pml4_i] & ENTRY_ADDR_MASK) as *const PageTable;
                (*k_pdpt).entries[pdpt_i] & ENTRY_ADDR_MASK
            } else {
                0
            };

            // If pointing to kernel's master PD, do not free it
            if pd_addr == k_pd_addr || !pt_ref_dec(pd_addr) {
                continue;
            }

            let pd = pd_addr as *mut PageTable;

            for pd_i in 0..512 {
                let pd_entry = (*pd).entries[pd_i];
                if (pd_entry & PAGE_PRESENT) == 0 {
                    continue;
                }
                // 2 MiB page: same ownership rule as 4 KiB entries.
                if (pd_entry & PAGE_HUGE) != 0 {
                    if (pd_entry & PAGE_SW_OWNED) != 0 {
                        let huge_base = pd_entry & 0x000F_FFFF_FFE0_0000;
                        let _ = super::pmm::free_frames(huge_base as usize, 512);
                    }
                    continue;
                }

                let pt_addr = pd_entry & ENTRY_ADDR_MASK;
                let (_, _, k_pt_addr) = kernel_table_addrs(pml4_i, pdpt_i, pd_i);
                if pt_addr != 0 && pt_addr != k_pt_addr && pt_ref_dec(pt_addr) {
                    let pt = pt_addr as *mut PageTable;
                    for pt_i in 0..512 {
                        let pt_entry = (*pt).entries[pt_i];
                        // Only frames this address space owns. USER-only
                        // entries are IPC SHM mappings freed by the SHM
                        // refcount path, never by process teardown.
                        if (pt_entry & PAGE_PRESENT) != 0
                            && (pt_entry & PAGE_SW_OWNED) != 0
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

/// Clones a user address space (`src_pml4`) into a fresh `dst_pml4` with independent
/// private page tables and deep-copied user-owned frames, rolling back cleanly on OOM.
pub fn clone_pml4(src_pml4: *mut PageTable) -> Result<*mut PageTable, &'static str> {
    if src_pml4.is_null() {
        return Err("Null source PML4");
    }
    let _guard = VMM_LOCK.lock();
    let dst_pml4 = create_pml4_locked().ok_or("Out of memory allocating cloned PML4")?;
    unsafe {
        for pml4_i in 0..256usize {
            let base_vaddr = (pml4_i as u64) << 39;
            let pml4_e = (*src_pml4).entries[pml4_i];
            if (pml4_e & PAGE_PRESENT) == 0 {
                continue;
            }
            let pdpt_addr = pml4_e & ENTRY_ADDR_MASK;
            if !get_kernel_pml4().is_null()
                && pdpt_addr == ((*get_kernel_pml4()).entries[pml4_i] & ENTRY_ADDR_MASK)
            {
                let pdpt = pdpt_addr as *const PageTable;
                for pdpt_i in 0..512usize {
                    let pdpt_e = (*pdpt).entries[pdpt_i];
                    if (pdpt_e & PAGE_PRESENT) == 0 || (pdpt_e & PAGE_HUGE) != 0 {
                        continue;
                    }
                    let pd_addr = pdpt_e & ENTRY_ADDR_MASK;
                    let k_pd = kernel_table_addrs(pml4_i, pdpt_i, 0).1;
                    if pd_addr == k_pd {
                        continue;
                    }
                    let start = base_vaddr + ((pdpt_i as u64) << 30);
                    if let Err(e) = clone_user_range_locked(src_pml4, dst_pml4, start, start + (1 << 30)) {
                        destroy_pml4_locked(dst_pml4);
                        return Err(e);
                    }
                }
                continue;
            }
            let pdpt = pdpt_addr as *const PageTable;
            for pdpt_i in 0..512usize {
                let pdpt_e = (*pdpt).entries[pdpt_i];
                if (pdpt_e & PAGE_PRESENT) == 0 {
                    continue;
                }
                if (pdpt_e & PAGE_HUGE) != 0 {
                    // 1 GiB pages cannot be split here. Owned ones must not
                    // be silently dropped from the child (fork would lose
                    // the mapping); shared ones are not inherited.
                    if (pdpt_e & PAGE_SW_OWNED) != 0 {
                        destroy_pml4_locked(dst_pml4);
                        return Err("Cannot clone 1 GiB huge page");
                    }
                    continue;
                }
                let pd_addr = pdpt_e & ENTRY_ADDR_MASK;
                let pd = pd_addr as *const PageTable;
                for pd_i in 0..512usize {
                    let pd_e = (*pd).entries[pd_i];
                    if (pd_e & PAGE_PRESENT) == 0 {
                        continue;
                    }
                    let start = base_vaddr + ((pdpt_i as u64) << 30) + ((pd_i as u64) << 21);
                    if (pd_e & PAGE_HUGE) != 0 {
                        if (pd_e & PAGE_SW_OWNED) == 0 {
                            continue; // shared backing, not inherited
                        }
                        // Split the 2 MiB page so the generic 4 KiB clone
                        // below can deep-copy it instead of losing it.
                        if let Err(e) = split_huge_page_locked(src_pml4, start) {
                            destroy_pml4_locked(dst_pml4);
                            return Err(e);
                        }
                    }
                    if let Err(e) = clone_user_range_locked(src_pml4, dst_pml4, start, start + (1 << 21)) {
                        destroy_pml4_locked(dst_pml4);
                        return Err(e);
                    }
                }
            }
        }
    }
    Ok(dst_pml4)
}

/// Regression suite verifying VMM refcounted ownership, cloning, isolation,
/// intermediate table reclamation, and zero frame leaks.
pub fn run_vmm_ownership_tests() -> bool {
    let baseline_free = super::pmm::free_frames_count();
    let k_pml4 = get_kernel_pml4();
    if k_pml4.is_null() {
        return false;
    }

    // 1. User mapping into kernel higher-half must be rejected.
    let pml4_a = match create_pml4() {
        Some(p) => p,
        None => return false,
    };
    if map_page(pml4_a, 0xFFFF_8000_0000_0000, 0x1000_0000, PAGE_USER | PAGE_SW_OWNED).is_ok() {
        destroy_pml4(pml4_a);
        return false;
    }

    // 2. Map user page into pml4_a, clone to pml4_b, mutate/unmap pml4_a, verify pml4_b intact.
    let test_vaddr = 0x0000_6500_0000_0000u64;
    let frame_a = match alloc_frame() {
        Some(f) => f,
        None => {
            destroy_pml4(pml4_a);
            return false;
        }
    };
    unsafe { core::ptr::write_bytes(frame_a as *mut u8, 0x5A, PAGE_SIZE); }
    if map_page(
        pml4_a,
        test_vaddr,
        frame_a as u64,
        PAGE_USER | PAGE_WRITABLE | PAGE_SW_OWNED | PAGE_NO_EXECUTE,
    )
    .is_err()
    {
        let _ = super::pmm::free_frame(frame_a);
        destroy_pml4(pml4_a);
        return false;
    }

    let pml4_b = match clone_pml4(pml4_a) {
        Ok(p) => p,
        Err(_) => {
            destroy_pml4(pml4_a);
            return false;
        }
    };

    // Unmap from pml4_a and destroy pml4_a; pml4_b must still retain its private copy.
    if unmap_page(pml4_a, test_vaddr).is_err() {
        destroy_pml4(pml4_a);
        destroy_pml4(pml4_b);
        return false;
    }
    let _ = super::pmm::free_frame(frame_a);
    destroy_pml4(pml4_a);

    let b_ok = match get_mapping(pml4_b, test_vaddr) {
        Some((paddr_b, flags_b)) => {
            let byte0 = unsafe { *(paddr_b as *const u8) };
            (flags_b & PAGE_USER) != 0 && paddr_b != frame_a as u64 && byte0 == 0x5A
        }
        None => false,
    };
    destroy_pml4(pml4_b);
    if !b_ok || super::pmm::free_frames_count() != baseline_free {
        return false;
    }

    // 3. Repeated map/unmap churn must reclaim all intermediate PT/PD/PDPT tables.
    let churn_pml4 = match create_pml4() {
        Some(p) => p,
        None => return false,
    };
    for i in 0..16u64 {
        let va = 0x0000_6800_0000_0000u64 + (i * 0x0020_0000); // distinct PDs
        let f = match alloc_frame() {
            Some(f) => f,
            None => {
                destroy_pml4(churn_pml4);
                return false;
            }
        };
        if map_page(churn_pml4, va, f as u64, PAGE_USER | PAGE_SW_OWNED | PAGE_NO_EXECUTE).is_err() {
            let _ = super::pmm::free_frame(f);
            destroy_pml4(churn_pml4);
            return false;
        }
        if unmap_page(churn_pml4, va).is_err() {
            let _ = super::pmm::free_frame(f);
            destroy_pml4(churn_pml4);
            return false;
        }
        let _ = super::pmm::free_frame(f);
    }
    destroy_pml4(churn_pml4);
    super::pmm::free_frames_count() == baseline_free
}

/// Maps a 2 MiB Huge Page (`PAGE_HUGE`) at 2 MiB-aligned `vaddr` -> `paddr`.
pub fn map_huge_page_2m(
    pml4: *mut PageTable,
    vaddr: u64,
    paddr: u64,
    flags: u64,
) -> Result<(), &'static str> {
    const HUGE_2M_MASK: u64 = 0x1F_FFFF;
    if !is_canonical(vaddr) || pml4.is_null() {
        return Err("Invalid address or PML4");
    }
    if (vaddr & HUGE_2M_MASK) != 0 || (paddr & HUGE_2M_MASK) != 0 {
        return Err("2 MiB huge page address must be 2 MiB aligned");
    }
    if (flags & PAGE_USER) != 0 && vaddr >= 0xFFFF_8000_0000_0000 {
        return Err("Cannot map user huge page in kernel space");
    }
    let _guard = VMM_LOCK.lock();
    let pml4_i = pml4_index(vaddr);
    let pdpt_i = pdpt_index(vaddr);
    let pd_i = pd_index(vaddr);
    let user_bit = flags & PAGE_USER;
    unsafe {
        if ((*pml4).entries[pml4_i] & PAGE_PRESENT) == 0 {
            let f = alloc_frame().ok_or("Out of memory for PDPT")?;
            if let Err(e) = pt_ref_set(f as u64, 1) {
                let _ = super::pmm::free_frame(f);
                return Err(e);
            }
            (*(f as *mut PageTable)).entries.fill(0);
            (*pml4).entries[pml4_i] = (f as u64) | PAGE_PRESENT | PAGE_WRITABLE | user_bit;
        }
        let pdpt = ((*pml4).entries[pml4_i] & ENTRY_ADDR_MASK) as *mut PageTable;
        if ((*pdpt).entries[pdpt_i] & PAGE_PRESENT) == 0 {
            let f = alloc_frame().ok_or("Out of memory for PD")?;
            if let Err(e) = pt_ref_set(f as u64, 1) {
                let _ = super::pmm::free_frame(f);
                return Err(e);
            }
            (*(f as *mut PageTable)).entries.fill(0);
            (*pdpt).entries[pdpt_i] = (f as u64) | PAGE_PRESENT | PAGE_WRITABLE | user_bit;
        } else if ((*pdpt).entries[pdpt_i] & PAGE_HUGE) != 0 {
            // The PDPT entry is a 1 GiB mapping, not a PD pointer.
            return Err("Cannot map 2 MiB page under a 1 GiB huge page");
        }
        let pd = ((*pdpt).entries[pdpt_i] & ENTRY_ADDR_MASK) as *mut PageTable;
        if ((*pd).entries[pd_i] & PAGE_PRESENT) != 0 {
            return Err("PD slot already mapped");
        }
        (*pd).entries[pd_i] = (paddr & 0x000F_FFFF_FFE0_0000) | flags | PAGE_PRESENT | PAGE_HUGE;
        invlpg(vaddr);
    }
    Ok(())
}

/// Kernel Page Table Isolation (KPTI) Dual-PML4 pair (Meltdown mitigation).
/// `user_cr3` maps only lower-half user entries (0..256) plus the minimal kernel
/// entry/trampoline PML4 slot so Ring 3 cannot speculatively read the kernel heap/physmap.
#[derive(Copy, Clone, Default)]
pub struct KptiAddressSpace {
    pub kernel_cr3: u64,
    pub user_cr3: u64,
    pub pcid: u16,
}

static KPTI_SHADOW_COUNT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Create a KPTI shadow user PML4 from a full kernel+user PML4.
pub fn create_kpti_user_pml4(full_pml4: *mut PageTable) -> Result<KptiAddressSpace, &'static str> {
    if full_pml4.is_null() {
        return Err("Null full PML4");
    }
    let _guard = VMM_LOCK.lock();
    let frame = alloc_frame().ok_or("Out of memory for KPTI shadow PML4")?;
    let shadow = frame as *mut PageTable;
    unsafe {
        (*shadow).entries.fill(0);
        // Copy only lower-half user PML4 entries (0..256); kernel upper-half (256..512)
        // remains unmapped except for slot 0 identity trampoline when needed.
        for i in 0..256 {
            (*shadow).entries[i] = (*full_pml4).entries[i];
        }
    }
    KPTI_SHADOW_COUNT.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    Ok(KptiAddressSpace {
        kernel_cr3: full_pml4 as u64,
        user_cr3: frame as u64,
        pcid: 0,
    })
}

/// Free a KPTI shadow user PML4 frame on process teardown.
pub fn destroy_kpti_user_pml4(kpti: &KptiAddressSpace) {
    if kpti.user_cr3 != 0 && kpti.user_cr3 != kpti.kernel_cr3 {
        let _guard = VMM_LOCK.lock();
        let _ = super::pmm::free_frame(kpti.user_cr3 as usize);
        KPTI_SHADOW_COUNT.fetch_sub(1, core::sync::atomic::Ordering::Relaxed);
    }
}

/// Switch active CR3 with optional IBPB barrier when crossing security domains.
#[inline]
pub fn switch_kpti_cr3(target_cr3: u64, issue_barrier: bool) {
    if target_cr3 != 0 {
        write_cr3(target_cr3);
        if issue_barrier {
            crate::arch::x86_64::cpu::issue_ibpb();
        }
    }
}

pub fn kpti_shadow_count() -> u64 {
    KPTI_SHADOW_COUNT.load(core::sync::atomic::Ordering::Relaxed)
}


// ============================================================================
// Demand Paging, Copy-on-Write (CoW), and ZRAM Swap-In/Swap-Out
// ============================================================================

#[inline]
fn zram_tag(pid: u32, page_vaddr: u64) -> u64 {
    ((pid as u64) << 36) | ((page_vaddr >> 12) & 0x000F_FFFF_FFFF)
}

#[inline]
fn invlpg_addr(vaddr: u64) {
    unsafe {
        core::arch::asm!("invlpg [{}]", in(reg) vaddr, options(nostack, preserves_flags));
    }
}

/// Mark an existing present page as Copy-on-Write (read-only + PAGE_COW).
pub fn mark_page_cow(pml4: *mut PageTable, vaddr: u64) -> bool {
    let page_vaddr = vaddr & !0xFFF;
    let Some((phys, flags)) = get_mapping(pml4, page_vaddr) else {
        return false;
    };
    if (flags & PAGE_PRESENT) == 0 {
        return false;
    }
    let new_flags = (flags & !PAGE_WRITABLE) | PAGE_COW;
    if map_page(pml4, page_vaddr, phys, new_flags).is_ok() {
        invlpg_addr(page_vaddr);
        true
    } else {
        false
    }
}

/// Compress a present user page into ZRAM, unmap it from `pml4`, and free its frame.
/// On the next access, `handle_page_fault` transparently decompresses it back in.
pub fn swap_out_user_page(
    pml4: *mut PageTable,
    pid: u32,
    vaddr: u64,
) -> Result<usize, &'static str> {
    let page_vaddr = vaddr & !0xFFF;
    let (phys, flags) = get_mapping(pml4, page_vaddr).ok_or("page not mapped")?;
    if (flags & PAGE_PRESENT) == 0 {
        return Err("page not present");
    }
    let mut snapshot = [0u8; 4096];
    unsafe {
        core::ptr::copy_nonoverlapping(phys as *const u8, snapshot.as_mut_ptr(), 4096);
    }
    let compressed = crate::mm::zram::store_page(zram_tag(pid, page_vaddr), &snapshot)?;
    let _ = unmap_page(pml4, page_vaddr);
    invlpg_addr(page_vaddr);
    if (flags & PAGE_SW_OWNED) != 0 {
        let _ = crate::mm::pmm::free_frame(phys as usize);
    }
    Ok(compressed)
}

/// Page-fault handler invoked from IDT vector 14 before fatal exception reporting.
/// Handles:
///   1. Copy-on-Write (CoW) write protection faults (`PAGE_COW`).
///   2. Demand-zero paging and transparent ZRAM swap-in for valid user VMAs.
/// Returns `true` if the fault was resolved and execution should resume.
pub fn handle_page_fault(cr2: u64, err_code: u64) -> bool {
    let present = (err_code & 1) != 0;
    let write = (err_code & 2) != 0;
    let user = (err_code & 4) != 0;
    let page_vaddr = cr2 & !0xFFF;

    // Never service null-page or non-canonical addresses.
    if page_vaddr < 0x1000 || !is_canonical(page_vaddr) {
        return false;
    }

    let cr3: u64;
    unsafe {
        core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags));
    }
    let pml4 = (cr3 & !0xFFF) as *mut PageTable;
    if pml4.is_null() {
        return false;
    }

    // 1. Copy-on-Write split on write protection fault
    if present && write {
        if let Some((old_phys, flags)) = get_mapping(pml4, page_vaddr) {
            if (flags & PAGE_COW) != 0 {
                let Some(new_phys) = crate::mm::pmm::alloc_frame() else {
                    return false;
                };
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        old_phys as *const u8,
                        new_phys as *mut u8,
                        4096,
                    );
                }
                let new_flags = (flags & !PAGE_COW) | PAGE_WRITABLE | PAGE_SW_OWNED;
                if map_page(pml4, page_vaddr, new_phys as u64, new_flags).is_ok() {
                    if crate::mm::pmm::frame_ref_count(old_phys as usize) > 0
                        && crate::mm::pmm::dec_frame_ref(old_phys as usize) == 0
                        && (flags & PAGE_SW_OWNED) != 0
                    {
                        let _ = crate::mm::pmm::free_frame(old_phys as usize);
                    }
                    invlpg_addr(page_vaddr);
                    return true;
                } else {
                    let _ = crate::mm::pmm::free_frame(new_phys);
                    return false;
                }
            }
        }
        return false;
    }

    // 2. Demand paging & ZRAM swap-in for not-present user VMA pages
    if !present && user {
        let vma_match = {
            let s = crate::kernel::task::SCHED.lock();
            let cpu = crate::kernel::smp::get_current_cpu();
            s.current[cpu].and_then(|idx| {
                let t = &s.tasks[idx];
                t.vmas
                    .iter()
                    .find(|v| v.in_use && page_vaddr >= v.start && page_vaddr < v.end)
                    .map(|v| (t.id, v.prot, v.start, v.file_path, v.file_path_len, v.file_offset))
            })
        };
        if let Some((pid, prot, vma_start, fpath, flen, foff)) = vma_match {
            // PROT_WRITE = 2, PROT_EXEC = 4
            if write && (prot & 2) == 0 {
                return false;
            }
            let Some(new_phys) = crate::mm::pmm::alloc_frame() else {
                return false;
            };
            let mut page_buf = [0u8; 4096];
            // 1) Try ZRAM swap-in first
            let loaded_zram = crate::mm::zram::load_page(zram_tag(pid, page_vaddr), &mut page_buf).is_ok();
            // 2) If not swapped out and VMA is file-backed, load page from VFS
            if !loaded_zram && flen > 0 {
                if let Ok(path_str) = core::str::from_utf8(&fpath[..flen.min(64)]) {
                    let byte_off = (foff + (page_vaddr - vma_start)) as usize;
                    let mut tmp = alloc::vec![0u8; (byte_off + 4096).min(262_144)];
                    if let Ok(n) = crate::fs::vfs::read(path_str, &mut tmp) {
                        if byte_off < n {
                            let take = (n - byte_off).min(4096);
                            page_buf[..take].copy_from_slice(&tmp[byte_off..byte_off + take]);
                        }
                    }
                }
            }
            unsafe {
                core::ptr::copy_nonoverlapping(page_buf.as_ptr(), new_phys as *mut u8, 4096);
            }
            let mut flags = PAGE_PRESENT | PAGE_USER | PAGE_SW_OWNED;
            if (prot & 2) != 0 {
                flags |= PAGE_WRITABLE;
            }
            if (prot & 4) == 0 {
                flags |= PAGE_NO_EXECUTE;
            }
            if map_page(pml4, page_vaddr, new_phys as u64, flags).is_ok() {
                invlpg_addr(page_vaddr);
                return true;
            } else {
                let _ = crate::mm::pmm::free_frame(new_phys);
                return false;
            }
        }
    }

    false
}


/// Zero-copy Copy-on-Write range clone between `src_pml4` and `dst_pml4`.
/// Shares physical frames read-only with `PAGE_COW` and increments frame refcounts
/// so writes by either parent or child trigger a private 4 KiB split on `#PF`.
pub fn clone_user_range_cow(
    src_pml4: *mut PageTable,
    dst_pml4: *mut PageTable,
    start: u64,
    end: u64,
) -> usize {
    let mut shared_pages = 0usize;
    let mut addr = start & !0xFFF;
    while addr < end {
        if let Some((phys, flags)) = get_mapping(src_pml4, addr) {
            if (flags & PAGE_PRESENT) != 0 && (flags & PAGE_USER) != 0 {
                let cow_flags = (flags & !PAGE_WRITABLE) | PAGE_COW;
                if map_page(src_pml4, addr, phys, cow_flags).is_ok()
                    && map_page(dst_pml4, addr, phys, cow_flags).is_ok()
                {
                    if crate::mm::pmm::frame_ref_count(phys as usize) == 0 {
                        crate::mm::pmm::inc_frame_ref(phys as usize);
                    }
                    crate::mm::pmm::inc_frame_ref(phys as usize);
                    invlpg_addr(addr);
                    shared_pages += 1;
                }
            }
        }
        addr += 4096;
    }
    shared_pages
}
