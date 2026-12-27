//! Intel Volume Management Device (VMD) PCIe bridge driver (`intel-vmd`)
//! — Aegis64 APDRV module (ABI v2) for Storage.apdrvb.
//!
//! Covers Intel 11th–15th Gen laptops & Xeon platforms where internal NVMe SSDs
//! sit behind a VMD root domain (`8086:9A0B`, `467F`, `A77F`, `7D0B`, `B06F`,
//! `201D`, `28C0`). Maps BAR0 (CFGBAR) and scans child ECAM slots for NVMe/AHCI
//! storage controllers.

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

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
const VMD_DEVICES: &[u16] = &[
    0x201D, // Skylake-SP VMD
    0x28C0, // Ice Lake VMD
    0x467F, // Alder Lake VMD
    0x7D0B, // Meteor Lake VMD
    0x9A0B, // Tiger Lake VMD
    0xA77F, // Raptor Lake VMD
    0xB06F, // Arrow Lake / Lunar Lake VMD
];

// Map first 4 MiB of VMD CFGBAR (4 buses x 32 devices x 8 funcs x 4 KiB)
const CFGBAR_SCAN_SIZE: u64 = 4 * 1024 * 1024;

static READY: AtomicBool = AtomicBool::new(false);
static CFGBAR_PHYS: AtomicU64 = AtomicU64::new(0);
static CHILD_NVME_COUNT: AtomicU32 = AtomicU32::new(0);
static CHILD_AHCI_COUNT: AtomicU32 = AtomicU32::new(0);

#[inline]
unsafe fn ecam_read32(base: usize, bus: u32, dev: u32, func: u32, offset: u32) -> u32 {
    let addr = base + (((bus << 20) | (dev << 15) | (func << 12) | (offset & 0xFFC)) as usize);
    core::ptr::read_volatile(addr as *const u32)
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    let mut loc: u32 = 0;
    let mut found_bar: u64 = 0;

    for &dev_id in VMD_DEVICES {
        let bar = unsafe { pci_find_bar0(VENDOR_INTEL, dev_id, &mut loc) };
        if bar != 0 {
            found_bar = bar;
            break;
        }
    }

    if found_bar == 0 {
        log("intel-vmd: no Intel VMD controller present (direct NVMe/AHCI path active)");
        return 0;
    }

    let bus = ((loc >> 16) & 0xFF) as u8;
    let slot = ((loc >> 8) & 0xFF) as u8;
    let func = (loc & 0xFF) as u8;
    unsafe { pci_enable_bus_mastering(bus, slot, func) };

    let cfgbar_phys = found_bar & !0xFu64;
    let cfgbar_virt = unsafe { mmio_map_range(cfgbar_phys, CFGBAR_SCAN_SIZE) } as usize;
    if cfgbar_virt == 0 {
        log("intel-vmd: failed to map VMD CFGBAR MMIO window");
        return -1;
    }

    let mut nvme_found = 0u32;
    let mut ahci_found = 0u32;

    // Enumerate buses 0..4 inside the VMD PCIe domain
    for vbus in 0..4u32 {
        for vdev in 0..32u32 {
            let id = unsafe { ecam_read32(cfgbar_virt, vbus, vdev, 0, 0x00) };
            if id == 0xFFFF_FFFF || (id & 0xFFFF) == 0xFFFF {
                continue;
            }
            let class_rev = unsafe { ecam_read32(cfgbar_virt, vbus, vdev, 0, 0x08) };
            let base_class = (class_rev >> 24) & 0xFF;
            let sub_class = (class_rev >> 16) & 0xFF;
            let prog_if = (class_rev >> 8) & 0xFF;
            if base_class == 0x01 && sub_class == 0x08 && prog_if == 0x02 {
                nvme_found = nvme_found.saturating_add(1);
            } else if base_class == 0x01 && sub_class == 0x06 && prog_if == 0x01 {
                ahci_found = ahci_found.saturating_add(1);
            }
        }
    }

    CFGBAR_PHYS.store(cfgbar_phys, Ordering::Release);
    CHILD_NVME_COUNT.store(nvme_found, Ordering::Release);
    CHILD_AHCI_COUNT.store(ahci_found, Ordering::Release);
    READY.store(true, Ordering::Release);
    log("intel-vmd: VMD PCIe domain mapped and child storage controllers scanned");
    0
}

#[no_mangle]
pub extern "C" fn driver_probe() -> i32 {
    if READY.load(Ordering::Acquire) { 0 } else { -1 }
}

#[no_mangle]
pub extern "C" fn vmd_ready() -> i32 {
    if READY.load(Ordering::Acquire) { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn vmd_nvme_count() -> u32 {
    CHILD_NVME_COUNT.load(Ordering::Acquire)
}

#[no_mangle]
pub extern "C" fn vmd_ahci_count() -> u32 {
    CHILD_AHCI_COUNT.load(Ordering::Acquire)
}

#[no_mangle]
pub extern "C" fn vmd_cfgbar_phys() -> u64 {
    CFGBAR_PHYS.load(Ordering::Acquire)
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
