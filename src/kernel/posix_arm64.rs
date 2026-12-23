//! AegisARM64 POSIX surface for the shared kernel (`crate::kernel::posix`).
//!
//! The full POSIX layer in `posix.rs` builds on the x86 process model
//! (ring-3 tasks, syscalls, user copies).  ARM64 boots the kernel in EL1 with
//! no user processes yet, so this module provides the errno constants and the
//! credential queries shared filesystem code uses, answered as the kernel
//! identity.

// Standard errno values (same numbering as the x86 POSIX layer).
pub const EPERM: i64 = 1;
pub const ENOENT: i64 = 2;
pub const ESRCH: i64 = 3;
pub const EINTR: i64 = 4;
pub const EIO: i64 = 5;
pub const ENXIO: i64 = 6;
pub const E2BIG: i64 = 7;
pub const ENOEXEC: i64 = 8;
pub const EBADF: i64 = 9;
pub const ECHILD: i64 = 10;
pub const EAGAIN: i64 = 11;
pub const ENOMEM: i64 = 12;
pub const EACCES: i64 = 13;
pub const EFAULT: i64 = 14;
pub const EBUSY: i64 = 16;
pub const EEXIST: i64 = 17;
pub const EXDEV: i64 = 18;
pub const ENODEV: i64 = 19;
pub const ENOTDIR: i64 = 20;
pub const EISDIR: i64 = 21;
pub const EINVAL: i64 = 22;
pub const ENFILE: i64 = 23;
pub const EMFILE: i64 = 24;
pub const ENOSPC: i64 = 28;
pub const ESPIPE: i64 = 29;
pub const EROFS: i64 = 30;
pub const EPIPE: i64 = 32;
pub const ERANGE: i64 = 34;
pub const ENOSYS: i64 = 38;
pub const EOPNOTSUPP: i64 = 95;

/// No user task exists on ARM64 yet; the caller is the kernel.
pub fn current_task_is_user() -> bool {
    false
}

pub fn posix_geteuid() -> i64 {
    0
}

pub fn posix_getegid() -> i64 {
    0
}

pub fn posix_getpid() -> i64 {
    1
}
