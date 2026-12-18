//! Intel VT-d DMAR discovery and device-domain bookkeeping.
//!
//! This module does NOT program VT-d root/context entries or enable
//! translation, so it does not isolate devices.  [`assign_device_domain`]
//! records a binding and reports that explicitly through
//! [`DomainAssignment`]; callers must not treat it as hardware enforcement.

use crate::sync::Spinlock;

pub const MAX_DRHD_UNITS: usize = 4;
pub const MAX_IOMMU_BINDINGS: usize = 16;

/// DRHD flag bit 0: the unit covers every PCI device in its segment.
const DRHD_INCLUDE_PCI_ALL: u8 = 1;

#[derive(Copy, Clone)]
pub struct DrhdUnit {
    pub active: bool,
    pub flags: u8,
    pub segment: u16,
    pub reg_base: u64,
    pub root_table_phys: usize,
}

impl DrhdUnit {
    const EMPTY: Self = Self {
        active: false,
        flags: 0,
        segment: 0,
        reg_base: 0,
        root_table_phys: 0,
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

struct IommuState {
    units: [DrhdUnit; MAX_DRHD_UNITS],
    unit_count: usize,
    bindings: [DeviceDomainBinding; MAX_IOMMU_BINDINGS],
}

impl IommuState {
    const fn new() -> Self {
        Self {
            units: [DrhdUnit::EMPTY; MAX_DRHD_UNITS],
            unit_count: 0,
            bindings: [DeviceDomainBinding::EMPTY; MAX_IOMMU_BINDINGS],
        }
    }
}

static IOMMU: Spinlock<IommuState> = Spinlock::new(IommuState::new());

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

/// Parses the ACPI DMAR table (`"DMAR"`) to discover Intel VT-d DRHD units.
///
/// The table is only read when the firmware-provided address is actually
/// mapped in the current address space.
pub unsafe fn init_from_dmar(dmar_addr: Option<usize>) {
    let mut state = IOMMU.lock();
    state.unit_count = 0;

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
    let len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    if !(48..=256 * 1024).contains(&len) || addr.checked_add(len).is_none() {
        return;
    }
    if !range_is_mapped(addr, len) {
        return;
    }
    let table = core::slice::from_raw_parts(addr as *const u8, len);
    if table.iter().fold(0u8, |s, &b| s.wrapping_add(b)) != 0 {
        return;
    }

    let mut off = 48usize;
    while off + 4 <= table.len() {
        let rtype = u16::from_le_bytes(table[off..off + 2].try_into().unwrap());
        let rlen = u16::from_le_bytes(table[off + 2..off + 4].try_into().unwrap()) as usize;
        if rlen < 4 || off + rlen > table.len() {
            break;
        }
        // Type 0: DRHD (DMA Remapping Hardware Unit Definition)
        if rtype == 0 && rlen >= 16 && state.unit_count < MAX_DRHD_UNITS {
            let flags = table[off + 4];
            let segment = u16::from_le_bytes(table[off + 6..off + 8].try_into().unwrap());
            let reg_base = u64::from_le_bytes(table[off + 8..off + 16].try_into().unwrap());
            let idx = state.unit_count;
            state.units[idx] = DrhdUnit {
                active: true,
                flags,
                segment,
                reg_base,
                root_table_phys: 0,
            };
            state.unit_count += 1;
        }
        off += rlen;
    }
}

pub fn unit_count() -> usize {
    IOMMU.lock().unit_count
}

/// Result of [`assign_device_domain`].
///
/// This driver does not program VT-d root/context entries, second-level page
/// tables or invalidation, so a recorded binding is never enforcement.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DomainAssignment {
    /// Always false: the device is not isolated from DMA.
    pub enforced: bool,
    /// True when a segment-0 DRHD unit has INCLUDE_PCI_ALL and therefore
    /// owns this device.  False means coverage would depend on DMAR device
    /// scope entries, which this parser does not match.
    pub covered: bool,
}

/// Records `bus:slot.func` under `domain_id`.
///
/// The binding table is bookkeeping only: no VT-d translation structures are
/// written, so the returned status always reports `enforced == false`.
pub fn assign_device_domain(
    bus: u8,
    slot: u8,
    func: u8,
    domain_id: u16,
) -> Result<DomainAssignment, &'static str> {
    let mut state = IOMMU.lock();
    if state.unit_count == 0 {
        return Err("No IOMMU DRHD hardware unit detected");
    }
    // bus/slot/func only identify a device within PCI segment 0.
    let unit = state.units[..state.unit_count]
        .iter()
        .find(|unit| unit.active && unit.segment == 0)
        .ok_or("No IOMMU DRHD hardware unit for PCI segment 0")?;
    let covered = unit.flags & DRHD_INCLUDE_PCI_ALL != 0;
    let idx = state
        .bindings
        .iter()
        .position(|b| b.active && b.bus == bus && b.slot == slot && b.func == func)
        .or_else(|| state.bindings.iter().position(|b| !b.active))
        .ok_or("IOMMU device binding table full")?;
    state.bindings[idx] = DeviceDomainBinding {
        active: true,
        bus,
        slot,
        func,
        domain_id,
    };
    Ok(DomainAssignment {
        enforced: false,
        covered,
    })
}
