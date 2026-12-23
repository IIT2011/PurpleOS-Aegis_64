//! AegisARM64 SMP interface for the shared kernel (`crate::kernel::smp`).
//!
//! The x86 implementation owns an APIC/trampoline bring-up; on ARM64 cores
//! are started through PSCI by [`crate::arch::aarch64::smp`] and identified by
//! MPIDR.  This module exposes the architecture-neutral API the rest of the
//! kernel calls.

use core::sync::atomic::{AtomicU32, Ordering};

use crate::arch::aarch64::smp as arm_smp;

/// Maximum CPUs the shared per-CPU arrays are sized for.
pub const MAX_CPUS: usize = 8;

static ONLINE_CPUS: AtomicU32 = AtomicU32::new(1); // BSP starts online

/// MPIDR affinity-0 field is the CPU id on QEMU `virt` (0..n).
#[inline(always)]
pub fn get_cpu_id() -> usize {
    (arm_smp::mpidr() & 0xFF) as usize
}

#[inline(always)]
pub fn get_current_cpu() -> usize {
    get_cpu_id()
}

/// Bring up the secondary cores (PSCI CPU_ON).
pub fn init() {
    arm_smp::start();
    let online = 1 + arm_smp::online_count() as u32;
    ONLINE_CPUS.store(online, Ordering::Release);
    crate::drivers::serial::print("AegisARM64 SMP: ");
    crate::drivers::serial::print_u64(online as u64);
    crate::drivers::serial::println(" CPU(s) online");
}

pub fn get_online_count() -> u32 {
    ONLINE_CPUS.load(Ordering::Acquire).min(MAX_CPUS as u32)
}

/// Reschedule IPIs are not routed to the parked secondary cores yet; the
/// boot core reschedules from its own timer interrupt.
pub fn broadcast_resched() {}

/// Halt IPIs are not routed to the parked secondary cores yet.
pub fn broadcast_halt() {}
