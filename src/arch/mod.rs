#[cfg(target_arch = "x86_64")]
pub mod x86_64;

#[cfg(target_arch = "aarch64")]
pub mod aarch64;

/// Architecture-neutral Hardware Abstraction Layer (HAL) helpers.
pub mod hal {
    pub const PAGE_SIZE: usize = 4096;

    pub const fn arch_name() -> &'static str {
        #[cfg(target_arch = "x86_64")]
        {
            "x86_64"
        }
        #[cfg(target_arch = "aarch64")]
        {
            "aarch64"
        }
    }

    #[inline(always)]
    pub fn halt_once() {
        #[cfg(target_arch = "x86_64")]
        crate::arch::x86_64::cpu::hlt();
        #[cfg(target_arch = "aarch64")]
        crate::arch::aarch64::halt_wait();
    }

    #[inline(always)]
    pub fn spin_pause() {
        #[cfg(target_arch = "x86_64")]
        crate::arch::x86_64::cpu::pause();
        #[cfg(target_arch = "aarch64")]
        unsafe {
            core::arch::asm!("yield", options(nomem, nostack));
        }
    }
}
