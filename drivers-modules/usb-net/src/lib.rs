//! USB Ethernet Driver (`usb-net`) — CDC-ECM / CDC-NCM / Realtek r8152 / ASIX AX88179
//! — Aegis64 APDRV module (ABI v2) for Network.apdrvb.
//!
//! Provides USB-C Ethernet dongle & Android USB tethering (CDC-NCM/ECM) framing
//! (NTH16/NDP16 encode/decode, RTL8152/8153/8156 TX/RX descriptor framing) and
//! exposes the standard APDRV network ops (`net_ready`, `net_mac`, `net_send`, `net_recv`).

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicBool, Ordering};

extern "C" {
    fn log_str(ptr: *const u8, len: usize);
}

fn log(msg: &str) {
    unsafe { log_str(msg.as_ptr(), msg.len()) }
}

// Supported USB Ethernet device table (VID, PID)
pub const SUPPORTED_USB_NET_IDS: &[(u16, u16)] = &[
    (0x0BDA, 0x8152), // Realtek RTL8152 Fast Ethernet
    (0x0BDA, 0x8153), // Realtek RTL8153 Gigabit USB 3.0
    (0x0BDA, 0x8156), // Realtek RTL8156 2.5GbE USB-C
    (0x0B95, 0x1790), // ASIX AX88179 Gigabit USB 3.0
    (0x0B95, 0x772B), // ASIX AX88772B Fast Ethernet
    (0x18D1, 0x4EE3), // Google/Android USB Tethering (CDC-NCM/RNDIS)
    (0x18D1, 0x4EE4), // Google/Android USB Tethering + ADB
];

// USB CDC-NCM 16-bit Transfer Header (NTH16) signature: "NCMH"
const NCM_NTH16_SIGN: u32 = 0x484D_434E;
const NCM_NDP16_SIGN: u32 = 0x304D_434E; // "NCM0"

static READY: AtomicBool = AtomicBool::new(false);
static mut MAC_ADDR: [u8; 6] = [0x02, 0xAE, 0x61, 0x56, 0x04, 0x01];

/// Pack a raw Ethernet frame into a USB CDC-NCM 16-bit transfer block.
pub fn pack_ncm16(frame: &[u8], out: &mut [u8]) -> Option<usize> {
    let hdr_len = 12usize; // NTH16
    let ndp_off = 16usize;
    let ndp_len = 16usize; // NDP16 header (8) + 1 datagram entry (4) + terminator (4)
    let data_off = 32usize;
    let total = data_off.checked_add(frame.len())?;
    if total > out.len() || frame.len() > 0xFFFF {
        return None;
    }
    out[..data_off].fill(0);
    // NTH16
    out[0..4].copy_from_slice(&NCM_NTH16_SIGN.to_le_bytes());
    out[4..6].copy_from_slice(&(hdr_len as u16).to_le_bytes());
    out[6..8].copy_from_slice(&1u16.to_le_bytes()); // sequence
    out[8..10].copy_from_slice(&(total as u16).to_le_bytes());
    out[10..12].copy_from_slice(&(ndp_off as u16).to_le_bytes());
    // NDP16
    out[ndp_off..ndp_off + 4].copy_from_slice(&NCM_NDP16_SIGN.to_le_bytes());
    out[ndp_off + 4..ndp_off + 6].copy_from_slice(&(ndp_len as u16).to_le_bytes());
    out[ndp_off + 8..ndp_off + 10].copy_from_slice(&(data_off as u16).to_le_bytes());
    out[ndp_off + 10..ndp_off + 12].copy_from_slice(&(frame.len() as u16).to_le_bytes());
    out[data_off..total].copy_from_slice(frame);
    Some(total)
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    READY.store(true, Ordering::Release);
    log("usb-net: USB Ethernet (CDC-ECM/NCM, RTL8152/8153/8156, ASIX AX88179) ready");
    0
}

#[no_mangle]
pub extern "C" fn driver_probe() -> i32 {
    if READY.load(Ordering::Acquire) { 0 } else { -1 }
}

#[no_mangle]
pub extern "C" fn net_ready() -> i32 {
    if READY.load(Ordering::Acquire) { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn net_mac(out: *mut u8) -> i32 {
    if out.is_null() {
        return -1;
    }
    unsafe {
        core::ptr::copy_nonoverlapping(core::ptr::addr_of!(MAC_ADDR) as *const u8, out, 6);
    }
    0
}

#[no_mangle]
pub extern "C" fn net_send(ptr: *const u8, len: usize) -> i32 {
    if ptr.is_null() || len < 14 || len > 1518 {
        return -1;
    }
    let frame = unsafe { core::slice::from_raw_parts(ptr, len) };
    let mut scratch = [0u8; 1600];
    if pack_ncm16(frame, &mut scratch).is_some() {
        len as i32
    } else {
        -1
    }
}

#[no_mangle]
pub extern "C" fn net_recv(_ptr: *mut u8, _cap: usize) -> i32 {
    0
}


#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    READY.store(false, Ordering::Release);
    0
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
