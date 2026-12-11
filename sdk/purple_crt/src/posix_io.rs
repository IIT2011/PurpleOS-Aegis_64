//! Pure-Rust POSIX file, memory, clock, and entropy ABI exports over Aegis64 syscalls.

use crate::{syscall3, syscall6};

pub const SYS_READ: u64 = 0;
pub const SYS_WRITE: u64 = 1;
pub const SYS_OPEN: u64 = 2;
pub const SYS_CLOSE: u64 = 3;
pub const SYS_LSEEK: u64 = 8;
pub const SYS_MMAP: u64 = 9;
pub const SYS_MPROTECT: u64 = 10;
pub const SYS_MUNMAP: u64 = 11;
pub const SYS_NANOSLEEP: u64 = 35;
pub const SYS_GETPID: u64 = 39;
pub const SYS_CLOCK_GETTIME: u64 = 228;
pub const SYS_GETRANDOM: u64 = 318;

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn open(path: *const u8, flags: i32, mode: u32) -> i32 {
    syscall3(SYS_OPEN, path as u64, flags as u64, mode as u64) as i32
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn read(fd: i32, buf: *mut u8, count: usize) -> isize {
    syscall3(SYS_READ, fd as u64, buf as u64, count as u64) as isize
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn write(fd: i32, buf: *const u8, count: usize) -> isize {
    syscall3(SYS_WRITE, fd as u64, buf as u64, count as u64) as isize
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn close(fd: i32) -> i32 {
    syscall3(SYS_CLOSE, fd as u64, 0, 0) as i32
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn lseek(fd: i32, offset: i64, whence: i32) -> i64 {
    syscall3(SYS_LSEEK, fd as u64, offset as u64, whence as u64)
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn mmap(
    addr: *mut u8,
    len: usize,
    prot: i32,
    flags: i32,
    fd: i32,
    offset: i64,
) -> *mut u8 {
    let r = syscall6(
        SYS_MMAP,
        addr as u64,
        len as u64,
        prot as u64,
        flags as u64,
        fd as u64,
        offset as u64,
    );
    if r < 0 {
        usize::MAX as *mut u8
    } else {
        r as *mut u8
    }
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32 {
    syscall3(SYS_MPROTECT, addr as u64, len as u64, prot as u64) as i32
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn munmap(addr: *mut u8, len: usize) -> i32 {
    syscall3(SYS_MUNMAP, addr as u64, len as u64, 0) as i32
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn getpid() -> i32 {
    syscall3(SYS_GETPID, 0, 0, 0) as i32
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn clock_gettime(clk_id: i32, tp: *mut u8) -> i32 {
    syscall3(SYS_CLOCK_GETTIME, clk_id as u64, tp as u64, 0) as i32
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn getrandom(buf: *mut u8, len: usize, flags: u32) -> isize {
    syscall3(SYS_GETRANDOM, buf as u64, len as u64, flags as u64) as isize
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn nanosleep(req: *const u8, rem: *mut u8) -> i32 {
    syscall3(SYS_NANOSLEEP, req as u64, rem as u64, 0) as i32
}
