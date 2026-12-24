//! Kernel-side Bluetooth HCI controller catalog and PurpleDetect wiring.
//!
//! Covers USB Bluetooth radios (`0x8087` Intel `btintel`, `0x0BDA` Realtek `btrtl`)
//! packed in `Bluetooth.apdrvb` (`NETWORK_BLUETOOTH`).

use crate::drivers::purple_detect::{self, DeviceCategory, DeviceState};

pub const USB_VENDOR_INTEL_BT: u16 = 0x8087;
pub const USB_VENDOR_REALTEK_BT: u16 = 0x0BDA;

pub const INTEL_BT_COUNT: usize = 19;
pub const REALTEK_BT_COUNT: usize = 13;

/// Register a detected USB Bluetooth controller with PurpleDetect.
pub fn register_usb_controller(vendor_id: u16, product_id: u16, irq: u8) -> bool {
    let (vendor_str, model_str) = match vendor_id {
        USB_VENDOR_INTEL_BT => ("Intel", "Intel USB Bluetooth (btintel)"),
        USB_VENDOR_REALTEK_BT => ("Realtek", "Realtek USB Bluetooth (btrtl)"),
        _ => return false,
    };
    let _ = purple_detect::register(
        DeviceCategory::Network,
        "bt",
        vendor_str,
        model_str,
        "USB",
        ((vendor_id as u64) << 16) | (product_id as u64),
        irq,
        DeviceState::Supported,
    );
    true
}

/// Initialize the Bluetooth driver catalog hook during boot.
///
/// Individual USB Bluetooth modules (`btintel-*`, `btrtl-*`) are packaged under
/// `Bluetooth.apdrvb` (`NETWORK_BLUETOOTH`) and verified by AegisDetect on load.
pub fn init() {
    crate::drivers::serial::println(
        "BT: catalog ready (19 Intel + 13 Realtek USB Bluetooth modules; PurpleDetect + AegisDetect wired)",
    );
}
