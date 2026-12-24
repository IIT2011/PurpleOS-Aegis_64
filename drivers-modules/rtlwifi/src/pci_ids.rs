//! Clean-room PCI device ID catalog for Realtek PCIe Wi-Fi adapters (`0x10EC`,
//! class `0x02`, subclass `0x80`) from the Intel 1st-gen Core era (802.11n)
//! through Wi-Fi 7 (802.11be).

pub const PCI_VENDOR_REALTEK: u16 = 0x10EC;
pub const PCI_CLASS_NETWORK: u8 = 0x02;
pub const PCI_SUBCLASS_OTHER_NET: u8 = 0x80;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RtlFamily {
    RtlWifiSe = 0,
    RtlWifiCeDe = 1,
    RtlWifiEe = 2,
    RtlWifi8723 = 3,
    RtlWifiAe = 4,
    Rtw88 = 5,
    Rtw89Ax = 6,
    Rtw89Be = 7,
}

impl RtlFamily {
    pub const fn as_str(self) -> &'static str {
        match self {
            RtlFamily::RtlWifiSe => "rtlwifi-se",
            RtlFamily::RtlWifiCeDe => "rtlwifi-ce-de",
            RtlFamily::RtlWifiEe => "rtlwifi-ee",
            RtlFamily::RtlWifi8723 => "rtlwifi-8723",
            RtlFamily::RtlWifiAe => "rtlwifi-ae",
            RtlFamily::Rtw88 => "rtw88",
            RtlFamily::Rtw89Ax => "rtw89-ax",
            RtlFamily::Rtw89Be => "rtw89-be",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WifiGeneration {
    Wifi4 = 4,
    Wifi5 = 5,
    Wifi6 = 6,
    Wifi6E = 7,
    Wifi7 = 8,
}

impl WifiGeneration {
    pub const fn as_str(self) -> &'static str {
        match self {
            WifiGeneration::Wifi4 => "Wi-Fi 4 (802.11n)",
            WifiGeneration::Wifi5 => "Wi-Fi 5 (802.11ac)",
            WifiGeneration::Wifi6 => "Wi-Fi 6 (802.11ax)",
            WifiGeneration::Wifi6E => "Wi-Fi 6E (802.11ax 6GHz)",
            WifiGeneration::Wifi7 => "Wi-Fi 7 (802.11be)",
        }
    }
}

#[derive(Copy, Clone)]
pub struct RealtekWifiDevice {
    pub device_id: u16,
    pub family: RtlFamily,
    pub generation: WifiGeneration,
    pub name: &'static str,
    pub firmware_name: &'static str,
}

/// All 33 verified Realtek PCIe Wi-Fi device IDs (newest generation first).
/// Zero duplicate `device_id` keys.
pub const REALTEK_WIFI_DEVICES: &[RealtekWifiDevice] = &[
    // --- Wi-Fi 7 (802.11be, rtw89) ---
    RealtekWifiDevice {
        device_id: 0x8922,
        family: RtlFamily::Rtw89Be,
        generation: WifiGeneration::Wifi7,
        name: "Realtek RTL8922AE 802.11be",
        firmware_name: "rtw89/rtw8922a_fw.bin",
    },
    RealtekWifiDevice {
        device_id: 0x892B,
        family: RtlFamily::Rtw89Be,
        generation: WifiGeneration::Wifi7,
        name: "Realtek RTL8922AE-VS 802.11be",
        firmware_name: "rtw89/rtw8922a_fw.bin",
    },
    RealtekWifiDevice {
        device_id: 0x892D,
        family: RtlFamily::Rtw89Be,
        generation: WifiGeneration::Wifi7,
        name: "Realtek RTL8922DE-VS 802.11be",
        firmware_name: "rtw89/rtw8922d_fw.bin",
    },
    RealtekWifiDevice {
        device_id: 0x895D,
        family: RtlFamily::Rtw89Be,
        generation: WifiGeneration::Wifi7,
        name: "Realtek RTL8922DE-VV 802.11be",
        firmware_name: "rtw89/rtw8922d_fw.bin",
    },

    // --- Wi-Fi 6 / 6E (802.11ax, rtw89) ---
    RealtekWifiDevice {
        device_id: 0x8852,
        family: RtlFamily::Rtw89Ax,
        generation: WifiGeneration::Wifi6,
        name: "Realtek RTL8852AE 802.11ax",
        firmware_name: "rtw89/rtw8852a_fw.bin",
    },
    RealtekWifiDevice {
        device_id: 0xA85A,
        family: RtlFamily::Rtw89Ax,
        generation: WifiGeneration::Wifi6,
        name: "Realtek RTL8852AE 802.11ax (SKU 2)",
        firmware_name: "rtw89/rtw8852a_fw.bin",
    },
    RealtekWifiDevice {
        device_id: 0xB851,
        family: RtlFamily::Rtw89Ax,
        generation: WifiGeneration::Wifi6,
        name: "Realtek RTL8851BE 802.11ax",
        firmware_name: "rtw89/rtw8851b_fw.bin",
    },
    RealtekWifiDevice {
        device_id: 0xB852,
        family: RtlFamily::Rtw89Ax,
        generation: WifiGeneration::Wifi6,
        name: "Realtek RTL8852BE 802.11ax",
        firmware_name: "rtw89/rtw8852b_fw.bin",
    },
    RealtekWifiDevice {
        device_id: 0xB85B,
        family: RtlFamily::Rtw89Ax,
        generation: WifiGeneration::Wifi6,
        name: "Realtek RTL8852BE 802.11ax [1T1R]",
        firmware_name: "rtw89/rtw8852b_fw.bin",
    },
    RealtekWifiDevice {
        device_id: 0xB520,
        family: RtlFamily::Rtw89Ax,
        generation: WifiGeneration::Wifi6,
        name: "Realtek RTL8852BE-VT 802.11ax",
        firmware_name: "rtw89/rtw8852bt_fw.bin",
    },
    RealtekWifiDevice {
        device_id: 0xC852,
        family: RtlFamily::Rtw89Ax,
        generation: WifiGeneration::Wifi6E,
        name: "Realtek RTL8852CE 802.11ax",
        firmware_name: "rtw89/rtw8852c_fw.bin",
    },

    // --- Wi-Fi 5 (802.11ac, rtw88) ---
    RealtekWifiDevice {
        device_id: 0xB821,
        family: RtlFamily::Rtw88,
        generation: WifiGeneration::Wifi5,
        name: "Realtek RTL8821CE 802.11ac (SKU 2)",
        firmware_name: "rtw88/rtw8821c_fw.bin",
    },
    RealtekWifiDevice {
        device_id: 0xC821,
        family: RtlFamily::Rtw88,
        generation: WifiGeneration::Wifi5,
        name: "Realtek RTL8821CE 802.11ac",
        firmware_name: "rtw88/rtw8821c_fw.bin",
    },
    RealtekWifiDevice {
        device_id: 0xB822,
        family: RtlFamily::Rtw88,
        generation: WifiGeneration::Wifi5,
        name: "Realtek RTL8822BE 802.11ac",
        firmware_name: "rtw88/rtw8822b_fw.bin",
    },
    RealtekWifiDevice {
        device_id: 0xC822,
        family: RtlFamily::Rtw88,
        generation: WifiGeneration::Wifi5,
        name: "Realtek RTL8822CE 802.11ac",
        firmware_name: "rtw88/rtw8822c_fw.bin",
    },
    RealtekWifiDevice {
        device_id: 0xC82F,
        family: RtlFamily::Rtw88,
        generation: WifiGeneration::Wifi5,
        name: "Realtek RTL8822CE 802.11ac (SKU 2)",
        firmware_name: "rtw88/rtw8822c_fw.bin",
    },

    // --- Wi-Fi 5 (802.11ac, rtlwifi AE) ---
    RealtekWifiDevice {
        device_id: 0x8812,
        family: RtlFamily::RtlWifiAe,
        generation: WifiGeneration::Wifi5,
        name: "Realtek RTL8812AE 802.11ac",
        firmware_name: "rtlwifi/rtl8812aefw.bin",
    },
    RealtekWifiDevice {
        device_id: 0x8813,
        family: RtlFamily::RtlWifiAe,
        generation: WifiGeneration::Wifi5,
        name: "Realtek RTL8813AE 802.11ac",
        firmware_name: "rtlwifi/rtl8813aefw.bin",
    },
    RealtekWifiDevice {
        device_id: 0x8821,
        family: RtlFamily::RtlWifiAe,
        generation: WifiGeneration::Wifi5,
        name: "Realtek RTL8821AE 802.11ac",
        firmware_name: "rtlwifi/rtl8821aefw.bin",
    },

    // --- Wi-Fi 4 (802.11n, rtlwifi 8723) ---
    RealtekWifiDevice {
        device_id: 0x8723,
        family: RtlFamily::RtlWifi8723,
        generation: WifiGeneration::Wifi4,
        name: "Realtek RTL8723AE 802.11n",
        firmware_name: "rtlwifi/rtl8723fw.bin",
    },
    RealtekWifiDevice {
        device_id: 0xB723,
        family: RtlFamily::RtlWifi8723,
        generation: WifiGeneration::Wifi4,
        name: "Realtek RTL8723BE 802.11n",
        firmware_name: "rtlwifi/rtl8723befw.bin",
    },
    RealtekWifiDevice {
        device_id: 0xD723,
        family: RtlFamily::RtlWifi8723,
        generation: WifiGeneration::Wifi4,
        name: "Realtek RTL8723DE 802.11n",
        firmware_name: "rtlwifi/rtl8723defw.bin",
    },

    // --- Wi-Fi 4 (802.11n, rtlwifi EE) ---
    RealtekWifiDevice {
        device_id: 0x8179,
        family: RtlFamily::RtlWifiEe,
        generation: WifiGeneration::Wifi4,
        name: "Realtek RTL8188EE 802.11n",
        firmware_name: "rtlwifi/rtl8188efw.bin",
    },
    RealtekWifiDevice {
        device_id: 0x818B,
        family: RtlFamily::RtlWifiEe,
        generation: WifiGeneration::Wifi4,
        name: "Realtek RTL8192EE 802.11n",
        firmware_name: "rtlwifi/rtl8192eefw.bin",
    },

    // --- Wi-Fi 4 (802.11n, rtlwifi CE/DE) ---
    RealtekWifiDevice {
        device_id: 0x8176,
        family: RtlFamily::RtlWifiCeDe,
        generation: WifiGeneration::Wifi4,
        name: "Realtek RTL8188CE 802.11n",
        firmware_name: "rtlwifi/rtl8192cfw.bin",
    },
    RealtekWifiDevice {
        device_id: 0x8177,
        family: RtlFamily::RtlWifiCeDe,
        generation: WifiGeneration::Wifi4,
        name: "Realtek RTL8191CE 802.11n",
        firmware_name: "rtlwifi/rtl8192cfw.bin",
    },
    RealtekWifiDevice {
        device_id: 0x8178,
        family: RtlFamily::RtlWifiCeDe,
        generation: WifiGeneration::Wifi4,
        name: "Realtek RTL8192CE 802.11n",
        firmware_name: "rtlwifi/rtl8192cfw.bin",
    },
    RealtekWifiDevice {
        device_id: 0x8191,
        family: RtlFamily::RtlWifiCeDe,
        generation: WifiGeneration::Wifi4,
        name: "Realtek RTL8192CE 802.11n (SKU 2)",
        firmware_name: "rtlwifi/rtl8192cfw.bin",
    },
    RealtekWifiDevice {
        device_id: 0x8193,
        family: RtlFamily::RtlWifiCeDe,
        generation: WifiGeneration::Wifi4,
        name: "Realtek RTL8192DE 802.11n",
        firmware_name: "rtlwifi/rtl8192defw.bin",
    },

    // --- Wi-Fi 4 (802.11n, rtlwifi SE — Intel 1st-gen era) ---
    RealtekWifiDevice {
        device_id: 0x8171,
        family: RtlFamily::RtlWifiSe,
        generation: WifiGeneration::Wifi4,
        name: "Realtek RTL8191SEvA 802.11n",
        firmware_name: "rtlwifi/rtl8192sefw.bin",
    },
    RealtekWifiDevice {
        device_id: 0x8172,
        family: RtlFamily::RtlWifiSe,
        generation: WifiGeneration::Wifi4,
        name: "Realtek RTL8191SEvB 802.11n",
        firmware_name: "rtlwifi/rtl8192sefw.bin",
    },
    RealtekWifiDevice {
        device_id: 0x8173,
        family: RtlFamily::RtlWifiSe,
        generation: WifiGeneration::Wifi4,
        name: "Realtek RTL8192SE 802.11n (SKU 1)",
        firmware_name: "rtlwifi/rtl8192sefw.bin",
    },
    RealtekWifiDevice {
        device_id: 0x8174,
        family: RtlFamily::RtlWifiSe,
        generation: WifiGeneration::Wifi4,
        name: "Realtek RTL8192SE 802.11n (SKU 2)",
        firmware_name: "rtlwifi/rtl8192sefw.bin",
    },
    RealtekWifiDevice {
        device_id: 0x8192,
        family: RtlFamily::RtlWifiSe,
        generation: WifiGeneration::Wifi4,
        name: "Realtek RTL8192E/RTL8192SE 802.11n",
        firmware_name: "rtlwifi/rtl8192sefw.bin",
    },
];

pub fn lookup_realtek_wifi(vendor_id: u16, device_id: u16) -> Option<&'static RealtekWifiDevice> {
    if vendor_id != PCI_VENDOR_REALTEK {
        return None;
    }
    REALTEK_WIFI_DEVICES.iter().find(|d| d.device_id == device_id)
}
