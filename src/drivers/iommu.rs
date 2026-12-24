//! Intel VT-d (DMAR) driver: DRHD discovery, root/context tables,
//! second-level DMA translation and register-based invalidation.
//!
//! [`init`] programs the remapping hardware but leaves translation off.
//! [`enable_translation`] turns it on, and [`enable_identity_translation`]
//! is the safe activation path: it attaches every enumerated PCI function to
//! one shared identity domain covering all PMM-managed memory before TE is
//! set.  Until translation is enabled, [`is_enforced`] is false and
//! [`assign_device_domain`] records bindings as bookkeeping only.

use crate::mm::pmm::{alloc_frame, free_frame, MAX_PHYS_ADDR, PAGE_SIZE};
use crate::sync::Spinlock;
use core::sync::atomic::{fence, Ordering};

pub const MAX_DRHD_UNITS: usize = 4;
/// Must cover every PCI function the device inventory can report (32) plus
/// room for later assignments; a full table would abort identity activation.
pub const MAX_IOMMU_BINDINGS: usize = 64;

/// Maximum number of concurrently allocated DMA domains.
const MAX_DOMAINS: usize = 64;

/// Deepest second-level page table supported by VT-d (57-bit, 5-level).
const MAX_LEVELS: usize = 5;

/// DRHD flag bit 0: the unit covers every PCI device in its segment.
const DRHD_INCLUDE_PCI_ALL: u8 = 1;

// Register offsets from the DRHD register base (VT-d spec, Section 10.4).
const CAP_REG: u64 = 0x008;
const ECAP_REG: u64 = 0x010;
const GCMD_REG: u64 = 0x018;
const GSTS_REG: u64 = 0x01c;
const RTADDR_REG: u64 = 0x020;
const CCMD_REG: u64 = 0x028;
const FECTL_REG: u64 = 0x038;
const IQH_REG: u64 = 0x080;
const IQT_REG: u64 = 0x088;

// Global command/status bits.
const GCMD_TE: u32 = 1 << 31;
const GCMD_SRTP: u32 = 1 << 30;
const GCMD_WBF: u32 = 1 << 27;
const GCMD_QIE: u32 = 1 << 26;
const GCMD_IRE: u32 = 1 << 25;
const GSTS_TES: u32 = 1 << 31;
const GSTS_RTPS: u32 = 1 << 30;
const GSTS_WBFS: u32 = 1 << 27;
const GSTS_QIES: u32 = 1 << 26;
const GSTS_IRES: u32 = 1 << 25;

// Capability register fields.
const CAP_RWBF: u64 = 1 << 4;
const CAP_WRITE_DRAIN: u64 = 1 << 54;
const CAP_READ_DRAIN: u64 = 1 << 55;

// Extended capability register fields.
const ECAP_COHERENT: u64 = 1 << 0;

// Context-cache invalidation register fields.
const CCMD_ICC: u64 = 1 << 63;
const CCMD_GLOBAL: u64 = 1 << 61;
const CCMD_DOMAIN: u64 = 2 << 61;
const CCMD_DEVICE: u64 = 3 << 61;
const CCMD_SID_SHIFT: u32 = 16;

// IOTLB invalidation register fields (register lives at iotlb_offset + 8).
const IOTLB_IVT: u64 = 1 << 63;
const IOTLB_GLOBAL: u64 = 1 << 60;
const IOTLB_DOMAIN: u64 = 2 << 60;
const IOTLB_DID_SHIFT: u32 = 32;
const IOTLB_IAIG_MASK: u64 = 3 << 57;
const IOTLB_READ_DRAIN: u64 = 1 << 49;
const IOTLB_WRITE_DRAIN: u64 = 1 << 48;

const FECTL_IM: u32 = 1 << 31;

// Second-level page table entry fields.
const SL_READ: u64 = 1 << 0;
const SL_WRITE: u64 = 1 << 1;
const SL_SUPER: u64 = 1 << 7;
const SL_ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;
const SL_2M_MASK: u64 = 0x000F_FFFF_FFE0_0000;
const SL_MAX_ADDR: u64 = 0x0010_0000_0000_0000;

const SUPER_2M: u64 = 1 << 21;
const SUPER_1G: u64 = 1 << 30;

/// Bound for every hardware register wait.  A stuck unit must not hang the
/// kernel, so polls give up after this many iterations.
const REG_WAIT_LIMIT: u32 = 1_000_000;

#[derive(Copy, Clone)]
pub struct DrhdUnit {
    pub active: bool,
    pub flags: u8,
    pub segment: u16,
    pub reg_base: u64,
    pub root_table_phys: usize,
    enabled: bool,
    gcmd: u32,
    cap: u64,
    ecap: u64,
    levels: u8,
    aw: u8,
    mgaw: u8,
    iotlb_offset: u64,
}

impl DrhdUnit {
    const EMPTY: Self = Self {
        active: false,
        flags: 0,
        segment: 0,
        reg_base: 0,
        root_table_phys: 0,
        enabled: false,
        gcmd: 0,
        cap: 0,
        ecap: 0,
        levels: 0,
        aw: 0,
        mgaw: 0,
        iotlb_offset: 0,
    };
}

#[derive(Copy, Clone)]
pub struct DeviceDomainBinding {
    pub active: bool,
    pub bus: u8,
    pub slot: u8,
    pub func: u8,
    pub domain_id: u16,
}

impl DeviceDomainBinding {
    const EMPTY: Self = Self {
        active: false,
        bus: 0,
        slot: 0,
        func: 0,
        domain_id: 0,
    };
}

/// One second-level translation domain (a DID and its page table root).
#[derive(Copy, Clone)]
struct DomainState {
    active: bool,
    did: u16,
    levels: u8,
    aw: u8,
    root_phys: usize,
    addr_limit: u64,
    phys_limit: u64,
}

impl DomainState {
    const EMPTY: Self = Self {
        active: false,
        did: 0,
        levels: 0,
        aw: 0,
        root_phys: 0,
        addr_limit: 0,
        phys_limit: 0,
    };
}

struct IommuState {
    units: [DrhdUnit; MAX_DRHD_UNITS],
    unit_count: usize,
    bindings: [DeviceDomainBinding; MAX_IOMMU_BINDINGS],
    domains: [DomainState; MAX_DOMAINS],
    enforced: bool,
    /// Root/context tables are programmed on every unit, but TE is still off.
    prepared: bool,
    /// Shared identity domain DID (0 until created).
    identity_domain: u16,
    /// Translation is on and every device uses the shared identity domain.
    identity_active: bool,
    /// Host address width from the DMAR header (bits), capped at 64.
    host_aw: u8,
    /// Firmware asked software not to enable DMA remapping (DMAR flags).
    firmware_opt_out: bool,
    /// The DMAR table described a unit that could not be recorded.
    incomplete: bool,
}

impl IommuState {
    const fn new() -> Self {
        Self {
            units: [DrhdUnit::EMPTY; MAX_DRHD_UNITS],
            unit_count: 0,
            bindings: [DeviceDomainBinding::EMPTY; MAX_IOMMU_BINDINGS],
            domains: [DomainState::EMPTY; MAX_DOMAINS],
            enforced: false,
            prepared: false,
            identity_domain: 0,
            identity_active: false,
            host_aw: 52,
            firmware_opt_out: false,
            incomplete: false,
        }
    }
}

static IOMMU: Spinlock<IommuState> = Spinlock::new(IommuState::new());

/// The DRHD units currently described by the DMAR table.
fn units(state: &IommuState) -> &[DrhdUnit] {
    &state.units[..state.unit_count.min(MAX_DRHD_UNITS)]
}

fn first_enabled_unit(state: &IommuState) -> Option<DrhdUnit> {
    units(state)
        .iter()
        .copied()
        .find(|unit| unit.active && unit.enabled)
}

/// Unit owning `bus` for DMA.  Device-scope entries are not matched, so a
/// unit that covers the whole segment is preferred over an unscoped one.
fn unit_for_bdf(state: &IommuState, _bus: u8) -> Option<DrhdUnit> {
    let segment_zero = || {
        units(state)
            .iter()
            .copied()
            .filter(|unit| unit.active && unit.segment == 0 && unit.enabled)
    };
    segment_zero()
        .clone()
        .find(|unit| unit.flags & DRHD_INCLUDE_PCI_ALL != 0)
        .or_else(|| segment_zero().next())
}

fn domain_index(state: &IommuState, did: u16) -> Option<usize> {
    state
        .domains
        .iter()
        .position(|domain| domain.active && domain.did == did)
}

fn binding_slot(state: &IommuState, bus: u8, slot: u8, func: u8) -> Option<usize> {
    state
        .bindings
        .iter()
        .position(|b| b.active && b.bus == bus && b.slot == slot && b.func == func)
        .or_else(|| state.bindings.iter().position(|b| !b.active))
}

/// Whether DMA translation is enabled on the hardware.
fn is_enforced_locked(state: &IommuState) -> bool {
    state.enforced
}

/// Number of domains (and thus highest DID + 1) the unit advertises.
fn max_did(unit: &DrhdUnit) -> u16 {
    let nd = (unit.cap & 0x7) as u32;
    let domains = 1u32 << (4 + 2 * nd);
    domains.saturating_sub(1).min(u32::from(u16::MAX)) as u16
}

fn width_limit(bits: u32) -> u64 {
    if bits >= 64 {
        u64::MAX
    } else {
        1u64 << bits
    }
}

fn domain_addr_limit(levels: u8, mgaw: u8) -> u64 {
    let table_bits = 12 + 9 * u32::from(levels);
    width_limit(table_bits.min(u32::from(mgaw)))
}

/// Picks the widest page-table depth we can program: 4-level (48-bit) is
/// preferred, then 3-level (39-bit) and 5-level (57-bit).
fn supported_levels(cap: u64) -> Option<u8> {
    let sagaw = (cap >> 8) & 0x1f;
    [4u8, 3, 5]
        .into_iter()
        .find(|levels| sagaw & (1 << (levels - 2)) != 0)
}

#[inline]
fn level_index(addr: u64, level: u8) -> usize {
    let shift = 12 + 9 * (u32::from(level) - 1);
    ((addr >> shift) & 0x1FF) as usize
}

#[inline]
unsafe fn entry_ptr(table: usize, index: usize) -> *mut u64 {
    (table as *mut u64).add(index)
}

unsafe fn mmio_read32(base: u64, offset: u64) -> u32 {
    core::ptr::read_volatile(base.wrapping_add(offset) as *const u32)
}

unsafe fn mmio_write32(base: u64, offset: u64, value: u32) {
    core::ptr::write_volatile(base.wrapping_add(offset) as *mut u32, value);
}

unsafe fn mmio_read64(base: u64, offset: u64) -> u64 {
    core::ptr::read_volatile(base.wrapping_add(offset) as *const u64)
}

unsafe fn mmio_write64(base: u64, offset: u64, value: u64) {
    core::ptr::write_volatile(base.wrapping_add(offset) as *mut u64, value);
}

unsafe fn clflush_range(addr: usize, len: usize) {
    let end = addr.saturating_add(len);
    let mut line = addr & !63usize;
    while line < end {
        core::arch::asm!("clflush [{}]", in(reg) line, options(nostack, preserves_flags));
        match line.checked_add(64) {
            Some(next) => line = next,
            None => break,
        }
    }
    core::arch::asm!("mfence", options(nostack, preserves_flags));
}

/// Flushes a table written by the CPU when hardware page walks are not
/// coherent (ECAP.C == 0).
fn flush_table_cache(unit: &DrhdUnit, addr: usize, len: usize) {
    if unit.ecap & ECAP_COHERENT != 0 {
        return;
    }
    unsafe { clflush_range(addr, len) }
}

/// Flushes one modified page-table entry so a non-coherent walker sees it.
fn flush_entry(unit: &DrhdUnit, entry: *mut u64) {
    flush_table_cache(unit, entry as usize, core::mem::size_of::<u64>());
}

fn wait_gsts(base: u64, mask: u32, set: bool) -> bool {
    for _ in 0..REG_WAIT_LIMIT {
        let status = unsafe { mmio_read32(base, GSTS_REG) };
        if ((status & mask) != 0) == set {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn flush_write_buffer(unit: &DrhdUnit) -> bool {
    if unit.cap & CAP_RWBF == 0 {
        return true;
    }
    let base = unit.reg_base;
    unsafe {
        mmio_write32(base, GCMD_REG, unit.gcmd | GCMD_WBF);
    }
    wait_gsts(base, GSTS_WBFS, false)
}

/// Register-based context-cache invalidation.
fn invalidate_context(unit: &DrhdUnit, did: u16, sid: u16, device: bool) -> bool {
    if !flush_write_buffer(unit) {
        return false;
    }
    let base = unit.reg_base;
    let mut value = CCMD_ICC;
    if device {
        value |= CCMD_DEVICE | u64::from(did) | (u64::from(sid) << CCMD_SID_SHIFT);
    } else if did == 0 {
        value |= CCMD_GLOBAL;
    } else {
        value |= CCMD_DOMAIN | u64::from(did);
    }
    unsafe {
        fence(Ordering::SeqCst);
        mmio_write64(base, CCMD_REG, value);
        for _ in 0..REG_WAIT_LIMIT {
            if mmio_read64(base, CCMD_REG) & CCMD_ICC == 0 {
                return true;
            }
            core::hint::spin_loop();
        }
    }
    false
}

/// Register-based IOTLB invalidation (global or domain-selective).
fn invalidate_iotlb(unit: &DrhdUnit, did: u16, global: bool) -> bool {
    if !flush_write_buffer(unit) {
        return false;
    }
    let base = unit.reg_base;
    let offset = unit.iotlb_offset + 8;
    let mut value = IOTLB_IVT;
    if global {
        value |= IOTLB_GLOBAL;
    } else {
        value |= IOTLB_DOMAIN | (u64::from(did) << IOTLB_DID_SHIFT);
    }
    if unit.cap & CAP_READ_DRAIN != 0 {
        value |= IOTLB_READ_DRAIN;
    }
    if unit.cap & CAP_WRITE_DRAIN != 0 {
        value |= IOTLB_WRITE_DRAIN;
    }
    unsafe {
        fence(Ordering::SeqCst);
        mmio_write64(base, offset, value);
        for _ in 0..REG_WAIT_LIMIT {
            let current = mmio_read64(base, offset);
            if current & IOTLB_IVT == 0 {
                return current & IOTLB_IAIG_MASK != 0;
            }
            core::hint::spin_loop();
        }
    }
    false
}

/// Invalidates a domain on every unit that may cache it.
fn flush_domain_iotlb(state: &IommuState, did: u16) -> bool {
    let mut ok = true;
    for unit in units(state)
        .iter()
        .filter(|unit| unit.active && unit.enabled)
    {
        if !invalidate_iotlb(unit, did, false) {
            ok = false;
        }
    }
    ok
}

/// Raises TE on one unit whose root/context tables are already programmed.
unsafe fn turn_on_unit(unit: &mut DrhdUnit) -> bool {
    let value = unit.gcmd | GCMD_TE;
    mmio_write32(unit.reg_base, GCMD_REG, value);
    if !wait_gsts(unit.reg_base, GSTS_TES, true) {
        return false;
    }
    unit.gcmd = value;
    true
}

/// Lowers TE again, leaving the root pointer and tables programmed.
unsafe fn turn_off_unit(unit: &mut DrhdUnit) -> bool {
    if mmio_read32(unit.reg_base, GSTS_REG) & GSTS_TES == 0 {
        return true;
    }
    let value = unit.gcmd & !GCMD_TE;
    mmio_write32(unit.reg_base, GCMD_REG, value);
    if !wait_gsts(unit.reg_base, GSTS_TES, false) {
        return false;
    }
    unit.gcmd = value;
    true
}

/// Programs one DRHD unit: root table, root pointer and invalidations.
/// Translation stays off; callers attach devices first and use
/// [`turn_on_unit`] afterwards.
unsafe fn enable_unit(unit: &mut DrhdUnit) -> bool {
    let base = unit.reg_base;

    let cap = mmio_read64(base, CAP_REG);
    let ecap = mmio_read64(base, ECAP_REG);
    if cap == u64::MAX && ecap == u64::MAX {
        return false;
    }
    unit.cap = cap;
    unit.ecap = ecap;
    let Some(levels) = supported_levels(cap) else {
        return false;
    };
    unit.levels = levels;
    unit.aw = levels - 2;
    unit.mgaw = (((cap >> 16) & 0x3f) + 1) as u8;

    let iotlb_offset = ((ecap >> 8) & 0x3ff) * 16;
    let Some(iotlb_addr) = (base as usize).checked_add(iotlb_offset as usize) else {
        return false;
    };
    if !range_is_mapped(iotlb_addr, 16) {
        return false;
    }
    unit.iotlb_offset = iotlb_offset;

    // Reconstruct the command shadow from status, as GCMD is not a reliable
    // read-back register (Linux does the same in alloc_iommu()).
    let gsts = mmio_read32(base, GSTS_REG);
    let mut gcmd = 0u32;
    if gsts & GSTS_TES != 0 {
        gcmd |= GCMD_TE;
    }
    if gsts & GSTS_QIES != 0 {
        gcmd |= GCMD_QIE;
    }
    if gsts & GSTS_IRES != 0 {
        gcmd |= GCMD_IRE;
    }
    unit.gcmd = gcmd;

    // Translation must be off before the root pointer can be changed.
    if gcmd & GCMD_TE != 0 {
        let value = gcmd & !GCMD_TE;
        mmio_write32(base, GCMD_REG, value);
        if !wait_gsts(base, GSTS_TES, false) {
            return false;
        }
        gcmd = value;
    }
    // This driver uses register-based invalidation, so the firmware's
    // queued-invalidation interface (if any) has to be shut down first.
    if gcmd & GCMD_QIE != 0 {
        for _ in 0..REG_WAIT_LIMIT {
            if mmio_read32(base, IQH_REG) == mmio_read32(base, IQT_REG) {
                break;
            }
            core::hint::spin_loop();
        }
        let value = gcmd & !(GCMD_TE | GCMD_QIE);
        mmio_write32(base, GCMD_REG, value);
        if !wait_gsts(base, GSTS_QIES, false) {
            return false;
        }
        gcmd = value;
    }
    unit.gcmd = gcmd & !(GCMD_TE | GCMD_SRTP);

    // Root table: 4 KiB, 256 entries of 128 bits.
    let root = if unit.root_table_phys != 0 {
        unit.root_table_phys
    } else {
        let Some(frame) = alloc_frame() else {
            return false;
        };
        core::ptr::write_bytes(frame as *mut u8, 0, PAGE_SIZE);
        unit.root_table_phys = frame;
        frame
    };
    flush_table_cache(unit, root, PAGE_SIZE);

    // Publish the root pointer, then wait for the hardware to acknowledge.
    mmio_write64(base, RTADDR_REG, root as u64);
    fence(Ordering::SeqCst);
    let value = unit.gcmd | GCMD_SRTP;
    mmio_write32(base, GCMD_REG, value);
    if !wait_gsts(base, GSTS_RTPS, true) {
        return false;
    }
    unit.gcmd &= !GCMD_SRTP;

    // SRTP invalidates the caches, but the spec still requires explicit
    // context-cache and IOTLB invalidation after the root pointer moves.
    if !invalidate_context(unit, 0, 0, false) {
        return false;
    }
    if !invalidate_iotlb(unit, 0, true) {
        return false;
    }

    // No fault handler exists yet: keep fault interrupts masked.
    let fectl = mmio_read32(base, FECTL_REG);
    mmio_write32(base, FECTL_REG, fectl | FECTL_IM);

    unit.enabled = true;
    true
}

unsafe fn disable_unit(unit: &mut DrhdUnit) {
    let _ = turn_off_unit(unit);
    unit.enabled = false;
}

fn alloc_table(unit: &DrhdUnit) -> Option<usize> {
    let frame = alloc_frame()?;
    unsafe {
        core::ptr::write_bytes(frame as *mut u8, 0, PAGE_SIZE);
    }
    flush_table_cache(unit, frame, PAGE_SIZE);
    Some(frame)
}

/// Lazily allocates the 4 KiB context table for `bus` and links it from the
/// unit's root table.
fn context_table(unit: &DrhdUnit, bus: u8) -> Option<usize> {
    if unit.root_table_phys == 0 {
        return None;
    }
    let root = unit.root_table_phys as *mut u64;
    let index = usize::from(bus) * 2;
    let entry = unsafe { core::ptr::read_volatile(root.add(index)) };
    if entry & 1 != 0 {
        let addr = (entry & SL_ADDR_MASK) as usize;
        if addr == 0 || addr % PAGE_SIZE != 0 || addr >= MAX_PHYS_ADDR {
            return None;
        }
        return Some(addr);
    }
    let frame = alloc_frame()?;
    unsafe {
        core::ptr::write_bytes(frame as *mut u8, 0, PAGE_SIZE);
        flush_table_cache(unit, frame, PAGE_SIZE);
        core::ptr::write_volatile(root.add(index), frame as u64 | 1);
        fence(Ordering::SeqCst);
        flush_entry(unit, root.add(index));
    }
    Some(frame)
}

/// Installs a legacy-mode context entry (multi-level second-stage paging)
/// for one requester and invalidates the caches that may hold the old one.
fn write_context_entry(unit: &DrhdUnit, bus: u8, slot: u8, func: u8, domain: &DomainState) -> bool {
    let Some(table) = context_table(unit, bus) else {
        return false;
    };
    let devfn = ((slot & 0x1f) << 3) | (func & 0x7);
    let index = usize::from(devfn) * 2;
    let entry = unsafe { entry_ptr(table, index) };
    let sid = (u16::from(bus) << 8) | u16::from(devfn);
    unsafe {
        let old_lo = core::ptr::read_volatile(entry);
        let old_hi = core::ptr::read_volatile(entry.add(1));
        if old_lo & 1 != 0 {
            let old_did = (old_hi >> 8) as u16;
            // Withdraw the entry before changing it, then flush the
            // translation caches that may still reference it.
            core::ptr::write_volatile(entry, old_lo & !1);
            fence(Ordering::SeqCst);
            flush_entry(unit, entry);
            if !invalidate_context(unit, old_did, sid, true) {
                return false;
            }
            if !invalidate_iotlb(unit, old_did, false) {
                return false;
            }
        }
        let hi = u64::from(domain.aw) | (u64::from(domain.did) << 8);
        let lo = (domain.root_phys as u64) & SL_ADDR_MASK;
        // Upper half first, then publish the entry with P set.
        core::ptr::write_volatile(entry.add(1), hi);
        fence(Ordering::SeqCst);
        core::ptr::write_volatile(entry, lo | 1);
        fence(Ordering::SeqCst);
        flush_table_cache(unit, table, PAGE_SIZE);
    }
    if !invalidate_context(unit, domain.did, sid, true) {
        return false;
    }
    invalidate_iotlb(unit, domain.did, false)
}

fn destroy_domain_locked(state: &mut IommuState, index: usize) {
    let Some(domain) = state.domains.get(index).copied() else {
        return;
    };
    if domain.active && domain.root_phys != 0 {
        let _ = free_frame(domain.root_phys);
    }
    if let Some(slot) = state.domains.get_mut(index) {
        *slot = DomainState::EMPTY;
    }
}

fn create_domain_with_did_locked(state: &mut IommuState, did: u16) -> Option<usize> {
    if did == 0 || domain_index(state, did).is_some() {
        return None;
    }
    let unit = first_enabled_unit(state)?;
    if u32::from(did) > u32::from(max_did(&unit)) {
        return None;
    }
    let slot = state.domains.iter().position(|domain| !domain.active)?;
    let frame = alloc_frame()?;
    unsafe {
        core::ptr::write_bytes(frame as *mut u8, 0, PAGE_SIZE);
    }
    flush_table_cache(&unit, frame, PAGE_SIZE);
    let levels = unit.levels;
    let host_aw = state.host_aw;
    state.domains[slot] = DomainState {
        active: true,
        did,
        levels,
        aw: levels.saturating_sub(2),
        root_phys: frame,
        addr_limit: domain_addr_limit(levels, unit.mgaw),
        phys_limit: SL_MAX_ADDR.min(width_limit(u32::from(host_aw))),
    };
    Some(slot)
}

fn attach_locked(state: &mut IommuState, bdf: (u8, u8, u8), did: u16) -> bool {
    let (bus, slot, func) = bdf;
    if slot >= 32 || func >= 8 {
        return false;
    }
    let Some(unit) = unit_for_bdf(state, bus) else {
        return false;
    };
    if !unit.enabled {
        return false;
    }
    let created = domain_index(state, did).is_none();
    let domain_slot = match domain_index(state, did) {
        Some(index) => index,
        None => match create_domain_with_did_locked(state, did) {
            Some(index) => index,
            None => return false,
        },
    };
    let domain = state.domains[domain_slot];
    let Some(binding) = binding_slot(state, bus, slot, func) else {
        if created {
            destroy_domain_locked(state, domain_slot);
        }
        return false;
    };
    if !write_context_entry(&unit, bus, slot, func, &domain) {
        // The context entry may already point at the domain's root table,
        // so the domain must stay allocated even on a late failure.
        return false;
    }
    state.bindings[binding] = DeviceDomainBinding {
        active: true,
        bus,
        slot,
        func,
        domain_id: did,
    };
    true
}

/// Whether every page touched by `[addr, addr+len)` is present in the
/// current kernel address space.  Reading ACPI table memory without this
/// check would fault (or read unmapped garbage) on a bad firmware pointer.
fn range_is_mapped(addr: usize, len: usize) -> bool {
    let Some(end) = addr.checked_add(len) else {
        return false;
    };
    let pml4 = crate::mm::vmm::get_kernel_pml4();
    if pml4.is_null() {
        return false;
    }
    let mut page = addr & !0xFFF;
    while page < end {
        if crate::mm::vmm::get_mapping(pml4, page as u64).is_none() {
            return false;
        }
        let Some(next) = page.checked_add(0x1000) else {
            return false;
        };
        page = next;
    }
    true
}

fn read_le_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let slice = bytes.get(offset..end)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_le_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let slice = bytes.get(offset..end)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_le_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    let end = offset.checked_add(8)?;
    let slice = bytes.get(offset..end)?;
    Some(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

/// Parses the ACPI DMAR table (`"DMAR"`) to discover Intel VT-d DRHD units.
///
/// The table is only read when the firmware-provided address is actually
/// mapped in the current address space.
pub unsafe fn init_from_dmar(dmar_addr: Option<usize>) {
    let mut state = IOMMU.lock();

    // Once root tables exist, re-parsing would orphan them.
    if units(&state).iter().any(|unit| unit.root_table_phys != 0) {
        return;
    }
    state.unit_count = 0;
    state.host_aw = 52;
    state.firmware_opt_out = false;
    state.incomplete = false;

    let Some(addr) = dmar_addr else {
        return;
    };
    // The physical address is firmware input: validate the range before
    // forming any slice from it.
    if addr < 0x1000 || !range_is_mapped(addr, 48) {
        return;
    }
    let header = core::slice::from_raw_parts(addr as *const u8, 48);
    if &header[..4] != b"DMAR" {
        return;
    }
    let Some(len_u32) = read_le_u32(header, 4) else {
        return;
    };
    let len = len_u32 as usize;
    if !(48..=256 * 1024).contains(&len) || addr.checked_add(len).is_none() {
        return;
    }
    if !range_is_mapped(addr, len) {
        return;
    }
    let table = core::slice::from_raw_parts(addr as *const u8, len);
    if table.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte)) != 0 {
        return;
    }
    // DMAR-specific header fields follow the 36-byte ACPI header:
    // host address width (minus one) and policy flags.
    if let Some(&width) = table.get(36) {
        let host_aw = u32::from(width) + 1;
        state.host_aw = if (12..=64).contains(&host_aw) {
            host_aw as u8
        } else {
            52
        };
    }
    if let Some(&flags) = table.get(37) {
        // Bit 3: firmware requires DMA remapping to stay disabled.
        state.firmware_opt_out = flags & (1 << 3) != 0;
    }

    let mut offset = 48usize;
    while let Some(record_type) = read_le_u16(table, offset) {
        let Some(record_len_u16) = read_le_u16(table, offset + 2) else {
            break;
        };
        let record_len = record_len_u16 as usize;
        let Some(record_end) = offset.checked_add(record_len) else {
            break;
        };
        if record_len < 4 || record_end > table.len() {
            break;
        }
        // Type 0: DRHD (DMA Remapping Hardware Unit Definition).
        if record_type == 0 && record_len >= 16 {
            if let (Some(&flags), Some(segment), Some(reg_base)) = (
                table.get(offset + 4),
                read_le_u16(table, offset + 6),
                read_le_u64(table, offset + 8),
            ) {
                let duplicate = units(&state).iter().any(|unit| {
                    unit.active && unit.segment == segment && unit.reg_base == reg_base
                });
                if duplicate {
                    // The same unit may legitimately be listed twice.
                } else if reg_base == 0
                    || reg_base & 0xFFF != 0
                    || state.unit_count >= MAX_DRHD_UNITS
                    || state.unit_count >= state.units.len()
                {
                    // A unit we cannot program must prevent "enforced".
                    state.incomplete = true;
                } else {
                    let index = state.unit_count;
                    state.units[index] = DrhdUnit {
                        active: true,
                        flags,
                        segment,
                        reg_base,
                        root_table_phys: 0,
                        ..DrhdUnit::EMPTY
                    };
                    state.unit_count += 1;
                }
            } else {
                state.incomplete = true;
            }
        }
        offset = record_end;
    }
}

pub fn unit_count() -> usize {
    IOMMU.lock().unit_count
}

/// Programs every DRHD unit (root table, root pointer, mandatory
/// invalidations) but leaves DMA translation disabled.
///
/// This used to enable TE itself.  It no longer does: translation is only
/// turned on by [`enable_translation`] or, for the safe identity path, by
/// [`enable_identity_translation`], after every DMA master is attached.
/// Returns true when every active unit is programmed.
pub fn init() -> bool {
    let mut state = IOMMU.lock();
    let prepared = prepare_locked(&mut state);
    let enforced = state.enforced;
    drop(state);
    if !prepared {
        crate::drivers::serial::println(
            "VT-d: hardware preparation failed; DMA remapping not enabled",
        );
    } else if !enforced {
        crate::drivers::serial::println(
            "VT-d: remapping hardware prepared (translation still off)",
        );
    }
    prepared
}

fn prepare_locked(state: &mut IommuState) -> bool {
    if state.prepared || state.enforced {
        state.prepared = true;
        return true;
    }
    if state.unit_count == 0 || state.firmware_opt_out || state.incomplete {
        return false;
    }

    let count = state.unit_count.min(MAX_DRHD_UNITS);
    let mut attempted = 0usize;
    let mut failed = false;
    for index in 0..count {
        let mut unit = state.units[index];
        if !unit.active || unit.enabled {
            continue;
        }
        let Some(base) = usize::try_from(unit.reg_base).ok() else {
            failed = true;
            continue;
        };
        if base < PAGE_SIZE || unit.reg_base & 0xFFF != 0 || !range_is_mapped(base, PAGE_SIZE) {
            failed = true;
            continue;
        }
        attempted += 1;
        if !unsafe { enable_unit(&mut unit) } {
            failed = true;
        }
        state.units[index] = unit;
    }

    let all_enabled = units(state).iter().all(|unit| !unit.active || unit.enabled);
    if attempted == 0 || failed || !all_enabled {
        // Never leave a partially programmed state behind.
        for index in 0..count {
            if state.units[index].enabled {
                let mut unit = state.units[index];
                unsafe { disable_unit(&mut unit) };
                state.units[index] = unit;
            }
        }
        return false;
    }
    state.prepared = true;
    true
}

/// Enables DMA translation on every prepared DRHD unit.
///
/// Only call this once every DMA master has a context entry: a master without
/// one can no longer reach memory.  [`enable_identity_translation`] performs
/// the attachment first and is the preferred activation path.
pub fn enable_translation() -> bool {
    let mut state = IOMMU.lock();
    if !enable_translation_locked(&mut state) {
        drop(state);
        crate::drivers::serial::println(
            "VT-d: failed to enable translation; DMA remapping not enforced",
        );
        return false;
    }
    drop(state);
    crate::drivers::serial::println("VT-d: DMA remapping enabled (register-based invalidation)");
    true
}

fn enable_translation_locked(state: &mut IommuState) -> bool {
    if state.enforced {
        return true;
    }
    if !state.prepared {
        return false;
    }
    let count = state.unit_count.min(MAX_DRHD_UNITS);
    let mut turned_on = [false; MAX_DRHD_UNITS];
    let mut ok = true;
    for index in 0..count {
        let mut unit = state.units[index];
        if !unit.active || !unit.enabled {
            continue;
        }
        if unsafe { turn_on_unit(&mut unit) } {
            turned_on[index] = true;
            state.units[index] = unit;
        } else {
            state.units[index] = unit;
            ok = false;
            break;
        }
    }
    if !ok {
        // Return to the translation-off state on units just enabled.
        for index in 0..count {
            if turned_on[index] {
                let mut unit = state.units[index];
                unsafe { turn_off_unit(&mut unit) };
                state.units[index] = unit;
            }
        }
        return false;
    }
    state.enforced = true;
    true
}

/// Allocates a new DMA domain (DID) with an empty second-level page table.
pub fn create_domain() -> Option<u16> {
    let mut state = IOMMU.lock();
    let unit = first_enabled_unit(&state)?;
    let max = max_did(&unit);
    let mut candidate = 2u32;
    let did = loop {
        if candidate > u32::from(max) {
            return None;
        }
        if domain_index(&state, candidate as u16).is_none() {
            break candidate as u16;
        }
        candidate += 1;
    };
    let index = create_domain_with_did_locked(&mut state, did)?;
    Some(state.domains[index].did)
}

/// Attaches `bdf` to `domain`, creating the domain (and its page table)
/// when it does not exist yet.  Requires [`init`] to have succeeded; it may
/// run before translation is enabled so the identity path can attach every
/// device first.
pub fn attach_device(bdf: (u8, u8, u8), domain: u16) -> bool {
    let (bus, slot, func) = bdf;
    if slot >= 32 || func >= 8 {
        return false;
    }
    let mut state = IOMMU.lock();
    if !state.prepared && !state.enforced {
        return false;
    }
    attach_locked(&mut state, (bus, slot, func), domain)
}

/// Maps `[iova, iova+size)` to `[phys, phys+size)` in `domain`.
///
/// Uses 2 MiB pages when both ranges are aligned, 4 KiB pages otherwise.
pub fn map_dma(domain: u16, iova: u64, phys: u64, size: u64, writable: bool) -> bool {
    let state = IOMMU.lock();
    let Some(index) = domain_index(&state, domain) else {
        return false;
    };
    let Some(unit) = first_enabled_unit(&state) else {
        return false;
    };
    let dom = state.domains[index];
    if validate_range(&dom, iova, Some(phys), size).is_err() {
        return false;
    }
    if map_span(&unit, &dom, iova, phys, size, writable).is_err() {
        return false;
    }
    if !flush_domain_iotlb(&state, dom.did) {
        let _ = unmap_span(&unit, &dom, iova, size);
        return false;
    }
    true
}

/// Removes every mapping in `[iova, iova+size)` from `domain`.
///
/// The whole range must be mapped; partially mapped ranges are rejected
/// before anything is torn down.
pub fn unmap_dma(domain: u16, iova: u64, size: u64) -> bool {
    let state = IOMMU.lock();
    let Some(index) = domain_index(&state, domain) else {
        return false;
    };
    let Some(unit) = first_enabled_unit(&state) else {
        return false;
    };
    let dom = state.domains[index];
    if validate_range(&dom, iova, None, size).is_err() {
        return false;
    }
    // Pre-validate the whole range so a bad request cannot tear down a
    // prefix. Super pages advance by their own size.
    let mut done = 0u64;
    while done < size {
        let current = iova + done;
        let remaining = size - done;
        let Some(path) = lookup_path(&dom, current) else {
            return false;
        };
        let step = match path.leaf_level {
            1 => PAGE_SIZE as u64,
            2 => {
                if current & (SUPER_2M - 1) == 0 && remaining >= SUPER_2M {
                    SUPER_2M
                } else {
                    PAGE_SIZE as u64
                }
            }
            3 => {
                if current & (SUPER_1G - 1) == 0 && remaining >= SUPER_1G {
                    SUPER_1G
                } else {
                    return false;
                }
            }
            _ => return false,
        };
        done += step;
    }
    if unmap_span(&unit, &dom, iova, size).is_err() {
        return false;
    }
    flush_domain_iotlb(&state, dom.did)
}

/// True only after translation was enabled on every DRHD unit.
pub fn is_enforced() -> bool {
    let state = IOMMU.lock();
    is_enforced_locked(&state)
}

/// Upper bound of the physical window covered by the identity domain.
/// It matches the PMM's managed range so every coherent DMA buffer is
/// reachable once translation is on.
pub const IDENTITY_DMA_LIMIT: u64 = MAX_PHYS_ADDR as u64;

/// Granularity used while populating the identity domain: large enough for
/// 2 MiB super pages, small enough to keep each locked step bounded.
const IDENTITY_MAP_CHUNK: u64 = 1 << 30;

/// Serializes identity-domain setup with itself.
static IDENTITY_LOCK: Spinlock<()> = Spinlock::new(());

fn ensure_identity_domain() -> Option<u16> {
    {
        let state = IOMMU.lock();
        if state.identity_domain != 0 && domain_index(&state, state.identity_domain).is_some() {
            return Some(state.identity_domain);
        }
    }
    let did = create_domain()?;
    let mut state = IOMMU.lock();
    state.identity_domain = did;
    Some(did)
}

fn map_identity_window(domain: u16) -> bool {
    let limit = (crate::mm::pmm::managed_limit() as u64).min(IDENTITY_DMA_LIMIT);
    let mut offset = 0u64;
    while offset < limit {
        let remaining = limit - offset;
        let chunk = remaining.min(IDENTITY_MAP_CHUNK);
        if !map_dma(domain, offset, offset, chunk, true) {
            return false;
        }
        offset += chunk;
    }
    true
}

fn attach_all_pci(domain: u16) -> bool {
    let mut ok = true;
    crate::drivers::pci::for_each_device(|dev| {
        if !ok {
            return;
        }
        if !attach_device((dev.bus, dev.slot, dev.func), domain) {
            ok = false;
            crate::drivers::serial::print("VT-d: failed to attach PCI device ");
            crate::drivers::serial::print_u64(u64::from(dev.bus));
            crate::drivers::serial::print(":");
            crate::drivers::serial::print_u64(u64::from(dev.slot));
            crate::drivers::serial::print(".");
            crate::drivers::serial::print_u64(u64::from(dev.func));
            crate::drivers::serial::println("; translation stays off");
        }
    });
    ok
}

/// Safe VT-d activation: attaches every enumerated PCI function to one
/// shared identity domain that maps all PMM-managed memory (0..4 GiB), and
/// only then enables translation.
///
/// Call after `pci::init` and before any driver performs DMA (and before
/// [`enable_translation`]).  If translation is somehow already on, context
/// entries are rewritten one device at a time while DMA may be in flight.
/// On any failure translation is left off and false is returned.  Repeated
/// successful calls are idempotent.
pub fn enable_identity_translation() -> bool {
    let _serialize = IDENTITY_LOCK.lock();
    {
        let state = IOMMU.lock();
        if state.identity_active {
            return true;
        }
    }
    if !init() {
        return false;
    }
    let Some(domain) = ensure_identity_domain() else {
        crate::drivers::serial::println("VT-d: no DMA domain available; translation stays off");
        return false;
    };
    if !map_identity_window(domain) {
        crate::drivers::serial::println(
            "VT-d: identity window mapping failed; translation stays off",
        );
        return false;
    }
    if !attach_all_pci(domain) {
        return false;
    }
    if !enable_translation() {
        return false;
    }
    let mut state = IOMMU.lock();
    state.identity_active = true;
    true
}

/// Diagnostics for the DMA isolation state.
///
/// `"enforced"` means translation is on with per-device domains,
/// `"identity"` means translation is on but every device shares the identity
/// domain (no isolation between devices), and `"off"` means translation is
/// not enabled.
pub fn isolation_status() -> &'static str {
    let state = IOMMU.lock();
    if !state.enforced {
        "off"
    } else if state.identity_active {
        "identity"
    } else {
        "enforced"
    }
}

fn validate_range(
    domain: &DomainState,
    iova: u64,
    phys: Option<u64>,
    size: u64,
) -> Result<(), &'static str> {
    if !domain.active || domain.root_phys == 0 || domain.levels < 3 {
        return Err("VT-d domain is not usable");
    }
    if size == 0 || size % PAGE_SIZE as u64 != 0 || iova % PAGE_SIZE as u64 != 0 {
        return Err("VT-d range must be a non-empty multiple of 4 KiB");
    }
    let end = iova.checked_add(size).ok_or("VT-d IOVA range overflows")?;
    if end > domain.addr_limit {
        return Err("VT-d IOVA range exceeds the domain address width");
    }
    if let Some(paddr) = phys {
        if paddr % PAGE_SIZE as u64 != 0 {
            return Err("VT-d physical range is not page aligned");
        }
        let pend = paddr
            .checked_add(size)
            .ok_or("VT-d physical range overflows")?;
        if pend > domain.phys_limit {
            return Err("VT-d physical range exceeds the host address width");
        }
    }
    Ok(())
}

fn map_span(
    unit: &DrhdUnit,
    domain: &DomainState,
    iova: u64,
    phys: u64,
    size: u64,
    writable: bool,
) -> Result<(), &'static str> {
    let mut done = 0u64;
    while done < size {
        let current_iova = iova + done;
        let current_phys = phys + done;
        let remaining = size - done;
        let result = if remaining >= SUPER_2M
            && current_iova & (SUPER_2M - 1) == 0
            && current_phys & (SUPER_2M - 1) == 0
        {
            match map_2m(unit, domain, current_iova, current_phys, writable) {
                Ok(()) => Ok(SUPER_2M),
                Err(_) => {
                    map_4k(unit, domain, current_iova, current_phys, writable).map(|()| 0x1000)
                }
            }
        } else {
            map_4k(unit, domain, current_iova, current_phys, writable).map(|()| 0x1000)
        };
        match result {
            Ok(step) => done += step,
            Err(error) => {
                if done > 0 {
                    let _ = unmap_span(unit, domain, iova, done);
                }
                return Err(error);
            }
        }
    }
    Ok(())
}

fn map_4k(
    unit: &DrhdUnit,
    domain: &DomainState,
    iova: u64,
    phys: u64,
    writable: bool,
) -> Result<(), &'static str> {
    let mut table = domain.root_phys;
    let mut level = domain.levels;
    while level > 1 {
        let index = level_index(iova, level);
        let entry = unsafe { entry_ptr(table, index) };
        let mut value = unsafe { core::ptr::read_volatile(entry) };
        if value & (SL_READ | SL_WRITE) == 0 {
            let frame = alloc_table(unit).ok_or("Out of memory for VT-d page table")?;
            value = frame as u64 | SL_READ | SL_WRITE;
            unsafe { core::ptr::write_volatile(entry, value) };
            fence(Ordering::SeqCst);
            flush_entry(unit, entry);
        } else if value & SL_SUPER != 0 {
            if level == 2 {
                unsafe { split_2m(unit, table, index, value)? };
                value = unsafe { core::ptr::read_volatile(entry) };
            } else {
                return Err("Cannot map under a 1 GiB VT-d page");
            }
        }
        let next = (value & SL_ADDR_MASK) as usize;
        if next == 0 || next % PAGE_SIZE != 0 || next >= MAX_PHYS_ADDR {
            return Err("Corrupt VT-d page table entry");
        }
        table = next;
        level -= 1;
    }
    let index = level_index(iova, 1);
    let entry = unsafe { entry_ptr(table, index) };
    let mut value = (phys & SL_ADDR_MASK) | SL_READ;
    if writable {
        value |= SL_WRITE;
    }
    unsafe { core::ptr::write_volatile(entry, value) };
    fence(Ordering::SeqCst);
    flush_entry(unit, entry);
    Ok(())
}

fn map_2m(
    unit: &DrhdUnit,
    domain: &DomainState,
    iova: u64,
    phys: u64,
    writable: bool,
) -> Result<(), &'static str> {
    if domain.levels < 3 {
        return Err("VT-d domain does not support 2 MiB pages");
    }
    let mut table = domain.root_phys;
    let mut level = domain.levels;
    while level > 2 {
        let index = level_index(iova, level);
        let entry = unsafe { entry_ptr(table, index) };
        let mut value = unsafe { core::ptr::read_volatile(entry) };
        if value & (SL_READ | SL_WRITE) == 0 {
            let frame = alloc_table(unit).ok_or("Out of memory for VT-d page table")?;
            value = frame as u64 | SL_READ | SL_WRITE;
            unsafe { core::ptr::write_volatile(entry, value) };
            fence(Ordering::SeqCst);
            flush_entry(unit, entry);
        } else if value & SL_SUPER != 0 {
            return Err("Cannot map under a 1 GiB VT-d page");
        }
        let next = (value & SL_ADDR_MASK) as usize;
        if next == 0 || next % PAGE_SIZE != 0 || next >= MAX_PHYS_ADDR {
            return Err("Corrupt VT-d page table entry");
        }
        table = next;
        level -= 1;
    }
    let index = level_index(iova, 2);
    let entry = unsafe { entry_ptr(table, index) };
    let existing = unsafe { core::ptr::read_volatile(entry) };
    if existing & (SL_READ | SL_WRITE) != 0 && existing & SL_SUPER == 0 {
        // A 4 KiB page table already covers this slot; fall back to 4 KiB.
        return Err("VT-d 2 MiB slot already mapped with 4 KiB pages");
    }
    let mut value = (phys & SL_2M_MASK) | SL_READ | SL_SUPER;
    if writable {
        value |= SL_WRITE;
    }
    unsafe { core::ptr::write_volatile(entry, value) };
    fence(Ordering::SeqCst);
    flush_entry(unit, entry);
    Ok(())
}

unsafe fn split_2m(
    unit: &DrhdUnit,
    pd_phys: usize,
    index: usize,
    huge: u64,
) -> Result<(), &'static str> {
    if pd_phys == 0 {
        return Err("Missing VT-d page directory");
    }
    let frame = alloc_table(unit).ok_or("Out of memory splitting VT-d 2 MiB page")?;
    let base = huge & SL_2M_MASK;
    let flags = huge & (SL_READ | SL_WRITE);
    for i in 0..512u64 {
        core::ptr::write_volatile(
            entry_ptr(frame, i as usize),
            base + i * PAGE_SIZE as u64 | flags,
        );
    }
    fence(Ordering::SeqCst);
    flush_table_cache(unit, frame, PAGE_SIZE);
    core::ptr::write_volatile(entry_ptr(pd_phys, index), frame as u64 | SL_READ | SL_WRITE);
    fence(Ordering::SeqCst);
    flush_entry(unit, entry_ptr(pd_phys, index));
    Ok(())
}

struct LeafPath {
    tables: [usize; MAX_LEVELS + 1],
    indices: [usize; MAX_LEVELS + 1],
    leaf_level: u8,
    value: u64,
}

fn lookup_path(domain: &DomainState, iova: u64) -> Option<LeafPath> {
    if domain.root_phys == 0 || domain.levels < 2 || usize::from(domain.levels) > MAX_LEVELS {
        return None;
    }
    let mut path = LeafPath {
        tables: [0; MAX_LEVELS + 1],
        indices: [0; MAX_LEVELS + 1],
        leaf_level: 0,
        value: 0,
    };
    let mut table = domain.root_phys;
    let mut level = domain.levels;
    loop {
        let index = level_index(iova, level);
        let value = unsafe { core::ptr::read_volatile(entry_ptr(table, index)) };
        path.tables[level as usize] = table;
        path.indices[level as usize] = index;
        if value & (SL_READ | SL_WRITE) == 0 {
            return None;
        }
        if level == 1 || value & SL_SUPER != 0 {
            path.leaf_level = level;
            path.value = value;
            return Some(path);
        }
        let next = (value & SL_ADDR_MASK) as usize;
        if next == 0 || next % PAGE_SIZE != 0 || next >= MAX_PHYS_ADDR {
            return None;
        }
        table = next;
        level -= 1;
    }
}

unsafe fn clear_entry(unit: &DrhdUnit, path: &LeafPath, level: u8) {
    let table = path.tables[level as usize];
    let index = path.indices[level as usize];
    if table != 0 {
        let entry = entry_ptr(table, index);
        core::ptr::write_volatile(entry, 0);
        fence(Ordering::SeqCst);
        flush_entry(unit, entry);
    }
}

/// Frees now-empty lower-level tables after a leaf was cleared.
unsafe fn reclaim_path(unit: &DrhdUnit, domain: &DomainState, path: &LeafPath) {
    let mut level = u32::from(path.leaf_level);
    while level < u32::from(domain.levels) {
        let table = path.tables[level as usize];
        if table == 0 {
            break;
        }
        let empty = (0..512).all(|i| core::ptr::read_volatile(entry_ptr(table, i)) == 0);
        if !empty {
            break;
        }
        let parent = path.tables[(level + 1) as usize];
        let index = path.indices[(level + 1) as usize];
        if parent == 0 {
            break;
        }
        let entry = entry_ptr(parent, index);
        core::ptr::write_volatile(entry, 0);
        fence(Ordering::SeqCst);
        flush_entry(unit, entry);
        let _ = free_frame(table);
        level += 1;
    }
}

fn unmap_span(
    unit: &DrhdUnit,
    domain: &DomainState,
    iova: u64,
    size: u64,
) -> Result<(), &'static str> {
    let mut done = 0u64;
    while done < size {
        let current = iova + done;
        let Some(path) = lookup_path(domain, current) else {
            return Err("VT-d mapping is not present");
        };
        match path.leaf_level {
            1 => {
                unsafe {
                    clear_entry(unit, &path, 1);
                    reclaim_path(unit, domain, &path);
                }
                done += PAGE_SIZE as u64;
            }
            2 => {
                if current & (SUPER_2M - 1) == 0 && size - done >= SUPER_2M {
                    unsafe {
                        clear_entry(unit, &path, 2);
                        reclaim_path(unit, domain, &path);
                    }
                    done += SUPER_2M;
                } else {
                    unsafe { split_2m(unit, path.tables[2], path.indices[2], path.value)? };
                    // Retry the same address; it is now covered by 4 KiB entries.
                }
            }
            3 => {
                if current & (SUPER_1G - 1) == 0 && size - done >= SUPER_1G {
                    unsafe {
                        clear_entry(unit, &path, 3);
                        reclaim_path(unit, domain, &path);
                    }
                    done += SUPER_1G;
                } else {
                    return Err("Cannot partially unmap a 1 GiB VT-d page");
                }
            }
            _ => return Err("Invalid VT-d super page level"),
        }
    }
    Ok(())
}

/// Result of [`assign_device_domain`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DomainAssignment {
    /// True when VT-d translation is enabled on the hardware and the
    /// device's context entry was programmed (see [`is_enforced`]).
    pub enforced: bool,
    /// True when a segment-0 DRHD unit has INCLUDE_PCI_ALL and therefore
    /// owns this device.  False means coverage would depend on DMAR device
    /// scope entries, which this parser does not match.
    pub covered: bool,
}

/// Records `bus:slot.func` under `domain_id` and, once [`init`] succeeded,
/// programs its context entry.
pub fn assign_device_domain(
    bus: u8,
    slot: u8,
    func: u8,
    domain_id: u16,
) -> Result<DomainAssignment, &'static str> {
    if slot >= 32 || func >= 8 {
        return Err("Invalid PCI device address");
    }
    let mut state = IOMMU.lock();
    if state.unit_count == 0 {
        return Err("No IOMMU DRHD hardware unit detected");
    }
    let covered = units(&state)
        .iter()
        .find(|unit| unit.active && unit.segment == 0)
        .map(|unit| unit.flags & DRHD_INCLUDE_PCI_ALL != 0)
        .ok_or("No IOMMU DRHD hardware unit for PCI segment 0")?;
    let enforced = is_enforced_locked(&state);
    if enforced {
        if !attach_locked(&mut state, (bus, slot, func), domain_id) {
            return Err("VT-d context entry programming failed");
        }
    } else {
        let index =
            binding_slot(&state, bus, slot, func).ok_or("IOMMU device binding table full")?;
        state.bindings[index] = DeviceDomainBinding {
            active: true,
            bus,
            slot,
            func,
            domain_id,
        };
    }
    Ok(DomainAssignment { enforced, covered })
}
