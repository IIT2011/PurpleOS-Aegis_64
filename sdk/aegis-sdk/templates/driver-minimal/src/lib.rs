//! Minimal APDRV driver entrypoints (Purple OS / Aegis64).
//!
//! APDRV modules are relocatable kernel modules loaded by the kernel
//! (`insmod` / PCI auto-probe). The loader resolves named imports against
//! the kernel symbol table, applies relocations, maps sections W^X, and
//! calls these entrypoints by header offset:
//! - `apdrv_init`  → header `entry_init`
//! - `apdrv_fini`  → header `entry_fini`
//! - `apdrv_probe` → header `entry_probe` (vendor, device) -> 0 = bind
//! - `apdrv_ioctl` → header `entry_ioctl` (cmd, arg_ptr) -> 0 = ok
//!
//! IMPORTANT (honest status): there is currently **no upstream Rust-object
//! → APDRV relocatable packaging pipeline**. The kernel's
//! `scripts/build_apdrv.py` assembles hand-written fixture entrypoints; it
//! does not consume this Rust rlib. This template therefore proves the
//! *source* compiles for the target and provides the exact ABI surface to
//! fill in, while packaging uses the kernel builder's fixture entrypoints
//! (see README). Do not mistake the fixture `.apdrv` for a compiled build
//! of this file, and do not expect it to drive real hardware.

#![no_std]

/// PCI identity this driver binds. 0xFFFF fields are wildcards in the
/// APDRV matcher; the template claims one placeholder device so probe
/// behaviour is explicit. Replace with your hardware's IDs (driver.toml).
pub const TARGET_VENDOR: u32 = 0xFFFF;
pub const TARGET_DEVICE: u32 = 0xFFFF;

#[no_mangle]
pub extern "C" fn apdrv_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn apdrv_fini() -> i32 {
    // Cleanup convention: release anything acquired in init/probe.
    // The fixture has no unload path in the SDK — the kernel loader is
    // idempotent on re-load (already-loaded modules return silently).
    0
}

#[no_mangle]
pub extern "C" fn apdrv_probe(vendor: u32, device: u32) -> i32 {
    let vendor_ok = TARGET_VENDOR == 0xFFFF || vendor == TARGET_VENDOR;
    let device_ok = TARGET_DEVICE == 0xFFFF || device == TARGET_DEVICE;
    if vendor_ok && device_ok {
        0 // bind
    } else {
        -1
    }
}

/// ioctl commands understood by this template (mirror of the kernel
/// builder fixture): 0x1001 = get status, 0x1002 = reset.
#[no_mangle]
pub extern "C" fn apdrv_ioctl(cmd: u32, _arg: *mut u8) -> i32 {
    match cmd {
        0x1001 | 0x1002 => 0,
        _ => -1,
    }
}
