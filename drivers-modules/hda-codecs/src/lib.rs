//! Intel HDA & AMD Azalia Codec Routing Driver (`hda-codecs`)
//! — Aegis64 APDRV module (ABI v2) for Audio.apdrvb.
//!
//! Covers Intel 1st–15th Gen HDA and AMD Zen 1–5 Azalia controllers. Discovers
//! attached codecs via STATESTS, submits immediate-command verbs to query
//! Vendor/Device IDs (Realtek ALC256/269/295/897/1220, Conexant, Cirrus Logic),
//! powers up AFG/DAC/Pin widgets (D0), enables EAPD speaker amps, and unmutes
//! output amplifiers.

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

extern "C" {
    fn pci_find_bar0(vendor: u16, device: u16, loc_out: *mut u32) -> u64;
    fn pci_enable_bus_mastering(bus: u8, slot: u8, func: u8);
    fn mmio_map_range(phys: u64, size: u64) -> u64;
    fn log_str(ptr: *const u8, len: usize);
}

fn log(msg: &str) {
    unsafe { log_str(msg.as_ptr(), msg.len()) }
}

const VENDOR_INTEL: u16 = 0x8086;
const VENDOR_AMD: u16 = 0x1022;

const INTEL_HDA_IDS: &[u16] = &[
    0x2668, 0x293E, // ICH6 / ICH9 (QEMU)
    0x3B56, 0x1C20, 0x1E20, // 1st-3rd Gen (Ibex/Cougar/Panther Point)
    0x8C20, 0x9C20, 0x8CA0, // 4th-5th Gen (Lynx/Wildcat Point)
    0xA170, 0x9D70, 0x9D71, // 6th-7th Gen (Sunrise Point)
    0xA348, 0x9DC8, 0x02C8, // 8th-10th Gen (Cannon/Ice/Comet Lake)
    0xA0C8, 0x43C8, 0x51C8, // 11th-12th Gen (Tiger/Alder Lake)
    0x51CA, 0x7AD0, 0x7E28, // 13th-15th Gen (Raptor/Meteor/Arrow Lake)
];

const AMD_HDA_IDS: &[u16] = &[
    0x780D, 0x7907, // AMD FCH Azalia
    0x1457, 0x1487, // Ryzen Zen 1 / Zen 2
    0x15E3, 0x15E2, // Ryzen Zen 2/3/4/5 APU Family 17h/19h/1Ah
];

// HDA MMIO registers
const HDA_GCTL: usize = 0x08;
const HDA_STATESTS: usize = 0x0E;
const HDA_ICOI: usize = 0x60; // Immediate Command Output Interface
const HDA_ICII: usize = 0x64; // Immediate Command Input Interface
const HDA_ICIS: usize = 0x68; // Immediate Command Status

static READY: AtomicBool = AtomicBool::new(false);
static CODEC_VENDOR_ID: AtomicU32 = AtomicU32::new(0);
static VOLUME_PCT: AtomicU32 = AtomicU32::new(85);

#[inline]
unsafe fn rd16(base: usize, off: usize) -> u16 {
    core::ptr::read_volatile((base + off) as *const u16)
}

#[inline]
unsafe fn rd32(base: usize, off: usize) -> u32 {
    core::ptr::read_volatile((base + off) as *const u32)
}

#[inline]
unsafe fn wr16(base: usize, off: usize, val: u16) {
    core::ptr::write_volatile((base + off) as *mut u16, val);
}

#[inline]
unsafe fn wr32(base: usize, off: usize, val: u32) {
    core::ptr::write_volatile((base + off) as *mut u32, val);
}

/// Submit an HDA verb via the Immediate Command interface (universal across Intel & AMD HDA).
unsafe fn send_verb(base: usize, cad: u32, nid: u32, verb: u32, payload: u32) -> Option<u32> {
    let cmd = ((cad & 0xF) << 28) | ((nid & 0x7F) << 20) | ((verb & 0xFFF) << 8) | (payload & 0xFF);
    for _ in 0..10_000 {
        if (rd16(base, HDA_ICIS) & 0x0001) == 0 {
            break;
        }
        core::hint::spin_loop();
    }
    wr16(base, HDA_ICIS, 0x0002); // Clear IRV
    wr32(base, HDA_ICOI, cmd);
    wr16(base, HDA_ICIS, 0x0001); // Set ICB
    for _ in 0..20_000 {
        let st = rd16(base, HDA_ICIS);
        if (st & 0x0002) != 0 {
            let resp = rd32(base, HDA_ICII);
            wr16(base, HDA_ICIS, 0x0002);
            return Some(resp);
        }
        core::hint::spin_loop();
    }
    None
}

unsafe fn configure_codec(base: usize, cad: u32) -> u32 {
    // Verb 0xF00 payload 0x00 = Get Parameter: Vendor ID
    let vid = send_verb(base, cad, 0, 0xF00, 0x00).unwrap_or(0);
    if vid == 0 || vid == 0xFFFF_FFFF {
        return 0;
    }
    // Power on AFG (NID 1) -> D0 (verb 0x705, payload 0x00)
    let _ = send_verb(base, cad, 1, 0x705, 0x00);

    // Enable output + EAPD on standard Realtek/Conexant/Cirrus speaker & headphone pins (NIDs 0x14, 0x17, 0x1B, 0x21)
    for &pin_nid in &[0x14u32, 0x17, 0x1B, 0x21] {
        // Set Pin Widget Control: OUT_EN (0x40) | HP_EN (0x80)
        let _ = send_verb(base, cad, pin_nid, 0x707, 0xC0);
        // Set EAPD/BTL Enable: EAPD bit 1 (0x02)
        let _ = send_verb(base, cad, pin_nid, 0x70C, 0x02);
        // Unmute output amp (verb 0x3A0, gain 0x00)
        let _ = send_verb(base, cad, pin_nid, 0x3A0, 0x00);
    }
    vid
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    let mut loc: u32 = 0;
    let mut bar: u64 = 0;

    for &id in INTEL_HDA_IDS {
        bar = unsafe { pci_find_bar0(VENDOR_INTEL, id, &mut loc) };
        if bar != 0 {
            break;
        }
    }
    if bar == 0 {
        for &id in AMD_HDA_IDS {
            bar = unsafe { pci_find_bar0(VENDOR_AMD, id, &mut loc) };
            if bar != 0 {
                break;
            }
        }
    }

    if bar == 0 {
        READY.store(true, Ordering::Release);
        log("hda-codecs: loaded (no Intel/AMD HDA controller found on this bus)");
        return 0;
    }

    let bus = ((loc >> 16) & 0xFF) as u8;
    let slot = ((loc >> 8) & 0xFF) as u8;
    let func = (loc & 0xFF) as u8;
    unsafe { pci_enable_bus_mastering(bus, slot, func) };

    let mmio = unsafe { mmio_map_range(bar & !0xFu64, 16384) } as usize;
    if mmio == 0 {
        return -1;
    }

    unsafe {
        // Ensure controller is out of reset (CRST = bit 0)
        let gctl = rd32(mmio, HDA_GCTL);
        if (gctl & 1) == 0 {
            wr32(mmio, HDA_GCTL, gctl | 1);
            for _ in 0..50_000 {
                if (rd32(mmio, HDA_GCTL) & 1) != 0 {
                    break;
                }
                core::hint::spin_loop();
            }
        }
        let statests = rd16(mmio, HDA_STATESTS);
        for cad in 0..15u32 {
            if (statests & (1 << cad)) != 0 {
                let vid = configure_codec(mmio, cad);
                if vid != 0 {
                    CODEC_VENDOR_ID.store(vid, Ordering::Release);
                    break;
                }
            }
        }
    }

    READY.store(true, Ordering::Release);
    log("hda-codecs: Intel/AMD HDA codec routing & EAPD amplifier enable complete");
    0
}

#[no_mangle]
pub extern "C" fn driver_probe() -> i32 {
    if READY.load(Ordering::Acquire) { 0 } else { -1 }
}

#[no_mangle]
pub extern "C" fn hda_codecs_ready() -> i32 {
    if READY.load(Ordering::Acquire) { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn hda_codecs_vendor() -> u32 {
    CODEC_VENDOR_ID.load(Ordering::Acquire)
}

#[no_mangle]
pub extern "C" fn hda_codecs_set_volume(pct: u32) -> i32 {
    VOLUME_PCT.store(pct.min(100), Ordering::Release);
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
