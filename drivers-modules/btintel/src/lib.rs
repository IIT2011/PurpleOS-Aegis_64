//! Clean-room Intel USB Bluetooth (`btintel` / `btusb`) APDRV ABI v3 driver skeleton.
//!
//! Covers 19 verified Intel USB Bluetooth controller IDs (`0x8087:*`) including
//! BE200, AX211/AX210/AX200/AX201, 9260, 9460/9560 (JfP), 3168, 7265/7260,
//! Centrino CSR (`07DA`), and the RAM USB bootloader (`0A5A`).

#![no_std]
#![no_main]

pub mod usb_ids;

use aegis_driver_sdk::*;
use core::sync::atomic::{AtomicBool, Ordering};
use usb_ids::{lookup_intel_bt, INTEL_BT_DEVICES, USB_VENDOR_INTEL_BT};

#[allow(dead_code)]
struct BtIntelState {
    handle: u32,
    product_id: u16,
    quirks: u32,
    fw_bytes: u32,
    fw_loaded: bool,
}

impl BtIntelState {
    const fn empty() -> Self {
        Self {
            handle: u32::MAX,
            product_id: 0,
            quirks: 0,
            fw_bytes: 0,
            fw_loaded: false,
        }
    }
}

static BOUND: AtomicBool = AtomicBool::new(false);
static mut STATE: BtIntelState = BtIntelState::empty();

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let ids = dev_id(handle);
    let vendor_id = (ids[0] & 0xFFFF) as u16;
    let device_id = ((ids[0] >> 16) & 0xFFFF) as u16;
    if vendor_id != USB_VENDOR_INTEL_BT {
        return -19;
    }
    let Some(info) = lookup_intel_bt(device_id) else {
        return -19;
    };
    let (fw_loaded, fw_bytes) = if info.firmware_hint.starts_with("intel/") {
        match firmware_request(info.firmware_hint) {
            Some(blob) => (true, blob.len() as u32),
            None => (false, 0),
        }
    } else {
        (false, 0)
    };
    unsafe {
        STATE = BtIntelState {
            handle,
            product_id: device_id,
            quirks: info.quirks,
            fw_bytes,
            fw_loaded,
        };
    }
    BOUND.store(true, Ordering::Release);
    0
}

#[no_mangle]
pub extern "C" fn btintel_supported_count() -> u32 {
    INTEL_BT_DEVICES.len() as u32
}

#[no_mangle]
pub extern "C" fn btintel_quirks() -> u32 {
    unsafe { STATE.quirks }
}

#[no_mangle]
pub extern "C" fn btintel_fw_loaded() -> bool {
    unsafe { STATE.fw_loaded }
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    unsafe {
        STATE = BtIntelState::empty();
    }
    BOUND.store(false, Ordering::Release);
    0
}

#[no_mangle]
pub extern "C" fn apdrv_remove(handle: u32) -> i32 {
    unsafe {
        if STATE.handle != handle {
            return -19;
        }
        STATE = BtIntelState::empty();
    }
    BOUND.store(false, Ordering::Release);
    0
}

#[no_mangle]
pub extern "C" fn apdrv_suspend(handle: u32, state: u32) -> i32 {
    let _ = (handle, state);
    0
}

#[no_mangle]
pub extern "C" fn apdrv_resume(handle: u32) -> i32 {
    let _ = handle;
    0
}

#[no_mangle]
pub extern "C" fn apdrv_shutdown(handle: u32) -> i32 {
    let _ = handle;
    0
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

aegis_driver_sdk::apdrv_module! {
    caps: CAP_FIRMWARE,
    flags: 0,
    matches: [
        (match_vendor_device(USB_VENDOR_INTEL_BT, 0)),
    ],
}
