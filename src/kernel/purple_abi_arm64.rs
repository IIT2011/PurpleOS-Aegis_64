//! AegisARM64 Purple ABI surface for the shared kernel (`crate::kernel::purple_abi`).
//!
//! The x86 ABI dispatcher owns the full native syscall table; ARM64 has no
//! EL0 entry path yet.  This module keeps the capability constants shared
//! filesystem and driver code references and fails closed for dispatch.

use crate::kernel::posix;

pub const PURPLE_CAP_RAW_STORAGE: u64 = 1 << 2;
pub const PURPLE_CAP_SYS_ADMIN: u64 = 1 << 6;
pub const SYS_PURPLE_STORAGE_FLUSH: u64 = 0x1084;

/// Capability checks fail closed until ARM64 tasks carry credentials.
pub fn task_has_cap(_capability: u64) -> bool {
    false
}

/// No native syscall can be dispatched without an EL0 entry path.
pub fn dispatch_native_syscall(
    _sys_no: u64,
    _a1: u64,
    _a2: u64,
    _a3: u64,
    _a4: u64,
    _a5: u64,
    _a6: u64,
) -> i64 {
    -posix::ENOSYS
}
