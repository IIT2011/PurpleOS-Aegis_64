//! ARM generic timer (EL1 physical) used as the system tick.

use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

static TICKS: AtomicU64 = AtomicU64::new(0);
static INTERVAL: AtomicU64 = AtomicU64::new(0);

pub fn init(hz: u64) {
    let frequency: u64;
    unsafe { asm!("mrs {}, cntfrq_el0", out(reg) frequency, options(nomem, nostack)) };
    let interval = frequency / hz.max(1);
    INTERVAL.store(interval, Ordering::Relaxed);
    unsafe {
        asm!("msr cntp_tval_el0, {}", in(reg) interval, options(nostack));
        asm!("msr cntp_ctl_el0, {}", in(reg) 1u64, options(nostack)); // enable, unmask
    }
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

pub fn handle_irq() {
    TICKS.fetch_add(1, Ordering::Relaxed);
    let interval = INTERVAL.load(Ordering::Relaxed);
    unsafe { asm!("msr cntp_tval_el0, {}", in(reg) interval, options(nostack)) };
}
