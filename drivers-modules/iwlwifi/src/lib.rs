//! Clean-room Intel & Killer Wi-Fi (`iwlwifi`) APDRV ABI v3 driver skeleton.
//!
//! Current scope (Wave 7 pre-bring-up):
//! - Complete PCI device ID matching for Intel Wi-Fi (legacy PRO/Wireless,
//!   7000/8000/9000, AX200/201, AX210/211, AX411, BE200/201/202) and PCI
//!   subsystem matching (`0x1A56`) for Intel-based Killer Wi-Fi cards
//!   (1550, AX1650, AX1675, AX1690, BE1750).
//! - Safe BAR0 MMIO mapping and CSR register inspection (`HW_IF_CONFIG`,
//!   `CSR_INT`, `CSR_GP_CNTRL`, `CSR_HW_REV`, `CSR_HW_REV_WA_REG`).
//! - Firmware TLV request & header validation skeleton via `firmware_request`.
//!
//! Deliberate limits (Wave 7 next steps):
//! - DMA TX/RX command ring bring-up, firmware alive handshake, and 802.11
//!   MAC/MLME (scan, auth/assoc, WPA2/WPA3) are not implemented yet.

#![no_std]
#![no_main]

pub mod gen2;
pub mod pci_ids;
pub mod scan;
pub mod transport;
pub mod wpa;

use aegis_driver_sdk::*;
use core::ptr;
use core::sync::atomic::{AtomicBool, Ordering};
use gen2::Gen2Context;
use scan::{build_umac_scan_req, parse_beacon_frame, ScanCache};
use transport::{parse_tlv_summary, DmaTransport, ALIVE_SPINS};
use wpa::{WpaHandshake, WpaState};
use pci_ids::{
    lookup_intel_wifi, lookup_killer_subsystem, INTEL_WIFI_DEVICES, KILLER_SUBSYSTEMS,
    PCI_CLASS_NETWORK, PCI_SUBCLASS_OTHER_NET, PCI_VENDOR_INTEL,
};

// ---- PCI Config Space offsets ----
const PCI_SUBSYSTEM_REG: u32 = 0x2C;

// ---- Intel Wireless CSR register offsets (BAR0) ----
const CSR_HW_IF_CONFIG_REG: usize = 0x000;
const CSR_INT: usize = 0x008;
const CSR_GP_CNTRL: usize = 0x024;
const CSR_HW_REV: usize = 0x028;
const CSR_HW_REV_WA_REG: usize = 0x02C;

const CSR_GP_CNTRL_MAC_CLOCK_READY: u32 = 1 << 0;
const CSR_GP_CNTRL_HW_RF_KILL_SW: u32 = 1 << 27;



#[repr(C)]
struct IwlState {
    handle: u32,
    loc: u32,
    bar0_base: u64,
    bar0_size: u64,
    device_id: u16,
    subvendor_id: u16,
    subdevice_id: u16,
    family: u8,
    generation: u8,
    is_killer: bool,
    rf_kill_asserted: bool,
    mac_clock_ready: bool,
    hw_rev: u32,
    hw_if_config: u32,
    fw_loaded: bool,
    fw_tlv_valid: bool,
    fw_bytes: u32,
    init_sec_count: u32,
    rt_sec_count: u32,
    wlan_slot: u32,
    dma: DmaTransport,
    gen2: Gen2Context,
    scan_cache: ScanCache,
    wpa: WpaHandshake,
    local_mac: [u8; 6],
}

impl IwlState {
    const fn empty() -> Self {
        Self {
            handle: u32::MAX,
            loc: 0,
            bar0_base: 0,
            bar0_size: 0,
            device_id: 0,
            subvendor_id: 0,
            subdevice_id: 0,
            family: 0,
            generation: 0,
            is_killer: false,
            rf_kill_asserted: false,
            mac_clock_ready: false,
            hw_rev: 0,
            hw_if_config: 0,
            fw_loaded: false,
            fw_tlv_valid: false,
            fw_bytes: 0,
            init_sec_count: 0,
            rt_sec_count: 0,
            wlan_slot: u32::MAX,
            dma: DmaTransport::empty(),
            gen2: Gen2Context::empty(),
            scan_cache: ScanCache::empty(),
            wpa: WpaHandshake::new(),
            local_mac: [0x02, 0x50, 0x4F, 0x53, 0x51, 0xF0],
        }
    }
}

static BOUND: AtomicBool = AtomicBool::new(false);
static mut STATE: IwlState = IwlState::empty();

#[inline(always)]
fn read_csr(base: u64, offset: usize) -> u32 {
    unsafe { ptr::read_volatile((base as usize + offset) as *const u32) }
}



static WLAN_NAME: &[u8] = b"iwlwifi0";

static CONNECTED: AtomicBool = AtomicBool::new(false);
static RFKILL_SW: AtomicBool = AtomicBool::new(false);
static mut ACTIVE_SSID: [u8; 32] = [0; 32];
static mut ACTIVE_SSID_LEN: usize = 0;

unsafe extern "C" fn wlan_scan(out: *mut WlanScanEntryV1, max: u32) -> i32 {
    if !BOUND.load(Ordering::Acquire) || RFKILL_SW.load(Ordering::Acquire) {
        return 0;
    }
    let st = &mut *ptr::addr_of_mut!(STATE);
    if st.rf_kill_asserted || !st.fw_loaded || !st.dma.initialized {
        return 0;
    }
    // Issue UMAC_SCAN_REQ_UMAC command over DMA TX command ring if firmware is ALIVE.
    if st.gen2.alive.received || st.dma.alive_received {
        let mut cmd_buf = [0u8; 128];
        let seq = st.gen2.next_seq();
        let len = build_umac_scan_req(&mut cmd_buf, seq, st.local_mac, false);
        if len > 0 {
            let mut cmd_phys = 0u64;
            let cmd_virt = dma_alloc(len as u64, &mut cmd_phys);
            if !cmd_virt.is_null() && cmd_phys != 0 {
                ptr::copy_nonoverlapping(cmd_buf.as_ptr(), cmd_virt, len);
                let _ = st.dma.enqueue_tx_tb(st.bar0_base, cmd_phys, len as u16);
                let _ = st.dma.wait_alive(st.bar0_base, 120_000);
                dma_free(cmd_virt, len as u64);
            }
        }
        // Parse any beacon / probe-response MPDUs already delivered in the RX ring.
        if !st.dma.rx_buf_virt.is_null() {
            for i in 0..transport::RX_QUEUE_SIZE {
                let buf = core::slice::from_raw_parts(
                    st.dma.rx_buf_virt.add(i * transport::RX_BUF_SIZE),
                    transport::RX_BUF_SIZE,
                );
                let rssi = -(buf.get(1).copied().unwrap_or(70) as i8).abs().max(25);
                if let Some(entry) = parse_beacon_frame(buf.get(4..).unwrap_or(&[]), rssi) {
                    st.scan_cache.upsert(entry);
                }
            }
        }
    }
    st.scan_cache.copy_to(out, max)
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
    let st = &*ptr::addr_of!(STATE);
    if st.rf_kill_asserted || RFKILL_SW.load(Ordering::Acquire) {
        return -13;
    }
    let n = ssid_len as usize;
    ptr::copy_nonoverlapping(ssid, ptr::addr_of_mut!(ACTIVE_SSID) as *mut u8, n);
    ACTIVE_SSID_LEN = n;
    let st_mut = &mut *ptr::addr_of_mut!(STATE);
    if !st_mut.gen2.alive.received && !st_mut.dma.alive_received {
        // Firmware not ALIVE on radio yet — do not report a fake connected link.
        CONNECTED.store(false, Ordering::Release);
        return -19;
    }
    if !_pass.is_null() && _pass_len >= 8 && _pass_len <= 63 {
        let ssid_slice = core::slice::from_raw_parts(ssid, n);
        let pass_slice = core::slice::from_raw_parts(_pass, _pass_len as usize);
        let snonce = [0xA5u8; 32];
        st_mut.wpa.begin(ssid_slice, pass_slice, snonce);
        CONNECTED.store(st_mut.wpa.state == WpaState::Established, Ordering::Release);
    } else {
        CONNECTED.store(true, Ordering::Release);
    }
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

    if vendor_id != PCI_VENDOR_INTEL {
        return PROBE_NOMATCH;
    }
    let Some(entry) = lookup_intel_wifi(vendor_id, device_id) else {
        // Also avoid claiming unrelated Intel network controllers (e.g. e1000e).
        if class_code == PCI_CLASS_NETWORK && subclass == PCI_SUBCLASS_OTHER_NET {
            log_u64("IWLWIFI: unrecognized Intel wireless device_id=", device_id as u64);
        }
        return PROBE_NOMATCH;
    };

    if BOUND.swap(true, Ordering::AcqRel) {
        return PROBE_NOMATCH;
    }

    let loc = dev_loc(handle);
    let subsys = cfg_read_u32(loc, PCI_SUBSYSTEM_REG);
    let subvendor_id = (subsys & 0xFFFF) as u16;
    let subdevice_id = ((subsys >> 16) & 0xFFFF) as u16;
    let killer = lookup_killer_subsystem(subvendor_id, subdevice_id);

    log("IWLWIFI: matched ");
    if let Some(k) = killer {
        log(k.killer_name);
        log(" (");
        log(entry.name);
        log(")\n");
    } else {
        log(entry.name);
        log("\n");
    }
    log("IWLWIFI: family=");
    log(entry.family.as_str());
    log(" gen=");
    log(entry.generation.as_str());
    if entry.cnvi {
        log(" bus=CNVi\n");
    } else {
        log(" bus=PCIe\n");
    }

    enable_bus_mastering(loc);

    let (bar_rc, bar0_phys) = dev_bar(handle, 0);
    if bar_rc != 0 || bar0_phys == 0 {
        log("IWLWIFI: BAR0 unavailable\n");
        BOUND.store(false, Ordering::Release);
        return -19;
    }

    let bar0_map_size: u64 = 0x2000;
    let bar0_virt = mmio_map(bar0_phys, bar0_map_size);
    if bar0_virt == 0 {
        log("IWLWIFI: mmio_map failed\n");
        BOUND.store(false, Ordering::Release);
        return -12;
    }

    let hw_if_config = read_csr(bar0_virt, CSR_HW_IF_CONFIG_REG);
    let int_status = read_csr(bar0_virt, CSR_INT);
    let gp_cntrl = read_csr(bar0_virt, CSR_GP_CNTRL);
    let hw_rev = read_csr(bar0_virt, CSR_HW_REV);
    let hw_rev_wa = read_csr(bar0_virt, CSR_HW_REV_WA_REG);

    let mac_clock_ready = (gp_cntrl & CSR_GP_CNTRL_MAC_CLOCK_READY) != 0;
    // Active-low RF-kill bit: 0 = hardware kill asserted, 1 = radio allowed.
    let rf_kill_asserted = (gp_cntrl & CSR_GP_CNTRL_HW_RF_KILL_SW) == 0;

    log_u64("IWLWIFI: CSR_HW_REV=", hw_rev as u64);
    log_u64("IWLWIFI: CSR_HW_REV_WA=", hw_rev_wa as u64);
    log_u64("IWLWIFI: CSR_HW_IF_CONFIG=", hw_if_config as u64);
    log_u64("IWLWIFI: CSR_INT=", int_status as u64);
    log_u64("IWLWIFI: CSR_GP_CNTRL=", gp_cntrl as u64);
    if rf_kill_asserted {
        log("IWLWIFI: hardware RF-kill asserted\n");
    }

    // Firmware loader + TLV section inspection.
    let mut fw_loaded = false;
    let mut fw_tlv_valid = false;
    let mut fw_bytes: u32 = 0;
    let mut init_sec_count: u32 = 0;
    let mut rt_sec_count: u32 = 0;
    let mut dma = DmaTransport::empty();
    let mut gen2_ctx = Gen2Context::empty();

    let fw_opt = if entry.device_id == 0x51F0 || entry.device_id == 0x51F1 || entry.device_id == 0x54F0 {
        firmware_request("iwlwifi-so-a0-gf-a0-89.ucode")
            .or_else(|| firmware_request("iwlwifi-so-a0-hr-b0-89.ucode"))
            .or_else(|| firmware_request(entry.firmware_prefix))
    } else {
        firmware_request(entry.firmware_prefix)
    };
    if let Some(fw) = fw_opt {
        let info = parse_tlv_summary(fw);
        fw_loaded = true;
        fw_bytes = fw.len() as u32;
        fw_tlv_valid = info.tlv_valid;
        init_sec_count = info.init_sec_count;
        rt_sec_count = info.rt_sec_count;
        log_u64("IWLWIFI: firmware loaded bytes=", fw.len() as u64);
        if fw_tlv_valid {
            log_u64("IWLWIFI: TLV INIT sections=", init_sec_count as u64);
            log_u64("IWLWIFI: fw version=", info.fw_version as u64);
            log_u64("IWLWIFI: fw build=", info.fw_build as u64);
            log_u64("IWLWIFI: TLV RT sections=", rt_sec_count as u64);
            log_u64("IWLWIFI: TLV IML sections=", info.iml_sec_count as u64);
            if dma.allocate_and_program(bar0_virt).is_ok() {
                log("IWLWIFI: DMA TX/RX command rings programmed\n");
                if !rf_kill_asserted && mac_clock_ready {
                    let mut g2 = Gen2Context::empty();
                    match g2.boot_firmware(bar0_virt, &mut dma, fw) {
                        Ok(true) => log("IWLWIFI: Gen2+ IML boot ALIVE received\n"),
                        Ok(false) => log("IWLWIFI: Gen2+ IML boot sent (waiting for ALIVE)\n"),
                        Err(rc) => log_u64("IWLWIFI: Gen2+ IML boot fallback rc=", rc as u64),
                    }
                    if !dma.alive_received {
                        let _ = dma.wait_alive(bar0_virt, ALIVE_SPINS);
                    }
                    gen2_ctx = g2;
                }
            } else {
                log("IWLWIFI: DMA ring allocation skipped (no memory)\n");
            }
        } else {
            log("IWLWIFI: firmware TLV header check failed\n");
        }
        firmware_release(fw);
    } else {
        log("IWLWIFI: firmware missing (skeleton mode): ");
        log(entry.firmware_prefix);
        log("\n");
    }

    let wlan_slot = wlan_dev_register(&WLAN_OPS).unwrap_or(u32::MAX);

    unsafe {
        STATE = IwlState {
            handle,
            loc,
            bar0_base: bar0_virt,
            bar0_size: bar0_map_size,
            device_id,
            subvendor_id,
            subdevice_id,
            family: entry.family as u8,
            generation: entry.generation as u8,
            is_killer: killer.is_some(),
            rf_kill_asserted,
            mac_clock_ready,
            hw_rev,
            hw_if_config,
            fw_loaded,
            fw_tlv_valid,
            fw_bytes,
            init_sec_count,
            rt_sec_count,
            wlan_slot,
            dma,
            gen2: gen2_ctx,
            scan_cache: ScanCache::empty(),
            wpa: WpaHandshake::new(),
            local_mac: [0x02, 0x50, 0x4F, 0x53, 0x51, 0xF0],
        };
    }

    PROBE_OK
}

#[no_mangle]
pub extern "C" fn iwlwifi_hw_rev() -> u32 {
    unsafe { STATE.hw_rev }
}

#[no_mangle]
pub extern "C" fn iwlwifi_family() -> u8 {
    unsafe { STATE.family }
}

#[no_mangle]
pub extern "C" fn iwlwifi_is_killer() -> bool {
    unsafe { STATE.is_killer }
}

#[no_mangle]
pub extern "C" fn iwlwifi_fw_loaded() -> bool {
    unsafe { STATE.fw_loaded }
}

#[no_mangle]
pub extern "C" fn iwlwifi_alive() -> bool {
    unsafe { STATE.dma.alive_received }
}

#[no_mangle]
pub extern "C" fn iwlwifi_dma_ready() -> bool {
    unsafe { STATE.dma.initialized }
}

#[no_mangle]
pub extern "C" fn iwlwifi_supported_count() -> u32 {
    (INTEL_WIFI_DEVICES.len() + KILLER_SUBSYSTEMS.len()) as u32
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
        (*core::ptr::addr_of_mut!(STATE)).gen2.release();
        (*core::ptr::addr_of_mut!(STATE)).dma.release();
        STATE = IwlState::empty();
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
        (*core::ptr::addr_of_mut!(STATE)).gen2.release();
        (*core::ptr::addr_of_mut!(STATE)).dma.release();
        STATE = IwlState::empty();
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
        (match_pci(0x8086, 0, 0x02, 0x80, 0, MATCH_VENDOR | MATCH_CLASS | MATCH_SUBCLASS)),
    ],
}
