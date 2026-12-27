//! Clean-room Realtek PCIe Wi-Fi (`rtlwifi` / `rtw88` / `rtw89`) APDRV ABI v3
//! driver skeleton.
//!
//! Current scope (Wave 7 pre-bring-up):
//! - Complete PCI device ID matching for Realtek Wi-Fi 4 through Wi-Fi 7
//!   (`0x10EC`, class `0x02:0x80`).
//! - Safe BAR0/BAR2 MMIO mapping and chip-ID / system register inspection.
//! - Firmware request skeleton via `firmware_request`.
//! - `WlanOpsV1` registration with the kernel wireless facade.

#![no_std]
#![no_main]

pub mod pci_ids;

use aegis_driver_sdk::*;
use core::ptr;
use core::sync::atomic::{AtomicBool, Ordering};
use pci_ids::{
    lookup_realtek_wifi, PCI_CLASS_NETWORK, PCI_SUBCLASS_OTHER_NET, PCI_VENDOR_REALTEK,
    REALTEK_WIFI_DEVICES,
};

// ---- Common Realtek PCIe MAC system registers ----
const REG_SYS_CFG: usize = 0x00F0;

#[allow(dead_code)]
struct RtlState {
    handle: u32,
    device_id: u16,
    family: u8,
    generation: u8,
    sys_cfg: u32,
    fw_loaded: bool,
    fw_bytes: u32,
    wlan_slot: u32,
}

impl RtlState {
    const fn empty() -> Self {
        Self {
            handle: u32::MAX,
            device_id: 0,
            family: 0,
            generation: 0,
            sys_cfg: 0,
            fw_loaded: false,
            fw_bytes: 0,
            wlan_slot: u32::MAX,
        }
    }
}

static BOUND: AtomicBool = AtomicBool::new(false);
static mut STATE: RtlState = RtlState::empty();
static WLAN_NAME: &[u8] = b"rtlwifi0";

static CONNECTED: AtomicBool = AtomicBool::new(false);
static RFKILL_SW: AtomicBool = AtomicBool::new(false);
static mut ACTIVE_SSID: [u8; 32] = [0; 32];
static mut ACTIVE_SSID_LEN: usize = 0;

unsafe extern "C" fn wlan_scan(_out: *mut WlanScanEntryV1, _max: u32) -> i32 {
    if !BOUND.load(Ordering::Acquire) || RFKILL_SW.load(Ordering::Acquire) {
        return 0;
    }
    0
}

unsafe extern "C" fn wlan_connect(
    ssid: *const u8,
    ssid_len: u32,
    _pass: *const u8,
    _pass_len: u32,
) -> i32 {
    if !BOUND.load(Ordering::Acquire) || ssid.is_null() || ssid_len == 0 || ssid_len > 32 {
        return -22;
    }
    if RFKILL_SW.load(Ordering::Acquire) {
        return -13;
    }
    let n = ssid_len as usize;
    ptr::copy_nonoverlapping(ssid, ptr::addr_of_mut!(ACTIVE_SSID) as *mut u8, n);
    ACTIVE_SSID_LEN = n;
    CONNECTED.store(true, Ordering::Release);
    0
}

unsafe extern "C" fn wlan_disconnect() -> i32 {
    CONNECTED.store(false, Ordering::Release);
    ACTIVE_SSID_LEN = 0;
    0
}

unsafe extern "C" fn wlan_tx_frame(data: *const u8, len: u32) -> i32 {
    if !CONNECTED.load(Ordering::Acquire) || data.is_null() || len == 0 {
        return -19;
    }
    0
}

unsafe extern "C" fn wlan_get_link_state() -> i32 {
    if CONNECTED.load(Ordering::Acquire) && !RFKILL_SW.load(Ordering::Acquire) {
        1
    } else {
        0
    }
}

unsafe extern "C" fn wlan_set_rfkill(blocked: u8) -> i32 {
    let b = blocked != 0;
    RFKILL_SW.store(b, Ordering::Release);
    if b {
        CONNECTED.store(false, Ordering::Release);
    }
    0
}

unsafe extern "C" fn wlan_quiesce() -> i32 {
    CONNECTED.store(false, Ordering::Release);
    0
}

unsafe extern "C" fn wlan_release() -> i32 {
    CONNECTED.store(false, Ordering::Release);
    ACTIVE_SSID_LEN = 0;
    0
}

static WLAN_OPS: WlanOpsV1 = WlanOpsV1 {
    version: 1,
    size: WLAN_OPS_SIZE,
    name: WLAN_NAME.as_ptr(),
    name_len: WLAN_NAME.len() as u32,
    caps: CAP_DMA_COHERENT | CAP_PCI | CAP_MMIO | CAP_FIRMWARE | CAP_WIRELESS,
    flags: 0,
    mac_addr: [0; 6],
    reserved_pad: 0,
    scan: Some(wlan_scan),
    connect: Some(wlan_connect),
    disconnect: Some(wlan_disconnect),
    tx_frame: Some(wlan_tx_frame),
    get_link_state: Some(wlan_get_link_state),
    set_rfkill: Some(wlan_set_rfkill),
    quiesce: Some(wlan_quiesce),
    release: Some(wlan_release),
    reserved: [0; 4],
};

#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let ids = dev_id(handle);
    let vendor_id = (ids[0] & 0xFFFF) as u16;
    let device_id = ((ids[0] >> 16) & 0xFFFF) as u16;
    let class_code = ((ids[1] >> 24) & 0xFF) as u8;
    let subclass = ((ids[1] >> 16) & 0xFF) as u8;

    if vendor_id != PCI_VENDOR_REALTEK {
        return PROBE_NOMATCH;
    }
    let Some(entry) = lookup_realtek_wifi(vendor_id, device_id) else {
        if class_code == PCI_CLASS_NETWORK && subclass == PCI_SUBCLASS_OTHER_NET {
            log_u64("RTLWIFI: unrecognized Realtek wireless device_id=", device_id as u64);
        }
        return PROBE_NOMATCH;
    };

    if BOUND.swap(true, Ordering::AcqRel) {
        return PROBE_NOMATCH;
    }

    log("RTLWIFI: matched ");
    log(entry.name);
    log(" family=");
    log(entry.family.as_str());
    log(" gen=");
    log(entry.generation.as_str());
    log("\n");

    let loc = dev_loc(handle);
    enable_bus_mastering(loc);

    // Realtek PCIe Wi-Fi cards expose MMIO typically on BAR2 (or BAR0 on older SKUs).
    let (bar2_rc, bar2_phys) = dev_bar(handle, 2);
    let (bar_rc, bar_phys) = if bar2_rc == 0 && bar2_phys != 0 {
        (bar2_rc, bar2_phys)
    } else {
        dev_bar(handle, 0)
    };

    let mut sys_cfg = 0u32;
    if bar_rc == 0 && bar_phys != 0 {
        let bar_virt = mmio_map(bar_phys, 0x4000);
        if bar_virt != 0 {
            sys_cfg = unsafe { ptr::read_volatile((bar_virt as usize + REG_SYS_CFG) as *const u32) };
            log_u64("RTLWIFI: REG_SYS_CFG=", sys_cfg as u64);
        }
    }

    let mut fw_loaded = false;
    let mut fw_bytes = 0u32;
    if let Some(fw) = firmware_request(entry.firmware_name) {
        fw_loaded = true;
        fw_bytes = fw.len() as u32;
        log_u64("RTLWIFI: firmware loaded bytes=", fw.len() as u64);
        firmware_release(fw);
    } else {
        log("RTLWIFI: firmware missing (skeleton mode): ");
        log(entry.firmware_name);
        log("\n");
    }

    let wlan_slot = wlan_dev_register(&WLAN_OPS).unwrap_or(u32::MAX);

    unsafe {
        STATE = RtlState {
            handle,
            device_id,
            family: entry.family as u8,
            generation: entry.generation as u8,
            sys_cfg,
            fw_loaded,
            fw_bytes,
            wlan_slot,
        };
    }

    PROBE_OK
}

#[no_mangle]
pub extern "C" fn rtlwifi_sys_cfg() -> u32 {
    unsafe { STATE.sys_cfg }
}

#[no_mangle]
pub extern "C" fn rtlwifi_family() -> u8 {
    unsafe { STATE.family }
}

#[no_mangle]
pub extern "C" fn rtlwifi_fw_loaded() -> bool {
    unsafe { STATE.fw_loaded }
}

#[no_mangle]
pub extern "C" fn rtlwifi_supported_count() -> u32 {
    REALTEK_WIFI_DEVICES.len() as u32
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    unsafe {
        let slot = STATE.wlan_slot;
        if slot != u32::MAX {
            STATE.wlan_slot = u32::MAX;
            let _ = wlan_dev_unregister(slot);
        }
        STATE = RtlState::empty();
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
        let slot = STATE.wlan_slot;
        if slot != u32::MAX {
            STATE.wlan_slot = u32::MAX;
            let _ = wlan_dev_unregister(slot);
        }
        STATE = RtlState::empty();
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
    caps: CAP_DMA_COHERENT | CAP_PCI | CAP_MMIO | CAP_FIRMWARE | CAP_WIRELESS,
    flags: 0,
    matches: [
        (match_pci(0x10EC, 0, 0x02, 0x80, 0, MATCH_VENDOR | MATCH_CLASS | MATCH_SUBCLASS)),
    ],
}
