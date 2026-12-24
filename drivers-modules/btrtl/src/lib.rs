//! Clean-room Realtek USB Bluetooth (`btrtl` / `btusb`) APDRV ABI v3 driver skeleton.
//!
//! Covers 13 verified Realtek USB Bluetooth controller IDs (`0x0BDA:*`) across
//! RTL8723D, RTL8821C, RTL8822C, RTL8852A/B/B-VT, and RTL8922A/D.

#![no_std]
#![no_main]

pub mod usb_ids;

use aegis_driver_sdk::*;
use core::sync::atomic::{AtomicBool, Ordering};
use usb_ids::{
    lookup_realtek_bt, REALTEK_BT_DEVICES, USB_CLASS_WIRELESS, USB_PROTO_BLUETOOTH,
    USB_SUBCLASS_RF, USB_VENDOR_REALTEK_BT,
};

#[allow(dead_code)]
struct BtRtlState {
    handle: u32,
    product_id: u16,
    flags: u32,
    fw_bytes: u32,
    fw_loaded: bool,
    generic_fallback: bool,
}

impl BtRtlState {
    const fn empty() -> Self {
        Self {
            handle: u32::MAX,
            product_id: 0,
            flags: 0,
            fw_bytes: 0,
            fw_loaded: false,
            generic_fallback: false,
        }
    }
}

static BOUND: AtomicBool = AtomicBool::new(false);
static mut STATE: BtRtlState = BtRtlState::empty();

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let ids = dev_id(handle);
    let vendor_id = (ids[0] & 0xFFFF) as u16;
    let device_id = ((ids[0] >> 16) & 0xFFFF) as u16;
    let class_code = ((ids[1] >> 24) & 0xFF) as u8;
    let subclass = ((ids[1] >> 16) & 0xFF) as u8;
    let prog_if = ((ids[1] >> 8) & 0xFF) as u8;
    if vendor_id != USB_VENDOR_REALTEK_BT {
        return -19;
    }
    let matched = lookup_realtek_bt(device_id);
    let is_bt_interface = class_code == USB_CLASS_WIRELESS
        && subclass == USB_SUBCLASS_RF
        && prog_if == USB_PROTO_BLUETOOTH;
    if matched.is_none() && !is_bt_interface {
        return -19;
    }
    let (flags, fw_loaded, fw_bytes, generic_fallback) = match matched {
        Some(info) => match firmware_request(info.firmware_name) {
            Some(blob) => (info.flags, true, blob.len() as u32, false),
            None => (info.flags, false, 0, false),
        },
        None => (0, false, 0, true),
    };
    unsafe {
        STATE = BtRtlState {
            handle,
            product_id: device_id,
            flags,
            fw_bytes,
            fw_loaded,
            generic_fallback,
        };
    }
    BOUND.store(true, Ordering::Release);
    0
}

#[no_mangle]
pub extern "C" fn btrtl_supported_count() -> u32 {
    REALTEK_BT_DEVICES.len() as u32
}

#[no_mangle]
pub extern "C" fn btrtl_flags() -> u32 {
    unsafe { STATE.flags }
}

#[no_mangle]
pub extern "C" fn btrtl_fw_loaded() -> bool {
    unsafe { STATE.fw_loaded }
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    unsafe {
        STATE = BtRtlState::empty();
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
        STATE = BtRtlState::empty();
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
        (match_vendor_device(USB_VENDOR_REALTEK_BT, 0)),
    ],
}
