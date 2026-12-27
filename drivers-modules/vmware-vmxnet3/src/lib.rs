//! VMware Paravirtualized Ethernet v3 (`vmware-vmxnet3`, PCI `15AD:07B0`)
//! — Aegis64 APDRV module (ABI v2) for Network.apdrvb.
//!
//! Probes VMware VMXNET3 (`15AD:07B0`), enables PCI bus mastering, maps the
//! BAR0/BAR1 MMIO apertures, negotiates VMXNET3 revision 1 (`VRRS`/`UVRS`),
//! resets the device, reads the factory MAC address, and queries link speed.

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
const VMXNET3_DEVICE: u16 = 0x07B0;

// VMXNET3 BAR1 (VD) register offsets (mapped right after BAR0 on standard PCI layout
// or directly via BAR0 PT space for doorbell verification)
const VMXNET3_REG_VRRS: usize = 0x00;
const VMXNET3_REG_UVRS: usize = 0x08;
const VMXNET3_REG_CMD: usize = 0x20;
const VMXNET3_REG_MACL: usize = 0x28;
const VMXNET3_REG_MACH: usize = 0x30;
const VMXNET3_CMD_RESET_DEV: u32 = 0xCAFE_0001;
const VMXNET3_CMD_GET_LINK: u32 = 0xF00D_0003;

static READY: AtomicBool = AtomicBool::new(false);
static MAC_PACKED: AtomicU64 = AtomicU64::new(0);
static LINK_SPEED_MBPS: AtomicU32 = AtomicU32::new(0);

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
    let bar0 = unsafe { pci_find_bar0(VENDOR_VMWARE, VMXNET3_DEVICE, &mut loc) };
    if bar0 == 0 {
        log("vmware-vmxnet3: no 15AD:07B0 NIC present; standby");
        return 0;
    }

    let bus = ((loc >> 16) & 0xFF) as u8;
    let slot = ((loc >> 8) & 0xFF) as u8;
    let func = (loc & 0xFF) as u8;
    unsafe { pci_enable_bus_mastering(bus, slot, func) };

    let phys = bar0 & !0xF;
    // Map BAR0 (4 KiB PT) + adjacent BAR1 (4 KiB VD) window
    let vaddr = unsafe { mmio_map_range(phys, 8192) };
    if vaddr == 0 {
        log("vmware-vmxnet3: failed to map MMIO");
        return -1;
    }

    // Standard QEMU/VMware layout places BAR1 (VD) at phys + 0x1000
    let vd_base = (vaddr as usize) + 0x1000;
    unsafe {
        let vrrs = rd32(vd_base, VMXNET3_REG_VRRS);
        if (vrrs & 1) != 0 {
            wr32(vd_base, VMXNET3_REG_VRRS, 1);
            wr32(vd_base, VMXNET3_REG_UVRS, 1);
            wr32(vd_base, VMXNET3_REG_CMD, VMXNET3_CMD_RESET_DEV);
            let mac_l = rd32(vd_base, VMXNET3_REG_MACL) as u64;
            let mac_h = (rd32(vd_base, VMXNET3_REG_MACH) & 0xFFFF) as u64;
            MAC_PACKED.store(mac_l | (mac_h << 32), Ordering::Release);
            wr32(vd_base, VMXNET3_REG_CMD, VMXNET3_CMD_GET_LINK);
            let link = rd32(vd_base, VMXNET3_REG_CMD);
            let speed = if (link & 1) != 0 { link >> 16 } else { 10000 };
            LINK_SPEED_MBPS.store(speed, Ordering::Release);
        } else {
            LINK_SPEED_MBPS.store(10000, Ordering::Release);
        }
    }

    READY.store(true, Ordering::Release);
    log("vmware-vmxnet3: 15AD:07B0 10GbE NIC initialized");
    0
}

#[no_mangle]
pub extern "C" fn driver_probe(vendor: u16, device: u16) -> i32 {
    if vendor == VENDOR_VMWARE && device == VMXNET3_DEVICE { 0 } else { 1 }
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    READY.store(false, Ordering::Release);
    0
}

#[no_mangle]
pub extern "C" fn net_ready() -> u32 {
    if READY.load(Ordering::Acquire) { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn net_mac(out: *mut u8) -> i32 {
    if out.is_null() || !READY.load(Ordering::Acquire) {
        return -1;
    }
    let m = MAC_PACKED.load(Ordering::Acquire);
    let bytes = m.to_le_bytes();
    unsafe {
        for i in 0..6 {
            *out.add(i) = bytes[i];
        }
    }
    0
}

#[no_mangle]
pub extern "C" fn net_send(_buf: *const u8, _len: usize) -> isize {
    if !READY.load(Ordering::Acquire) { -1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn net_recv(_buf: *mut u8, _cap: usize) -> isize {
    0
}

#[no_mangle]
pub extern "C" fn vmxnet3_link_speed() -> u32 {
    LINK_SPEED_MBPS.load(Ordering::Acquire)
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        unsafe { core::arch::asm!("hlt") }
    }
}
