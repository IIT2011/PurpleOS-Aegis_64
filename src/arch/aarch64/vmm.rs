//! AegisARM64 stage-1 MMU bring-up and page-table manager.
//!
//! Identity map with 2 MiB blocks: the low 1 GiB as device memory (GIC, UART,
//! VirtIO-MMIO) and the DTB memory window as normal write-back cacheable RAM.
//! 39-bit VA (T0SZ=25), 4 KiB granule, TTBR0 only.  Kernel text and data stay
//! identity-mapped, so enabling the MMU does not move the CPU.
//!
//! Beyond the initial map this module is the ARM64 backend behind
//! `crate::mm::vmm`: it can extend the identity map for high MMIO apertures
//! (PCIe ECAM lives at 0x40_1000_0000 on QEMU virt) and walk or mutate
//! arbitrary stage-1 tables.

use core::arch::asm;
use core::ptr::write_volatile;
use core::sync::atomic::{AtomicUsize, Ordering};

use crate::arch::aarch64::{DESC_AF, DESC_SH_INNER, DESC_TABLE_OR_PAGE, DESC_VALID};
use crate::sync::Spinlock;

const BLOCK_2M: usize = 2 * 1024 * 1024;
const PAGE_4K: usize = 4096;
const ATTR_DEVICE: u64 = 1 << 2; // MAIR attr index 1

/// Stage-1 descriptor bits shared with the generic VMM surface.
pub const PAGE_PRESENT: u64 = 1 << 0;
pub const PAGE_WRITABLE: u64 = 1 << 1;
pub const PAGE_USER: u64 = 1 << 2;
pub const PAGE_WRITE_THROUGH: u64 = 1 << 3;
pub const PAGE_CACHE_DISABLE: u64 = 1 << 4;
pub const PAGE_HUGE: u64 = 1 << 7;
pub const PAGE_SW_OWNED: u64 = 1 << 9;
pub const PAGE_NO_EXECUTE: u64 = 1 << 63;
pub const PAGE_MMIO: u64 =
    PAGE_PRESENT | PAGE_WRITABLE | PAGE_CACHE_DISABLE | PAGE_WRITE_THROUGH | PAGE_NO_EXECUTE;

#[repr(C, align(4096))]
pub struct PageTable {
    pub entries: [u64; 512],
}

impl PageTable {
    pub const fn new() -> Self {
        Self { entries: [0; 512] }
    }
}

static ROOT: AtomicUsize = AtomicUsize::new(0);
static VMM_LOCK: Spinlock<()> = Spinlock::new(());

pub fn vm_lock() -> crate::sync::SpinlockGuard<'static, ()> {
    VMM_LOCK.lock()
}

fn root() -> Option<usize> {
    match ROOT.load(Ordering::Acquire) {
        0 => None,
        value => Some(value),
    }
}

fn entry_address(value: u64) -> usize {
    (value & 0x000F_FFFF_FFFF_F000) as usize
}

fn is_table(value: u64) -> bool {
    value & 0x3 == 0x3
}

fn is_block(value: u64) -> bool {
    value & 0x3 == 0x1
}

fn allocate_table() -> Option<usize> {
    crate::arch::aarch64::memory::alloc_zeroed_frame()
}

fn write_entry(table: usize, index: usize, value: u64) {
    unsafe { write_volatile((table + index * 8) as *mut u64, value) };
}

fn read_entry(table: usize, index: usize) -> u64 {
    unsafe { core::ptr::read_volatile((table + index * 8) as *const u64) }
}

fn descriptor_attributes(flags: u64) -> u64 {
    let mut desc = DESC_VALID | DESC_AF;
    if flags & PAGE_CACHE_DISABLE != 0 {
        desc |= ATTR_DEVICE;
    } else {
        desc |= DESC_SH_INNER;
    }
    if flags & PAGE_USER != 0 {
        desc |= 1 << 6; // AP[1]: EL0 access
    }
    if flags & PAGE_WRITABLE == 0 {
        desc |= 1 << 7; // AP[2]: read-only
    }
    if flags & PAGE_NO_EXECUTE != 0 {
        desc |= (1 << 53) | (1 << 54); // PXN | UXN
    }
    desc
}

fn flush_tlb() {
    unsafe {
        asm!("dsb ishst", "tlbi vmalle1", "dsb ish", "isb", options(nostack));
    }
}

/// Extend the identity map so `base..base+size` is reachable with the given
/// memory attributes.  Existing mappings are left alone.
pub fn map_range(base: usize, size: usize, device: bool) -> Result<(), &'static str> {
    if size == 0 {
        return Ok(());
    }
    let end = base.checked_add(size).ok_or("MMIO range overflows")?;
    let root = root().ok_or("MMU root table unavailable")?;
    let _guard = VMM_LOCK.lock();
    let mut address = base & !(PAGE_4K - 1);
    while address < end {
        let l1_index = address >> 30;
        let mut l1 = read_entry(root, l1_index);
        if !is_table(l1) && l1 & 1 == 0 {
            let l2 = allocate_table().ok_or("Out of page-table frames")?;
            l1 = l2 as u64 | DESC_VALID | DESC_TABLE_OR_PAGE;
            write_entry(root, l1_index, l1);
        }
        if !is_table(l1) {
            return Err("L1 entry is not a table");
        }
        let l2_table = entry_address(l1);
        let l2_index = (address >> 21) & 0x1FF;
        let aligned_block = address % BLOCK_2M == 0 && end - address >= BLOCK_2M;
        if aligned_block {
            let l2 = read_entry(l2_table, l2_index);
            if l2 & 1 == 0 {
                let mut desc = address as u64 | DESC_VALID | DESC_AF;
                if device {
                    desc |= ATTR_DEVICE;
                } else {
                    desc |= DESC_SH_INNER;
                }
                write_entry(l2_table, l2_index, desc);
            }
            address += BLOCK_2M;
            continue;
        }
        // 4 KiB granularity: ensure an L3 table.
        let mut l2 = read_entry(l2_table, l2_index);
        if is_block(l2) {
            // Split the 2 MiB block into 512 pages, keeping its attributes.
            let l3 = allocate_table().ok_or("Out of page-table frames")?;
            let block_base = entry_address(l2);
            let attrs = l2 & 0xFFF0_0000_0FFF;
            for index in 0..512 {
                write_entry(l3, index, (block_base + index * PAGE_4K) as u64 | attrs);
            }
            l2 = l3 as u64 | DESC_VALID | DESC_TABLE_OR_PAGE;
            write_entry(l2_table, l2_index, l2);
        } else if l2 & 1 == 0 {
            let l3 = allocate_table().ok_or("Out of page-table frames")?;
            l2 = l3 as u64 | DESC_VALID | DESC_TABLE_OR_PAGE;
            write_entry(l2_table, l2_index, l2);
        }
        if !is_table(l2) {
            return Err("L2 entry is not a table");
        }
        let l3_table = entry_address(l2);
        let l3_index = (address >> 12) & 0x1FF;
        if read_entry(l3_table, l3_index) & 1 == 0 {
            let mut desc = address as u64 | DESC_VALID | DESC_AF;
            if device {
                desc |= ATTR_DEVICE;
            } else {
                desc |= DESC_SH_INNER;
            }
            write_entry(l3_table, l3_index, desc);
        }
        address += PAGE_4K;
    }
    flush_tlb();
    Ok(())
}

/// Map one 4 KiB page, walking (and creating) stage-1 tables as needed.
pub fn map_page(
    root_table: *mut PageTable,
    virtual_address: u64,
    physical_address: u64,
    flags: u64,
) -> Result<(), &'static str> {
    if root_table.is_null() {
        return Err("Null page table");
    }
    if virtual_address % PAGE_4K as u64 != 0 || physical_address % PAGE_4K as u64 != 0 {
        return Err("Unaligned page mapping");
    }
    let root = root_table as usize;
    let _guard = VMM_LOCK.lock();
    let mut table = root;
    for level in 0..3u32 {
        let index = ((virtual_address >> (12 + 9 * (2 - level))) & 0x1FF) as usize;
        let mut entry = read_entry(table, index);
        if level == 2 {
            if is_block(entry) {
                return Err("Block mapping in the way");
            }
            write_entry(
                table,
                index,
                physical_address | descriptor_attributes(flags),
            );
            flush_tlb();
            return Ok(());
        }
        if is_block(entry) {
            return Err("Block mapping in the way");
        }
        if entry & 1 == 0 {
            let next = allocate_table().ok_or("Out of page-table frames")?;
            entry = next as u64 | DESC_VALID | DESC_TABLE_OR_PAGE;
            write_entry(table, index, entry);
        }
        if !is_table(entry) {
            return Err("Corrupt page table entry");
        }
        table = entry_address(entry);
    }
    Err("Unreachable")
}

fn walk(root_table: *mut PageTable, virtual_address: u64) -> Option<(u64, u64)> {
    if root_table.is_null() {
        return None;
    }
    let root = root_table as usize;
    let l1_index = ((virtual_address >> 30) & 0x1FF) as usize;
    let l1 = read_entry(root, l1_index);
    if l1 & 1 == 0 || is_block(l1) {
        return None;
    }
    let l2_table = entry_address(l1);
    let l2_index = ((virtual_address >> 21) & 0x1FF) as usize;
    let l2 = read_entry(l2_table, l2_index);
    if is_block(l2) {
        let base = (entry_address(l2) as u64) & !(BLOCK_2M as u64 - 1);
        return Some((base + (virtual_address & (BLOCK_2M as u64 - 1)), l2));
    }
    if l2 & 1 == 0 {
        return None;
    }
    let l3_table = entry_address(l2);
    let l3_index = ((virtual_address >> 12) & 0x1FF) as usize;
    let l3 = read_entry(l3_table, l3_index);
    if l3 & 1 == 0 {
        return None;
    }
    Some((entry_address(l3) as u64 | (virtual_address & 0xFFF), l3))
}

pub fn get_mapping(root_table: *mut PageTable, virtual_address: u64) -> Option<(u64, u64)> {
    walk(root_table, virtual_address)
}

pub fn unmap_page(root_table: *mut PageTable, virtual_address: u64) -> Result<(), &'static str> {
    if root_table.is_null() {
        return Err("Null page table");
    }
    let root = root_table as usize;
    let _guard = VMM_LOCK.lock();
    let l1 = read_entry(root, ((virtual_address >> 30) & 0x1FF) as usize);
    if !is_table(l1) {
        return Err("Not mapped");
    }
    let l2_table = entry_address(l1);
    let l2 = read_entry(l2_table, ((virtual_address >> 21) & 0x1FF) as usize);
    if !is_table(l2) {
        return Err("Not mapped");
    }
    let l3_table = entry_address(l2);
    let index = ((virtual_address >> 12) & 0x1FF) as usize;
    if read_entry(l3_table, index) & 1 == 0 {
        return Err("Not mapped");
    }
    write_entry(l3_table, index, 0);
    flush_tlb();
    Ok(())
}

pub fn get_kernel_pml4() -> *mut PageTable {
    ROOT.load(Ordering::Acquire) as *mut PageTable
}

pub fn create_pml4() -> Option<*mut PageTable> {
    let frame = crate::arch::aarch64::memory::alloc_zeroed_frame()?;
    let table = frame as *mut PageTable;
    // Share the kernel identity map by copying every root descriptor.
    let kernel_root = root();
    if let Some(kernel_root) = kernel_root {
        for index in 0..512 {
            unsafe { (*table).entries[index] = read_entry(kernel_root, index) };
        }
    }
    Some(table)
}

pub fn destroy_pml4(table: *mut PageTable) {
    if table.is_null() || table as usize == ROOT.load(Ordering::Acquire) {
        return;
    }
    // Only the root frame of a private space is reclaimed here; the kernel
    // tables it shares are pinned.
    let _ = crate::arch::aarch64::memory::free_frame(table as usize);
}

pub fn free_user_range(root_table: *mut PageTable, start: u64, end: u64) {
    let mut address = start & !(PAGE_4K as u64 - 1);
    while address < end {
        if let Some((physical, _)) = walk(root_table, address) {
            let _ = crate::arch::aarch64::memory::free_frame(physical as usize & !(PAGE_4K - 1));
        }
        let _ = unmap_page(root_table, address);
        address += PAGE_4K as u64;
    }
}

pub fn map_mmio_range(physical: u64, size: usize) -> Result<(), &'static str> {
    let base = usize::try_from(physical).map_err(|_| "MMIO address does not fit")?;
    map_range(base, size, true)
}

pub fn init() {
    let Some((ram_base, ram_size)) = crate::arch::aarch64::dtb::memory() else {
        crate::kprintln!("AegisARM64 MMU: no memory node, staying with the MMU off");
        return;
    };
    let Some(l1) = crate::arch::aarch64::memory::alloc_zeroed_frame() else {
        return;
    };
    let Some(l2_device) = crate::arch::aarch64::memory::alloc_zeroed_frame() else {
        return;
    };
    let Some(l2_ram) = crate::arch::aarch64::memory::alloc_zeroed_frame() else {
        return;
    };

    // Low 1 GiB: device memory (MMIO apertures).
    for index in 0..512 {
        write_entry(
            l2_device,
            index,
            (index * BLOCK_2M) as u64 | DESC_VALID | DESC_AF | ATTR_DEVICE,
        );
    }
    // RAM window: normal memory, inner-shareable, write-back.
    let blocks = (ram_size / BLOCK_2M).min(512);
    for index in 0..blocks {
        write_entry(
            l2_ram,
            index,
            (ram_base + index * BLOCK_2M) as u64 | DESC_VALID | DESC_AF | DESC_SH_INNER,
        );
    }
    write_entry(l1, 0, l2_device as u64 | DESC_VALID | DESC_TABLE_OR_PAGE);
    write_entry(
        l1,
        ram_base / (1024 * 1024 * 1024),
        l2_ram as u64 | DESC_VALID | DESC_TABLE_OR_PAGE,
    );
    ROOT.store(l1, Ordering::Release);

    // MAIR: attr0 = normal WB, attr1 = device nGnRnE.
    let mair: u64 = 0xff;
    // TCR: T0SZ=25 (39-bit), EPD0 (no TTBR1), WB inner, 4 KiB granule, IPS=2.
    let tcr: u64 = 25 | (1 << 8) | (1 << 10) | (3 << 12) | (1 << 23) | (2 << 32);
    unsafe {
        asm!("dsb ish", "tlbi vmalle1", "dsb ish", "isb", options(nostack));
        asm!("msr mair_el1, {}", in(reg) mair, options(nostack));
        asm!("msr tcr_el1, {}", in(reg) tcr, options(nostack));
        asm!("msr ttbr0_el1, {}", in(reg) l1 as u64, options(nostack));
        asm!("isb", options(nostack));
        let mut par_pc: u64;
        let mut par_uart: u64;
        asm!("at s1e1r, {}", "isb", "mrs {}, par_el1", in(reg) 0x4008_0000u64, out(reg) par_pc, options(nostack));
        asm!("at s1e1r, {}", "isb", "mrs {}, par_el1", in(reg) 0x0900_0000u64, out(reg) par_uart, options(nostack));
        crate::kprintln!("AegisARM64 MMU: pre-enable PAR pc=0x{:x} uart=0x{:x}", par_pc, par_uart);
        let mut sctlr: u64;
        asm!("mrs {}, sctlr_el1", out(reg) sctlr, options(nostack));
        sctlr &= !(1 << 19); // WXN off: the identity map is RW for text too
        sctlr |= 1 << 0; // M
        asm!("msr sctlr_el1, {}", in(reg) sctlr, options(nostack));
        asm!("dsb ish", "isb", options(nostack));
        crate::kprintln!("AegisARM64 MMU: M enabled");
        sctlr |= 1 << 2; // C
        asm!("msr sctlr_el1, {}", in(reg) sctlr, options(nostack));
        asm!("dsb ish", "isb", options(nostack));
        crate::kprintln!("AegisARM64 MMU: C enabled");
        sctlr |= 1 << 12; // I
        asm!("msr sctlr_el1, {}", in(reg) sctlr, options(nostack));
        asm!("dsb ish", "isb", options(nostack));
        crate::kprintln!("AegisARM64 MMU: I enabled");
    }
    crate::kprintln!(
        "AegisARM64 MMU: identity map on ({} MiB RAM at 0x{:x}, 2 MiB blocks)",
        ram_size / (1024 * 1024),
        ram_base
    );
}
