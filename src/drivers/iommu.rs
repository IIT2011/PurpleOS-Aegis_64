//! IOMMU Hardware Isolation (Intel VT-d DMAR Discovery & Device Domain Mapping)

use crate::sync::Spinlock;

pub const MAX_DRHD_UNITS: usize = 4;
pub const MAX_IOMMU_BINDINGS: usize = 16;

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

/// Parses ACPI DMAR table (`"DMAR"`) to discover Intel VT-d DRHD remapping units.
pub unsafe fn init_from_dmar(dmar_addr: Option<usize>) {
    let mut state = IOMMU.lock();
    state.unit_count = 0;

    let Some(addr) = dmar_addr else {
        return;
    };
    if !(0x1000..0xFE00_0000 - 48).contains(&addr) {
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

pub fn assign_device_domain(bus: u8, slot: u8, func: u8, domain_id: u16) -> Result<(), &'static str> {
    let mut state = IOMMU.lock();
    if state.unit_count == 0 {
        return Err("No IOMMU DRHD hardware unit detected");
    }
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
    Ok(())
}
