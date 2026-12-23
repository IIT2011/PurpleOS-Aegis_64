pub mod heap;
#[cfg(target_arch = "x86_64")]
pub mod numa;
#[cfg(target_arch = "aarch64")]
pub use crate::arch::aarch64::pmm;
#[cfg(target_arch = "x86_64")]
pub mod pmm;
#[cfg(target_arch = "aarch64")]
pub use crate::arch::aarch64::mm_vmm as vmm;
#[cfg(target_arch = "x86_64")]
pub mod vmm;
#[cfg(target_arch = "x86_64")]
pub mod zram;
