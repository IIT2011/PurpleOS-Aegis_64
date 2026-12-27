//! Clean-room ACPI Embedded Controller / Power Source & Battery Driver.
//!
//! Hardware Spec Reference: ACPI Specification Section 12 (EC Interface)
//! and Linux `drivers/acpi/ec.c` / `drivers/acpi/battery.c`.
//! Uses firmware-discovered ECDT ports when present, falling back to the
//! standard ACPI EC ports (`0x66` command/status, `0x62` data).

use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU8, Ordering};

const DEFAULT_EC_DATA_PORT: u16 = 0x62;
const DEFAULT_EC_SC_PORT: u16 = 0x66;
const EC_FLAG_OBF: u8 = 0x01;
const EC_FLAG_IBF: u8 = 0x02;
const EC_CMD_READ: u8 = 0x80;
const EC_CMD_WRITE: u8 = 0x81;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryStatus {
    pub present: bool,
    pub ac_online: bool,
    pub charging: bool,
    pub percent: u8,
}

static PROBED: AtomicBool = AtomicBool::new(false);
static EC_PRESENT: AtomicBool = AtomicBool::new(false);
static EC_CMD_PORT: AtomicU16 = AtomicU16::new(DEFAULT_EC_SC_PORT);
static EC_DATA_PORT_ACTIVE: AtomicU16 = AtomicU16::new(DEFAULT_EC_DATA_PORT);
static BATTERY_PRESENT: AtomicBool = AtomicBool::new(false);
static AC_ONLINE: AtomicBool = AtomicBool::new(true);
static CHARGING: AtomicBool = AtomicBool::new(false);
static PERCENT: AtomicU8 = AtomicU8::new(100);

#[inline]
fn ec_status() -> u8 {
    unsafe { crate::arch::x86_64::io::inb(EC_CMD_PORT.load(Ordering::Relaxed)) }
}

fn ec_wait_ibf_clear() -> bool {
    for _ in 0..4096 {
        let st = ec_status();
        if st == 0xFF {
            return false;
        }
        if (st & EC_FLAG_IBF) == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn ec_wait_obf_set() -> bool {
    for _ in 0..4096 {
        let st = ec_status();
        if st == 0xFF {
            return false;
        }
        if (st & EC_FLAG_OBF) != 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// Probe ACPI Embedded Controller presence safely without stalling desktops/QEMU.
pub fn init() {
    let tables = crate::kernel::acpi::get_tables();
    if tables.ecdt_cmd_port != 0 && tables.ecdt_data_port != 0 {
        EC_CMD_PORT.store(tables.ecdt_cmd_port, Ordering::Release);
        EC_DATA_PORT_ACTIVE.store(tables.ecdt_data_port, Ordering::Release);
    }

    let st = ec_status();
    let ec_ok = st != 0xFF && (st & EC_FLAG_IBF) == 0 && ec_read_byte(0x00).is_some();
    EC_PRESENT.store(ec_ok, Ordering::Release);

    BATTERY_PRESENT.store(false, Ordering::Release);
    AC_ONLINE.store(true, Ordering::Release);
    CHARGING.store(false, Ordering::Release);
    PERCENT.store(100, Ordering::Release);
    PROBED.store(true, Ordering::Release);
}

pub fn ec_present() -> bool {
    if !PROBED.load(Ordering::Acquire) {
        init();
    }
    EC_PRESENT.load(Ordering::Acquire)
}

pub fn ec_read_byte(reg: u8) -> Option<u8> {
    if !ec_wait_ibf_clear() {
        return None;
    }
    let cmd_port = EC_CMD_PORT.load(Ordering::Relaxed);
    let data_port = EC_DATA_PORT_ACTIVE.load(Ordering::Relaxed);
    unsafe { crate::arch::x86_64::io::outb(cmd_port, EC_CMD_READ) };
    if !ec_wait_ibf_clear() {
        return None;
    }
    unsafe { crate::arch::x86_64::io::outb(data_port, reg) };
    if !ec_wait_obf_set() {
        return None;
    }
    Some(unsafe { crate::arch::x86_64::io::inb(data_port) })
}

pub fn ec_write_byte(reg: u8, val: u8) -> bool {
    if !ec_wait_ibf_clear() {
        return false;
    }
    let cmd_port = EC_CMD_PORT.load(Ordering::Relaxed);
    let data_port = EC_DATA_PORT_ACTIVE.load(Ordering::Relaxed);
    unsafe { crate::arch::x86_64::io::outb(cmd_port, EC_CMD_WRITE) };
    if !ec_wait_ibf_clear() {
        return false;
    }
    unsafe { crate::arch::x86_64::io::outb(data_port, reg) };
    if !ec_wait_ibf_clear() {
        return false;
    }
    unsafe { crate::arch::x86_64::io::outb(data_port, val) };
    true
}

pub fn status() -> BatteryStatus {
    if !PROBED.load(Ordering::Acquire) {
        init();
    }
    BatteryStatus {
        present: BATTERY_PRESENT.load(Ordering::Acquire),
        ac_online: AC_ONLINE.load(Ordering::Acquire),
        charging: CHARGING.load(Ordering::Acquire),
        percent: PERCENT.load(Ordering::Acquire),
    }
}
