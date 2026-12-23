//! AegisARM64 stage-1 MMU and 4 KiB page-table manager.
//!
//! 48-bit VA (T0SZ=16, 4 KiB granule, TTBR0 only), identity-mapping the low
//! 1 GiB of MMIO as device memory and the DTB RAM window as normal
//! write-back cacheable memory with 2 MiB blocks.  The kernel root is shared
//! into every address space as L0 entry 0; user mappings live in L0 entries
//! 1..512.  `map`/`unmap` walk the tables, splitting 2 MiB blocks on demand so
//! the shared kernel identity map can be given per-page W^X permissions.

use core::arch::asm;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use crate::arch::aarch64::{
    DESC_AF, DESC_PXN, DESC_SH_INNER, DESC_TABLE_OR_PAGE, DESC_UXN, DESC_VALID,
};

pub const PAGE_SIZE: u64 = 4096;
/// Largest virtual address the kernel maps (48-bit VA).
pub const VA_LIMIT: u64 = 1 << 48;
/// Descriptor output-address field for a 48-bit PA space, bits [49:12].
pub const ADDR_MASK: u64 = 0x0000_FFFF_FFFF_F000;

/// MAIR attribute index 1: device nGnRnE.
pub const ATTR_DEVICE: u64 = 1 << 2;
/// MAIR attribute index 0: normal write-back cacheable.
pub const ATTR_NORMAL: u64 = 0;

/// Access-permission field (AP[2:1]).
const AP_MASK: u64 = 3 << 6;
const AP_EL1_RW: u64 = 0;
const AP_EL0_RW: u64 = 1 << 6;
const AP_EL1_RO: u64 = 2 << 6;
const AP_EL0_RO: u64 = 3 << 6;

/// Software bookkeeping bit in an ignored descriptor field: the frame behind
/// this leaf is private to an address space and must be returned to the PMM
/// when the mapping is torn down.
const DESC_SW_OWNED: u64 = 1 << 55;

// Architecture-neutral mapping flags used by this backend.
pub const MAP_WRITE: u64 = 1 << 0;
pub const MAP_USER: u64 = 1 << 1;
pub const MAP_EXEC: u64 = 1 << 2;
pub const MAP_DEVICE: u64 = 1 << 3;
pub const MAP_OWNED: u64 = 1 << 4;

const BLOCK_2M: u64 = 2 * 1024 * 1024;
const BLOCK_1G: u64 = 1024 * 1024 * 1024;

static KERNEL_ROOT: AtomicUsize = AtomicUsize::new(0);
static ROOTS_CREATED: AtomicU64 = AtomicU64::new(0);
static PAGES_MAPPED: AtomicU64 = AtomicU64::new(0);

fn write_entry(table: usize, index: usize, value: u64) {
    unsafe { core::ptr::write_volatile((table + index * 8) as *mut u64, value) };
}

fn read_entry(table: usize, index: usize) -> u64 {
    unsafe { core::ptr::read_volatile((table + index * 8) as *const u64) }
}

fn table_address(entry: u64) -> usize {
    (entry & ADDR_MASK) as usize
}

fn is_valid(entry: u64) -> bool {
    entry & DESC_VALID != 0
}

fn is_table(entry: u64) -> bool {
    entry & DESC_VALID != 0 && entry & DESC_TABLE_OR_PAGE != 0
}

fn is_block(entry: u64) -> bool {
    entry & DESC_VALID != 0 && entry & DESC_TABLE_OR_PAGE == 0
}

fn indices(vaddr: u64) -> (usize, usize, usize, usize) {
    (
        ((vaddr >> 39) & 511) as usize,
        ((vaddr >> 30) & 511) as usize,
        ((vaddr >> 21) & 511) as usize,
        ((vaddr >> 12) & 511) as usize,
    )
}

fn invalidate(vaddr: u64) {
    unsafe {
        asm!("dsb ishst", options(nostack));
        asm!("tlbi vaae1, {}", in(reg) vaddr >> 12, options(nostack));
        asm!("dsb ish", "isb", options(nostack));
    }
}

fn invalidate_all() {
    unsafe {
        asm!("dsb ishst", options(nostack));
        asm!("tlbi vmalle1", options(nostack));
        asm!("dsb ish", "isb", options(nostack));
    }
}

/// Encode a leaf descriptor's attribute bits from the neutral flag set.
fn attributes(flags: u64) -> u64 {
    let device = flags & MAP_DEVICE != 0;
    let mut desc = DESC_AF | if device { ATTR_DEVICE } else { ATTR_NORMAL };
    if !device {
        desc |= DESC_SH_INNER;
    }
    let write = flags & MAP_WRITE != 0;
    let user = flags & MAP_USER != 0;
    desc |= match (user, write) {
        (false, true) => AP_EL1_RW,
        (false, false) => AP_EL1_RO,
        (true, true) => AP_EL0_RW,
        (true, false) => AP_EL0_RO,
    };
    if flags & MAP_EXEC == 0 {
        desc |= DESC_PXN | DESC_UXN;
    }
    if flags & MAP_OWNED != 0 {
        desc |= DESC_SW_OWNED;
    }
    desc
}

fn flags_from_descriptor(desc: u64) -> u64 {
    let mut flags = 0;
    if desc & AP_MASK != AP_EL1_RO && desc & AP_MASK != AP_EL0_RO {
        flags |= MAP_WRITE;
    }
    if desc & AP_MASK == AP_EL0_RW || desc & AP_MASK == AP_EL0_RO {
        flags |= MAP_USER;
    }
    if desc & (DESC_PXN | DESC_UXN) == 0 {
        flags |= MAP_EXEC;
    }
    if desc & (0x7 << 2) == ATTR_DEVICE {
        flags |= MAP_DEVICE;
    }
    if desc & DESC_SW_OWNED != 0 {
        flags |= MAP_OWNED;
    }
    flags
}

fn alloc_table() -> Result<usize, &'static str> {
    crate::arch::aarch64::memory::alloc_zeroed_frame()
        .ok_or("out of physical frames for page tables")
}

/// Ensure a table exists at `entry` in `table`, splitting a block if needed.
/// Returns the child table address.
fn descend(table: usize, index: usize, level: u8) -> Result<usize, &'static str> {
    let entry = read_entry(table, index);
    if is_table(entry) {
        return Ok(table_address(entry));
    }
    if is_block(entry) {
        // Only L2 can hold blocks in this walk (L0/L1 blocks are 512 GiB / 1 GiB
        // and never produced by this kernel); split the 2 MiB block.
        if level != 2 {
            return Err("unexpected block mapping in page-table walk");
        }
        let block_base = entry & ADDR_MASK;
        let child = alloc_table()?;
        for page in 0..512 {
            // The block's attribute bits carry over, but an L3 entry is a
            // page descriptor: bit 1 must be set (a block bit pattern is
            // an invalid L3 entry).
            let page_desc = (entry & !ADDR_MASK)
                | DESC_TABLE_OR_PAGE
                | (block_base + page as u64 * PAGE_SIZE);
            write_entry(child, page, page_desc);
        }
        write_entry(table, index, child as u64 | DESC_VALID | DESC_TABLE_OR_PAGE);
        invalidate(block_base);
        return Ok(child);
    }
    let child = alloc_table()?;
    write_entry(table, index, child as u64 | DESC_VALID | DESC_TABLE_OR_PAGE);
    Ok(child)
}

/// The kernel's top-level translation table.
pub fn kernel_root() -> usize {
    KERNEL_ROOT.load(Ordering::Acquire)
}

/// Whether the MMU is up and the kernel root exists.
pub fn is_ready() -> bool {
    kernel_root() != 0
}

/// Build the initial identity map and enable the MMU.
pub fn init() {
    if is_ready() {
        return;
    }
    let Some((ram_base, ram_size)) = crate::arch::aarch64::dtb::memory() else {
        crate::kprintln!("AegisARM64 MMU: no memory node, staying with the MMU off");
        return;
    };
    let l0 = match alloc_table() {
        Ok(table) => table,
        Err(reason) => {
            crate::kprintln!("AegisARM64 MMU: {}", reason);
            return;
        }
    };
    let l1 = match alloc_table() {
        Ok(table) => table,
        Err(reason) => {
            crate::kprintln!("AegisARM64 MMU: {}", reason);
            return;
        }
    };
    let l2_device = match alloc_table() {
        Ok(table) => table,
        Err(reason) => {
            crate::kprintln!("AegisARM64 MMU: {}", reason);
            return;
        }
    };
    let l2_ram = match alloc_table() {
        Ok(table) => table,
        Err(reason) => {
            crate::kprintln!("AegisARM64 MMU: {}", reason);
            return;
        }
    };

    // Low 1 GiB: device memory (MMIO apertures), identity mapped.
    for index in 0..512 {
        write_entry(
            l2_device,
            index,
            (index as u64 * BLOCK_2M) | DESC_VALID | DESC_AF | ATTR_DEVICE,
        );
    }
    // RAM window: normal memory, inner-shareable, write-back.
    let blocks = ((ram_size as u64) / BLOCK_2M).min(512);
    for index in 0..blocks as usize {
        write_entry(
            l2_ram,
            index,
            (ram_base as u64 + index as u64 * BLOCK_2M)
                | DESC_VALID
                | DESC_AF
                | DESC_SH_INNER,
        );
    }
    write_entry(l1, 0, l2_device as u64 | DESC_VALID | DESC_TABLE_OR_PAGE);
    write_entry(
        l1,
        (ram_base as u64 / BLOCK_1G) as usize,
        l2_ram as u64 | DESC_VALID | DESC_TABLE_OR_PAGE,
    );
    write_entry(l0, 0, l1 as u64 | DESC_VALID | DESC_TABLE_OR_PAGE);
    KERNEL_ROOT.store(l0, Ordering::Release);

    // MAIR: attr0 = normal WB, attr1 = device nGnRnE.
    let mair: u64 = 0xff;
    // TCR: T0SZ=16 (48-bit VA), WB inner, 4 KiB granule, EPD1, IPS=5 (48-bit PA).
    let tcr: u64 = 16 | (1 << 8) | (1 << 10) | (3 << 12) | (1 << 23) | (5 << 32);
    unsafe {
        asm!("dsb ish", "tlbi vmalle1", "dsb ish", "isb", options(nostack));
        asm!("msr mair_el1, {}", in(reg) mair, options(nostack));
        asm!("msr tcr_el1, {}", in(reg) tcr, options(nostack));
        asm!("msr ttbr0_el1, {}", in(reg) l0 as u64, options(nostack));
        asm!("isb", options(nostack));
        let mut sctlr: u64;
        asm!("mrs {}, sctlr_el1", out(reg) sctlr, options(nostack));
        sctlr &= !(1 << 19); // WXN off: per-page PXN/UXN carry W^X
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
        "AegisARM64 MMU: identity map on ({} MiB RAM at 0x{:x}, 48-bit VA)",
        ram_size / (1024 * 1024),
        ram_base
    );
}

/// Map one 4 KiB page into `root`.
pub fn map(root: usize, vaddr: u64, paddr: u64, flags: u64) -> Result<(), &'static str> {
    if root == 0 {
        return Err("null address space");
    }
    if vaddr % PAGE_SIZE != 0 || paddr % PAGE_SIZE != 0 {
        return Err("unaligned page mapping");
    }
    if vaddr >= VA_LIMIT {
        return Err("virtual address outside the 48-bit VA space");
    }
    let (i0, i1, i2, i3) = indices(vaddr);
    let l1 = descend(root, i0, 0)?;
    let l2 = descend(l1, i1, 1)?;
    let l3 = descend(l2, i2, 2)?;
    let existing = read_entry(l3, i3);
    if is_valid(existing) {
        return Err("page already mapped");
    }
    write_entry(l3, i3, paddr | attributes(flags) | DESC_VALID | DESC_TABLE_OR_PAGE);
    invalidate(vaddr);
    PAGES_MAPPED.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

/// Map one page, replacing any existing mapping.
pub fn remap(root: usize, vaddr: u64, paddr: u64, flags: u64) -> Result<(), &'static str> {
    if root == 0 {
        return Err("null address space");
    }
    if vaddr % PAGE_SIZE != 0 || paddr % PAGE_SIZE != 0 {
        return Err("unaligned page mapping");
    }
    if vaddr >= VA_LIMIT {
        return Err("virtual address outside the 48-bit VA space");
    }
    let (i0, i1, i2, i3) = indices(vaddr);
    let l1 = descend(root, i0, 0)?;
    let l2 = descend(l1, i1, 1)?;
    let l3 = descend(l2, i2, 2)?;
    let fresh = !is_valid(read_entry(l3, i3));
    write_entry(l3, i3, paddr | attributes(flags) | DESC_VALID | DESC_TABLE_OR_PAGE);
    invalidate(vaddr);
    if fresh {
        PAGES_MAPPED.fetch_add(1, Ordering::Relaxed);
    }
    Ok(())
}

/// Translate `vaddr` in `root` to `(physical address, flags)`.
pub fn translate(root: usize, vaddr: u64) -> Option<(u64, u64)> {
    if root == 0 || vaddr >= VA_LIMIT {
        return None;
    }
    let (i0, i1, i2, i3) = indices(vaddr);
    let e0 = read_entry(root, i0);
    if !is_valid(e0) {
        return None;
    }
    if is_block(e0) {
        return Some(((e0 & ADDR_MASK) + (vaddr & (BLOCK_1G - 1)), flags_from_descriptor(e0)));
    }
    let l1 = table_address(e0);
    let e1 = read_entry(l1, i1);
    if !is_valid(e1) {
        return None;
    }
    if is_block(e1) {
        return Some(((e1 & ADDR_MASK) + (vaddr & (BLOCK_1G - 1)), flags_from_descriptor(e1)));
    }
    let l2 = table_address(e1);
    let e2 = read_entry(l2, i2);
    if !is_valid(e2) {
        return None;
    }
    if is_block(e2) {
        return Some(((e2 & ADDR_MASK) + (vaddr & (BLOCK_2M - 1)), flags_from_descriptor(e2)));
    }
    let l3 = table_address(e2);
    let e3 = read_entry(l3, i3);
    if !is_valid(e3) {
        return None;
    }
    Some(((e3 & ADDR_MASK) + (vaddr & (PAGE_SIZE - 1)), flags_from_descriptor(e3)))
}

/// Remove the mapping for `vaddr`. Returns the physical frame that was mapped.
pub fn unmap(root: usize, vaddr: u64) -> Result<u64, &'static str> {
    if root == 0 {
        return Err("null address space");
    }
    if vaddr >= VA_LIMIT {
        return Err("virtual address outside the 48-bit VA space");
    }
    if translate(root, vaddr).is_none() {
        return Err("address is not mapped");
    }
    let (i0, i1, i2, i3) = indices(vaddr);
    let l1 = descend(root, i0, 0)?;
    let l2 = descend(l1, i1, 1)?;
    let l3 = descend(l2, i2, 2)?;
    let entry = read_entry(l3, i3);
    write_entry(l3, i3, 0);
    invalidate(vaddr);
    Ok(entry & ADDR_MASK)
}

/// Allocate a fresh top-level table sharing the kernel identity map.
pub fn create_root() -> Option<usize> {
    let root = crate::arch::aarch64::memory::alloc_zeroed_frame()?;
    let kernel = kernel_root();
    if kernel != 0 {
        // Share the kernel's L0[0] (low 512 GiB identity map).  User address
        // spaces live in L0 entries 1.., so their tables never alias.
        write_entry(root, 0, read_entry(kernel, 0));
    }
    ROOTS_CREATED.fetch_add(1, Ordering::Relaxed);
    Some(root)
}

/// Install `root` as the current TTBR0 address space.
pub fn switch_root(root: usize) {
    if root == 0 {
        return;
    }
    unsafe {
        asm!("msr ttbr0_el1, {}", in(reg) root as u64, options(nostack));
        invalidate_all();
    }
}

/// Free every user-range page and table under `root`, then the root itself.
pub fn destroy_root(root: usize) {
    if root == 0 || root == kernel_root() {
        return;
    }
    for i0 in 1..512 {
        let e0 = read_entry(root, i0);
        if !is_valid(e0) {
            continue;
        }
        if !is_table(e0) {
            continue;
        }
        let l1 = table_address(e0);
        for i1 in 0..512 {
            let e1 = read_entry(l1, i1);
            if !is_table(e1) {
                continue;
            }
            let l2 = table_address(e1);
            for i2 in 0..512 {
                let e2 = read_entry(l2, i2);
                if !is_table(e2) {
                    continue;
                }
                let l3 = table_address(e2);
                for i3 in 0..512 {
                    let e3 = read_entry(l3, i3);
                    if is_valid(e3) && e3 & DESC_SW_OWNED != 0 {
                        let _ = crate::arch::aarch64::memory::free_frame((e3 & ADDR_MASK) as usize);
                    }
                }
                let _ = crate::arch::aarch64::memory::free_frame(l3);
            }
            let _ = crate::arch::aarch64::memory::free_frame(l2);
        }
        let _ = crate::arch::aarch64::memory::free_frame(l1);
    }
    let _ = crate::arch::aarch64::memory::free_frame(root);
}

/// Clone the user half of `src` into a fresh root (page tables copied, leaf
/// frames shared until `clone_user_range` deep-copies owned pages).
pub fn clone_root(src: usize) -> Option<usize> {
    let dst = create_root()?;
    for i0 in 1..512 {
        let e0 = read_entry(src, i0);
        if !is_table(e0) {
            continue;
        }
        let src_l1 = table_address(e0);
        let dst_l1 = match alloc_table() {
            Ok(table) => table,
            Err(_) => {
                destroy_root(dst);
                return None;
            }
        };
        write_entry(dst, i0, dst_l1 as u64 | DESC_VALID | DESC_TABLE_OR_PAGE);
        for i1 in 0..512 {
            let e1 = read_entry(src_l1, i1);
            if !is_table(e1) {
                continue;
            }
            let src_l2 = table_address(e1);
            let dst_l2 = match alloc_table() {
                Ok(table) => table,
                Err(_) => {
                    destroy_root(dst);
                    return None;
                }
            };
            write_entry(dst_l1, i1, dst_l2 as u64 | DESC_VALID | DESC_TABLE_OR_PAGE);
            for i2 in 0..512 {
                let e2 = read_entry(src_l2, i2);
                if !is_table(e2) {
                    continue;
                }
                let src_l3 = table_address(e2);
                let dst_l3 = match alloc_table() {
                    Ok(table) => table,
                    Err(_) => {
                        destroy_root(dst);
                        return None;
                    }
                };
                write_entry(dst_l2, i2, dst_l3 as u64 | DESC_VALID | DESC_TABLE_OR_PAGE);
                for i3 in 0..512 {
                    let e3 = read_entry(src_l3, i3);
                    if is_valid(e3) {
                        write_entry(dst_l3, i3, e3);
                    }
                }
            }
        }
    }
    Some(dst)
}

/// Statistics: (roots created, pages mapped).
pub fn stats() -> (u64, u64) {
    (ROOTS_CREATED.load(Ordering::Relaxed), PAGES_MAPPED.load(Ordering::Relaxed))
}
