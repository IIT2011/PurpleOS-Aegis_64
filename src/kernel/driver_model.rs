//! Kernel bus/device model — Phase 0 of the driver expansion plan.
//!
//! Every discovered device gets a stable opaque `u32` handle (1-based) and
//! a `DeviceRecord`. APDRV ABI v3 modules receive this handle from the
//! loader and query it through the `dev_*` imports; no kernel structs cross
//! the module boundary.
//!
//! Currently only PCI devices are enumerated (the boot bus). USB/ACPI/I2C
//! buses plug into the same table when their host controllers load.

#[cfg(target_arch = "x86_64")]
use crate::drivers::pci::{self, PciDevice};
use crate::sync::Spinlock;

pub const BUS_PCI: u8 = 1;
pub const BUS_USB: u8 = 2;
pub const BUS_ACPI: u8 = 3;
pub const BUS_VIRTIO_MMIO: u8 = 4;
pub const BUS_I2C: u8 = 5;

pub const MAX_DEVICES: usize = 64;
pub const UNBOUND: u32 = u32::MAX;

#[derive(Copy, Clone)]
pub struct DeviceRecord {
    pub used: bool,
    pub bus: u8,
    pub vendor: u16,
    pub device: u16,
    pub class: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub pci_bus: u8,
    pub pci_slot: u8,
    pub pci_func: u8,
    pub irq_line: u8,
    /// True when a compiled-in boot-core path already owns this device
    /// (handoff-eligible). Populated by the boot-core storage units.
    pub boot_core: bool,
    /// Module registry slot index + 1 once bound, 0 when unbound.
    pub bound_module: u32,
}

impl DeviceRecord {
    pub const fn empty() -> Self {
        Self {
            used: false,
            bus: 0,
            vendor: 0,
            device: 0,
            class: 0,
            subclass: 0,
            prog_if: 0,
            pci_bus: 0,
            pci_slot: 0,
            pci_func: 0,
            irq_line: 0,
            boot_core: false,
            bound_module: 0,
        }
    }
}

struct DeviceTable {
    count: usize,
    enumerated: bool,
    devices: [DeviceRecord; MAX_DEVICES],
}

static DEVICES: Spinlock<DeviceTable> = Spinlock::new(DeviceTable {
    count: 0,
    enumerated: false,
    devices: [DeviceRecord::empty(); MAX_DEVICES],
});

/// Snapshot the PCI inventory into the device table. Called once after
/// `drivers::pci::init()` and before `apdrv::init()`.
pub fn init() {
    let mut table = DEVICES.lock();
    if table.enumerated {
        return;
    }
    table.enumerated = true;
    drop(table);
    #[cfg(target_arch = "x86_64")]
    pci::for_each_device(|dev| {
        register_pci(dev);
    });
    let count = DEVICES.lock().count;
    crate::drivers::serial::print("DRV: device model enumerated ");
    crate::drivers::serial::print_u64(count as u64);
    crate::drivers::serial::println(" device(s)");
}

#[cfg(target_arch = "x86_64")]
fn register_pci(dev: &PciDevice) {
    let mut table = DEVICES.lock();
    if table.count >= MAX_DEVICES {
        return;
    }
    let idx = table.count;
    table.devices[idx] = DeviceRecord {
        used: true,
        bus: BUS_PCI,
        vendor: dev.vendor_id,
        device: dev.device_id,
        class: dev.class_id,
        subclass: dev.subclass_id,
        prog_if: dev.prog_if,
        pci_bus: dev.bus,
        pci_slot: dev.slot,
        pci_func: dev.func,
        irq_line: dev.irq_line,
        boot_core: false,
        bound_module: 0,
    };
    table.count += 1;
}

/// Number of registered devices.
pub fn count() -> usize {
    DEVICES.lock().count
}

/// Run `f` on the record for `handle` (1-based). Returns `None` for an
/// invalid handle. The table lock is held while `f` runs, so `f` must not
/// call back into the driver model.
pub fn with_device<R>(handle: u32, f: impl FnOnce(&DeviceRecord) -> R) -> Option<R> {
    if handle == 0 {
        return None;
    }
    let idx = (handle - 1) as usize;
    let table = DEVICES.lock();
    if idx < table.count && table.devices[idx].used {
        Some(f(&table.devices[idx]))
    } else {
        None
    }
}

/// Mark a device bound to module registry slot `module_slot`. Fails if the
/// device is already owned by another module.
pub fn bind_device(handle: u32, module_slot: u32) -> bool {
    if handle == 0 {
        return false;
    }
    let idx = (handle - 1) as usize;
    let mut table = DEVICES.lock();
    if idx >= table.count || !table.devices[idx].used || table.devices[idx].bound_module != 0 {
        return false;
    }
    table.devices[idx].bound_module = module_slot + 1;
    true
}

/// Atomically take over a boot-core device: only allowed when the record
/// is flagged `boot_core` and not already bound to another module.
pub fn takeover_device(handle: u32, module_slot: u32) -> bool {
    if handle == 0 {
        return false;
    }
    let idx = (handle - 1) as usize;
    let mut table = DEVICES.lock();
    if idx >= table.count || !table.devices[idx].used {
        return false;
    }
    let dev = &mut table.devices[idx];
    if !dev.boot_core || dev.bound_module != 0 {
        return false;
    }
    dev.boot_core = false;
    dev.bound_module = module_slot + 1;
    true
}

/// True if the device already has a bound module.
pub fn is_bound(handle: u32) -> bool {
    with_device(handle, |d| d.bound_module != 0).unwrap_or(false)
}

/// Iterate over a snapshot of unbound device handles/records.
pub fn for_each_unbound<F: FnMut(u32, DeviceRecord)>(mut f: F) {
    let (snapshot, count) = {
        let table = DEVICES.lock();
        (table.devices, table.count)
    };
    for idx in 0..count {
        let rec = snapshot[idx];
        if rec.used && rec.bound_module == 0 {
            f((idx + 1) as u32, rec);
        }
    }
}

/// Iterate over a snapshot of every device handle/record.
pub fn for_each<F: FnMut(u32, DeviceRecord)>(mut f: F) {
    let (snapshot, count) = {
        let table = DEVICES.lock();
        (table.devices, table.count)
    };
    for idx in 0..count {
        let rec = snapshot[idx];
        if rec.used {
            f((idx + 1) as u32, rec);
        }
    }
}

/// Iterate over a snapshot of PCI device handles and their locations
/// (bus, slot, function).  Other device buses are skipped.
pub fn for_each_pci<F: FnMut(u32, u8, u8, u8)>(mut f: F) {
    for_each(|handle, rec| {
        if rec.bus == BUS_PCI {
            f(handle, rec.pci_bus, rec.pci_slot, rec.pci_func);
        }
    });
}

/// Resolve a handle to a packed PCI location (bus<<16 | slot<<8 | func).
pub fn pci_loc(handle: u32) -> Option<(u8, u8, u8)> {
    with_device(handle, |d| {
        if d.bus == BUS_PCI {
            Some((d.pci_bus, d.pci_slot, d.pci_func))
        } else {
            None
        }
    })
    .flatten()
}

pub fn set_boot_core(handle: u32, value: bool) {
    if handle == 0 {
        return;
    }
    let idx = (handle - 1) as usize;
    let mut table = DEVICES.lock();
    if idx < table.count && table.devices[idx].used {
        table.devices[idx].boot_core = value;
    }
}

// ---- Stable C imports for ABI v3 modules -------------------------------

/// `dev_get_loc(handle) -> u32`: packed PCI location
/// (bus<<16 | slot<<8 | func) or 0 for non-PCI/invalid handles.
pub extern "C" fn driver_dev_get_loc(handle: u32) -> u32 {
    match with_device(handle, |d| {
        if d.bus == BUS_PCI {
            ((d.pci_bus as u32) << 16) | ((d.pci_slot as u32) << 8) | d.pci_func as u32
        } else {
            0
        }
    }) {
        Some(v) => v,
        None => 0,
    }
}

/// `dev_get_id(handle, out: *mut u32) -> i32`: writes four words:
/// `[0] vendor | device<<16`, `[1] class<<16 | subclass<<8 | prog_if`,
/// `[2] irq_line`, `[3] bus kind`.
pub extern "C" fn driver_dev_get_id(handle: u32, out: *mut u32) -> i32 {
    if out.is_null() {
        return -22;
    }
    let wrote = with_device(handle, |d| unsafe {
        out.write((d.vendor as u32) | ((d.device as u32) << 16));
        out.add(1)
            .write(((d.class as u32) << 16) | ((d.subclass as u32) << 8) | d.prog_if as u32);
        out.add(2).write(d.irq_line as u32);
        out.add(3).write(d.bus as u32);
    });
    if wrote.is_some() {
        0
    } else {
        -22
    }
}

/// `dev_get_bar(handle, idx, out: *mut u64) -> i32`: resolves a PCI BAR.
/// Returns 0 for an MMIO BAR, 1 for an I/O BAR, negative on error.
pub extern "C" fn driver_dev_get_bar(handle: u32, idx: u32, out: *mut u64) -> i32 {
    if out.is_null() || idx > 5 {
        return -22;
    }
    #[cfg(target_arch = "x86_64")]
    {
        let Some((bus, slot, func)) = pci_loc(handle) else {
            return -19;
        };
        let offset = (0x10 + idx * 4) as u8;
        let low = pci::read_config_u32(bus, slot, func, offset);
        if low == 0 || low == 0xFFFF_FFFF {
            return -19;
        }
        if (low & 1) != 0 {
            // I/O port BAR.
            unsafe { out.write((low & !3) as u64) };
            return 1;
        }
        let kind = (low >> 1) & 3;
        let addr = if kind == 2 && idx < 5 {
            let high = pci::read_config_u32(bus, slot, func, offset + 4);
            ((high as u64) << 32) | ((low & !0xF) as u64)
        } else {
            (low & !0xF) as u64
        };
        if addr == 0 {
            return -19;
        }
        unsafe { out.write(addr) };
        0
    }
    #[cfg(target_arch = "aarch64")]
    {
        // No PCI host bridge driver is bound on ARM64 yet.
        let _ = handle;
        -19
    }
}
