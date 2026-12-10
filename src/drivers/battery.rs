//! Clean-room ACPI Embedded Controller / Power Source & Battery Driver.
//!
//! Hardware Spec Reference: ACPI Specification Section 12 (EC Interface)
//! and Linux `drivers/acpi/ec.c` / `drivers/acpi/battery.c`.

use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

const EC_DATA_PORT: u16 = 0x62;
const EC_SC_PORT: u16 = 0x66;
const EC_FLAG_OBF: u8 = 0x01;
const EC_FLAG_IBF: u8 = 0x02;
const EC_CMD_READ: u8 = 0x80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryStatus {
    pub present: bool,
    pub ac_online: bool,
    pub charging: bool,
    pub percent: u8,
}

static PROBED: AtomicBool = AtomicBool::new(false);
static EC_PRESENT: AtomicBool = AtomicBool::new(false);
static BATTERY_PRESENT: AtomicBool = AtomicBool::new(false);
static AC_ONLINE: AtomicBool = AtomicBool::new(true);
static CHARGING: AtomicBool = AtomicBool::new(false);
static PERCENT: AtomicU8 = AtomicU8::new(100);

#[inline]
fn ec_status() -> u8 {
    unsafe { crate::arch::x86_64::io::inb(EC_SC_PORT) }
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
    let st = ec_status();
    // 0xFF (floating bus) or busy/stuck controller indicates no standard ACPI EC.
    let ec_ok = st != 0xFF && (st & EC_FLAG_IBF) == 0 && ec_probe_byte(0x00).is_some();
    EC_PRESENT.store(ec_ok, Ordering::Release);

    // ACPI EC battery offsets are platform/DSDT-specific (_PSR/_BIF/_BST AML);
    // without an AML evaluator, report AC online safely instead of guessing registers.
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

fn ec_probe_byte(reg: u8) -> Option<u8> {
    if !ec_wait_ibf_clear() {
        return None;
    }
    unsafe { crate::arch::x86_64::io::outb(EC_SC_PORT, EC_CMD_READ) };
    if !ec_wait_ibf_clear() {
        return None;
    }
    unsafe { crate::arch::x86_64::io::outb(EC_DATA_PORT, reg) };
    if !ec_wait_obf_set() {
        return None;
    }
    Some(unsafe { crate::arch::x86_64::io::inb(EC_DATA_PORT) })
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
