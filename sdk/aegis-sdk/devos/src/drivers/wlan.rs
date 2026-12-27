//! Kernel-side 802.11 Wireless LAN driver facade (APDRV ABI v3, CAP_WIRELESS).
//!
//! Mirrors the `audio_register` / `audio_unregister` module registration
//! contract in `src/drivers/audio.rs` so signed wireless APDRV modules such as
//! `iwlwifi.apdrv` can bind live at boot.

use crate::sync::Spinlock;

pub const WLAN_ABI_VERSION: u32 = 1;
pub const MAX_MODULE_WLAN: usize = 4;

pub const WLAN_OK: i32 = 0;
pub const WLAN_ERR_BOUNDS: i32 = -22;
pub const WLAN_ERR_BUSY: i32 = -16;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct WlanScanEntryV1 {
    pub bssid: [u8; 6],
    pub channel: u8,
    pub rssi_dbm: i8,
    pub ssid: [u8; 32],
    pub ssid_len: u8,
    pub security_flags: u8,
    pub reserved: u16,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct WlanOpsV1 {
    pub version: u32,
    pub size: u32,
    pub name: *const u8,
    pub name_len: u32,
    pub caps: u32,
    pub flags: u32,
    pub mac_addr: [u8; 6],
    pub reserved_pad: u16,
    pub scan: Option<unsafe extern "C" fn(out: *mut WlanScanEntryV1, max: u32) -> i32>,
    pub connect: Option<
        unsafe extern "C" fn(
            ssid: *const u8,
            ssid_len: u32,
            passphrase: *const u8,
            pass_len: u32,
        ) -> i32,
    >,
    pub disconnect: Option<unsafe extern "C" fn() -> i32>,
    pub tx_frame: Option<unsafe extern "C" fn(data: *const u8, len: u32) -> i32>,
    pub get_link_state: Option<unsafe extern "C" fn() -> i32>,
    pub set_rfkill: Option<unsafe extern "C" fn(blocked: u8) -> i32>,
    pub quiesce: Option<unsafe extern "C" fn() -> i32>,
    pub release: Option<unsafe extern "C" fn() -> i32>,
    pub reserved: [u32; 4],
}

unsafe impl Sync for WlanOpsV1 {}
unsafe impl Send for WlanOpsV1 {}

static MODULE_WLAN: Spinlock<[Option<WlanOpsV1>; MAX_MODULE_WLAN]> =
    Spinlock::new([None; MAX_MODULE_WLAN]);

pub fn registered_count() -> usize {
    MODULE_WLAN
        .lock()
        .iter()
        .filter(|entry| entry.is_some())
        .count()
}


/// Snapshot registered wireless adapters and invoke `f` outside the lock.
pub fn for_each_registered(mut f: impl FnMut(usize, &str, [u8; 6], u32, i32)) {
    let snapshot = *MODULE_WLAN.lock();
    for (slot, entry) in snapshot.iter().enumerate() {
        let Some(ops) = entry else {
            continue;
        };
        let name = if !ops.name.is_null() && ops.name_len > 0 && ops.name_len <= 31 {
            let bytes = unsafe { core::slice::from_raw_parts(ops.name, ops.name_len as usize) };
            core::str::from_utf8(bytes).unwrap_or("wlan")
        } else {
            "wlan"
        };
        let link = ops
            .get_link_state
            .map(|cb| unsafe { cb() })
            .unwrap_or(0);
        f(slot, name, ops.mac_addr, ops.flags, link);
    }
}

/// `wlan_register(ops, out_slot: *mut u32) -> i32` (ABI v3, CAP_WIRELESS).
pub extern "C" fn driver_wlan_register(ops: *const WlanOpsV1, out_slot: *mut u32) -> i32 {
    if ops.is_null() || out_slot.is_null() {
        return WLAN_ERR_BOUNDS;
    }
    let table = unsafe { &*ops };
    if table.version != WLAN_ABI_VERSION
        || table.size as usize != core::mem::size_of::<WlanOpsV1>()
        || table.name.is_null()
        || table.name_len == 0
        || table.name_len > 31
    {
        return WLAN_ERR_BOUNDS;
    }
    let mut registry = MODULE_WLAN.lock();
    let Some(slot) = registry.iter().position(|entry| entry.is_none()) else {
        return WLAN_ERR_BUSY;
    };
    registry[slot] = Some(*table);
    unsafe { out_slot.write(slot as u32) };
    drop(registry);
    let name = if !table.name.is_null() && table.name_len > 0 && table.name_len <= 31 {
        let bytes = unsafe { core::slice::from_raw_parts(table.name, table.name_len as usize) };
        core::str::from_utf8(bytes).unwrap_or("wlan")
    } else {
        "wlan"
    };
    let (vendor_str, model_str) = if name.starts_with("killer-") {
        ("Killer (Intel)", "Intel Killer Wi-Fi (APDRV)")
    } else if name.starts_with("rtl") || name.starts_with("rtw") {
        ("Realtek", "Realtek Wi-Fi (APDRV)")
    } else {
        ("Intel", "Intel Wi-Fi (APDRV)")
    };
    let _ = crate::drivers::purple_detect::register(
        crate::drivers::purple_detect::DeviceCategory::Network,
        name,
        vendor_str,
        model_str,
        "APDRV",
        slot as u64,
        0,
        crate::drivers::purple_detect::DeviceState::Active,
    );
    crate::drivers::serial::println("WLAN: registered wireless module (PurpleDetect + AegisDetect + VoidGate POSTROUTE)");
    WLAN_OK
}

/// `wlan_unregister(slot) -> i32`: quiesce and release, then detach.
pub extern "C" fn driver_wlan_unregister(slot: u32) -> i32 {
    let entry = {
        let mut registry = MODULE_WLAN.lock();
        match registry.get_mut(slot as usize).and_then(Option::take) {
            Some(entry) => entry,
            None => return WLAN_ERR_BOUNDS,
        }
    };
    if let Some(quiesce) = entry.quiesce {
        let _ = unsafe { quiesce() };
    }
    if let Some(release) = entry.release {
        let _ = unsafe { release() };
    }
    WLAN_OK
}

pub fn any_link_up() -> bool {
    let snapshot = *MODULE_WLAN.lock();
    for entry in snapshot.iter().flatten() {
        if let Some(cb) = entry.get_link_state {
            if unsafe { cb() } > 0 {
                return true;
            }
        }
    }
    false
}

/// Scan PCI for Intel Wi-Fi & Intel-based Killer Wi-Fi controllers (`0x8086`,
/// class `0x02:0x80`) and register them with PurpleDetect.
pub fn init() {
    use crate::drivers::pci;
    use crate::drivers::purple_detect::{self, DeviceCategory, DeviceState};

    pci::for_each_device(|dev| {
        if dev.class_id != 0x02 || dev.subclass_id != 0x80 {
            return;
        }
        let (vendor_str, model_str) = match dev.vendor_id {
            0x8086 => {
                let subsys = pci::read_config_u32(dev.bus, dev.slot, dev.func, 0x2C);
                let subvendor = (subsys & 0xFFFF) as u16;
                if subvendor == 0x1A56 {
                    ("Killer (Intel)", "Intel Killer Wi-Fi (iwlwifi)")
                } else {
                    ("Intel", "Intel Wi-Fi (iwlwifi)")
                }
            }
            0x10EC => ("Realtek", "Realtek Wi-Fi (rtlwifi/rtw88/rtw89)"),
            _ => return,
        };
        let _ = purple_detect::register(
            DeviceCategory::Network,
            "wlan",
            vendor_str,
            model_str,
            "PCI",
            dev.bar_addr_64(0),
            dev.irq_line,
            DeviceState::Supported,
        );
    });
}

/// Transmit a wireless frame through VoidGate `POSTROUTE` enforcement first
/// (fail-closed: dropped if VoidGate denies or is not ready for non-DHCP).
pub fn tx_frame_checked(slot: usize, frame: &[u8]) -> Result<(), &'static str> {
    if !crate::kernel::sys_services::dispatch_postroute(frame) {
        return Err("VoidGate dropped wireless TX frame");
    }
    let ops = {
        let reg = MODULE_WLAN.lock();
        reg.get(slot).and_then(|e| *e)
    }
    .ok_or("No wireless adapter at slot")?;
    let Some(tx) = ops.tx_frame else {
        return Err("Wireless adapter does not implement tx_frame");
    };
    let rc = unsafe { tx(frame.as_ptr(), frame.len() as u32) };
    if rc < 0 {
        return Err("Wireless driver rejected TX frame");
    }
    Ok(())
}

static ACTIVE_SSID: Spinlock<([u8; 32], usize)> = Spinlock::new(([0u8; 32], 0));

pub fn active_ssid(out: &mut [u8; 32]) -> usize {
    let guard = ACTIVE_SSID.lock();
    out[..guard.1].copy_from_slice(&guard.0[..guard.1]);
    guard.1
}

pub fn scan(out: &mut [WlanScanEntryV1]) -> usize {
    if out.is_empty() {
        return 0;
    }
    let snapshot = *MODULE_WLAN.lock();
    let mut total = 0usize;
    for entry in snapshot.iter().flatten() {
        if total >= out.len() {
            break;
        }
        if let Some(cb) = entry.scan {
            let rem = (out.len() - total) as u32;
            let n = unsafe { cb(out.as_mut_ptr().add(total), rem) };
            if n > 0 {
                total = (total + n as usize).min(out.len());
            }
        }
    }
    total
}

pub fn connect(ssid: &str, passphrase: &str) -> Result<(), &'static str> {
    if ssid.is_empty() || ssid.len() > 32 {
        return Err("Invalid SSID length (must be 1..=32 bytes)");
    }
    let snapshot = *MODULE_WLAN.lock();
    let mut found_adapter = false;
    for entry in snapshot.iter().flatten() {
        found_adapter = true;
        if let Some(cb) = entry.connect {
            let rc = unsafe {
                cb(
                    ssid.as_ptr(),
                    ssid.len() as u32,
                    passphrase.as_ptr(),
                    passphrase.len() as u32,
                )
            };
            if rc == 0 {
                let mut g = ACTIVE_SSID.lock();
                let n = ssid.len().min(32);
                g.0[..n].copy_from_slice(&ssid.as_bytes()[..n]);
                g.1 = n;
                return Ok(());
            }
            if rc == -13 {
                return Err("Wi-Fi RF-kill switch is active");
            }
            return Err("Wi-Fi adapter rejected connection (check passphrase/firmware)");
        }
    }
    if !found_adapter {
        return Err("No active Wi-Fi APDRV adapter loaded (iwlwifi/rtlwifi)");
    }
    Err("Wi-Fi adapter does not implement connect")
}

pub fn disconnect() -> Result<(), &'static str> {
    let snapshot = *MODULE_WLAN.lock();
    let mut found = false;
    for entry in snapshot.iter().flatten() {
        found = true;
        if let Some(cb) = entry.disconnect {
            let _ = unsafe { cb() };
        }
    }
    ACTIVE_SSID.lock().1 = 0;
    if found { Ok(()) } else { Err("No active Wi-Fi adapter loaded") }
}

pub fn set_rfkill(blocked: bool) -> Result<(), &'static str> {
    let snapshot = *MODULE_WLAN.lock();
    for entry in snapshot.iter().flatten() {
        if let Some(cb) = entry.set_rfkill {
            let rc = unsafe { cb(if blocked { 1 } else { 0 }) };
            if rc == 0 {
                if blocked {
                    ACTIVE_SSID.lock().1 = 0;
                }
                return Ok(());
            }
        }
    }
    Err("No active Wi-Fi adapter supports RF-kill control")
}
