//! Pure-Rust Userspace `libc` + `pthread` Runtime for Purple OS / Aegis64.
//!
//! Exports C-ABI symbols (`malloc`, `free`, `memcpy`, `memset`, `pthread_*`,
//! POSIX file/memory/futex wrappers) implemented 100% in Rust over Aegis64
//! `SYSCALL` interfaces.

#![cfg_attr(not(test), no_std)]

pub mod posix_io;
pub mod pthread;
pub use purple_gecko_shim;

#[cfg(all(target_os = "none", target_arch = "x86_64"))]
use core::arch::asm;

pub const SYS_EXIT: u64 = 60;
pub const SYS_FUTEX: u64 = 202;
pub const SYS_ALLOC: u64 = 0x1108;
pub const SYS_FREE: u64 = 0x1109;

#[cfg_attr(target_os = "none", no_mangle)]
pub static mut __dso_handle: *mut u8 = core::ptr::null_mut();

#[cfg_attr(target_os = "none", no_mangle)]
pub extern "C" fn __cxa_atexit(
    _func: Option<extern "C" fn(*mut u8)>,
    _arg: *mut u8,
    _dso: *mut u8,
) -> i32 {
    0
}

#[cfg(all(target_os = "none", target_arch = "x86_64"))]
#[inline(always)]
pub unsafe fn syscall3(num: u64, a1: u64, a2: u64, a3: u64) -> i64 {
    let ret: i64;
    asm!(
        "syscall",
        inlateout("rax") num => ret,
        in("rdi") a1,
        in("rsi") a2,
        in("rdx") a3,
        lateout("rcx") _,
        lateout("r11") _,
        options(nostack)
    );
    ret
}

#[cfg(all(target_os = "none", target_arch = "x86_64"))]
#[inline(always)]
pub unsafe fn syscall6(
    num: u64,
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
    a6: u64,
) -> i64 {
    let ret: i64;
    asm!(
        "syscall",
        inlateout("rax") num => ret,
        in("rdi") a1,
        in("rsi") a2,
        in("rdx") a3,
        in("r10") a4,
        in("r8") a5,
        in("r9") a6,
        lateout("rcx") _,
        lateout("r11") _,
        options(nostack)
    );
    ret
}

#[cfg(not(all(target_os = "none", target_arch = "x86_64")))]
#[inline(always)]
pub unsafe fn syscall3(_num: u64, _a1: u64, _a2: u64, _a3: u64) -> i64 {
    -38
}

#[cfg(not(all(target_os = "none", target_arch = "x86_64")))]
#[inline(always)]
pub unsafe fn syscall6(
    _num: u64,
    _a1: u64,
    _a2: u64,
    _a3: u64,
    _a4: u64,
    _a5: u64,
    _a6: u64,
) -> i64 {
    -38
}

#[no_mangle]
pub unsafe extern "C" fn purple_syscall3(num: u64, a1: u64, a2: u64, a3: u64) -> i64 {
    syscall3(num, a1, a2, a3)
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn malloc(size: usize) -> *mut u8 {
    if size == 0 {
        return core::ptr::null_mut();
    }
    let p = syscall3(SYS_ALLOC, size as u64, 0, 0);
    if p > 0 {
        p as *mut u8
    } else {
        core::ptr::null_mut()
    }
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn free(ptr: *mut u8) {
    if !ptr.is_null() {
        let _ = syscall3(SYS_FREE, ptr as u64, 0, 0);
    }
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn abort() -> ! {
    let _ = syscall3(SYS_EXIT, 134, 0, 0);
    loop {}
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn memcpy(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
    for i in 0..n {
        *dst.add(i) = *src.add(i);
    }
    dst
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn memmove(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
    if (dst as usize) < (src as usize) {
        for i in 0..n {
            *dst.add(i) = *src.add(i);
        }
    } else if (dst as usize) > (src as usize) {
        for i in (0..n).rev() {
            *dst.add(i) = *src.add(i);
        }
    }
    dst
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn memset(dst: *mut u8, c: i32, n: usize) -> *mut u8 {
    for i in 0..n {
        *dst.add(i) = c as u8;
    }
    dst
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn memcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    for i in 0..n {
        let va = *a.add(i);
        let vb = *b.add(i);
        if va != vb {
            return (va as i32) - (vb as i32);
        }
    }
    0
}

#[no_mangle]
pub unsafe extern "C" fn strlen(s: *const u8) -> usize {
    if s.is_null() {
        return 0;
    }
    let mut n = 0usize;
    while *s.add(n) != 0 {
        n += 1;
    }
    n
}

#[no_mangle]
pub unsafe extern "C" fn purple_futex_wait(uaddr: *const u32, expected: u32) -> i64 {
    syscall3(SYS_FUTEX, uaddr as u64, 0, expected as u64)
}

#[no_mangle]
pub unsafe extern "C" fn purple_futex_wake(uaddr: *const u32, count: u32) -> i64 {
    syscall3(SYS_FUTEX, uaddr as u64, 1, count as u64)
}

#[cfg(all(target_os = "none", target_arch = "x86_64", not(test)))]
#[no_mangle]
#[unsafe(naked)]
pub extern "C" fn _start() -> ! {
    core::arch::naked_asm!(
        "and rsp, -16",
        "call purple_cpp_main",
        "mov rdi, rax",
        "mov rax, 60",
        "syscall",
        "ud2",
    );
}

#[cfg(all(not(test), target_os = "none"))]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {}
}
