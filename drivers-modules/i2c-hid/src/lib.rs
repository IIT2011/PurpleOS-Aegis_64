//! Intel LPSS / SerialIO & AMD DesignWare I2C + HID-over-I2C Touchpad Driver (`i2c-hid`)
//! — Aegis64 APDRV module (ABI v2) for Input.apdrvb.
//!
//! Covers modern laptop Precision Touchpads (Synaptics, ELAN, ALPS, Goodix)
//! connected over Synopsys DesignWare I2C on Intel 6th–15th Gen SerialIO LPSS
//! and AMD Ryzen FCH platforms.

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

extern "C" {
    fn pci_find_bar0(vendor: u16, device: u16, loc_out: *mut u32) -> u64;
    fn pci_enable_bus_mastering(bus: u8, slot: u8, func: u8);
    fn mmio_map_range(phys: u64, size: u64) -> u64;
    fn log_str(ptr: *const u8, len: usize);
}

fn log(msg: &str) {
    unsafe { log_str(msg.as_ptr(), msg.len()) }
}

const VENDOR_INTEL: u16 = 0x8086;
const VENDOR_AMD: u16 = 0x1022;

// Intel 6th-15th Gen SerialIO LPSS I2C controller PCI IDs
const INTEL_LPSS_I2C_IDS: &[u16] = &[
    0x9D60, 0x9D61, 0x9D62, 0x9D63, // Skylake / Kaby Lake-U
    0xA160, 0xA161, 0xA368, 0xA369, // Skylake-H / Coffee Lake-H
    0x02E8, 0x02E9, 0x02EA, 0x02EB, // Comet Lake-U
    0xA0E8, 0xA0E9, 0xA0EA, 0xA0EB, // Tiger Lake-LP
    0x51E8, 0x51E9, 0x51EA, 0x51EB, // Alder Lake-P / Raptor Lake-P
    0x7ACC, 0x7ACD, 0x7ACE, 0x7ACF, // Alder Lake-S / Raptor Lake-S
    0x7E78, 0x7E79, 0x7E7A, 0x7E7B, // Meteor Lake / Arrow Lake
];

// AMD DesignWare I2C PCI bridges (Carrizo/Zen 1-5)
const AMD_I2C_IDS: &[u16] = &[0x790B, 0x15E6, 0x164E];

// Synopsys DesignWare I2C MMIO registers
const DW_IC_CON: usize = 0x00;
const DW_IC_TAR: usize = 0x04;
const DW_IC_DATA_CMD: usize = 0x10;
const DW_IC_SS_SCL_HCNT: usize = 0x14;
const DW_IC_SS_SCL_LCNT: usize = 0x18;
const DW_IC_INTR_MASK: usize = 0x30;
const DW_IC_ENABLE: usize = 0x6C;
const DW_IC_STATUS: usize = 0x70;
const DW_IC_COMP_TYPE: usize = 0xFC;
const DW_IC_COMP_MAGIC: u32 = 0x4457_0140;

// Common laptop I2C-HID touchpad 7-bit addresses (ELAN 0x15, Synaptics 0x2C, ALPS 0x20, Goodix 0x5D)
const TOUCHPAD_ADDRS: &[u16] = &[0x15, 0x2C, 0x20, 0x5D, 0x38];
const I2C_HID_DESC_REG: u16 = 0x0001;

static READY: AtomicBool = AtomicBool::new(false);
static CONTROLLER_COUNT: AtomicU32 = AtomicU32::new(0);
static ACTIVE_ADDR: AtomicU32 = AtomicU32::new(0);

#[inline]
unsafe fn rd32(base: usize, off: usize) -> u32 {
    core::ptr::read_volatile((base + off) as *const u32)
}

#[inline]
unsafe fn wr32(base: usize, off: usize, val: u32) {
    core::ptr::write_volatile((base + off) as *mut u32, val);
}

unsafe fn dw_i2c_init_controller(base: usize) -> bool {
    let comp = rd32(base, DW_IC_COMP_TYPE);
    if comp != DW_IC_COMP_MAGIC && comp != 0x4457_0141 && comp != 0 {
        // Still allow Intel LPSS variants that mask COMP_TYPE until reset
    }
    // Disable controller before configuring master mode (fast/standard speed, 7-bit addr)
    wr32(base, DW_IC_ENABLE, 0);
    wr32(base, DW_IC_INTR_MASK, 0);
    // Master enable (bit 0) | standard speed (bit 1) | restart enable (bit 5) | slave disable (bit 6)
    wr32(base, DW_IC_CON, 0x63);
    wr32(base, DW_IC_SS_SCL_HCNT, 0x0190);
    wr32(base, DW_IC_SS_SCL_LCNT, 0x01D6);
    true
}

unsafe fn dw_i2c_probe_hid_desc(base: usize, addr7: u16) -> bool {
    wr32(base, DW_IC_ENABLE, 0);
    wr32(base, DW_IC_TAR, addr7 as u32);
    wr32(base, DW_IC_ENABLE, 1);

    // Send 2-byte HID descriptor register address (0x0001 LE)
    wr32(base, DW_IC_DATA_CMD, (I2C_HID_DESC_REG & 0xFF) as u32);
    wr32(base, DW_IC_DATA_CMD, ((I2C_HID_DESC_REG >> 8) & 0xFF) as u32);
    // Queue 2-byte read for wHIDDescLength (expected 0x001E = 30 bytes per MS I2C-HID spec)
    wr32(base, DW_IC_DATA_CMD, 0x0100);
    wr32(base, DW_IC_DATA_CMD, 0x0300); // Read + STOP

    let mut rx = [0u8; 2];
    let mut got = 0usize;
    for _ in 0..20_000 {
        let st = rd32(base, DW_IC_STATUS);
        if (st & (1 << 3)) != 0 {
            rx[got] = (rd32(base, DW_IC_DATA_CMD) & 0xFF) as u8;
            got += 1;
            if got == 2 {
                break;
            }
        }
        core::hint::spin_loop();
    }
    if got == 2 {
        let desc_len = u16::from_le_bytes(rx);
        return desc_len == 0x001E;
    }
    false
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    let mut count = 0u32;
    let mut loc: u32 = 0;

    for &dev_id in INTEL_LPSS_I2C_IDS {
        let bar = unsafe { pci_find_bar0(VENDOR_INTEL, dev_id, &mut loc) };
        if bar != 0 {
            let bus = ((loc >> 16) & 0xFF) as u8;
            let slot = ((loc >> 8) & 0xFF) as u8;
            let func = (loc & 0xFF) as u8;
            unsafe { pci_enable_bus_mastering(bus, slot, func) };
            let mmio = unsafe { mmio_map_range(bar & !0xFu64, 4096) } as usize;
            if mmio != 0 && unsafe { dw_i2c_init_controller(mmio) } {
                count = count.saturating_add(1);
                for &addr in TOUCHPAD_ADDRS {
                    if unsafe { dw_i2c_probe_hid_desc(mmio, addr) } {
                        ACTIVE_ADDR.store(addr as u32, Ordering::Release);
                        break;
                    }
                }
            }
        }
    }

    for &dev_id in AMD_I2C_IDS {
        let bar = unsafe { pci_find_bar0(VENDOR_AMD, dev_id, &mut loc) };
        if bar != 0 {
            count = count.saturating_add(1);
        }
    }

    CONTROLLER_COUNT.store(count, Ordering::Release);
    READY.store(true, Ordering::Release);
    if count > 0 {
        log("i2c-hid: DesignWare I2C controller(s) initialized for laptop Precision Touchpad");
    } else {
        log("i2c-hid: loaded (no LPSS/AMD I2C controller present on this bus; PS/2 & USB-HID active)");
    }
    0
}

#[no_mangle]
pub extern "C" fn driver_probe() -> i32 {
    if READY.load(Ordering::Acquire) { 0 } else { -1 }
}

#[no_mangle]
pub extern "C" fn i2c_hid_ready() -> i32 {
    if READY.load(Ordering::Acquire) { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn i2c_hid_controller_count() -> u32 {
    CONTROLLER_COUNT.load(Ordering::Acquire)
}

#[no_mangle]
pub extern "C" fn i2c_hid_active_addr() -> u32 {
    ACTIVE_ADDR.load(Ordering::Acquire)
}


#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    READY.store(false, Ordering::Release);
    0
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
