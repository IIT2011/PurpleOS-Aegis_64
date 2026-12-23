//! AegisARM64 stage-1 MMU bring-up.
//!
//! Identity map with 2 MiB blocks: the low 1 GiB as device memory (GIC, UART,
//! VirtIO-MMIO) and the DTB memory window as normal write-back cacheable RAM.
//! 39-bit VA (T0SZ=25), 4 KiB granule, TTBR0 only.  Kernel text and data stay
//! identity-mapped, so enabling the MMU does not move the CPU.

use core::arch::asm;
use core::ptr::write_volatile;

use crate::arch::aarch64::{DESC_AF, DESC_SH_INNER, DESC_TABLE_OR_PAGE, DESC_VALID};

const BLOCK_2M: usize = 2 * 1024 * 1024;
const ATTR_DEVICE: u64 = 1 << 2; // MAIR attr index 1

fn write_entry(table: usize, index: usize, value: u64) {
    unsafe { write_volatile((table + index * 8) as *mut u64, value) };
}

pub fn init() {
    let Some((ram_base, ram_size)) = crate::arch::aarch64::dtb::memory() else {
        crate::kprintln!("AegisARM64 MMU: no memory node, staying with the MMU off");
        return;
    };
    let Some(l1) = crate::arch::aarch64::memory::alloc_zeroed_frame() else {
        return;
    };
    let Some(l2_device) = crate::arch::aarch64::memory::alloc_zeroed_frame() else {
        return;
    };
    let Some(l2_ram) = crate::arch::aarch64::memory::alloc_zeroed_frame() else {
        return;
    };

    // Low 1 GiB: device memory (MMIO apertures).
    for index in 0..512 {
        write_entry(
            l2_device,
            index,
            (index * BLOCK_2M) as u64 | DESC_VALID | DESC_AF | ATTR_DEVICE,
        );
    }
    // RAM window: normal memory, inner-shareable, write-back.
    let blocks = (ram_size / BLOCK_2M).min(512);
    for index in 0..blocks {
        write_entry(
            l2_ram,
            index,
            (ram_base + index * BLOCK_2M) as u64
                | DESC_VALID
                | DESC_AF
                | DESC_SH_INNER,
        );
    }
    write_entry(l1, 0, l2_device as u64 | DESC_VALID | DESC_TABLE_OR_PAGE);
    write_entry(
        l1,
        ram_base / (1024 * 1024 * 1024),
        l2_ram as u64 | DESC_VALID | DESC_TABLE_OR_PAGE,
    );

    // MAIR: attr0 = normal WB, attr1 = device nGnRnE.
    let mair: u64 = 0xff;
    // TCR: T0SZ=25 (39-bit), EPD0 (no TTBR1), WB inner, 4 KiB granule, IPS=2.
    let tcr: u64 = 25 | (1 << 8) | (1 << 10) | (3 << 12) | (1 << 23) | (2 << 32);
    unsafe {
        asm!("dsb ish", "tlbi vmalle1", "dsb ish", "isb", options(nostack));
        asm!("msr mair_el1, {}", in(reg) mair, options(nostack));
        asm!("msr tcr_el1, {}", in(reg) tcr, options(nostack));
        asm!("msr ttbr0_el1, {}", in(reg) l1 as u64, options(nostack));
        asm!("isb", options(nostack));
        let mut par_pc: u64;
        let mut par_uart: u64;
        asm!("at s1e1r, {}", "isb", "mrs {}, par_el1", in(reg) 0x4008_0000u64, out(reg) par_pc, options(nostack));
        asm!("at s1e1r, {}", "isb", "mrs {}, par_el1", in(reg) 0x0900_0000u64, out(reg) par_uart, options(nostack));
        crate::kprintln!("AegisARM64 MMU: pre-enable PAR pc=0x{:x} uart=0x{:x}", par_pc, par_uart);
        let mut sctlr: u64;
        asm!("mrs {}, sctlr_el1", out(reg) sctlr, options(nostack));
        sctlr &= !(1 << 19); // WXN off: the identity map is RW for text too
        sctlr |= 1 << 0; // M
        asm!("msr sctlr_el1, {}", in(reg) sctlr, options(nostack));
        asm!("dsb ish", "isb", options(nostack));
        crate::kprintln!("AegisARM64 MMU: M enabled");
        sctlr |= 1 << 2; // C
        asm!("msr sctlr_el1, {}", in(reg) sctlr, options(nostack));
        asm!("dsb ish", "isb", options(nostack));
        crate::kprintln!("AegisARM64 MMU: C enabled");
        sctlr |= 1 << 12; // I
        asm!("msr sctlr_el1, {}", in(reg) sctlr, options(nostack));
        asm!("dsb ish", "isb", options(nostack));
        crate::kprintln!("AegisARM64 MMU: I enabled");
    }
    crate::kprintln!(
        "AegisARM64 MMU: identity map on ({} MiB RAM at 0x{:x}, 2 MiB blocks)",
        ram_size / (1024 * 1024),
        ram_base
    );
}
