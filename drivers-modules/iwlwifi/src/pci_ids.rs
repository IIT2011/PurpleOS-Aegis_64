//! Clean-room PCI device & subsystem catalog for Intel Wi-Fi and Intel-based
//! Killer Wi-Fi adapters (PCI vendor `0x8086`, class `0x02`, subclass `0x80`).
//!
//! Note on Killer branding:
//! - Modern Killer adapters (1550, AX1650, AX1675, AX1690, BE1750) are built on
//!   Intel silicon (`0x8086`) and differentiated by Rivet Networks / Intel Killer
//!   PCI subsystem vendor ID `0x1A56`.
//! - Legacy Killer adapters (e.g., 1435, 1525, 1535) use Qualcomm Atheros
//!   (`0x168C`) silicon and are intentionally excluded from `iwlwifi`.

pub const PCI_VENDOR_INTEL: u16 = 0x8086;
pub const PCI_SUBVENDOR_KILLER: u16 = 0x1A56;

pub const PCI_CLASS_NETWORK: u8 = 0x02;
pub const PCI_SUBCLASS_OTHER_NET: u8 = 0x80;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum IwlFamily {
    /// Legacy PRO/Wireless & Centrino Wi-Fi Link (non-MVM)
    Legacy = 0,
    /// Wireless-AC 7000 / 316x series (MVM)
    Mvm7000 = 1,
    /// Wireless-AC 8000 series (MVM)
    Mvm8000 = 2,
    /// Wireless-AC 9000 series / Wave 2 (MVM)
    Mvm9000 = 3,
    /// Wi-Fi 6 AX200 / AX201 (22560 / MVM)
    Ax200 = 4,
    /// Wi-Fi 6E AX210 / AX211 (Typhoon Peak / Garfield Peak)
    Ax210 = 5,
    /// Wi-Fi 6E AX411 DCT (Garfield Peak DCT)
    Ax411 = 6,
    /// Wi-Fi 7 BE200 / BE201 / BE202 (Gale Peak / MLD)
    Be200 = 7,
}

impl IwlFamily {
    pub const fn as_str(self) -> &'static str {
        match self {
            IwlFamily::Legacy => "legacy",
            IwlFamily::Mvm7000 => "7000-mvm",
            IwlFamily::Mvm8000 => "8000-mvm",
            IwlFamily::Mvm9000 => "9000-mvm",
            IwlFamily::Ax200 => "ax200-mvm",
            IwlFamily::Ax210 => "ax210-mvm",
            IwlFamily::Ax411 => "ax411-mvm",
            IwlFamily::Be200 => "be200-mld",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WifiGeneration {
    Wifi3 = 3,
    Wifi4 = 4,
    Wifi5 = 5,
    Wifi6 = 6,
    Wifi6E = 7,
    Wifi7 = 8,
}

impl WifiGeneration {
    pub const fn as_str(self) -> &'static str {
        match self {
            WifiGeneration::Wifi3 => "Wi-Fi 3 (802.11a/b/g)",
            WifiGeneration::Wifi4 => "Wi-Fi 4 (802.11n)",
            WifiGeneration::Wifi5 => "Wi-Fi 5 (802.11ac)",
            WifiGeneration::Wifi6 => "Wi-Fi 6 (802.11ax)",
            WifiGeneration::Wifi6E => "Wi-Fi 6E (802.11ax 6GHz)",
            WifiGeneration::Wifi7 => "Wi-Fi 7 (802.11be)",
        }
    }
}

#[derive(Copy, Clone)]
pub struct IntelWifiDevice {
    pub device_id: u16,
    pub family: IwlFamily,
    pub generation: WifiGeneration,
    pub cnvi: bool,
    pub name: &'static str,
    pub firmware_prefix: &'static str,
}

#[derive(Copy, Clone)]
pub struct KillerSubsystem {
    pub subvendor_id: u16,
    pub subdevice_id: u16,
    pub killer_name: &'static str,
    pub base_intel_model: &'static str,
    pub cnvi: bool,
}

/// Complete primary PCI device ID catalog sorted by generation (newest first).
/// Zero duplicate `device_id` keys.
pub const INTEL_WIFI_DEVICES: &[IntelWifiDevice] = &[
    // --- Wi-Fi 7 (802.11be) — BE200 / BE201 / BE202 ---
    IntelWifiDevice {
        device_id: 0x272B,
        family: IwlFamily::Be200,
        generation: WifiGeneration::Wifi7,
        cnvi: false,
        name: "Intel Wi-Fi 7 BE200 (Gale Peak 2)",
        firmware_prefix: "iwlwifi-gl-c0-fm-c0-",
    },
    IntelWifiDevice {
        device_id: 0x2729,
        family: IwlFamily::Be200,
        generation: WifiGeneration::Wifi7,
        cnvi: false,
        name: "Intel Wi-Fi 7 BE202 (Misty Peak 2)",
        firmware_prefix: "iwlwifi-gl-c0-fm-c0-",
    },
    IntelWifiDevice {
        device_id: 0xA840,
        family: IwlFamily::Be200,
        generation: WifiGeneration::Wifi7,
        cnvi: true,
        name: "Intel Wi-Fi 7 BE201 CNVi (Lunar Lake)",
        firmware_prefix: "iwlwifi-bz-b0-fm-c0-",
    },
    IntelWifiDevice {
        device_id: 0xE440,
        family: IwlFamily::Be200,
        generation: WifiGeneration::Wifi7,
        cnvi: true,
        name: "Intel Wi-Fi 7 BE201 CNVi (Panther Lake)",
        firmware_prefix: "iwlwifi-sc-a0-fm-b0-",
    },
    IntelWifiDevice {
        device_id: 0x7740,
        family: IwlFamily::Be200,
        generation: WifiGeneration::Wifi7,
        cnvi: true,
        name: "Intel Wi-Fi 7 BE201 CNVi (Arrow Lake)",
        firmware_prefix: "iwlwifi-bz-b0-fm-c0-",
    },

    // --- Wi-Fi 6E (802.11ax 6 GHz) — AX210 / AX211 / AX411 ---
    IntelWifiDevice {
        device_id: 0x2725,
        family: IwlFamily::Ax210,
        generation: WifiGeneration::Wifi6E,
        cnvi: false,
        name: "Intel Wi-Fi 6E AX210 (Typhoon Peak)",
        firmware_prefix: "iwlwifi-ty-a0-gf-a0-",
    },
    IntelWifiDevice {
        device_id: 0x51F0,
        family: IwlFamily::Ax210,
        generation: WifiGeneration::Wifi6E,
        cnvi: true,
        name: "Intel Wi-Fi 6E AX211 CNVi (Alder Lake-P)",
        firmware_prefix: "iwlwifi-so-a0-gf-a0-",
    },
    IntelWifiDevice {
        device_id: 0x51F1,
        family: IwlFamily::Ax210,
        generation: WifiGeneration::Wifi6E,
        cnvi: true,
        name: "Intel Wi-Fi 6E AX211 CNVi (Raptor Lake-P)",
        firmware_prefix: "iwlwifi-so-a0-gf-a0-",
    },
    IntelWifiDevice {
        device_id: 0x54F0,
        family: IwlFamily::Ax210,
        generation: WifiGeneration::Wifi6E,
        cnvi: true,
        name: "Intel Wi-Fi 6E AX211 CNVi (Alder Lake-N)",
        firmware_prefix: "iwlwifi-so-a0-gf-a0-",
    },
    IntelWifiDevice {
        device_id: 0x7AF0,
        family: IwlFamily::Ax210,
        generation: WifiGeneration::Wifi6E,
        cnvi: true,
        name: "Intel Wi-Fi 6E AX211 CNVi (Alder/Raptor Lake-S)",
        firmware_prefix: "iwlwifi-so-a0-gf-a0-",
    },
    IntelWifiDevice {
        device_id: 0x7E40,
        family: IwlFamily::Ax210,
        generation: WifiGeneration::Wifi6E,
        cnvi: true,
        name: "Intel Wi-Fi 6E AX211 CNVi (Meteor Lake)",
        firmware_prefix: "iwlwifi-ma-b0-gf-a0-",
    },
    IntelWifiDevice {
        device_id: 0x7A70,
        family: IwlFamily::Ax411,
        generation: WifiGeneration::Wifi6E,
        cnvi: true,
        name: "Intel Wi-Fi 6E AX411 CNVi (DCT)",
        firmware_prefix: "iwlwifi-so-a0-gf4-a0-",
    },

    // --- Wi-Fi 6 (802.11ax) — AX200 / AX201 ---
    IntelWifiDevice {
        device_id: 0x2723,
        family: IwlFamily::Ax200,
        generation: WifiGeneration::Wifi6,
        cnvi: false,
        name: "Intel Wi-Fi 6 AX200 (Cyclone Peak)",
        firmware_prefix: "iwlwifi-cc-a0-",
    },
    IntelWifiDevice {
        device_id: 0x02F0,
        family: IwlFamily::Ax200,
        generation: WifiGeneration::Wifi6,
        cnvi: true,
        name: "Intel Wi-Fi 6 AX201 CNVi (Comet Lake-U)",
        firmware_prefix: "iwlwifi-QuZ-a0-hr-b0-",
    },
    IntelWifiDevice {
        device_id: 0x06F0,
        family: IwlFamily::Ax200,
        generation: WifiGeneration::Wifi6,
        cnvi: true,
        name: "Intel Wi-Fi 6 AX201 CNVi (Comet Lake-H/S)",
        firmware_prefix: "iwlwifi-QuZ-a0-hr-b0-",
    },
    IntelWifiDevice {
        device_id: 0x34F0,
        family: IwlFamily::Ax200,
        generation: WifiGeneration::Wifi6,
        cnvi: true,
        name: "Intel Wi-Fi 6 AX201 CNVi (Ice Lake)",
        firmware_prefix: "iwlwifi-Qu-b0-hr-b0-",
    },
    IntelWifiDevice {
        device_id: 0x43F0,
        family: IwlFamily::Ax200,
        generation: WifiGeneration::Wifi6,
        cnvi: true,
        name: "Intel Wi-Fi 6 AX201 CNVi (Tiger Lake-H)",
        firmware_prefix: "iwlwifi-QuZ-a0-hr-b0-",
    },
    IntelWifiDevice {
        device_id: 0xA0F0,
        family: IwlFamily::Ax200,
        generation: WifiGeneration::Wifi6,
        cnvi: true,
        name: "Intel Wi-Fi 6 AX201 CNVi (Tiger Lake-U)",
        firmware_prefix: "iwlwifi-QuZ-a0-hr-b0-",
    },

    // --- Wi-Fi 5 Wave 2 (802.11ac) — 9260 / 9560 / 9461 / 9462 ---
    IntelWifiDevice {
        device_id: 0x2526,
        family: IwlFamily::Mvm9000,
        generation: WifiGeneration::Wifi5,
        cnvi: false,
        name: "Intel Wireless-AC 9260 (Thunder Peak)",
        firmware_prefix: "iwlwifi-9260-th-b0-jf-b0-",
    },
    IntelWifiDevice {
        device_id: 0x9DF0,
        family: IwlFamily::Mvm9000,
        generation: WifiGeneration::Wifi5,
        cnvi: true,
        name: "Intel Wireless-AC 9560/9462 CNVi (Cannon Lake-U)",
        firmware_prefix: "iwlwifi-9000-pu-b0-jf-b0-",
    },
    IntelWifiDevice {
        device_id: 0xA370,
        family: IwlFamily::Mvm9000,
        generation: WifiGeneration::Wifi5,
        cnvi: true,
        name: "Intel Wireless-AC 9560 CNVi (Cannon Lake-H)",
        firmware_prefix: "iwlwifi-9000-pu-b0-jf-b0-",
    },
    IntelWifiDevice {
        device_id: 0x31DC,
        family: IwlFamily::Mvm9000,
        generation: WifiGeneration::Wifi5,
        cnvi: true,
        name: "Intel Wireless-AC 9560/9461 CNVi (Gemini Lake)",
        firmware_prefix: "iwlwifi-9000-pu-b0-jf-b0-",
    },

    // --- Wi-Fi 5 (802.11ac) — 8000 / 7000 MVM Series ---
    IntelWifiDevice {
        device_id: 0x24FD,
        family: IwlFamily::Mvm8000,
        generation: WifiGeneration::Wifi5,
        cnvi: false,
        name: "Intel Dual Band Wireless-AC 8265",
        firmware_prefix: "iwlwifi-8265-",
    },
    IntelWifiDevice {
        device_id: 0x24F3,
        family: IwlFamily::Mvm8000,
        generation: WifiGeneration::Wifi5,
        cnvi: false,
        name: "Intel Dual Band Wireless-AC 8260",
        firmware_prefix: "iwlwifi-8000C-",
    },
    IntelWifiDevice {
        device_id: 0x24F4,
        family: IwlFamily::Mvm8000,
        generation: WifiGeneration::Wifi5,
        cnvi: false,
        name: "Intel Dual Band Wireless-AC 8260 (SKU 2)",
        firmware_prefix: "iwlwifi-8000C-",
    },
    IntelWifiDevice {
        device_id: 0x095A,
        family: IwlFamily::Mvm7000,
        generation: WifiGeneration::Wifi5,
        cnvi: false,
        name: "Intel Dual Band Wireless-AC 7265",
        firmware_prefix: "iwlwifi-7265D-",
    },
    IntelWifiDevice {
        device_id: 0x095B,
        family: IwlFamily::Mvm7000,
        generation: WifiGeneration::Wifi5,
        cnvi: false,
        name: "Intel Dual Band Wireless-AC 7265 (SKU 2)",
        firmware_prefix: "iwlwifi-7265D-",
    },
    IntelWifiDevice {
        device_id: 0x24FB,
        family: IwlFamily::Mvm7000,
        generation: WifiGeneration::Wifi5,
        cnvi: false,
        name: "Intel Dual Band Wireless-AC 3168",
        firmware_prefix: "iwlwifi-3168-",
    },
    IntelWifiDevice {
        device_id: 0x3165,
        family: IwlFamily::Mvm7000,
        generation: WifiGeneration::Wifi5,
        cnvi: false,
        name: "Intel Dual Band Wireless-AC 3165",
        firmware_prefix: "iwlwifi-7265D-",
    },
    IntelWifiDevice {
        device_id: 0x3166,
        family: IwlFamily::Mvm7000,
        generation: WifiGeneration::Wifi5,
        cnvi: false,
        name: "Intel Dual Band Wireless-AC 3165 (SKU 2)",
        firmware_prefix: "iwlwifi-7265D-",
    },
    IntelWifiDevice {
        device_id: 0x08B1,
        family: IwlFamily::Mvm7000,
        generation: WifiGeneration::Wifi5,
        cnvi: false,
        name: "Intel Dual Band Wireless-AC 7260",
        firmware_prefix: "iwlwifi-7260-",
    },
    IntelWifiDevice {
        device_id: 0x08B2,
        family: IwlFamily::Mvm7000,
        generation: WifiGeneration::Wifi5,
        cnvi: false,
        name: "Intel Dual Band Wireless-AC 7260 (SKU 2)",
        firmware_prefix: "iwlwifi-7260-",
    },

    // --- Legacy Intel PRO/Wireless & Centrino (non-MVM) ---
    IntelWifiDevice {
        device_id: 0x4220,
        family: IwlFamily::Legacy,
        generation: WifiGeneration::Wifi3,
        cnvi: false,
        name: "Intel PRO/Wireless 2200BG (legacy)",
        firmware_prefix: "ipw2200-bss",
    },
    IntelWifiDevice {
        device_id: 0x4232,
        family: IwlFamily::Legacy,
        generation: WifiGeneration::Wifi4,
        cnvi: false,
        name: "Intel WiFi Link 5100 AGN",
        firmware_prefix: "iwlwifi-5000-",
    },
    IntelWifiDevice {
        device_id: 0x4237,
        family: IwlFamily::Legacy,
        generation: WifiGeneration::Wifi4,
        cnvi: false,
        name: "Intel WiFi Link 5100 (SKU 2)",
        firmware_prefix: "iwlwifi-5000-",
    },
    IntelWifiDevice {
        device_id: 0x422C,
        family: IwlFamily::Legacy,
        generation: WifiGeneration::Wifi4,
        cnvi: false,
        name: "Intel Centrino Advanced-N 6200",
        firmware_prefix: "iwlwifi-6000-",
    },
    IntelWifiDevice {
        device_id: 0x4239,
        family: IwlFamily::Legacy,
        generation: WifiGeneration::Wifi4,
        cnvi: false,
        name: "Intel Centrino Advanced-N 6200 (SKU 2)",
        firmware_prefix: "iwlwifi-6000-",
    },
    IntelWifiDevice {
        device_id: 0x422B,
        family: IwlFamily::Legacy,
        generation: WifiGeneration::Wifi4,
        cnvi: false,
        name: "Intel Centrino Ultimate-N 6300",
        firmware_prefix: "iwlwifi-6000-",
    },
    IntelWifiDevice {
        device_id: 0x4238,
        family: IwlFamily::Legacy,
        generation: WifiGeneration::Wifi4,
        cnvi: false,
        name: "Intel Centrino Ultimate-N 6300 (SKU 2)",
        firmware_prefix: "iwlwifi-6000-",
    },
];

/// Intel-based Killer Wi-Fi PCI subsystem ID catalog (`subvendor = 0x1A56`).
pub const KILLER_SUBSYSTEMS: &[KillerSubsystem] = &[
    // --- Killer Wi-Fi 7 BE1750 Series ---
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1773,
        killer_name: "Killer Wi-Fi 7 BE1750w",
        base_intel_model: "BE200",
        cnvi: false,
    },
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1774,
        killer_name: "Killer Wi-Fi 7 BE1750x",
        base_intel_model: "BE200",
        cnvi: false,
    },
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1791,
        killer_name: "Killer Wi-Fi 7 BE1750s",
        base_intel_model: "BE201 CNVi",
        cnvi: true,
    },
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1792,
        killer_name: "Killer Wi-Fi 7 BE1750i",
        base_intel_model: "BE201 CNVi",
        cnvi: true,
    },

    // --- Killer Wi-Fi 6E AX1690 Series (DCT) ---
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1691,
        killer_name: "Killer Wi-Fi 6E AX1690s",
        base_intel_model: "AX411 CNVi",
        cnvi: true,
    },
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1692,
        killer_name: "Killer Wi-Fi 6E AX1690i",
        base_intel_model: "AX411 CNVi",
        cnvi: true,
    },

    // --- Killer Wi-Fi 6E AX1675 Series ---
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1671,
        killer_name: "Killer Wi-Fi 6E AX1675s",
        base_intel_model: "AX211 CNVi",
        cnvi: true,
    },
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1672,
        killer_name: "Killer Wi-Fi 6E AX1675i",
        base_intel_model: "AX211 CNVi",
        cnvi: true,
    },
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1673,
        killer_name: "Killer Wi-Fi 6E AX1675w",
        base_intel_model: "AX210",
        cnvi: false,
    },
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1674,
        killer_name: "Killer Wi-Fi 6E AX1675x",
        base_intel_model: "AX210",
        cnvi: false,
    },

    // --- Killer Wi-Fi 6 AX1650 Series ---
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1651,
        killer_name: "Killer Wi-Fi 6 AX1650s",
        base_intel_model: "AX201 CNVi",
        cnvi: true,
    },
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1652,
        killer_name: "Killer Wi-Fi 6 AX1650i",
        base_intel_model: "AX201 CNVi",
        cnvi: true,
    },
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1653,
        killer_name: "Killer Wi-Fi 6 AX1650w",
        base_intel_model: "AX200",
        cnvi: false,
    },
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1654,
        killer_name: "Killer Wi-Fi 6 AX1650x",
        base_intel_model: "AX200",
        cnvi: false,
    },

    // --- Killer Wireless-AC 1550 Series (Wi-Fi 5 Wave 2) ---
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1550,
        killer_name: "Killer Wireless-AC 1550",
        base_intel_model: "9260",
        cnvi: false,
    },
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1551,
        killer_name: "Killer Wireless-AC 1550s",
        base_intel_model: "9560 CNVi",
        cnvi: true,
    },
    KillerSubsystem {
        subvendor_id: PCI_SUBVENDOR_KILLER,
        subdevice_id: 0x1552,
        killer_name: "Killer Wireless-AC 1550i",
        base_intel_model: "9560 CNVi",
        cnvi: true,
    },
];

pub fn lookup_intel_wifi(vendor_id: u16, device_id: u16) -> Option<&'static IntelWifiDevice> {
    if vendor_id != PCI_VENDOR_INTEL {
        return None;
    }
    INTEL_WIFI_DEVICES.iter().find(|d| d.device_id == device_id)
}

pub fn lookup_killer_subsystem(
    subvendor_id: u16,
    subdevice_id: u16,
) -> Option<&'static KillerSubsystem> {
    KILLER_SUBSYSTEMS
        .iter()
        .find(|k| k.subvendor_id == subvendor_id && k.subdevice_id == subdevice_id)
}
