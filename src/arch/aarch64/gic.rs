//! GICv2 (distributor + CPU interface) for QEMU `virt` and GIC-400 boards.

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicUsize, Ordering};

static DIST: AtomicUsize = AtomicUsize::new(0);
static CPU: AtomicUsize = AtomicUsize::new(0);

fn write32(address: usize, value: u32) {
    unsafe { write_volatile(address as *mut u32, value) };
}

fn read32(address: usize) -> u32 {
    unsafe { read_volatile(address as *const u32) }
}

/// `dist` is the distributor base; the CPU interface is `dist + 0x10000`.
pub fn init(dist: usize) {
    let cpu = dist + 0x10000;
    DIST.store(dist, Ordering::Relaxed);
    CPU.store(cpu, Ordering::Relaxed);
    write32(dist, 0); // distributor off while configuring
    // IRQ 30 (EL1 physical timer) is a banked PPI: priority byte + enable bit.
    unsafe { write_volatile((dist + 0x400 + 30) as *mut u8, 0xA0) };
    write32(dist + 0x100, 1 << 30); // ISENABLER0
    write32(dist, 1); // distributor on
    write32(cpu + 0x4, 0xF0); // priority mask
    write32(cpu, 1); // CPU interface on
}

/// Bring up this core's CPU interface after the distributor is running.
pub fn init_cpu_interface() {
    let cpu = CPU.load(Ordering::Relaxed);
    if cpu == 0 {
        return;
    }
    write32(cpu + 0x4, 0xF0); // priority mask
    write32(cpu, 1); // CPU interface on
}

pub fn acknowledge() -> u32 {
    read32(CPU.load(Ordering::Relaxed) + 0xC) // ICCIAR / GICC_IAR
}

pub fn end_of_interrupt(intid: u32) {
    if intid >= 1020 {
        return; // spurious
    }
    write32(CPU.load(Ordering::Relaxed) + 0x10, intid); // ICCEOIR / GICC_EOIR
}
