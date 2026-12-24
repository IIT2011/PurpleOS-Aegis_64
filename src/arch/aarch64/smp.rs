//! AegisARM64 SMP bring-up: MPIDR identity, PSCI CPU_ON and secondary entry.
//!
//! The boot CPU keeps the scheduler; secondaries get their own stacks, enable
//! FP/SIMD and their GIC CPU interface, then park until an SGI/scheduler path
//! claims them.  No secondary ever touches the boot core's data structures.

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicUsize, Ordering};

const PSCI_CPU_ON: u64 = 0xC400_0003;
const PSCI_SUCCESS: i64 = 0;
const SECONDARY_STACK_SIZE: usize = 16 * 1024;
const MAX_SECONDARIES: usize = 8;

static ONLINE: AtomicUsize = AtomicUsize::new(0);

global_asm!(
    ".section .text",
    ".global arm64_secondary_entry",
    "arm64_secondary_entry:", // x0 = context id (MPIDR)
    "and x1, x0, #0xff",
    "add x1, x1, #1",
    "mov x2, #16384", // SECONDARY_STACK_SIZE
    "mul x1, x1, x2",
    "adrp x2, secondary_stacks",
    "add x2, x2, :lo12:secondary_stacks",
    "add sp, x2, x1",
    // FP/SIMD must be enabled before the first Rust instruction.
    "mrs x3, cpacr_el1",
    "orr x3, x3, #(0x3 << 20)",
    "msr cpacr_el1, x3",
    "isb",
    "bl arm64_secondary_main",
    "1:",
    "wfi",
    "b 1b",
    ".section .bss",
    ".balign 16",
    "secondary_stacks:",
    ".space 8 * 16384",
);

unsafe extern "C" {
    fn arm64_secondary_entry(context: u64) -> !;
}

pub fn mpidr() -> u64 {
    let value: u64;
    unsafe { asm!("mrs {}, mpidr_el1", out(reg) value, options(nomem, nostack)) };
    value
}

/// Aff0 CPU id (sufficient for QEMU virt; matches GIC CPU interface target).
pub fn cpu_id() -> usize {
    (mpidr() & 0xff) as usize
}

pub fn is_boot_cpu() -> bool {
    cpu_id() == 0
}

fn psci_cpu_on(method: usize, target: u64, entry: u64, context: u64) -> i64 {
    let result: i64;
    unsafe {
        match method {
            1 => {
                asm!(
                    "hvc #0",
                    inlateout("x0") PSCI_CPU_ON => result,
                    in("x1") target, in("x2") entry, in("x3") context,
                    lateout("x4") _, lateout("x5") _, lateout("x6") _,
                    lateout("x7") _, lateout("x8") _, lateout("x9") _,
                    lateout("x10") _, lateout("x11") _, lateout("x12") _,
                    lateout("x13") _, lateout("x14") _, lateout("x15") _,
                    lateout("x16") _, lateout("x17") _,
                    options(nostack),
                );
            }
            _ => {
                asm!(
                    ".inst 0xd4000003", // smc #0 (EL3 conduit, encoded directly)
                    inlateout("x0") PSCI_CPU_ON => result,
                    in("x1") target, in("x2") entry, in("x3") context,
                    lateout("x4") _, lateout("x5") _, lateout("x6") _,
                    lateout("x7") _, lateout("x8") _, lateout("x9") _,
                    lateout("x10") _, lateout("x11") _, lateout("x12") _,
                    lateout("x13") _, lateout("x14") _, lateout("x15") _,
                    lateout("x16") _, lateout("x17") _,
                    options(nostack),
                );
            }
        }
    }
    result
}

fn psci_error(result: i64) -> &'static str {
    match result {
        -1 => "not supported",
        -2 => "invalid argument",
        -3 => "denied",
        -4 => "already on",
        -5 => "on pending",
        -6 => "internal failure",
        -7 => "not present",
        -8 => "disabled",
        _ => "unknown error",
    }
}

/// Start every CPU the device tree advertises (except this one) through PSCI.
pub fn start() {
    let method = crate::arch::aarch64::dtb::psci_method();
    let count = crate::arch::aarch64::dtb::cpu_count();
    crate::kprintln!("AegisARM64 SMP: {} CPU(s) in DTB, PSCI method {}", count, method);
    if method == 0 {
        crate::kprintln!("AegisARM64 SMP: no PSCI conduit, staying uniprocessor");
        return;
    }
    let me = mpidr() & 0x00ff_ffff;
    let mut started = 0usize;
    for index in 0..count {
        let Some(target) = crate::arch::aarch64::dtb::cpu_mpidr(index) else {
            continue;
        };
        let target_full = (target as u64) & 0x00ff_ffff;
        if target_full == me {
            continue;
        }
        let target_aff0 = (target_full & 0xff) as usize;
        if target_aff0 == 0 || target_aff0 >= 8 {
            crate::kprintln!("AegisARM64 SMP: refusing CPU with unsupported Aff0 {}", target_aff0);
            continue;
        }
        // PSCI CPU_ON takes the target MPIDR affinity fields. Pass full Aff0-2.
        let result = psci_cpu_on(
            method,
            target_full,
            arm64_secondary_entry as usize as u64,
            target_aff0 as u64,
        );
        if result == PSCI_SUCCESS {
            started += 1;
            crate::kprintln!("AegisARM64 SMP: CPU{} (mpidr 0x{:x}) started", target_aff0, target_full);
        } else {
            crate::kprintln!(
                "AegisARM64 SMP: CPU{} (mpidr 0x{:x}) failed: {} ({})",
                target_aff0,
                target_full,
                psci_error(result),
                result
            );
        }
    }
    crate::kprintln!("AegisARM64 SMP: {} secondary CPU(s) started (scheduler remains boot-CPU only)", started);
    let _ = MAX_SECONDARIES;
}

/// Secondary CPU entry, running on its own stack with FP/SIMD enabled.
#[unsafe(no_mangle)]
pub extern "C" fn arm64_secondary_main(context: u64) -> ! {
    crate::arch::aarch64::gic::init_cpu_interface();
    ONLINE.fetch_add(1, Ordering::AcqRel);
    crate::kprintln!("AegisARM64 SMP: CPU{} online (MPIDR 0x{:x})", context & 0xff, mpidr());
    loop {
        crate::arch::aarch64::halt_wait();
    }
}

pub fn online_count() -> usize {
    ONLINE.load(Ordering::Acquire)
}
