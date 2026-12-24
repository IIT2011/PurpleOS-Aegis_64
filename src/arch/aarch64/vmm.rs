//! AegisARM64 stage-1 MMU and 4 KiB page-table manager.
//!
//! 48-bit VA (T0SZ=16, 4 KiB granule, TTBR0 only), identity-mapping the low
//! 1 GiB of MMIO as Device-nGnRnE and the DTB RAM window as Normal
//! write-back cacheable memory.  The kernel root is shared into every address
//! space as L0 entry 0 (the first 512 GiB, [`KERNEL_VA_LIMIT`]); user mappings
//! live above it.  `map`/`unmap` walk the tables, splitting 2 MiB blocks on
//! demand so the shared kernel identity map can be given per-page W^X
//! permissions.
//!
//! After the MMU is enabled the kernel image is re-split and protected
//! ([`protect_kernel_image`]): `.text` is read-only + EL1-executable,
//! `.rodata` read-only, `.data`/`.bss`/stacks read-write and non-executable,
//! the boot-stack guard page read-only, and every page is EL0-inaccessible.

use core::arch::asm;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use crate::arch::aarch64::{
    DESC_AF, DESC_ATTR_INDX_MASK, DESC_NG, DESC_PXN, DESC_SH_INNER, DESC_TABLE_OR_PAGE, DESC_UXN,
    DESC_VALID,
};

pub const PAGE_SIZE: u64 = 4096;
/// Largest virtual address the kernel maps (48-bit VA).
pub const VA_LIMIT: u64 = 1 << 48;
/// End of the kernel identity region: L0 entry 0 covers [0, 512 GiB).
///
/// This is the kernel/user boundary for the future TTBR1 split: everything
/// below it is shared kernel space, everything above it belongs to a private
/// address space.  User mappings below it are refused.
pub const KERNEL_VA_LIMIT: u64 = 1 << 39;
/// First virtual address usable for private (user) mappings.
pub const USER_VA_START: u64 = KERNEL_VA_LIMIT;
/// Descriptor output-address field for a 48-bit PA space, bits [49:12].
pub const ADDR_MASK: u64 = 0x0000_FFFF_FFFF_F000;

/// MAIR attribute index 0: Normal write-back read/write-allocate.
pub const ATTR_NORMAL: u64 = 0 << 2;
/// MAIR attribute index 1: Device-nGnRnE.
pub const ATTR_DEVICE: u64 = 1 << 2;
/// MAIR attribute index 2: Normal non-cacheable (framebuffers).
pub const ATTR_NORMAL_NC: u64 = 2 << 2;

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
/// Normal non-cacheable memory (framebuffer); ignored for device mappings.
pub const MAP_NORMAL_NC: u64 = 1 << 5;

const BLOCK_2M: u64 = 2 * 1024 * 1024;
const BLOCK_1G: u64 = 1024 * 1024 * 1024;

const MAIR_VALUE: u64 = 0xff | (0x00 << 8) | (0x44 << 16);

const SCTLR_M: u64 = 1 << 0;
const SCTLR_A: u64 = 1 << 1;
const SCTLR_C: u64 = 1 << 2;
const SCTLR_SA: u64 = 1 << 3;
const SCTLR_I: u64 = 1 << 12;
const SCTLR_WXN: u64 = 1 << 19;
const SCTLR_PAN: u64 = 1 << 20;
const SCTLR_SPAN: u64 = 1 << 23;
const SCTLR_E0E: u64 = 1 << 24;
const SCTLR_EE: u64 = 1 << 25;

static KERNEL_ROOT: AtomicUsize = AtomicUsize::new(0);
static ROOTS_CREATED: AtomicU64 = AtomicU64::new(0);
static PAGES_MAPPED: AtomicU64 = AtomicU64::new(0);
static IMAGE_PROTECTED: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" {
    static __kernel_start: u8;
    static __kernel_end: u8;
    static __text_start: u8;
    static __text_end: u8;
    static __rodata_start: u8;
    static __rodata_end: u8;
    static __data_start: u8;
    static __data_end: u8;
    static __bss_start: u8;
    static __bss_end: u8;
    static __boot_stack_guard: u8;
    static __boot_stack_bottom: u8;
}

fn symbol_address(symbol: *const u8) -> usize {
    symbol as usize
}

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

/// Invalidate one VA (all ASIDs) in the EL1&0 translation regime.
///
/// Ordering per the ARM ARM: `DSB ISHST` (finish prior page-table writes) ->
/// TLBI -> `DSB ISH` (wait for completion) -> `ISB` (synchronize context).
pub fn tlb_flush_va(vaddr: u64) {
    unsafe {
        asm!("dsb ishst", options(nostack));
        asm!("tlbi vaae1, {}", in(reg) vaddr >> 12, options(nostack));
        asm!("dsb ish", "isb", options(nostack));
    }
}

/// Invalidate the whole EL1&0 stage-1 TLB.
pub fn tlb_flush_all() {
    unsafe {
        asm!("dsb ishst", options(nostack));
        asm!("tlbi vmalle1", options(nostack));
        asm!("dsb ish", "isb", options(nostack));
    }
}

fn invalidate(vaddr: u64) {
    tlb_flush_va(vaddr);
}

fn invalidate_all() {
    tlb_flush_all();
}

/// Encode a leaf descriptor's attribute bits from the neutral flag set.
///
/// PXN/UXN are derived from `(user, exec)`, never from `exec` alone:
/// kernel executable -> EL1 only; user executable -> EL0 only;
/// non-executable -> neither.  Device memory is always non-executable.
fn attributes(flags: u64) -> u64 {
    let device = flags & MAP_DEVICE != 0;
    let user = flags & MAP_USER != 0;
    let exec = flags & MAP_EXEC != 0 && !device;
    let write = flags & MAP_WRITE != 0;
    let mut desc = DESC_AF;
    if device {
        // Device-nGnRnE: AttrIndx 1, non-shareable (SH=0).
        desc |= ATTR_DEVICE;
    } else {
        desc |= DESC_SH_INNER;
        desc |= if flags & MAP_NORMAL_NC != 0 { ATTR_NORMAL_NC } else { ATTR_NORMAL };
    }
    desc |= match (user, write) {
        (false, true) => AP_EL1_RW,
        (false, false) => AP_EL1_RO,
        (true, true) => AP_EL0_RW,
        (true, false) => AP_EL0_RO,
    };
    if !exec {
        desc |= DESC_PXN | DESC_UXN;
    } else if user {
        desc |= DESC_PXN;
    } else {
        desc |= DESC_UXN;
    }
    if user {
        // Tag private mappings with the address-space ID.
        desc |= DESC_NG;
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
    if desc & DESC_PXN == 0 || desc & DESC_UXN == 0 {
        flags |= MAP_EXEC;
    }
    if desc & DESC_ATTR_INDX_MASK == ATTR_DEVICE {
        flags |= MAP_DEVICE;
    } else if desc & DESC_ATTR_INDX_MASK == ATTR_NORMAL_NC {
        flags |= MAP_NORMAL_NC;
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
            // page descriptor: bit 1 must be set (a block bit pattern is an
            // invalid L3 entry).
            let page_desc = (entry & !ADDR_MASK)
                | DESC_TABLE_OR_PAGE
                | (block_base + page as u64 * PAGE_SIZE);
            write_entry(child, page, page_desc);
        }
        write_entry(table, index, child as u64 | DESC_VALID | DESC_TABLE_OR_PAGE);
        // The block covered 2 MiB: every VA in it may be cached in the TLB,
        // not just block_base.
        invalidate_all();
        return Ok(child);
    }
    let child = alloc_table()?;
    write_entry(table, index, child as u64 | DESC_VALID | DESC_TABLE_OR_PAGE);
    Ok(child)
}

/// Reject mappings that would land in the shared kernel region of a private
/// address space, or user-accessible mappings anywhere in kernel space.
fn validate_target(root: usize, vaddr: u64, flags: u64) -> Result<(), &'static str> {
    if vaddr >= VA_LIMIT {
        return Err("virtual address outside the 48-bit VA space");
    }
    if vaddr < KERNEL_VA_LIMIT {
        if flags & MAP_USER != 0 {
            return Err("user mapping inside the kernel identity region");
        }
        let kernel = kernel_root();
        if kernel != 0 && root != kernel {
            return Err("private mapping inside the shared kernel region");
        }
    }
    Ok(())
}

/// The kernel's top-level translation table.
pub fn kernel_root() -> usize {
    KERNEL_ROOT.load(Ordering::Acquire)
}

/// Whether the MMU is up and the kernel root exists.
pub fn is_ready() -> bool {
    kernel_root() != 0
}

/// Whether the kernel image has been re-mapped with W^X permissions.
pub fn image_is_protected() -> bool {
    IMAGE_PROTECTED.load(Ordering::Acquire) != 0
}

fn read_id_aa64mmfr0() -> u64 {
    crate::arch::aarch64::id_aa64mmfr0_el1()
}

/// Build the initial identity map and enable the MMU.
///
/// Fails closed: on any inconsistency (missing memory node, unsupported
/// granule, RAM outside the VA/PA space, allocation failure) the core parks
/// instead of continuing with a half-built address space.
pub fn init() {
    if is_ready() {
        return;
    }
    if let Err(reason) = init_inner() {
        crate::kprintln!("AegisARM64 MMU: FATAL: {}", reason);
        loop {
            crate::arch::aarch64::halt_wait();
        }
    }
}

fn init_inner() -> Result<(), &'static str> {
    let Some((ram_base, ram_size)) = crate::arch::aarch64::dtb::memory() else {
        return Err("no memory node in the device tree");
    };
    let ram_base = ram_base as u64;
    let ram_size = ram_size as u64;
    if ram_size == 0 {
        return Err("device tree memory node is empty");
    }
    if ram_base % BLOCK_2M != 0 {
        return Err("RAM base is not 2 MiB aligned");
    }
    let ram_end = ram_base
        .checked_add(ram_size)
        .ok_or("RAM window overflows the physical address space")?;
    if ram_end > KERNEL_VA_LIMIT {
        return Err("RAM window exceeds the 512 GiB kernel identity region");
    }
    if ram_base < BLOCK_1G {
        return Err("RAM overlaps the low 1 GiB device aperture");
    }

    // IPS from ID_AA64MMFR0_EL1.PARange; the descriptor format here is 48-bit,
    // so a 52-bit PA is clamped to 48 bits.
    let mmfr0 = read_id_aa64mmfr0();
    // TGran4[31:28]: 0b0000 = 4 KiB supported, 0b0001 = supported with
    // FEAT_LPA (52-bit PA), 0b1111 = not supported.
    if (mmfr0 >> 28) & 0xf == 0xf {
        return Err("hardware does not support a 4 KiB translation granule");
    }
    let parange = mmfr0 & 0xf;
    let ips = parange.min(5);
    let pa_bits = match ips {
        0 => 32,
        1 => 36,
        2 => 40,
        3 => 42,
        4 => 44,
        _ => 48,
    };
    if ram_end > (1u64 << pa_bits) {
        return Err("RAM window exceeds the physical address range");
    }

    let l0 = alloc_table()?;
    let l1 = alloc_table()?;

    // Low 1 GiB: Device-nGnRnE MMIO apertures, identity mapped, never
    // executable at any exception level.
    let l2_device = alloc_table()?;
    for index in 0..512 {
        write_entry(
            l2_device,
            index,
            (index as u64 * BLOCK_2M)
                | DESC_VALID
                | DESC_AF
                | ATTR_DEVICE
                | DESC_PXN
                | DESC_UXN,
        );
    }
    write_entry(l1, 0, l2_device as u64 | DESC_VALID | DESC_TABLE_OR_PAGE);

    // RAM window: Normal write-back, inner shareable.  UXN keeps it out of
    // EL0; PXN is cleared so the kernel can execute from it until the image is
    // split and protected after the MMU is on.
    let blocks = ram_size.div_ceil(BLOCK_2M);
    for index in 0..blocks {
        let va = ram_base + index * BLOCK_2M;
        let l1_index = (va / BLOCK_1G) as usize;
        let l2_index = ((va % BLOCK_1G) / BLOCK_2M) as usize;
        let entry = read_entry(l1, l1_index);
        let l2 = if is_table(entry) {
            table_address(entry)
        } else {
            let table = alloc_table()?;
            write_entry(l1, l1_index, table as u64 | DESC_VALID | DESC_TABLE_OR_PAGE);
            table
        };
        write_entry(
            l2,
            l2_index,
            va | DESC_VALID
                | DESC_AF
                | DESC_SH_INNER
                | ATTR_NORMAL
                | DESC_UXN,
        );
    }

    write_entry(l0, 0, l1 as u64 | DESC_VALID | DESC_TABLE_OR_PAGE);
    KERNEL_ROOT.store(l0, Ordering::Release);

    // TCR: T0SZ=16 (48-bit VA), WB-WA inner/outer, inner-shareable walk,
    // 4 KiB granule (TG0=0), EPD1=1 (no TTBR1 yet), IPS from PARange.
    // AS=0/A1=0: 8-bit ASID from TTBR0 (ASID 0 until an allocator exists);
    // TBI0=0: no tagged user addresses.
    let tcr: u64 = 16 | (1 << 8) | (1 << 10) | (3 << 12) | (1 << 23) | (ips << 32);
    unsafe {
        asm!("dsb ishst", "tlbi vmalle1", "dsb ish", "isb", options(nostack));
        asm!("msr mair_el1, {}", in(reg) MAIR_VALUE, options(nostack));
        asm!("msr tcr_el1, {}", in(reg) tcr, options(nostack));
        asm!("msr ttbr0_el1, {}", in(reg) l0 as u64, options(nostack));
        asm!("isb", options(nostack));
    }

    // SCTLR_EL1 policy (read-modify-write so RES1 bits stay set):
    //   M=1  MMU on          A=0  no alignment trap (no unaligned-access audit)
    //   C=1  data cache      SA=1 SP alignment checked at EL1
    //   I=1  instruction cache (after IC IALLU)
    //   WXN=1 after the image split: writable implies non-executable
    //   PAN=1 when FEAT_PAN: EL1 cannot touch EL0 pages without pan_disable
    //   SPAN=0: PSTATE.PAN is set on exception entry
    //   E0E=0, EE=0: little-endian data accesses at EL0/EL1
    let pan = crate::arch::aarch64::pan_supported();
    let mut sctlr: u64;
    unsafe { asm!("mrs {}, sctlr_el1", out(reg) sctlr, options(nostack)) };
    sctlr &= !(SCTLR_A | SCTLR_C | SCTLR_SA | SCTLR_I | SCTLR_WXN | SCTLR_PAN | SCTLR_SPAN
        | SCTLR_E0E | SCTLR_EE);
    sctlr |= SCTLR_M | SCTLR_C | SCTLR_SA;
    if pan {
        sctlr |= SCTLR_PAN;
    }
    unsafe {
        asm!("msr sctlr_el1, {}", in(reg) sctlr, options(nostack));
        asm!("dsb ish", "isb", options(nostack));
    }
    crate::kprintln!("AegisARM64 MMU: M/C enabled (IPS {} bits, SA=1, PAN={})", pa_bits, pan);
    crate::arch::aarch64::icache_invalidate_all();
    sctlr |= SCTLR_I;
    unsafe {
        asm!("msr sctlr_el1, {}", in(reg) sctlr, options(nostack));
        asm!("dsb ish", "isb", options(nostack));
    }
    crate::kprintln!("AegisARM64 MMU: I enabled");

    protect_kernel_image(l0)?;

    // W^X: every writable mapping is now non-executable, so enforce it
    // architecturally as well as per descriptor.
    unsafe {
        asm!("mrs {}, sctlr_el1", out(reg) sctlr, options(nostack));
        sctlr |= SCTLR_WXN;
        asm!("msr sctlr_el1, {}", in(reg) sctlr, options(nostack));
        asm!("dsb ish", "isb", options(nostack));
    }
    IMAGE_PROTECTED.store(1, Ordering::Release);

    crate::kprintln!(
        "AegisARM64 MMU: identity map on ({} MiB RAM at 0x{:x}, 48-bit VA, kernel < 0x{:x})",
        ram_size / (1024 * 1024),
        ram_base,
        KERNEL_VA_LIMIT
    );
    Ok(())
}

fn protect_range(root: usize, start: usize, end: usize, flags: u64) -> Result<(), &'static str> {
    let start = (start as u64) & !(PAGE_SIZE - 1);
    let end = ((end as u64) + PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
    let mut va = start;
    while va < end {
        // Identity mapping: the physical address is the virtual address.
        remap(root, va, va, flags)?;
        va += PAGE_SIZE;
    }
    Ok(())
}

/// Give the kernel image its final W^X permissions:
///   image default: read-write, non-executable
///   .text:         read-only, EL1-executable, EL0-never
///   .rodata:       read-only, non-executable
///   stack guard:   read-only, non-executable
fn protect_kernel_image(root: usize) -> Result<(), &'static str> {
    let kernel_start = symbol_address(unsafe { &__kernel_start });
    let kernel_end = symbol_address(unsafe { &__kernel_end });
    let text_start = symbol_address(unsafe { &__text_start });
    let text_end = symbol_address(unsafe { &__text_end });
    let rodata_start = symbol_address(unsafe { &__rodata_start });
    let rodata_end = symbol_address(unsafe { &__rodata_end });
    let data_start = symbol_address(unsafe { &__data_start });
    let bss_end = symbol_address(unsafe { &__bss_end });
    let guard = symbol_address(unsafe { &__boot_stack_guard });
    let stack_bottom = symbol_address(unsafe { &__boot_stack_bottom });

    if !(kernel_start <= text_start
            && text_end <= rodata_start
            && rodata_start <= rodata_end
            && rodata_end <= data_start
            && data_start <= guard
            && guard <= stack_bottom
            && stack_bottom <= bss_end
            && bss_end <= kernel_end)
    {
        return Err("kernel image symbols are inconsistent");
    }

    // Order matters: the code performing the remap executes from .text, so
    // .text must keep PXN=0 at every step.  Give it its final read-only +
    // executable permissions first; only then make the rest non-executable.
    protect_range(root, text_start, text_end, MAP_EXEC)?;
    // Read-only data stays read-only and is never executable.
    protect_range(root, rodata_start, rodata_end, 0)?;
    // Everything else in the image (data, .bss, boot stack) is writable and
    // non-executable.
    protect_range(root, data_start, stack_bottom, MAP_WRITE)?;
    protect_range(root, stack_bottom, bss_end, MAP_WRITE)?;
    // Guard page below the boot stack: any overflow write faults.
    protect_range(root, guard, stack_bottom, 0)?;
    crate::kprintln!(
        "AegisARM64 MMU: kernel W^X (text 0x{:x}..0x{:x} RO+X, data/stacks NX)",
        text_start,
        text_end
    );
    Ok(())
}

/// Map one 4 KiB page into `root`. Fails if the address is already mapped.
pub fn map(root: usize, vaddr: u64, paddr: u64, flags: u64) -> Result<(), &'static str> {
    if root == 0 {
        return Err("null address space");
    }
    if vaddr % PAGE_SIZE != 0 || paddr % PAGE_SIZE != 0 {
        return Err("unaligned page mapping");
    }
    validate_target(root, vaddr, flags)?;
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

/// Map one page, updating the attributes of an existing mapping.
///
/// Replacing a live mapping with a different physical frame is only allowed
/// when the old entry is not owned by this address space (shared kernel or
/// cloned leaf): an owned frame would be leaked.  Callers that need to move an
/// owned page must [`unmap`] it first and release the returned frame.
pub fn remap(root: usize, vaddr: u64, paddr: u64, flags: u64) -> Result<(), &'static str> {
    if root == 0 {
        return Err("null address space");
    }
    if vaddr % PAGE_SIZE != 0 || paddr % PAGE_SIZE != 0 {
        return Err("unaligned page mapping");
    }
    validate_target(root, vaddr, flags)?;
    let (i0, i1, i2, i3) = indices(vaddr);
    let l1 = descend(root, i0, 0)?;
    let l2 = descend(l1, i1, 1)?;
    let l3 = descend(l2, i2, 2)?;
    let existing = read_entry(l3, i3);
    if is_valid(existing)
        && (existing & ADDR_MASK) != paddr
        && existing & DESC_SW_OWNED != 0
    {
        return Err("refusing to replace an owned page mapping");
    }
    let fresh = !is_valid(existing);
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
    if vaddr % PAGE_SIZE != 0 {
        return Err("unaligned page address");
    }
    validate_target(root, vaddr, 0)?;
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
        // Share the kernel's L0[0] (low 512 GiB identity map).  Private
        // address spaces live in L0 entries 1.., so their tables never alias.
        write_entry(root, 0, read_entry(kernel, 0));
    }
    ROOTS_CREATED.fetch_add(1, Ordering::Relaxed);
    Some(root)
}

fn current_ttbr0() -> usize {
    let value: u64;
    unsafe { asm!("mrs {}, ttbr0_el1", out(reg) value, options(nomem, nostack)) };
    (value & ADDR_MASK) as usize
}

/// Install `root` as the current TTBR0 address space.
pub fn switch_root(root: usize) {
    if root == 0 || root == current_ttbr0() {
        return;
    }
    unsafe {
        asm!("dsb ishst", options(nostack));
        asm!("msr ttbr0_el1, {}", in(reg) root as u64, options(nostack));
        // The TTBR write is only visible to subsequent operations after an ISB.
        asm!("isb", options(nostack));
        asm!("tlbi vmalle1", options(nostack));
        asm!("dsb ish", "isb", options(nostack));
    }
}

/// Free every user-range page and table under `root`, then the root itself.
pub fn destroy_root(root: usize) {
    if root == 0 || root == kernel_root() || root == current_ttbr0() {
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
///
/// Ownership bits are cleared on the copied leaves: the child does not own the
/// shared frames, so destroying it can never double-free them.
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
                        write_entry(dst_l3, i3, e3 & !DESC_SW_OWNED);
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
