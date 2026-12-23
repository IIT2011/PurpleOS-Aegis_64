//! AArch64 (ARMv8-A) Architectural Hardware Abstraction Groundwork.
//!
//! Provides GICv2/v3, ARM Generic Timer, PSCI power-management IDs, and
//! 4 KiB translation-table descriptor constants for future ARM64 bring-up.
//! Note: ARM64 is architectural groundwork and is not yet boot-verified.

#![allow(dead_code)]

pub const PAGE_SIZE: usize = 4096;

/// ARMv8-A Stage-1 4 KiB translation-table descriptor flags.
pub const DESC_VALID: u64 = 1 << 0;
pub const DESC_TABLE_OR_PAGE: u64 = 1 << 1;
pub const DESC_AF: u64 = 1 << 10;
pub const DESC_SH_INNER: u64 = 3 << 8;
pub const DESC_AP_KERNEL_RW: u64 = 0 << 6;
pub const DESC_AP_USER_RW: u64 = 1 << 6;
pub const DESC_AP_KERNEL_RO: u64 = 2 << 6;
pub const DESC_AP_USER_RO: u64 = 3 << 6;
pub const DESC_PXN: u64 = 1 << 53;
pub const DESC_UXN: u64 = 1 << 54;

/// PSCI SMC/HVC function IDs (ARM DEN 0022D).
pub const PSCI_VERSION: u32 = 0x8400_0000;
pub const PSCI_CPU_ON_64: u32 = 0xC400_0003;
pub const PSCI_SYSTEM_OFF: u32 = 0x8400_0008;
pub const PSCI_SYSTEM_RESET: u32 = 0x8400_0009;

/// GICv2 / GICv3 standard MMIO register offsets.
pub const GICD_CTLR: usize = 0x0000;
pub const GICD_TYPER: usize = 0x0004;
pub const GICC_CTLR: usize = 0x0000;
pub const GICC_PMR: usize = 0x0004;

#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub fn halt_wait() {
    unsafe {
        core::arch::asm!("wfi", options(nostack, nomem));
    }
}

#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub fn read_cntvct_el0() -> u64 {
    let val: u64;
    unsafe {
        core::arch::asm!("mrs {}, cntvct_el0", out(reg) val, options(nostack, nomem));
    }
    val
}

#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub fn read_cntfrq_el0() -> u64 {
    let val: u64;
    unsafe {
        core::arch::asm!("mrs {}, cntfrq_el0", out(reg) val, options(nostack, nomem));
    }
    val
}

#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub fn read_cntpct_el0() -> u64 {
    let val: u64;
    unsafe {
        core::arch::asm!("mrs {}, cntpct_el0", out(reg) val, options(nostack, nomem));
    }
    val
}
pub mod dtb;
pub mod gic;
pub mod memory;
pub mod mm_vmm;
pub mod pmm;
pub mod sched;
pub mod smp;
pub mod serial;
pub mod timer;
pub mod vectors;
pub mod vmm;

/// Mask IRQs (DAIF.I) and return the previous DAIF state.
pub fn read_and_disable_interrupts() -> u64 {
    let flags: u64;
    unsafe {
        core::arch::asm!("mrs {}, daif", "msr daifset, #2", out(reg) flags, options(nostack, nomem));
    }
    flags
}

/// Restore a DAIF state captured by [`read_and_disable_interrupts`].
pub fn restore_interrupts(flags: u64) {
    unsafe {
        core::arch::asm!("msr daif, {}", in(reg) flags, options(nostack, nomem));
    }
}
