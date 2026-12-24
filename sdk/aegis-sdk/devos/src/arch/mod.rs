#[cfg(target_arch = "x86_64")]
pub mod x86_64;

/// Architecture-neutral Hardware Abstraction Layer (HAL) helpers.
pub mod hal {
    pub const PAGE_SIZE: usize = 4096;

    pub const fn arch_name() -> &'static str {
        "x86_64"
    }

    #[inline(always)]
    pub fn halt_once() {
        crate::arch::x86_64::cpu::hlt();
    }

    #[inline(always)]
    pub fn spin_pause() {
        crate::arch::x86_64::cpu::pause();
    }
}

/// Architecture-neutral interrupt-masking helpers.
pub mod hal_irq {
    pub fn read_and_disable_interrupts() -> u64 {
        crate::arch::x86_64::cpu::read_and_disable_interrupts()
    }

    pub fn restore_interrupts(flags: u64) {
        crate::arch::x86_64::cpu::restore_interrupts(flags);
    }
}
