//! Intel I225 / I226 2.5GbE PCIe Ethernet controller (`igc`) foundation.
//!
//! Probes modern Intel Foxville (I225/I226) controllers, maps BAR0 MMIO,
//! reads the hardware MAC from `RAL0`/`RAH0`, checks link status via `STATUS`,
//! and registers the adapter with PurpleDetect. Full TX/RX DMA descriptor rings
//! are not yet enabled without live I225/I226 hardware for verification.

use crate::drivers::pci::{enable_bus_mastering, find_device, PciDevice};
use crate::drivers::purple_detect::{self, DeviceCategory, DeviceState};
use crate::drivers::serial;
use crate::mm::vmm;
use crate::sync::Spinlock;

pub const INTEL_VENDOR: u16 = 0x8086;

const SUPPORTED_DEVICES: &[(u16, &str)] = &[
    (0x15F2, "Intel I225-LM 2.5GbE"),
    (0x15F3, "Intel I225-V 2.5GbE"),
    (0x125B, "Intel I226-LM 2.5GbE"),
    (0x125C, "Intel I226-V 2.5GbE"),
    (0x125D, "Intel I226-IT 2.5GbE"),
    (0x5502, "Intel I225-LMvP 2.5GbE"),
    (0x3100, "Killer E3100G 2.5GbE (I225)"),
    (0x3101, "Killer E3100 2.5GbE (I225)"),
];

const MMIO_SIZE: usize = 128 * 1024;
const REG_CTRL: usize = 0x0000;
const REG_STATUS: usize = 0x0008;
const REG_IMC: usize = 0x00D8;
const REG_RAL0: usize = 0x5400;
const REG_RAH0: usize = 0x5404;

const CTRL_RST: u32 = 0x0400_0000;
const STATUS_LU: u32 = 0x0000_0002;
const RESET_POLL_LIMIT: u32 = 100_000;

struct IgcState {
    detected: bool,
    mmio: usize,
    mac: [u8; 6],
    device_id: u16,
}

static IGC: Spinlock<IgcState> = Spinlock::new(IgcState {
    detected: false,
    mmio: 0,
    mac: [0; 6],
    device_id: 0,
});

#[inline]
unsafe fn read32(mmio: usize, off: usize) -> u32 {
    ((mmio + off) as *const u32).read_volatile()
}

#[inline]
unsafe fn write32(mmio: usize, off: usize, val: u32) {
    ((mmio + off) as *mut u32).write_volatile(val)
}

fn find_supported() -> Option<(PciDevice, &'static str)> {
    for &(id, name) in SUPPORTED_DEVICES {
        if let Some(dev) = find_device(INTEL_VENDOR, id) {
            return Some((dev, name));
        }
    }
    None
}

pub fn init() {
    let Some((pci, name)) = find_supported() else {
        return;
    };
    let bar0 = pci.bar_addr_64(0);
    if bar0 == 0 || (pci.bar0 & 1 != 0) {
        serial::println("igc: BAR0 is not a valid MMIO aperture");
        return;
    }
    enable_bus_mastering(pci.bus, pci.slot, pci.func);
    if vmm::map_mmio_range(bar0, MMIO_SIZE).is_err() {
        serial::println("igc: failed to map BAR0 MMIO");
        return;
    }

    let mmio = bar0 as usize;
    let mac: [u8; 6];
    let link_up: bool;
    unsafe {
        // Mask interrupts before resetting.
        write32(mmio, REG_IMC, 0xFFFF_FFFF);
        let ral = read32(mmio, REG_RAL0);
        let rah = read32(mmio, REG_RAH0);
        mac = [
            (ral & 0xFF) as u8,
            ((ral >> 8) & 0xFF) as u8,
            ((ral >> 16) & 0xFF) as u8,
            ((ral >> 24) & 0xFF) as u8,
            (rah & 0xFF) as u8,
            ((rah >> 8) & 0xFF) as u8,
        ];

        // Soft reset and wait for completion.
        let ctrl = read32(mmio, REG_CTRL);
        write32(mmio, REG_CTRL, ctrl | CTRL_RST);
        for _ in 0..RESET_POLL_LIMIT {
            if read32(mmio, REG_CTRL) & CTRL_RST == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        write32(mmio, REG_IMC, 0xFFFF_FFFF);
        link_up = read32(mmio, REG_STATUS) & STATUS_LU != 0;
    }

    {
        let mut st = IGC.lock();
        st.detected = true;
        st.mmio = mmio;
        st.mac = mac;
        st.device_id = pci.device_id;
    }

    serial::print("igc: detected ");
    serial::print(name);
    serial::print(" (MAC ");
    for (i, b) in mac.iter().enumerate() {
        if i != 0 {
            serial::print(":");
        }
        if *b < 0x10 {
            serial::print("0");
        }
        serial::print_hex(u64::from(*b));
    }
    serial::println(if link_up {
        ", link up; TX/RX rings pending HW bringup)"
    } else {
        ", link down; TX/RX rings pending HW bringup)"
    });

    let _ = purple_detect::register(
        DeviceCategory::Network,
        "igc",
        "Intel",
        name,
        "PCI",
        bar0,
        pci.irq_line,
        DeviceState::Supported,
    );
}

#[allow(dead_code)]
pub fn is_detected() -> bool {
    IGC.lock().detected
}

#[allow(dead_code)]
pub fn get_mac() -> [u8; 6] {
    IGC.lock().mac
}
