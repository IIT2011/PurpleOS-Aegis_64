use crate::arch::x86_64::cpu::{rdmsr, wrmsr};
use crate::kernel::posix::{
    self, LinuxDirent64, PollFd, PosixStat, PosixSysinfo, PosixUtsname, SigAction, Timespec,
};
use crate::kernel::uaccess;

const MSR_EFER: u32 = 0xC0000080;
const MSR_STAR: u32 = 0xC0000081;
const MSR_LSTAR: u32 = 0xC0000082;
const MSR_SFMASK: u32 = 0xC0000084;
const MSR_KERNEL_GS_BASE: u32 = 0xC0000102;
const EFER_SCE: u64 = 0x00000001;
const KERNEL_FLAG_MASK: u64 = (1 << 8) | (1 << 9) | (1 << 10) | (1 << 18);

// Standard Linux / POSIX.1-2024 x86_64 Syscall Numbers
pub const SYS_READ: u64 = 0;
pub const SYS_WRITE: u64 = 1;
pub const SYS_OPEN: u64 = 2;
pub const SYS_CLOSE: u64 = 3;
pub const SYS_STAT: u64 = 4;
pub const SYS_FSTAT: u64 = 5;
pub const SYS_POLL: u64 = 7;
pub const SYS_LSEEK: u64 = 8;
pub const SYS_MMAP: u64 = 9;
pub const SYS_MPROTECT: u64 = 10;
pub const SYS_MUNMAP: u64 = 11;
pub const SYS_BRK: u64 = 12;
pub const SYS_RT_SIGACTION: u64 = 13;
pub const SYS_RT_SIGPROCMASK: u64 = 14;
pub const SYS_IOCTL: u64 = 16;
pub const SYS_PREAD64: u64 = 17;
pub const SYS_PWRITE64: u64 = 18;
pub const SYS_ACCESS: u64 = 21;
pub const SYS_PIPE: u64 = 22;
pub const SYS_SCHED_YIELD: u64 = 24;
pub const SYS_DUP: u64 = 32;
pub const SYS_DUP2: u64 = 33;
pub const SYS_PAUSE: u64 = 34;
pub const SYS_NANOSLEEP: u64 = 35;
pub const SYS_GETPID: u64 = 39;
pub const SYS_SOCKET: u64 = 41;
pub const SYS_CONNECT: u64 = 42;
pub const SYS_ACCEPT: u64 = 43;
pub const SYS_BIND: u64 = 49;
pub const SYS_LISTEN: u64 = 50;
pub const SYS_GETSOCKNAME: u64 = 51;
pub const SYS_GETPEERNAME: u64 = 52;
pub const SYS_CLONE: u64 = 56;
pub const SYS_FORK: u64 = 57;
pub const SYS_EXECVE: u64 = 59;
pub const SYS_EXIT: u64 = 60;
pub const SYS_WAIT4: u64 = 61;
pub const SYS_KILL: u64 = 62;
pub const SYS_UNAME: u64 = 63;
pub const SYS_FCNTL: u64 = 72;
pub const SYS_TRUNCATE: u64 = 76;
pub const SYS_FTRUNCATE: u64 = 77;
pub const SYS_GETCWD: u64 = 79;
pub const SYS_CHDIR: u64 = 80;
pub const SYS_RENAME: u64 = 82;
pub const SYS_MKDIR: u64 = 83;
pub const SYS_RMDIR: u64 = 84;
pub const SYS_UNLINK: u64 = 87;
pub const SYS_UMASK: u64 = 95;
pub const SYS_SYSINFO: u64 = 99;
pub const SYS_GETUID: u64 = 102;
pub const SYS_GETGID: u64 = 104;
pub const SYS_GETEUID: u64 = 107;
pub const SYS_GETEGID: u64 = 108;
pub const SYS_SETPGID: u64 = 109;
pub const SYS_GETPPID: u64 = 110;
pub const SYS_SETSID: u64 = 112;
pub const SYS_GETPGID: u64 = 121;
pub const SYS_GETSID: u64 = 124;
pub const SYS_ARCH_PRCTL: u64 = 158;
pub const SYS_FUTEX: u64 = 202;
pub const SYS_GETDENTS64: u64 = 217;
pub const SYS_CLOCK_GETTIME: u64 = 228;
pub const SYS_CLOCK_GETRES: u64 = 229;
pub const SYS_CLOCK_NANOSLEEP: u64 = 230;
pub const SYS_EXIT_GROUP: u64 = 231;
pub const SYS_DUP3: u64 = 292;
pub const SYS_PIPE2: u64 = 293;
pub const SYS_GETRANDOM: u64 = 318;

// Internal backward-compatible syscall aliases
pub const SYS_LEGACY_EXIT: u64 = 60;
pub const SYS_LEGACY_YIELD: u64 = 24;
pub const SYS_PRINT: u64 = 20;

#[repr(C)]
pub struct PerCpuSyscall {
    pub kernel_rsp: u64,
    pub user_rsp: u64,
}

static mut PER_CPU_SYSCALL: [PerCpuSyscall; 8] = [
    PerCpuSyscall {
        kernel_rsp: 0,
        user_rsp: 0,
    },
    PerCpuSyscall {
        kernel_rsp: 0,
        user_rsp: 0,
    },
    PerCpuSyscall {
        kernel_rsp: 0,
        user_rsp: 0,
    },
    PerCpuSyscall {
        kernel_rsp: 0,
        user_rsp: 0,
    },
    PerCpuSyscall {
        kernel_rsp: 0,
        user_rsp: 0,
    },
    PerCpuSyscall {
        kernel_rsp: 0,
        user_rsp: 0,
    },
    PerCpuSyscall {
        kernel_rsp: 0,
        user_rsp: 0,
    },
    PerCpuSyscall {
        kernel_rsp: 0,
        user_rsp: 0,
    },
];

extern "C" {
    fn syscall_entry_asm();
}

pub fn init() {
    let efer = rdmsr(MSR_EFER);
    wrmsr(MSR_EFER, efer | EFER_SCE);

    // STAR: User CS=0x10 (SYSRET loads CS=0x23, SS=0x1B), Kernel CS=0x08 (SYSCALL loads CS=0x08, SS=0x10)
    let star = (0x0010u64 << 48) | (0x0008u64 << 32);
    wrmsr(MSR_STAR, star);

    wrmsr(MSR_LSTAR, syscall_entry_asm as *const () as usize as u64);

    // Clear user TF, IF, DF, and AC before entering the kernel.
    wrmsr(MSR_SFMASK, KERNEL_FLAG_MASK);

    // Configure per-CPU kernel GS base with dedicated kernel syscall stack
    let stack_top = crate::arch::x86_64::gdt::get_default_stack_top(0);
    unsafe {
        PER_CPU_SYSCALL[0].kernel_rsp = stack_top;
        PER_CPU_SYSCALL[0].user_rsp = 0;
        wrmsr(MSR_KERNEL_GS_BASE, &raw const PER_CPU_SYSCALL[0] as u64);
    }

    crate::drivers::serial::println(
        "Syscall: Hardware SYSCALL/SYSRET MSRs initialized with secure stack switching",
    );
}

pub fn init_ap(cpu_id: usize) {
    let efer = rdmsr(MSR_EFER);
    wrmsr(MSR_EFER, efer | EFER_SCE);
    let star = (0x0010u64 << 48) | (0x0008u64 << 32);
    wrmsr(MSR_STAR, star);
    wrmsr(MSR_LSTAR, syscall_entry_asm as *const () as usize as u64);
    wrmsr(MSR_SFMASK, KERNEL_FLAG_MASK);

    let cpu = cpu_id.min(7);
    let stack_top = crate::arch::x86_64::gdt::get_default_stack_top(cpu);
    unsafe {
        PER_CPU_SYSCALL[cpu].kernel_rsp = stack_top;
        PER_CPU_SYSCALL[cpu].user_rsp = 0;
        wrmsr(MSR_KERNEL_GS_BASE, &raw const PER_CPU_SYSCALL[cpu] as u64);
    }
}

pub fn set_per_cpu_kernel_stack(cpu: usize, stack_top: u64) {
    let cpu = cpu.min(7);
    unsafe {
        PER_CPU_SYSCALL[cpu].kernel_rsp = stack_top;
    }
}

pub fn ensure_user_gs_base(cpu: usize) {
    let cpu_idx = cpu.min(7);
    let per_cpu_ptr = unsafe { &raw const PER_CPU_SYSCALL[cpu_idx] as u64 };
    wrmsr(MSR_KERNEL_GS_BASE, per_cpu_ptr);
    wrmsr(0xC0000101, 0);
}

#[unsafe(no_mangle)]
pub extern "C" fn prepare_user_entry() {
    let cpu = crate::kernel::smp::get_cpu_id().min(7);
    let per_cpu_ptr = unsafe { &raw const PER_CPU_SYSCALL[cpu] as u64 };
    wrmsr(MSR_KERNEL_GS_BASE, per_cpu_ptr);
    wrmsr(0xC0000101, 0);
}

pub fn validate_user_ptr(ptr: *const u8, len: usize) -> bool {
    uaccess::validate_user_range(ptr as u64, len, false).is_ok()
}

#[unsafe(no_mangle)]
pub extern "C" fn syscall_dispatch(
    sys_no: u64,
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
    a6: u64,
) -> i64 {
    if let Some((id, native)) = crate::kernel::task::current_native() {
        if sys_no >= crate::kernel::app_runtime::SYS_ABI_VERSION
            && sys_no <= crate::kernel::app_runtime::SYS_HTTPS_ROOTS
        {
            crate::kernel::task::record_current_syscall();
            return crate::kernel::app_runtime::dispatch(id, native, sys_no, a1, a2, a3);
        }
    }
    // PurpleOS Native First-Class System Calls (Strictly non-POSIX, native ABI)
    if sys_no >= crate::kernel::purple_abi::SYS_PURPLE_BASE
        && sys_no <= crate::kernel::purple_abi::SYS_PURPLE_MAX
    {
        return crate::kernel::purple_abi::dispatch_native_syscall(sys_no, a1, a2, a3, a4, a5, a6);
    }

    crate::kernel::task::record_current_syscall();
    match sys_no {
        // POSIX 0: sys_read(fd, buf, count)
        SYS_READ => {
            let fd = a1 as usize;
            let user_buf = a2;
            let count = a3 as usize;
            if count == 0 {
                return 0;
            }
            let mut kbuf = [0u8; 4096];
            let to_read = count.min(kbuf.len());
            if let Err(e) = uaccess::validate_user_range(user_buf, to_read, true) {
                return e;
            }
            match posix::posix_read(fd, &mut kbuf[..to_read]) {
                Ok(n) => {
                    if n > 0 {
                        if let Err(e) = uaccess::copy_to_user(&kbuf[..n], user_buf) {
                            return e;
                        }
                    }
                    n as i64
                }
                Err(e) => e,
            }
        }

        // POSIX 1: sys_write(fd, buf, count)
        SYS_WRITE => {
            let fd = a1 as usize;
            let user_buf = a2;
            let count = a3 as usize;
            if count == 0 {
                return 0;
            }
            let mut kbuf = [0u8; 4096];
            let to_write = count.min(kbuf.len());
            if let Err(e) = uaccess::copy_from_user(user_buf, &mut kbuf[..to_write]) {
                return e;
            }
            match posix::posix_write(fd, &kbuf[..to_write]) {
                Ok(n) => n as i64,
                Err(e) => e,
            }
        }

        // POSIX 2: sys_open(filename, flags, mode)
        SYS_OPEN => {
            let path_ptr = a1;
            let flags = a2 as u32;
            let mode = a3 as u32;
            let mut path_buf = [0u8; 256];
            match uaccess::copy_str_from_user(path_ptr, &mut path_buf) {
                Ok(len) => {
                    if let Ok(path) = core::str::from_utf8(&path_buf[..len]) {
                        match posix::posix_open(path, flags, mode) {
                            Ok(fd) => fd as i64,
                            Err(e) => e,
                        }
                    } else {
                        -posix::EINVAL
                    }
                }
                Err(e) => e,
            }
        }

        // POSIX 3: sys_close(fd)
        SYS_CLOSE => match posix::posix_close(a1 as usize) {
            Ok(()) => 0,
            Err(e) => e,
        },

        // POSIX 4: sys_stat(path, statbuf)
        SYS_STAT => {
            let path_ptr = a1;
            let stat_ptr = a2;
            let mut path_buf = [0u8; 256];
            match uaccess::copy_str_from_user(path_ptr, &mut path_buf) {
                Ok(len) => {
                    if let Ok(path) = core::str::from_utf8(&path_buf[..len]) {
                        let mut statbuf = PosixStat::default();
                        match posix::posix_stat(path, &mut statbuf) {
                            Ok(()) => {
                                let slice = unsafe {
                                    core::slice::from_raw_parts(
                                        &statbuf as *const PosixStat as *const u8,
                                        core::mem::size_of::<PosixStat>(),
                                    )
                                };
                                match uaccess::copy_to_user(slice, stat_ptr) {
                                    Ok(()) => 0,
                                    Err(e) => e,
                                }
                            }
                            Err(e) => e,
                        }
                    } else {
                        -posix::EINVAL
                    }
                }
                Err(e) => e,
            }
        }

        // POSIX 5: sys_fstat(fd, statbuf)
        SYS_FSTAT => {
            let fd = a1 as usize;
            let stat_ptr = a2;
            let mut statbuf = PosixStat::default();
            match posix::posix_fstat(fd, &mut statbuf) {
                Ok(()) => {
                    let slice = unsafe {
                        core::slice::from_raw_parts(
                            &statbuf as *const PosixStat as *const u8,
                            core::mem::size_of::<PosixStat>(),
                        )
                    };
                    match uaccess::copy_to_user(slice, stat_ptr) {
                        Ok(()) => 0,
                        Err(e) => e,
                    }
                }
                Err(e) => e,
            }
        }

        // POSIX 8: sys_lseek(fd, offset, whence)
        SYS_LSEEK => {
            let fd = a1 as usize;
            let offset = a2 as i64;
            let whence = a3 as i32;
            match posix::posix_lseek(fd, offset, whence) {
                Ok(pos) => pos,
                Err(e) => e,
            }
        }

        // POSIX 9: sys_mmap(addr, len, prot, flags, fd, offset)
        SYS_MMAP => {
            match posix::posix_mmap(a1, a2 as usize, a3 as i32, a4 as i32, a5 as i32, a6 as i64) {
                Ok(vaddr) => vaddr as i64,
                Err(e) => e,
            }
        }

        // POSIX 10: sys_mprotect(addr, len, prot)
        SYS_MPROTECT => match posix::posix_mprotect(a1, a2 as usize, a3 as i32) {
            Ok(()) => 0,
            Err(e) => e,
        },

        // POSIX 11: sys_munmap(addr, len)
        SYS_MUNMAP => match posix::posix_munmap(a1, a2 as usize) {
            Ok(()) => 0,
            Err(e) => e,
        },

        // POSIX 12: sys_brk(addr)
        SYS_BRK => match posix::posix_brk(a1) {
            Ok(cur) => cur as i64,
            Err(e) => e,
        },

        // POSIX 13: sys_rt_sigaction(signum, act, oldact, sigsetsize)
        SYS_RT_SIGACTION => {
            let signum = a1 as i32;
            let act_ptr = a2;
            let oldact_ptr = a3;

            let mut act_val = SigAction::default();
            let act = if act_ptr != 0 {
                let slice = unsafe {
                    core::slice::from_raw_parts_mut(
                        &mut act_val as *mut SigAction as *mut u8,
                        core::mem::size_of::<SigAction>(),
                    )
                };
                if let Err(e) = uaccess::copy_from_user(act_ptr, slice) {
                    return e;
                }
                Some(&act_val)
            } else {
                None
            };

            let mut oldact_val = SigAction::default();
            let oldact = if oldact_ptr != 0 {
                Some(&mut oldact_val)
            } else {
                None
            };

            match posix::posix_rt_sigaction(signum, act, oldact) {
                Ok(()) => {
                    if oldact_ptr != 0 {
                        let slice = unsafe {
                            core::slice::from_raw_parts(
                                &oldact_val as *const SigAction as *const u8,
                                core::mem::size_of::<SigAction>(),
                            )
                        };
                        if let Err(e) = uaccess::copy_to_user(slice, oldact_ptr) {
                            return e;
                        }
                    }
                    0
                }
                Err(e) => e,
            }
        }

        // POSIX 14: sys_rt_sigprocmask(how, set, oldset, sigsetsize)
        SYS_RT_SIGPROCMASK => {
            let how = a1 as i32;
            let set_ptr = a2;
            let oldset_ptr = a3;

            let mut set_val = 0u64;
            let set = if set_ptr != 0 {
                let slice = unsafe {
                    core::slice::from_raw_parts_mut(&mut set_val as *mut u64 as *mut u8, 8)
                };
                if let Err(e) = uaccess::copy_from_user(set_ptr, slice) {
                    return e;
                }
                Some(set_val)
            } else {
                None
            };

            let mut oldset_val = 0u64;
            let oldset = if oldset_ptr != 0 {
                Some(&mut oldset_val)
            } else {
                None
            };

            match posix::posix_rt_sigprocmask(how, set, oldset) {
                Ok(()) => {
                    if oldset_ptr != 0 {
                        let slice = unsafe {
                            core::slice::from_raw_parts(&oldset_val as *const u64 as *const u8, 8)
                        };
                        if let Err(e) = uaccess::copy_to_user(slice, oldset_ptr) {
                            return e;
                        }
                    }
                    0
                }
                Err(e) => e,
            }
        }

        // POSIX 16: sys_ioctl(fd, req, arg)
        SYS_IOCTL => {
            let fd = a1 as usize;
            let req = a2;
            let arg = a3;
            match posix::posix_ioctl(fd, req, arg) {
                Ok(res) => res,
                Err(e) => e,
            }
        }

        // POSIX 7: sys_poll(fds, nfds, timeout)
        SYS_POLL => {
            let fds_ptr = a1;
            let nfds = (a2 as usize).min(32);
            let timeout = a3 as i32;
            if nfds == 0 {
                return 0;
            }
            let mut kfds = [PollFd::default(); 32];
            let byte_len = nfds * core::mem::size_of::<PollFd>();
            let slice = unsafe {
                core::slice::from_raw_parts_mut(kfds.as_mut_ptr() as *mut u8, byte_len)
            };
            if let Err(e) = uaccess::copy_from_user(fds_ptr, slice) {
                return e;
            }
            match posix::posix_poll(&mut kfds[..nfds], timeout) {
                Ok(n) => {
                    let out_slice = unsafe {
                        core::slice::from_raw_parts(kfds.as_ptr() as *const u8, byte_len)
                    };
                    if let Err(e) = uaccess::copy_to_user(out_slice, fds_ptr) {
                        return e;
                    }
                    n
                }
                Err(e) => e,
            }
        }

        // POSIX 17: sys_pread64(fd, buf, count, offset)
        SYS_PREAD64 => {
            let fd = a1 as usize;
            let user_buf = a2;
            let count = a3 as usize;
            let offset = a4 as i64;
            if count == 0 {
                return 0;
            }
            let mut kbuf = [0u8; 4096];
            let to_read = count.min(kbuf.len());
            if let Err(e) = uaccess::validate_user_range(user_buf, to_read, true) {
                return e;
            }
            match posix::posix_pread64(fd, &mut kbuf[..to_read], offset) {
                Ok(n) => {
                    if n > 0 {
                        if let Err(e) = uaccess::copy_to_user(&kbuf[..n], user_buf) {
                            return e;
                        }
                    }
                    n as i64
                }
                Err(e) => e,
            }
        }

        // POSIX 18: sys_pwrite64(fd, buf, count, offset)
        SYS_PWRITE64 => {
            let fd = a1 as usize;
            let user_buf = a2;
            let count = a3 as usize;
            let offset = a4 as i64;
            if count == 0 {
                return 0;
            }
            let mut kbuf = [0u8; 4096];
            let to_write = count.min(kbuf.len());
            if let Err(e) = uaccess::copy_from_user(user_buf, &mut kbuf[..to_write]) {
                return e;
            }
            match posix::posix_pwrite64(fd, &kbuf[..to_write], offset) {
                Ok(n) => n as i64,
                Err(e) => e,
            }
        }

        // POSIX 21: sys_access(path, mode)
        SYS_ACCESS => {
            let path_ptr = a1;
            let mode = a2 as i32;
            let mut path_buf = [0u8; 256];
            match uaccess::copy_str_from_user(path_ptr, &mut path_buf) {
                Ok(len) => {
                    if let Ok(path) = core::str::from_utf8(&path_buf[..len]) {
                        match posix::posix_access(path, mode) {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    } else {
                        -posix::EINVAL
                    }
                }
                Err(e) => e,
            }
        }

        // POSIX 22: sys_pipe(pipefd[2])
        SYS_PIPE => {
            let pipe_ptr = a1;
            let mut pipe_fds = [0i32; 2];
            match posix::posix_pipe(&mut pipe_fds) {
                Ok(()) => {
                    let slice = unsafe {
                        core::slice::from_raw_parts(&pipe_fds as *const [i32; 2] as *const u8, 8)
                    };
                    match uaccess::copy_to_user(slice, pipe_ptr) {
                        Ok(()) => 0,
                        Err(e) => e,
                    }
                }
                Err(e) => e,
            }
        }

        // POSIX 24: sys_sched_yield
        SYS_SCHED_YIELD => {
            crate::kernel::task::yield_now();
            0
        }

        // POSIX 32: sys_dup(oldfd)
        SYS_DUP => match posix::posix_dup(a1 as usize) {
            Ok(newfd) => newfd as i64,
            Err(e) => e,
        },

        // POSIX 33: sys_dup2(oldfd, newfd)
        SYS_DUP2 => match posix::posix_dup2(a1 as usize, a2 as usize) {
            Ok(newfd) => newfd as i64,
            Err(e) => e,
        },

        // POSIX 34: sys_pause
        SYS_PAUSE => {
            crate::kernel::task::yield_now();
            0
        }

        // POSIX 35: sys_nanosleep(req, rem)
        SYS_NANOSLEEP => {
            let req_ptr = a1;
            let mut req = Timespec::default();
            let slice = unsafe {
                core::slice::from_raw_parts_mut(
                    &mut req as *mut Timespec as *mut u8,
                    core::mem::size_of::<Timespec>(),
                )
            };
            if let Err(e) = uaccess::copy_from_user(req_ptr, slice) {
                return e;
            }
            match posix::posix_nanosleep(&req, None) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        // POSIX 39: sys_getpid
        SYS_GETPID => posix::posix_getpid(),

        // POSIX 41: sys_socket(domain, type, protocol)
        SYS_SOCKET => match posix::posix_socket(a1 as i32, a2 as i32) {
            Ok(fd) => fd as i64,
            Err(e) => e,
        },

        // POSIX 42: sys_connect(fd, addr, addrlen)
        SYS_CONNECT => {
            let len = (a3 as usize).min(16);
            if len < 8 {
                return -posix::EINVAL;
            }
            let mut kaddr = [0u8; 16];
            if let Err(e) = uaccess::copy_from_user(a2, &mut kaddr[..len]) {
                return e;
            }
            match posix::posix_connect(a1 as usize, &kaddr[..len]) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        // POSIX 49: sys_bind(fd, addr, addrlen)
        SYS_BIND => {
            let len = (a3 as usize).min(16);
            if len < 8 {
                return -posix::EINVAL;
            }
            let mut kaddr = [0u8; 16];
            if let Err(e) = uaccess::copy_from_user(a2, &mut kaddr[..len]) {
                return e;
            }
            match posix::posix_bind(a1 as usize, &kaddr[..len]) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        // POSIX 43: sys_accept(fd, addr, addrlen)
        SYS_ACCEPT => match posix::posix_accept(a1 as usize) {
            Ok((new_fd, sa)) => {
                if a2 != 0 {
                    let _ = uaccess::copy_to_user(&sa, a2);
                    if a3 != 0 {
                        let _ = uaccess::copy_to_user(&(sa.len() as u32).to_le_bytes(), a3);
                    }
                }
                new_fd as i64
            }
            Err(e) => e,
        },

        // POSIX 50: sys_listen(fd, backlog)
        SYS_LISTEN => match posix::posix_listen(a1 as usize, a2 as i32) {
            Ok(()) => 0,
            Err(e) => e,
        },

        // POSIX 51: sys_getsockname(fd, addr, addrlen)
        SYS_GETSOCKNAME => match posix::posix_getsockname(a1 as usize) {
            Ok(sa) => {
                if let Err(e) = uaccess::copy_to_user(&sa, a2) {
                    return e;
                }
                if a3 != 0 {
                    let _ = uaccess::copy_to_user(&(sa.len() as u32).to_le_bytes(), a3);
                }
                0
            }
            Err(e) => e,
        },

        // POSIX 52: sys_getpeername(fd, addr, addrlen)
        SYS_GETPEERNAME => match posix::posix_getpeername(a1 as usize) {
            Ok(sa) => {
                if let Err(e) = uaccess::copy_to_user(&sa, a2) {
                    return e;
                }
                if a3 != 0 {
                    let _ = uaccess::copy_to_user(&(sa.len() as u32).to_le_bytes(), a3);
                }
                0
            }
            Err(e) => e,
        },

        // Aegis64/Linux 56: sys_clone(flags, child_rsp, entry_rip, clear_child_tid, fs_base)
        SYS_CLONE => {
            const CLONE_VM: u64 = 0x0000_0100;
            const CLONE_THREAD: u64 = 0x0001_0000;
            if (a1 & (CLONE_VM | CLONE_THREAD)) != (CLONE_VM | CLONE_THREAD) {
                -posix::EINVAL
            } else {
                match crate::kernel::task::spawn_user_thread(a3, a2, a5, a4) {
                    Ok(tid) => tid as i64,
                    Err(e) => e,
                }
            }
        }

        // POSIX 57: sys_fork
        SYS_FORK => match posix::posix_fork() {
            Ok(child_pid) => child_pid as i64,
            Err(e) => e,
        },

        // POSIX 59: sys_execve(filename, argv, envp)
        SYS_EXECVE => {
            let path_ptr = a1;
            let mut path_buf = [0u8; 256];
            match uaccess::copy_str_from_user(path_ptr, &mut path_buf) {
                Ok(len) => {
                    if let Ok(path) = core::str::from_utf8(&path_buf[..len]) {
                        match posix::posix_execve(path, &[], &[]) {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    } else {
                        -posix::EINVAL
                    }
                }
                Err(e) => e,
            }
        }

        // POSIX 60: sys_exit(status)
        SYS_EXIT => {
            prepare_user_entry();
            crate::kernel::task::exit_with_code(a1 as i32);
        }

        // POSIX 61: sys_wait4(pid, status, options, rusage)
        SYS_WAIT4 => {
            let target_pid = a1 as i32;
            let status_ptr = a2 as *mut i32;
            let options = a3 as i32;
            match posix::posix_wait4(target_pid, status_ptr, options) {
                Ok(pid) => pid as i64,
                Err(e) => e,
            }
        }

        // POSIX 62: sys_kill(pid, sig)
        SYS_KILL => {
            let pid = a1 as i32;
            let sig = a2 as i32;
            match posix::posix_kill(pid, sig) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        // POSIX 63: sys_uname(buf)
        SYS_UNAME => {
            let mut uts = PosixUtsname::default();
            match posix::posix_uname(&mut uts) {
                Ok(()) => {
                    let slice = unsafe {
                        core::slice::from_raw_parts(
                            &uts as *const PosixUtsname as *const u8,
                            core::mem::size_of::<PosixUtsname>(),
                        )
                    };
                    match uaccess::copy_to_user(slice, a1) {
                        Ok(()) => 0,
                        Err(e) => e,
                    }
                }
                Err(e) => e,
            }
        }

        // POSIX 72: sys_fcntl(fd, cmd, arg)
        SYS_FCNTL => {
            let fd = a1 as usize;
            let cmd = a2 as i32;
            let arg = a3;
            match posix::posix_fcntl(fd, cmd, arg) {
                Ok(res) => res,
                Err(e) => e,
            }
        }

        // POSIX 76: sys_truncate(path, length)
        SYS_TRUNCATE => {
            let mut path_buf = [0u8; 256];
            match uaccess::copy_str_from_user(a1, &mut path_buf) {
                Ok(len) => match core::str::from_utf8(&path_buf[..len]) {
                    Ok(path) => match posix::posix_truncate(path, a2 as i64) {
                        Ok(()) => 0,
                        Err(e) => e,
                    },
                    Err(_) => -posix::EINVAL,
                },
                Err(e) => e,
            }
        }

        // POSIX 77: sys_ftruncate(fd, length)
        SYS_FTRUNCATE => match posix::posix_ftruncate(a1 as usize, a2 as i64) {
            Ok(()) => 0,
            Err(e) => e,
        },

        // POSIX 79: sys_getcwd(buf, size)
        SYS_GETCWD => {
            let buf_ptr = a1;
            let size = a2 as usize;
            if size == 0 {
                return -posix::EINVAL;
            }
            let mut kbuf = [0u8; 256];
            let max_len = size.min(kbuf.len());
            match posix::posix_getcwd(&mut kbuf[..max_len]) {
                Ok(len) => {
                    let copy_len = (len + 1).min(max_len);
                    if let Err(e) = uaccess::copy_to_user(&kbuf[..copy_len], buf_ptr) {
                        return e;
                    }
                    len as i64
                }
                Err(e) => e,
            }
        }

        // POSIX 80: sys_chdir(path)
        SYS_CHDIR => {
            let path_ptr = a1;
            let mut path_buf = [0u8; 256];
            match uaccess::copy_str_from_user(path_ptr, &mut path_buf) {
                Ok(len) => {
                    if let Ok(path) = core::str::from_utf8(&path_buf[..len]) {
                        match posix::posix_chdir(path) {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    } else {
                        -posix::EINVAL
                    }
                }
                Err(e) => e,
            }
        }

        // POSIX 82: sys_rename(oldpath, newpath)
        SYS_RENAME => {
            let mut old_buf = [0u8; 256];
            let mut new_buf = [0u8; 256];
            let old_len = match uaccess::copy_str_from_user(a1, &mut old_buf) {
                Ok(l) => l,
                Err(e) => return e,
            };
            let new_len = match uaccess::copy_str_from_user(a2, &mut new_buf) {
                Ok(l) => l,
                Err(e) => return e,
            };
            match (
                core::str::from_utf8(&old_buf[..old_len]),
                core::str::from_utf8(&new_buf[..new_len]),
            ) {
                (Ok(o), Ok(n)) => match posix::posix_rename(o, n) {
                    Ok(()) => 0,
                    Err(e) => e,
                },
                _ => -posix::EINVAL,
            }
        }

        // POSIX 83: sys_mkdir(path, mode)
        SYS_MKDIR => {
            let path_ptr = a1;
            let mode = a2 as u32;
            let mut path_buf = [0u8; 256];
            match uaccess::copy_str_from_user(path_ptr, &mut path_buf) {
                Ok(len) => {
                    if let Ok(path) = core::str::from_utf8(&path_buf[..len]) {
                        match posix::posix_mkdir(path, mode) {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    } else {
                        -posix::EINVAL
                    }
                }
                Err(e) => e,
            }
        }

        // POSIX 84: sys_rmdir(path)
        SYS_RMDIR => {
            let path_ptr = a1;
            let mut path_buf = [0u8; 256];
            match uaccess::copy_str_from_user(path_ptr, &mut path_buf) {
                Ok(len) => {
                    if let Ok(path) = core::str::from_utf8(&path_buf[..len]) {
                        match posix::posix_rmdir(path) {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    } else {
                        -posix::EINVAL
                    }
                }
                Err(e) => e,
            }
        }

        // POSIX 87: sys_unlink(path)
        SYS_UNLINK => {
            let path_ptr = a1;
            let mut path_buf = [0u8; 256];
            match uaccess::copy_str_from_user(path_ptr, &mut path_buf) {
                Ok(len) => {
                    if let Ok(path) = core::str::from_utf8(&path_buf[..len]) {
                        match posix::posix_unlink(path) {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    } else {
                        -posix::EINVAL
                    }
                }
                Err(e) => e,
            }
        }

        // POSIX 95: sys_umask(mask)
        SYS_UMASK => posix::posix_umask(a1 as u32) as i64,

        // POSIX 99: sys_sysinfo(info)
        SYS_SYSINFO => {
            let mut info = PosixSysinfo::default();
            match posix::posix_sysinfo(&mut info) {
                Ok(()) => {
                    let slice = unsafe {
                        core::slice::from_raw_parts(
                            &info as *const PosixSysinfo as *const u8,
                            core::mem::size_of::<PosixSysinfo>(),
                        )
                    };
                    match uaccess::copy_to_user(slice, a1) {
                        Ok(()) => 0,
                        Err(e) => e,
                    }
                }
                Err(e) => e,
            }
        }

        // POSIX 102, 104, 107, 108: User & Group IDs
        SYS_GETUID => posix::posix_getuid(),
        SYS_GETGID => posix::posix_getgid(),
        SYS_GETEUID => posix::posix_geteuid(),
        SYS_GETEGID => posix::posix_getegid(),
        SYS_SETPGID => match posix::posix_setpgid(a1 as i32, a2 as i32) {
            Ok(()) => 0,
            Err(e) => e,
        },
        SYS_GETPPID => posix::posix_getppid(),
        SYS_SETSID => match posix::posix_setsid() {
            Ok(sid) => sid,
            Err(e) => e,
        },
        SYS_GETPGID => match posix::posix_getpgid(a1 as i32) {
            Ok(pgid) => pgid,
            Err(e) => e,
        },
        SYS_GETSID => match posix::posix_getsid(a1 as i32) {
            Ok(sid) => sid,
            Err(e) => e,
        },

        // Linux/Aegis64 158: sys_arch_prctl(code, addr)
        SYS_ARCH_PRCTL => {
            const ARCH_SET_FS: u64 = 0x1002;
            const ARCH_GET_FS: u64 = 0x1003;
            match a1 {
                ARCH_SET_FS => match crate::kernel::task::set_current_fs_base(a2) {
                    Ok(()) => 0,
                    Err(e) => e,
                },
                ARCH_GET_FS => {
                    let fs = crate::kernel::task::get_current_fs_base();
                    match uaccess::copy_to_user(&fs.to_ne_bytes(), a2) {
                        Ok(()) => 0,
                        Err(e) => e,
                    }
                }
                _ => -posix::EINVAL,
            }
        }

        // POSIX 202: sys_futex(uaddr, op, val, ...)
        SYS_FUTEX => match posix::posix_futex(a1, a2 as i32, a3 as u32) {
            Ok(n) => n,
            Err(e) => e,
        },

        // POSIX 217: sys_getdents64(fd, dirp, count)
        SYS_GETDENTS64 => {
            let fd = a1 as usize;
            let dirp = a2 as *mut LinuxDirent64;
            let count = a3 as usize;
            match posix::posix_getdents64(fd, dirp, count) {
                Ok(n) => n,
                Err(e) => e,
            }
        }

        // POSIX 228: sys_clock_gettime(clock_id, tp)
        SYS_CLOCK_GETTIME => {
            let clock_id = a1 as i32;
            let tp_ptr = a2;
            let mut tp = Timespec::default();
            match posix::posix_clock_gettime(clock_id, &mut tp) {
                Ok(()) => {
                    let slice = unsafe {
                        core::slice::from_raw_parts(
                            &tp as *const Timespec as *const u8,
                            core::mem::size_of::<Timespec>(),
                        )
                    };
                    match uaccess::copy_to_user(slice, tp_ptr) {
                        Ok(()) => 0,
                        Err(e) => e,
                    }
                }
                Err(e) => e,
            }
        }

        // POSIX 229: sys_clock_getres(clock_id, res)
        SYS_CLOCK_GETRES => {
            let mut tp = Timespec::default();
            match posix::posix_clock_getres(a1 as i32, &mut tp) {
                Ok(()) => {
                    if a2 == 0 {
                        0
                    } else {
                        let slice = unsafe {
                            core::slice::from_raw_parts(
                                &tp as *const Timespec as *const u8,
                                core::mem::size_of::<Timespec>(),
                            )
                        };
                        match uaccess::copy_to_user(slice, a2) {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    }
                }
                Err(e) => e,
            }
        }

        // POSIX 230: sys_clock_nanosleep(clock_id, flags, req, rem)
        SYS_CLOCK_NANOSLEEP => {
            let req_ptr = a3;
            let mut req = Timespec::default();
            let slice = unsafe {
                core::slice::from_raw_parts_mut(
                    &mut req as *mut Timespec as *mut u8,
                    core::mem::size_of::<Timespec>(),
                )
            };
            if let Err(e) = uaccess::copy_from_user(req_ptr, slice) {
                return e;
            }
            match posix::posix_nanosleep(&req, None) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        // POSIX 231: sys_exit_group(status)
        SYS_EXIT_GROUP => {
            prepare_user_entry();
            crate::kernel::task::exit_with_code(a1 as i32);
        }

        // POSIX 292: sys_dup3(oldfd, newfd, flags)
        SYS_DUP3 => match posix::posix_dup3(a1 as usize, a2 as usize, a3 as u32) {
            Ok(fd) => fd as i64,
            Err(e) => e,
        },

        // POSIX 293: sys_pipe2(pipefd, flags)
        SYS_PIPE2 => {
            let mut pipe_fds = [0i32; 2];
            match posix::posix_pipe2(&mut pipe_fds, a2 as u32) {
                Ok(()) => {
                    let slice = unsafe {
                        core::slice::from_raw_parts(&pipe_fds as *const [i32; 2] as *const u8, 8)
                    };
                    match uaccess::copy_to_user(slice, a1) {
                        Ok(()) => 0,
                        Err(e) => e,
                    }
                }
                Err(e) => e,
            }
        }

        // POSIX 318: sys_getrandom(buf, buflen, flags)
        SYS_GETRANDOM => {
            let user_buf = a1;
            let count = (a2 as usize).min(4096);
            if count == 0 {
                return 0;
            }
            if let Err(e) = uaccess::validate_user_range(user_buf, count, true) {
                return e;
            }
            let mut kbuf = [0u8; 4096];
            match posix::posix_getrandom(&mut kbuf[..count], a3 as u32) {
                Ok(n) => match uaccess::copy_to_user(&kbuf[..n], user_buf) {
                    Ok(()) => n as i64,
                    Err(e) => e,
                },
                Err(e) => e,
            }
        }

        // Backward compatibility: Print message
        SYS_PRINT => {
            let ptr = a1;
            let len = (a2 as usize).min(1024);
            let mut kbuf = [0u8; 1024];
            if len == 0 {
                return 0;
            }
            match uaccess::copy_from_user(ptr, &mut kbuf[..len]) {
                Ok(()) => {
                    if let Ok(s) = core::str::from_utf8(&kbuf[..len]) {
                        crate::drivers::serial::print("[USER APP] ");
                        crate::drivers::serial::println(s);
                        len as i64
                    } else {
                        -posix::EINVAL
                    }
                }
                Err(e) => e,
            }
        }

        _ => -posix::ENOSYS,
    }
}
