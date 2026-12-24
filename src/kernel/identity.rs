//! Calling identity for shared kernel code.
//!
//! Forwards to the POSIX, task, and Purple ABI subsystems.

/// Effective user id of the caller.
pub fn euid() -> i64 {
    crate::kernel::posix::posix_geteuid()
}

/// Effective group id of the caller.
pub fn egid() -> i64 {
    crate::kernel::posix::posix_getegid()
}

/// Process id of the caller.
pub fn pid() -> i64 {
    crate::kernel::posix::posix_getpid()
}

/// Home directory of the calling task.
pub fn current_home() -> ([u8; 64], usize) {
    crate::kernel::task::current_home()
}

/// True when the caller is a Ring-3 user task.
pub fn current_task_is_user() -> bool {
    crate::kernel::posix::current_task_is_user()
}

/// Capability check for the caller.
pub fn has_cap(cap: u64) -> bool {
    crate::kernel::purple_abi::task_has_cap(cap)
}

/// Named capability constants used by shared call sites.
pub const CAP_RAW_STORAGE: u64 = crate::kernel::purple_abi::PURPLE_CAP_RAW_STORAGE;
pub const CAP_SYS_ADMIN: u64 = crate::kernel::purple_abi::PURPLE_CAP_SYS_ADMIN;
