//! EL1 exception vectors and their Rust handlers.

use core::arch::asm;

core::arch::global_asm!(include_str!("vectors.s"));

unsafe extern "C" {
    static aarch64_vectors: u8;
}

pub fn init() {
    unsafe {
        asm!("msr vbar_el1, {}", in(reg) &aarch64_vectors as *const u8 as usize, options(nostack));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn aarch64_irq_handler() {
    let intid = crate::arch::aarch64::gic::acknowledge();
    if intid == 30 {
        crate::arch::aarch64::timer::handle_irq();
        crate::drivers::pit::notify_tick();
    }
    crate::arch::aarch64::gic::end_of_interrupt(intid);
    // Reschedule only after EOI: switching with the IRQ still active would
    // block further interrupts in the resumed task (GIC running priority).
    crate::arch::aarch64::sched::preempt();
}

#[unsafe(no_mangle)]
pub extern "C" fn aarch64_sync_handler() {
    let esr: u64;
    let far: u64;
    let elr: u64;
    unsafe {
        asm!("mrs {}, esr_el1", out(reg) esr, options(nomem, nostack));
        asm!("mrs {}, far_el1", out(reg) far, options(nomem, nostack));
        asm!("mrs {}, elr_el1", out(reg) elr, options(nomem, nostack));
    }
    crate::kprintln!(
        "aarch64 EXCEPTION: esr_el1=0x{:x} far_el1=0x{:x} elr_el1=0x{:x}",
        esr, far, elr
    );
    loop {
        crate::arch::aarch64::halt_wait();
    }
}
