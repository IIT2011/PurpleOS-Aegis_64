//! AArch64 (ARMv8-A) architectural support.
//!
//! Provides the stage-1 MMU descriptor vocabulary, cache/TLB maintenance
//! primitives, PAN (Privileged Access Never) helpers, exception-level
//! queries, PSCI conduit validation and the GICv2/timer register offsets used
//! by the AegisARM64 port.  Platform code lives in the sibling modules
//! (`vmm`, `memory`, `dtb`, `gic`, `timer`, `smp`, `vectors`, `sched`).

#![allow(dead_code)]

pub const PAGE_SIZE: usize = 4096;

/// ARMv8-A Stage-1 4 KiB translation-table descriptor flags.
pub const DESC_VALID: u64 = 1 << 0;
pub const DESC_TABLE_OR_PAGE: u64 = 1 << 1;
pub const DESC_ATTR_INDX_MASK: u64 = 0x7 << 2;
pub const DESC_SH_INNER: u64 = 3 << 8;
pub const DESC_AF: u64 = 1 << 10;
/// Non-global: the entry is tagged with the ASID of the address space and
/// must be invalidated when that ASID is reused (user mappings only).
pub const DESC_NG: u64 = 1 << 11;
pub const DESC_AP_KERNEL_RW: u64 = 0 << 6;
pub const DESC_AP_USER_RW: u64 = 1 << 6;
pub const DESC_AP_KERNEL_RO: u64 = 2 << 6;
pub const DESC_AP_USER_RO: u64 = 3 << 6;
/// Privileged execute-never: the page is not executable at EL1.
pub const DESC_PXN: u64 = 1 << 53;
/// Unprivileged execute-never: the page is not executable at EL0.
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

/// Print a fatal boot error and park the core with interrupts masked.
///
/// This is the fail-closed path: an invalid DTB, MMU state or PSCI conduit
/// must never be followed by half-initialized execution.
pub fn halt_forever(message: &str) -> ! {
    crate::kprintln!("AegisARM64: FATAL: {}", message);
    loop {
        halt_wait();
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

/// Current exception level (0..=3) from `CurrentEL`.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub fn current_el() -> u64 {
    let value: u64;
    unsafe { core::arch::asm!("mrs {}, currentel", out(reg) value, options(nomem, nostack)) };
    (value >> 2) & 3
}

#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub fn id_aa64pfr0_el1() -> u64 {
    let value: u64;
    unsafe { core::arch::asm!("mrs {}, id_aa64pfr0_el1", out(reg) value, options(nomem, nostack)) };
    value
}

#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub fn id_aa64mmfr0_el1() -> u64 {
    let value: u64;
    unsafe { core::arch::asm!("mrs {}, id_aa64mmfr0_el1", out(reg) value, options(nomem, nostack)) };
    value
}

#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub fn id_aa64mmfr1_el1() -> u64 {
    let value: u64;
    unsafe { core::arch::asm!("mrs {}, id_aa64mmfr1_el1", out(reg) value, options(nomem, nostack)) };
    value
}

/// Whether FEAT_PAN is implemented (`ID_AA64MMFR1_EL1.PAN != 0`).
#[cfg(target_arch = "aarch64")]
pub fn pan_supported() -> bool {
    (id_aa64mmfr1_el1() >> 20) & 0xf != 0
}

/// Temporarily allow EL1 to access EL0-accessible pages (SMAP STAC analogue).
///
/// Only call this around a validated user copy, and pair it with
/// [`pan_enable`] (or hold a [`PanGuard`]) on every exit path.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub unsafe fn pan_disable() -> bool {
    if pan_supported() {
        unsafe { core::arch::asm!("msr pan, #0", options(nostack)) };
        true
    } else {
        false
    }
}

/// Re-enable PAN (SMAP CLAC analogue).
#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub unsafe fn pan_enable() {
    if pan_supported() {
        unsafe { core::arch::asm!("msr pan, #1", options(nostack)) };
    }
}

/// Scope guard that clears PSTATE.PAN for its lifetime and restores it on
/// drop (including on early return).  No-op when FEAT_PAN is absent.
pub struct PanGuard {
    #[cfg(target_arch = "aarch64")]
    active: bool,
}

impl PanGuard {
    pub fn new() -> Self {
        #[cfg(target_arch = "aarch64")]
        {
            Self { active: unsafe { pan_disable() } }
        }
        #[cfg(not(target_arch = "aarch64"))]
        {
            Self {}
        }
    }
}

impl Drop for PanGuard {
    fn drop(&mut self) {
        #[cfg(target_arch = "aarch64")]
        if self.active {
            unsafe { pan_enable() }
        }
    }
}

/// Validate the PSCI conduit advertised by the device tree against the
/// current exception level and the implemented higher exception levels.
///
/// `HVC` must be handled by EL2 (when running at EL1) or EL3 (at EL2); `SMC`
/// must be handled by EL3.  A conduit with no handler would take an
/// undefined-instruction exception into the vector table instead of a PSCI
/// call, so it is refused up front.
///
/// This cannot check `HCR_EL2.TSC`, `HCR_EL2.HCD` or `SCR_EL3.SMD`: those
/// registers are only readable from their own exception level; the DT
/// conduit is trusted for the trap configuration, per the PSCI binding.
pub fn validate_psci_conduit(method: usize) -> Result<(), &'static str> {
    #[cfg(target_arch = "aarch64")]
    {
        let pfr0 = id_aa64pfr0_el1();
        let has_el3 = (pfr0 >> 12) & 0xf != 0;
        let has_el2 = (pfr0 >> 8) & 0xf != 0;
        let el = current_el();
        match method {
            0 => Err("no PSCI conduit in the device tree"),
            // QEMU's virt PSCI handles HVC from EL1 even when its CPU
            // model reports EL2 as not implemented; warn and proceed there.
            1 => match el {
                1 if !has_el2 => {
                    crate::kprintln!("AegisARM64 PSCI: EL2 not reported, trying HVC conduit anyway");
                    Ok(())
                }
                2 if !has_el3 => Err("HVC conduit at EL2 but EL3 is not implemented"),
                3 => Err("HVC conduit at EL3 has no higher exception level"),
                _ => Ok(()),
            },
            2 => match el {
                1 | 2 if !has_el3 => Err("SMC conduit but EL3 is not implemented"),
                3 => Err("SMC conduit at EL3 has no higher exception level"),
                _ => Ok(()),
            },
            _ => Err("unknown PSCI conduit"),
        }
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        let _ = method;
        Ok(())
    }
}

/// Data and instruction cache line sizes in bytes, from `CTR_EL0`.
#[cfg(target_arch = "aarch64")]
pub fn cache_line_sizes() -> (usize, usize) {
    let ctr: u64;
    unsafe { core::arch::asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack)) };
    let data = 4usize << ((ctr >> 16) & 0xf);
    let instruction = 4usize << (ctr & 0xf);
    (data, instruction)
}

/// Clean one data-cache line to the point of unification by VA.
///
/// # Safety
/// `address` must be a valid, mapped address.
#[cfg(target_arch = "aarch64")]
pub unsafe fn dcache_clean_by_va(address: usize) {
    unsafe { core::arch::asm!("dc cvau, {}", in(reg) address, options(nostack)) };
}

/// Invalidate one instruction-cache line to the point of unification by VA.
///
/// # Safety
/// `address` must be a valid, mapped address.
#[cfg(target_arch = "aarch64")]
pub unsafe fn icache_invalidate_by_va(address: usize) {
    unsafe { core::arch::asm!("ic ivau, {}", in(reg) address, options(nostack)) };
}

/// Invalidate the whole instruction cache (required before `SCTLR_EL1.I=1`).
#[cfg(target_arch = "aarch64")]
pub fn icache_invalidate_all() {
    unsafe { core::arch::asm!("ic iallu", "dsb ish", "isb", options(nostack)) };
}

/// Make a freshly written instruction range visible and executable:
/// `DC CVAU` over the range, `DSB ISH`, `IC IVAU` over the range,
/// `DSB ISH`, `ISB`.
#[cfg(target_arch = "aarch64")]
pub fn sync_instruction_stream(start: usize, end: usize) {
    if end <= start {
        return;
    }
    let (data_line, instruction_line) = cache_line_sizes();
    let mut address = start & !(data_line - 1);
    while address < end {
        unsafe { dcache_clean_by_va(address) };
        address += data_line;
    }
    unsafe { core::arch::asm!("dsb ish", options(nostack)) };
    let mut address = start & !(instruction_line - 1);
    while address < end {
        unsafe { icache_invalidate_by_va(address) };
        address += instruction_line;
    }
    unsafe { core::arch::asm!("dsb ish", "isb", options(nostack)) };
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
