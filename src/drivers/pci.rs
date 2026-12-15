use crate::arch::x86_64::io::{inl, outl};
use crate::sync::Spinlock;

const PCI_CONFIG_ADDRESS: u16 = 0xCF8;
const PCI_CONFIG_DATA: u16 = 0xCFC;

#[derive(Copy, Clone, Default)]
pub struct PciDevice {
    pub bus: u8,
    pub slot: u8,
    pub func: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class_id: u8,
    pub subclass_id: u8,
    pub prog_if: u8,
    pub bar0: u32,
    pub bar1: u32,
    pub bar2: u32,
    pub bar3: u32,
    pub bar4: u32,
    pub bar5: u32,
    pub irq_line: u8,
}

impl PciDevice {
    pub fn vendor_name(&self) -> &'static str {
        match self.vendor_id {
            0x1002 => "AMD",
            0x10de => "NVIDIA",
            0x10ec => "Realtek",
            0x1234 | 0x1b36 => "QEMU",
            0x8086 => "Intel",
            _ => "",
        }
    }

    pub fn model_name(&self) -> &'static str {
        match (self.vendor_id, self.device_id) {
            (0x8086, 0x100e) => "82540EM Gigabit Ethernet",
            (0x8086, 0x1237) => "440FX Host Bridge",
            (0x8086, 0x2668) => "ICH6 High Definition Audio",
            (0x8086, 0x2918) => "ICH9 LPC Bridge",
            (0x8086, 0x2922) => "ICH9 SATA AHCI Controller",
            (0x8086, 0x2930) => "ICH9 SMBus Controller",
            (0x8086, 0x29c0) => "Q35 Host Bridge",
            (0x8086, 0x46a6) => "Alder Lake-P Iris Xe Graphics",
            (0x8086, 0x7000) => "PIIX3 PCI-to-ISA Bridge",
            (0x8086, 0x7010) => "PIIX3 IDE Controller",
            (0x8086, 0x7113) => "PIIX4 ACPI Controller",
            (0x10ec, 0x8139) => "RTL8139 Fast Ethernet",
            (0x1234, 0x1111) => "Standard VGA (Bochs VBE)",
            (0x1b36, 0x000d) => "xHCI USB Controller",
            _ => self.class_name(),
        }
    }

    fn class_name(&self) -> &'static str {
        match (self.class_id, self.subclass_id, self.prog_if) {
            (0x01, 0x01, _) => "IDE Controller",
            (0x01, 0x06, 0x01) => "SATA AHCI Controller",
            (0x01, 0x08, 0x02) => "NVMe Controller",
            (0x01, _, _) => "Mass Storage Controller",
            (0x02, 0x00, _) => "Ethernet Controller",
            (0x02, _, _) => "Network Controller",
            (0x03, 0x00, _) => "VGA Controller",
            (0x03, _, _) => "Display Controller",
            (0x04, 0x03, _) => "High Definition Audio",
            (0x04, _, _) => "Multimedia Controller",
            (0x06, 0x00, _) => "Host Bridge",
            (0x06, 0x01, _) => "ISA Bridge",
            (0x06, 0x04, _) => "PCI Bridge",
            (0x06, _, _) => "Bridge Device",
            (0x0c, 0x03, 0x30) => "xHCI USB Controller",
            (0x0c, 0x03, _) => "USB Controller",
            (0x0c, 0x05, _) => "SMBus Controller",
            (0x0c, _, _) => "Serial Bus Controller",
            _ => "PCI Device",
        }
    }

    pub fn print_inventory_line(&self) {
        let vendor = self.vendor_name();
        crate::kprintln!(
            "  {:02x}:{:02x}.{}  {}{}{} [{:04x}:{:04x}]",
            self.bus,
            self.slot,
            self.func,
            vendor,
            if vendor.is_empty() { "" } else { " " },
            self.model_name(),
            self.vendor_id,
            self.device_id
        );
    }

    /// Returns the full 64-bit physical address for memory BAR `index` (`0..=5`),
    /// combining BAR[index + 1] when the BAR encodes a 64-bit MMIO type (`0x04`).
    pub fn bar_addr_64(&self, index: usize) -> u64 {
        let bars = [self.bar0, self.bar1, self.bar2, self.bar3, self.bar4, self.bar5];
        if index >= bars.len() {
            return 0;
        }
        let low = bars[index];
        if (low & 0x01) != 0 {
            return u64::from(low & !0x03);
        }
        let base = u64::from(low & !0x0F);
        if (low & 0x06) == 0x04 && index + 1 < bars.len() {
            base | (u64::from(bars[index + 1]) << 32)
        } else {
            base
        }
    }
}

struct PciState {
    devices: [PciDevice; 32],
    count: usize,
}

static PCI_STATE: Spinlock<PciState> = Spinlock::new(PciState {
    devices: [PciDevice {
        bus: 0,
        slot: 0,
        func: 0,
        vendor_id: 0,
        device_id: 0,
        class_id: 0,
        subclass_id: 0,
        prog_if: 0,
        bar0: 0,
        bar1: 0,
        bar2: 0,
        bar3: 0,
        bar4: 0,
        bar5: 0,
        irq_line: 0,
    }; 32],
    count: 0,
});

pub fn read_config_u32(bus: u8, slot: u8, func: u8, offset: u8) -> u32 {
    let address = ((bus as u32) << 16)
        | ((slot as u32) << 11)
        | ((func as u32) << 8)
        | ((offset as u32) & 0xFC)
        | 0x80000000;
    unsafe {
        outl(PCI_CONFIG_ADDRESS, address);
        inl(PCI_CONFIG_DATA)
    }
}

pub fn write_config_u32(bus: u8, slot: u8, func: u8, offset: u8, val: u32) {
    let address = ((bus as u32) << 16)
        | ((slot as u32) << 11)
        | ((func as u32) << 8)
        | ((offset as u32) & 0xFC)
        | 0x80000000;
    unsafe {
        outl(PCI_CONFIG_ADDRESS, address);
        outl(PCI_CONFIG_DATA, val);
    }
}

pub fn enable_bus_mastering(bus: u8, slot: u8, func: u8) {
    let cmd = read_config_u32(bus, slot, func, 0x04);
    write_config_u32(bus, slot, func, 0x04, (cmd & 0xffff) | 0x07);
}

pub fn init() {
    let mut state = PCI_STATE.lock();
    state.count = 0;

    crate::drivers::serial::println("PCI: Scanning PCI Bus hierarchy...");

    for bus in 0..=8 {
        for slot in 0..32 {
            let first_id = read_config_u32(bus, slot, 0, 0);
            if matches!(first_id as u16, 0 | 0xffff) {
                continue;
            }
            let header = read_config_u32(bus, slot, 0, 0x0c);
            let functions = if header & (1 << 23) != 0 { 8 } else { 1 };
            for func in 0..functions {
                let id = if func == 0 {
                    first_id
                } else {
                    read_config_u32(bus, slot, func, 0)
                };
                let vendor = id as u16;
                if vendor == 0xffff || vendor == 0 {
                    continue;
                }
                let device = (id >> 16) as u16;
                let reg8 = read_config_u32(bus, slot, func, 8);
                let class_id = ((reg8 >> 24) & 0xFF) as u8;
                let subclass_id = ((reg8 >> 16) & 0xFF) as u8;
                let prog_if = ((reg8 >> 8) & 0xFF) as u8;

                let bar0 = read_config_u32(bus, slot, func, 0x10);
                let bar1 = read_config_u32(bus, slot, func, 0x14);
                let bar2 = read_config_u32(bus, slot, func, 0x18);
                let bar3 = read_config_u32(bus, slot, func, 0x1C);
                let bar4 = read_config_u32(bus, slot, func, 0x20);
                let bar5 = read_config_u32(bus, slot, func, 0x24);
                let reg3c = read_config_u32(bus, slot, func, 0x3C);
                let irq_line = (reg3c & 0xFF) as u8;

                let detected = PciDevice {
                    bus,
                    slot,
                    func,
                    vendor_id: vendor,
                    device_id: device,
                    class_id,
                    subclass_id,
                    prog_if,
                    bar0,
                    bar1,
                    bar2,
                    bar3,
                    bar4,
                    bar5,
                    irq_line,
                };
                if state.count < state.devices.len() {
                    let idx = state.count;
                    state.devices[idx] = detected;
                    state.count += 1;
                }

                detected.print_inventory_line();
            }
        }
    }
}

pub fn for_each_device<F: FnMut(&PciDevice)>(mut f: F) {
    // Snapshot under lock, invoke callback unlocked: callbacks may
    // probe loadable drivers that call find_device (PCI_STATE) —
    // holding the lock across the callback self-deadlocks.
    let (snapshot, count) = {
        let state = PCI_STATE.lock();
        (state.devices, state.count)
    };
    for i in 0..count {
        f(&snapshot[i]);
    }
}

pub fn find_device(vendor: u16, device: u16) -> Option<PciDevice> {
    let state = PCI_STATE.lock();
    for i in 0..state.count {
        if state.devices[i].vendor_id == vendor && state.devices[i].device_id == device {
            return Some(state.devices[i]);
        }
    }
    None
}

/// Transitions a PCI device between D0 (active) and D3hot (low-power sleep)
/// using the PCI Power Management Capability (Capability ID 0x01).
pub fn set_power_state(bus: u8, slot: u8, func: u8, d_state: u8) -> Result<(), &'static str> {
    if d_state > 3 || d_state == 1 || d_state == 2 {
        return Err("Unsupported PCI power state (use D0=0 or D3hot=3)");
    }
    let id_dword = read_config_u32(bus, slot, func, 0x00);
    if (id_dword & 0xFFFF) == 0xFFFF {
        return Err("PCI device not present");
    }
    let status = (read_config_u32(bus, slot, func, 0x04) >> 16) as u16;
    if (status & (1 << 4)) == 0 {
        return Err("PCI device does not expose Capabilities List");
    }
    let mut cap_ptr = (read_config_u32(bus, slot, func, 0x34) & 0xFC) as u8;
    for _ in 0..48 {
        if cap_ptr < 0x40 || cap_ptr > 0xF8 {
            break;
        }
        let cap_dword = read_config_u32(bus, slot, func, cap_ptr);
        let cap_id = (cap_dword & 0xFF) as u8;
        if cap_id == 0x01 {
            let pmcsr_off = cap_ptr + 4;
            let pmcsr = read_config_u32(bus, slot, func, pmcsr_off);
            let next = (pmcsr & !0x0003) | u32::from(d_state & 0x03);
            write_config_u32(bus, slot, func, pmcsr_off, next);
            let readback = (read_config_u32(bus, slot, func, pmcsr_off) & 0x03) as u8;
            if readback != (d_state & 0x03) {
                write_config_u32(bus, slot, func, pmcsr_off, pmcsr);
                return Err("PCI device failed power-state transition");
            }
            return Ok(());
        }
        let next_ptr = ((cap_dword >> 8) & 0xFC) as u8;
        if next_ptr == cap_ptr {
            break;
        }
        cap_ptr = next_ptr;
    }
    Err("PCI Power Management capability not found")
}
