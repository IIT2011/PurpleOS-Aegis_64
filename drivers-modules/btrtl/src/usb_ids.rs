//! Verified Realtek USB Bluetooth (`0x0BDA`) device catalog from Linux `btusb.c`,
//! `btrtl.c`, and upstream patches.

pub const USB_VENDOR_REALTEK_BT: u16 = 0x0BDA;

pub const USB_CLASS_WIRELESS: u8 = 0xE0;
pub const USB_SUBCLASS_RF: u8 = 0x01;
pub const USB_PROTO_BLUETOOTH: u8 = 0x01;

// Realtek Bluetooth feature flags (clean-room bitfield)
pub const RTL_BT_WIDEBAND_SPEECH: u32 = 1 << 0;
pub const RTL_BT_NEEDS_CONFIG: u32 = 1 << 1;

#[derive(Copy, Clone)]
pub struct RealtekBtDevice {
    pub product_id: u16,
    pub chip: &'static str,
    pub name: &'static str,
    pub firmware_name: &'static str,
    pub flags: u32,
}

pub const REALTEK_BT_DEVICES: &[RealtekBtDevice] = &[
    // RTL8922 series (Bluetooth 5.4 / latest btrtl)
    RealtekBtDevice {
        product_id: 0x8922,
        chip: "RTL8922A",
        name: "Realtek RTL8922AE Bluetooth Radio",
        firmware_name: "rtl_bt/rtl8922au_fw.bin",
        flags: RTL_BT_WIDEBAND_SPEECH,
    },
    RealtekBtDevice {
        product_id: 0xA82D,
        chip: "RTL8922D",
        name: "Realtek RTL8922D Bluetooth Radio",
        firmware_name: "rtl_bt/rtl8922du_fw.bin",
        flags: RTL_BT_WIDEBAND_SPEECH,
    },
    // RTL8852 series
    RealtekBtDevice {
        product_id: 0x4853,
        chip: "RTL8852B",
        name: "Realtek RTL8852BE Bluetooth Radio (4853)",
        firmware_name: "rtl_bt/rtl8852bu_fw.bin",
        flags: RTL_BT_WIDEBAND_SPEECH,
    },
    RealtekBtDevice {
        product_id: 0xB85B,
        chip: "RTL8852B",
        name: "Realtek RTL8852BE Bluetooth Radio (B85B)",
        firmware_name: "rtl_bt/rtl8852bu_fw.bin",
        flags: RTL_BT_WIDEBAND_SPEECH,
    },
    RealtekBtDevice {
        product_id: 0xB86A,
        chip: "RTL8852B-VT",
        name: "Realtek RTL8852BE-VT Bluetooth Radio",
        firmware_name: "rtl_bt/rtl8852btu_fw.bin",
        flags: RTL_BT_WIDEBAND_SPEECH,
    },
    RealtekBtDevice {
        product_id: 0x2852,
        chip: "RTL8852A",
        name: "Realtek RTL8852AE Bluetooth Radio (2852)",
        firmware_name: "rtl_bt/rtl8852au_fw.bin",
        flags: RTL_BT_WIDEBAND_SPEECH,
    },
    RealtekBtDevice {
        product_id: 0x385A,
        chip: "RTL8852A",
        name: "Realtek RTL8852AE Bluetooth Radio (385A)",
        firmware_name: "rtl_bt/rtl8852au_fw.bin",
        flags: RTL_BT_WIDEBAND_SPEECH,
    },
    RealtekBtDevice {
        product_id: 0x4852,
        chip: "RTL8852A",
        name: "Realtek RTL8852AE Bluetooth Radio (4852)",
        firmware_name: "rtl_bt/rtl8852au_fw.bin",
        flags: RTL_BT_WIDEBAND_SPEECH,
    },
    RealtekBtDevice {
        product_id: 0xC852,
        chip: "RTL8852A",
        name: "Realtek RTL8852AE Bluetooth Radio (C852)",
        firmware_name: "rtl_bt/rtl8852au_fw.bin",
        flags: RTL_BT_WIDEBAND_SPEECH,
    },
    // RTL8822 / RTL8821 series
    RealtekBtDevice {
        product_id: 0xB00C,
        chip: "RTL8822C",
        name: "Realtek RTL8822CE Bluetooth Radio (B00C)",
        firmware_name: "rtl_bt/rtl8822cu_fw.bin",
        flags: RTL_BT_WIDEBAND_SPEECH | RTL_BT_NEEDS_CONFIG,
    },
    RealtekBtDevice {
        product_id: 0xC822,
        chip: "RTL8822C",
        name: "Realtek RTL8822CE Bluetooth Radio (C822)",
        firmware_name: "rtl_bt/rtl8822cu_fw.bin",
        flags: RTL_BT_WIDEBAND_SPEECH | RTL_BT_NEEDS_CONFIG,
    },
    RealtekBtDevice {
        product_id: 0xC024,
        chip: "RTL8821C",
        name: "Realtek RTL8821CE Bluetooth Radio (C024)",
        firmware_name: "rtl_bt/rtl8821cu_fw.bin",
        flags: RTL_BT_NEEDS_CONFIG,
    },
    // RTL8723 series
    RealtekBtDevice {
        product_id: 0xB009,
        chip: "RTL8723D",
        name: "Realtek RTL8723DE Bluetooth Radio",
        firmware_name: "rtl_bt/rtl8723du_fw.bin",
        flags: RTL_BT_NEEDS_CONFIG,
    },
];

pub fn lookup_realtek_bt(product_id: u16) -> Option<&'static RealtekBtDevice> {
    let mut i = 0;
    while i < REALTEK_BT_DEVICES.len() {
        if REALTEK_BT_DEVICES[i].product_id == product_id {
            return Some(&REALTEK_BT_DEVICES[i]);
        }
        i += 1;
    }
    None
}
