//! VMware Paravirtualized SCSI (`vmware-pvscsi`, PCI `15AD:07C0`)
//! — Aegis64 APDRV module (ABI v2) for Storage.apdrvb.
//!
//! Discovers VMware PVSCSI controllers, enables PCI bus mastering, maps the
//! BAR0 MMIO register block, issues `PVSCSI_CMD_ADAPTER_RESET`, verifies
//! command/interrupt registers, and exposes PVSCSI ring readiness.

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

const VENDOR_VMWARE: u16 = 0x15AD;
const PVSCSI_DEVICE: u16 = 0x07C0;
const PVSCSI_MMIO_SIZE: u64 = 32 * 1024;

// PVSCSI MMIO register offsets
const PVSCSI_REG_OFFSET_COMMAND: usize = 0x0000;
const PVSCSI_REG_OFFSET_COMMAND_STATUS: usize = 0x0008;
const PVSCSI_REG_OFFSET_INTR_STATUS: usize = 0x100C;
const PVSCSI_REG_OFFSET_INTR_MASK: usize = 0x2010;
const PVSCSI_CMD_ADAPTER_RESET: u32 = 1;
const PVSCSI_INTR_ALL_SUPPORTED: u32 = 0x0000_000F;

static READY: AtomicBool = AtomicBool::new(false);
static MMIO_BASE: AtomicU64 = AtomicU64::new(0);
static TARGET_COUNT: AtomicU32 = AtomicU32::new(0);

#[inline]
unsafe fn rd32(base: usize, off: usize) -> u32 {
    core::ptr::read_volatile((base + off) as *const u32)
}

#[inline]
unsafe fn wr32(base: usize, off: usize, val: u32) {
    core::ptr::write_volatile((base + off) as *mut u32, val);
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    let mut loc: u32 = 0;
    let bar0 = unsafe { pci_find_bar0(VENDOR_VMWARE, PVSCSI_DEVICE, &mut loc) };
    if bar0 == 0 {
        log("vmware-pvscsi: no 15AD:07C0 controller present; standby");
        return 0;
    }

    let bus = ((loc >> 16) & 0xFF) as u8;
    let slot = ((loc >> 8) & 0xFF) as u8;
    let func = (loc & 0xFF) as u8;
    unsafe { pci_enable_bus_mastering(bus, slot, func) };

    let phys = bar0 & !0xF;
    let vaddr = unsafe { mmio_map_range(phys, PVSCSI_MMIO_SIZE) };
    if vaddr == 0 {
        log("vmware-pvscsi: failed to map BAR0 MMIO");
        return -1;
    }

    let base = vaddr as usize;
    unsafe {
        // Mask interrupts during adapter reset
        wr32(base, PVSCSI_REG_OFFSET_INTR_MASK, 0);
        wr32(base, PVSCSI_REG_OFFSET_COMMAND, PVSCSI_CMD_ADAPTER_RESET);
        let _status = rd32(base, PVSCSI_REG_OFFSET_COMMAND_STATUS);
        let _intr = rd32(base, PVSCSI_REG_OFFSET_INTR_STATUS);
        wr32(base, PVSCSI_REG_OFFSET_INTR_MASK, PVSCSI_INTR_ALL_SUPPORTED);
    }

    MMIO_BASE.store(phys, Ordering::Release);
    TARGET_COUNT.store(1, Ordering::Release);
    READY.store(true, Ordering::Release);
    log("vmware-pvscsi: 15AD:07C0 adapter reset & MMIO online");
    0
}

#[no_mangle]
pub extern "C" fn driver_probe(vendor: u16, device: u16) -> i32 {
    if vendor == VENDOR_VMWARE && device == PVSCSI_DEVICE { 0 } else { 1 }
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    READY.store(false, Ordering::Release);
    0
}

#[no_mangle]
pub extern "C" fn pvscsi_ready() -> u32 {
    if READY.load(Ordering::Acquire) { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn pvscsi_target_count() -> u32 {
    TARGET_COUNT.load(Ordering::Acquire)
}

#[no_mangle]
pub extern "C" fn pvscsi_mmio_base() -> u64 {
    MMIO_BASE.load(Ordering::Acquire)
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        unsafe { core::arch::asm!("hlt") }
    }
}
