//! Verified Intel USB Bluetooth (`0x8087`) device catalog from Linux `btusb.c`
//! and LKDDb (`CONFIG_BT` / `CONFIG_BT_HCIBTUSB`).

pub const USB_VENDOR_INTEL_BT: u16 = 0x8087;

pub const USB_CLASS_WIRELESS: u8 = 0xE0;
pub const USB_SUBCLASS_RF: u8 = 0x01;
pub const USB_PROTO_BLUETOOTH: u8 = 0x01;

// Driver quirk / transport flags (clean-room bitfield mirroring btusb info flags)
pub const QUIRK_INTEL_COMBINED: u32 = 1 << 0;
pub const QUIRK_CSR: u32 = 1 << 1;
pub const QUIRK_INTEL_BOOT: u32 = 1 << 2;
pub const QUIRK_NO_WBS: u32 = 1 << 3;
pub const QUIRK_BROKEN_SHUTDOWN_LED: u32 = 1 << 4;
pub const QUIRK_BROKEN_INITIAL_NCMD: u32 = 1 << 5;
pub const QUIRK_BROKEN_ISOC: u32 = 1 << 6;

#[derive(Copy, Clone)]
pub struct IntelBtDevice {
    pub product_id: u16,
    pub family: &'static str,
    pub name: &'static str,
    pub firmware_hint: &'static str,
    pub quirks: u32,
}

pub const INTEL_BT_DEVICES: &[IntelBtDevice] = &[
    // Current generation (BE200 & newer LKDDb entries)
    IntelBtDevice {
        product_id: 0x0036,
        family: "bt-be200",
        name: "Intel BE200 Bluetooth",
        firmware_hint: "intel/ibt-0291-0291.sfi",
        quirks: QUIRK_INTEL_COMBINED,
    },
    IntelBtDevice {
        product_id: 0x0035,
        family: "bt-gen-next",
        name: "Intel Wireless Bluetooth (0035)",
        firmware_hint: "intel/ibt-next.sfi",
        quirks: QUIRK_INTEL_COMBINED,
    },
    IntelBtDevice {
        product_id: 0x0037,
        family: "bt-gen-next",
        name: "Intel Wireless Bluetooth (0037)",
        firmware_hint: "intel/ibt-next.sfi",
        quirks: QUIRK_INTEL_COMBINED,
    },
    IntelBtDevice {
        product_id: 0x0038,
        family: "bt-gen-next",
        name: "Intel(R) Wireless Bluetooth(R) (0038)",
        firmware_hint: "intel/ibt-next.sfi",
        quirks: QUIRK_INTEL_COMBINED,
    },
    IntelBtDevice {
        product_id: 0x0039,
        family: "bt-gen-next",
        name: "Intel Wireless Bluetooth (0039)",
        firmware_hint: "intel/ibt-next.sfi",
        quirks: QUIRK_INTEL_COMBINED,
    },
    IntelBtDevice {
        product_id: 0x0040,
        family: "bt-gen-next",
        name: "Intel Wireless Bluetooth (0040)",
        firmware_hint: "intel/ibt-next.sfi",
        quirks: QUIRK_INTEL_COMBINED,
    },
    IntelBtDevice {
        product_id: 0x0043,
        family: "bt-gen-next",
        name: "Intel Wireless Bluetooth (0043)",
        firmware_hint: "intel/ibt-next.sfi",
        quirks: QUIRK_INTEL_COMBINED,
    },
    // AX-series Bluetooth controllers
    IntelBtDevice {
        product_id: 0x0033,
        family: "bt-ax211",
        name: "Intel AX211 Bluetooth",
        firmware_hint: "intel/ibt-0040-0041.sfi",
        quirks: QUIRK_INTEL_COMBINED,
    },
    IntelBtDevice {
        product_id: 0x0032,
        family: "bt-ax210",
        name: "Intel AX210 Bluetooth",
        firmware_hint: "intel/ibt-0041-0041.sfi",
        quirks: QUIRK_INTEL_COMBINED,
    },
    IntelBtDevice {
        product_id: 0x0029,
        family: "bt-ax200",
        name: "Intel AX200 Bluetooth",
        firmware_hint: "intel/ibt-20-1-3.sfi",
        quirks: QUIRK_INTEL_COMBINED,
    },
    IntelBtDevice {
        product_id: 0x0026,
        family: "bt-ax201",
        name: "Intel AX201 Bluetooth",
        firmware_hint: "intel/ibt-19-0-4.sfi",
        quirks: QUIRK_INTEL_COMBINED,
    },
    // 9000 / 8000 / 7000 / 3168 Bluetooth controllers
    IntelBtDevice {
        product_id: 0x0025,
        family: "bt-9260",
        name: "Intel Wireless-AC 9260 Bluetooth Adapter",
        firmware_hint: "intel/ibt-18-16-1.sfi",
        quirks: QUIRK_INTEL_COMBINED,
    },
    IntelBtDevice {
        product_id: 0x0AAA,
        family: "bt-jfp",
        name: "Intel Bluetooth 9460/9560 Jefferson Peak (JfP)",
        firmware_hint: "intel/ibt-17-16-1.sfi",
        quirks: QUIRK_INTEL_COMBINED,
    },
    IntelBtDevice {
        product_id: 0x0AA7,
        family: "bt-3168",
        name: "Intel Wireless-AC 3168 Bluetooth",
        firmware_hint: "intel/ibt-hw-37.8.10-fw-22.50.19.14.f.bseq",
        quirks: QUIRK_INTEL_COMBINED | QUIRK_BROKEN_SHUTDOWN_LED,
    },
    IntelBtDevice {
        product_id: 0x0A2B,
        family: "bt-826x",
        name: "Intel Bluetooth Wireless Interface (0A2B)",
        firmware_hint: "intel/ibt-11-5.sfi",
        quirks: QUIRK_INTEL_COMBINED,
    },
    IntelBtDevice {
        product_id: 0x0A2A,
        family: "bt-7265",
        name: "Intel Bluetooth Wireless Interface (0A2A)",
        firmware_hint: "intel/ibt-hw-37.8.10-fw-1.10.3.11.e.bseq",
        quirks: QUIRK_INTEL_COMBINED | QUIRK_NO_WBS | QUIRK_BROKEN_SHUTDOWN_LED,
    },
    IntelBtDevice {
        product_id: 0x07DC,
        family: "bt-7260",
        name: "Intel Bluetooth Wireless Interface (07DC)",
        firmware_hint: "intel/ibt-hw-37.7.10-fw-1.80.2.3.d.bseq",
        quirks: QUIRK_INTEL_COMBINED
            | QUIRK_NO_WBS
            | QUIRK_BROKEN_INITIAL_NCMD
            | QUIRK_BROKEN_SHUTDOWN_LED,
    },
    // Legacy CSR & RAM bootloader
    IntelBtDevice {
        product_id: 0x07DA,
        family: "bt-centrino-csr",
        name: "Intel Centrino Bluetooth Wireless Transceiver",
        firmware_hint: "none (CSR ROM)",
        quirks: QUIRK_CSR,
    },
    IntelBtDevice {
        product_id: 0x0A5A,
        family: "bt-bootloader",
        name: "Intel Bluetooth USB Bootloader (RAM module)",
        firmware_hint: "intel/ibt-ram-loader",
        quirks: QUIRK_INTEL_BOOT | QUIRK_BROKEN_ISOC,
    },
];

pub fn lookup_intel_bt(product_id: u16) -> Option<&'static IntelBtDevice> {
    let mut i = 0;
    while i < INTEL_BT_DEVICES.len() {
        if INTEL_BT_DEVICES[i].product_id == product_id {
            return Some(&INTEL_BT_DEVICES[i]);
        }
        i += 1;
    }
    None
}
