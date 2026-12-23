//! Architecture-neutral calling identity for shared kernel code.
//!
//! x86_64 forwards to the POSIX, task and Purple ABI subsystems, so behaviour
//! is unchanged there.  aarch64 kernel tasks run at EL1 with no user address
//! space yet, so the kernel identity (uid/gid 0, full capabilities, the
//! boot-scoped account's home directory) applies.

/// Effective user id of the caller.
pub fn euid() -> i64 {
    #[cfg(target_arch = "x86_64")]
    {
        crate::kernel::posix::posix_geteuid()
    }
    #[cfg(target_arch = "aarch64")]
    {
        0
    }
}

/// Effective group id of the caller.
pub fn egid() -> i64 {
    #[cfg(target_arch = "x86_64")]
    {
        crate::kernel::posix::posix_getegid()
    }
    #[cfg(target_arch = "aarch64")]
    {
        0
    }
}

/// Process id of the caller.
pub fn pid() -> i64 {
    #[cfg(target_arch = "x86_64")]
    {
        crate::kernel::posix::posix_getpid()
    }
    #[cfg(target_arch = "aarch64")]
    {
        0
    }
}

/// Home directory of the calling task.
pub fn current_home() -> ([u8; 64], usize) {
    #[cfg(target_arch = "x86_64")]
    {
        crate::kernel::task::current_home()
    }
    #[cfg(target_arch = "aarch64")]
    {
        let mut home = [0u8; 64];
        let mut scratch = [0u8; 28];
        let text = crate::kernel::accounts::local().home(&mut scratch);
        let bytes = text.as_bytes();
        let len = bytes.len().min(home.len());
        home[..len].copy_from_slice(&bytes[..len]);
        (home, len)
    }
}

/// True when the caller is a Ring-3 user task.
pub fn current_task_is_user() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        crate::kernel::posix::current_task_is_user()
    }
    #[cfg(target_arch = "aarch64")]
    {
        false
    }
}

/// Capability check for the caller.  The aarch64 kernel has no user
/// boundary yet, so EL1 code holds every capability.
pub fn has_cap(cap: u64) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        crate::kernel::purple_abi::task_has_cap(cap)
    }
    #[cfg(target_arch = "aarch64")]
    {
        let _ = cap;
        true
    }
}

/// Named capability constants used by shared call sites.
#[cfg(target_arch = "x86_64")]
pub const CAP_RAW_STORAGE: u64 = crate::kernel::purple_abi::PURPLE_CAP_RAW_STORAGE;
#[cfg(target_arch = "aarch64")]
pub const CAP_RAW_STORAGE: u64 = 1 << 2;
#[cfg(target_arch = "x86_64")]
pub const CAP_SYS_ADMIN: u64 = crate::kernel::purple_abi::PURPLE_CAP_SYS_ADMIN;
#[cfg(target_arch = "aarch64")]
pub const CAP_SYS_ADMIN: u64 = 1 << 6;
