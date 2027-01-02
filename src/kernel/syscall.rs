use crate::arch::x86_64::cpu::{rdmsr, wrmsr};
use crate::kernel::posix::{
    self, PollFd, PosixStat, PosixSysinfo, PosixUtsname, SigAction, Timespec,
};
use crate::kernel::uaccess;

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct IoVec {
    base: u64,
    len: u64,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct MsgHdr {
    name: u64,
    namelen: u32,
    iov: u64,
    iovlen: u64,
    control: u64,
    controllen: u64,
    flags: i32,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Itimerspec {
    interval: Timespec,
    value: Timespec,
}

const MAX_IOV: usize = 64;
const MSG_DONTWAIT: i64 = 0x40;

/// Copies up to `count` bytes from user memory in 4 KiB chunks through
/// `f`, returning the total processed or the first negative errno (which is
/// suppressed in favour of the partial total once anything succeeded).
fn copy_from_user_chunks<F: FnMut(&[u8]) -> Result<usize, i64>>(
    user_buf: u64,
    count: usize,
    mut f: F,
) -> i64 {
    let mut total: i64 = 0;
    let mut done = 0usize;
    let mut kbuf = [0u8; 4096];
    while done < count {
        let chunk = (count - done).min(kbuf.len());
        if let Err(e) = uaccess::copy_from_user(user_buf + done as u64, &mut kbuf[..chunk]) {
            return if total > 0 { total } else { e };
        }
        match f(&kbuf[..chunk]) {
            Ok(n) => {
                done += n;
                total += n as i64;
                if n < chunk {
                    break;
                }
            }
            Err(e) => return if total > 0 { total } else { e },
        }
    }
    total
}

fn copy_to_user_chunks<F: FnMut(&mut [u8]) -> Result<usize, i64>>(
    user_buf: u64,
    count: usize,
    mut f: F,
) -> i64 {
    let mut total: i64 = 0;
    let mut done = 0usize;
    let mut kbuf = [0u8; 4096];
    while done < count {
        let chunk = (count - done).min(kbuf.len());
        match f(&mut kbuf[..chunk]) {
            Ok(0) => break,
            Ok(n) => {
                if let Err(e) = uaccess::copy_to_user(&kbuf[..n], user_buf + done as u64) {
                    return if total > 0 { total } else { e };
                }
                done += n;
                total += n as i64;
                if n < chunk {
                    break;
                }
            }
            Err(e) => return if total > 0 { total } else { e },
        }
    }
    total
}

/// Adds a fixed offset to a user pointer, rejecting address wraparound so a
/// malicious base can never point back into kernel space.
fn user_ptr_add(base: u64, off: u64) -> Result<u64, i64> {
    base.checked_add(off).ok_or(-posix::EFAULT)
}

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
pub const SYS_LSTAT: u64 = 6;
pub const SYS_POLL: u64 = 7;
pub const SYS_READLINK: u64 = 89;
pub const SYS_LSEEK: u64 = 8;
pub const SYS_MMAP: u64 = 9;
pub const SYS_MPROTECT: u64 = 10;
pub const SYS_MUNMAP: u64 = 11;
pub const SYS_BRK: u64 = 12;
pub const SYS_RT_SIGACTION: u64 = 13;
pub const SYS_RT_SIGRETURN: u64 = 15;
pub const SYS_RT_SIGPROCMASK: u64 = 14;
pub const SYS_IOCTL: u64 = 16;
pub const SYS_PREAD64: u64 = 17;
pub const SYS_PWRITE64: u64 = 18;
pub const SYS_READV: u64 = 19;
pub const SYS_WRITEV: u64 = 20;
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
pub const SYS_SENDTO: u64 = 44;
pub const SYS_RECVFROM: u64 = 45;
pub const SYS_SENDMSG: u64 = 46;
pub const SYS_RECVMSG: u64 = 47;
pub const SYS_SHUTDOWN: u64 = 48;
pub const SYS_BIND: u64 = 49;
pub const SYS_SOCKETPAIR: u64 = 53;
pub const SYS_MREMAP: u64 = 25;
pub const SYS_MSYNC: u64 = 26;
pub const SYS_MADVISE: u64 = 28;
pub const SYS_SENDFILE: u64 = 40;
pub const SYS_PRCTL: u64 = 157;
pub const SYS_MEMFD_CREATE: u64 = 319;
pub const SYS_COPY_FILE_RANGE: u64 = 326;
pub const SYS_CHOWN: u64 = 92;
pub const SYS_FCHOWN: u64 = 93;
pub const SYS_GETTIMEOFDAY: u64 = 96;
pub const SYS_GETRLIMIT: u64 = 97;
pub const SYS_GETRUSAGE: u64 = 98;
pub const SYS_SYNC: u64 = 162;
pub const SYS_TKILL: u64 = 200;
pub const SYS_TGKILL: u64 = 234;
pub const SYS_SET_ROBUST_LIST: u64 = 273;
pub const SYS_PRLIMIT64: u64 = 302;
pub const SYS_FLOCK: u64 = 73;
pub const SYS_SIGALTSTACK: u64 = 131;
pub const SYS_STATFS: u64 = 137;
pub const SYS_FSTATFS: u64 = 138;
pub const SYS_GETPRIORITY: u64 = 140;
pub const SYS_SETPRIORITY: u64 = 141;
pub const SYS_FADVISE64: u64 = 221;
pub const SYS_EPOLL_PWAIT: u64 = 281;
pub const SYS_ACCEPT4: u64 = 288;



pub const SYS_LISTEN: u64 = 50;
pub const SYS_GETSOCKNAME: u64 = 51;
pub const SYS_GETPEERNAME: u64 = 52;
pub const SYS_SETSOCKOPT: u64 = 54;
pub const SYS_GETSOCKOPT: u64 = 55;
pub const SYS_FSYNC: u64 = 74;
pub const SYS_FDATASYNC: u64 = 75;
pub const SYS_CLONE: u64 = 56;
pub const SYS_FORK: u64 = 57;
pub const SYS_VFORK: u64 = 58;
pub const SYS_EXECVE: u64 = 59;
pub const SYS_EXIT: u64 = 60;
pub const SYS_WAIT4: u64 = 61;
pub const SYS_KILL: u64 = 62;
pub const SYS_UNAME: u64 = 63;
pub const SYS_FCNTL: u64 = 72;
pub const SYS_TRUNCATE: u64 = 76;
pub const SYS_FTRUNCATE: u64 = 77;
pub const SYS_CHMOD: u64 = 90;
pub const SYS_FCHMOD: u64 = 91;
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
pub const SYS_GETTID: u64 = 186;
pub const SYS_FUTEX: u64 = 202;
pub const SYS_SCHED_SETAFFINITY: u64 = 203;
pub const SYS_SCHED_GETAFFINITY: u64 = 204;
pub const SYS_GETDENTS64: u64 = 217;
pub const SYS_SET_TID_ADDRESS: u64 = 218;
pub const SYS_EPOLL_WAIT: u64 = 232;
pub const SYS_EPOLL_CTL: u64 = 233;
pub const SYS_OPENAT: u64 = 257;
pub const SYS_NEWFSTATAT: u64 = 262;
pub const SYS_FACCESSAT: u64 = 269;
pub const SYS_PSELECT6: u64 = 270;
pub const SYS_PPOLL: u64 = 271;
pub const SYS_TIMERFD_CREATE: u64 = 283;
pub const SYS_TIMERFD_SETTIME: u64 = 286;
pub const SYS_TIMERFD_GETTIME: u64 = 287;
pub const SYS_EVENTFD2: u64 = 290;
pub const SYS_EPOLL_CREATE1: u64 = 291;
pub const SYS_STATX: u64 = 332;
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
// NOTE: number 20 is Linux SYS_WRITEV. The former internal SYS_PRINT alias
// that occupied 20 has been retired in favour of Linux compatibility.

#[repr(C)]
pub struct PerCpuSyscall {
    pub kernel_rsp: u64, // gs:0
    pub user_rsp: u64,   // gs:8
    // ---- fork capture (offsets used by syscall_entry.s) ----
    pub user_rip: u64, // gs:16 (post-syscall resume point)
    pub entry_seq: u64, // gs:24 (increments on every syscall entry)
    pub saved_rbx: u64, // gs:32
    pub saved_rbp: u64, // gs:40
    pub saved_r12: u64, // gs:48
    pub saved_r13: u64, // gs:56
    pub saved_r14: u64, // gs:64
    pub saved_r15: u64, // gs:72
    pub user_cr3: u64,  // gs:80 (address-space identity for fork validation)
}

const EMPTY_PER_CPU_SYSCALL: PerCpuSyscall = PerCpuSyscall {
    kernel_rsp: 0,
    user_rsp: 0,
    user_rip: 0,
    entry_seq: 0,
    saved_rbx: 0,
    saved_rbp: 0,
    saved_r12: 0,
    saved_r13: 0,
    saved_r14: 0,
    saved_r15: 0,
    user_cr3: 0,
};

static mut PER_CPU_SYSCALL: [PerCpuSyscall; crate::kernel::task::MAX_CPUS] =
    [EMPTY_PER_CPU_SYSCALL; crate::kernel::task::MAX_CPUS];

extern "C" {
    fn syscall_entry_asm();
}

/// Snapshot of the user frame captured by `syscall_entry_asm` at entry.
/// Used by fork so the child can resume at the exact post-syscall RIP with
/// its callee-saved registers intact.
#[derive(Copy, Clone)]
pub struct ForkFrame {
    pub rip: u64,
    pub rsp: u64,
    pub seq: u64,
    pub cr3: u64,
    pub callee_saved: [u64; 6], // rbx, rbp, r12, r13, r14, r15
}

pub fn current_fork_frame() -> ForkFrame {
    let cpu = crate::kernel::smp::get_cpu_id().min(crate::kernel::task::MAX_CPUS - 1);
    unsafe {
        let p = &raw const PER_CPU_SYSCALL[cpu];
        let mut frame = ForkFrame {
            rip: 0,
            rsp: 0,
            seq: 0,
            cr3: 0,
            callee_saved: [0; 6],
        };
        // Double-read the entry sequence: if a same-CPU syscall entry from
        // another task interleaved, retry so the snapshot is consistent.
        // (The cr3 field additionally lets fork validate address-space
        // identity against the currently loaded CR3.)
        for _ in 0..4 {
            let seq1 = (*p).entry_seq;
            frame = ForkFrame {
                rip: (*p).user_rip,
                rsp: (*p).user_rsp,
                seq: seq1,
                cr3: (*p).user_cr3,
                callee_saved: [
                    (*p).saved_rbx,
                    (*p).saved_rbp,
                    (*p).saved_r12,
                    (*p).saved_r13,
                    (*p).saved_r14,
                    (*p).saved_r15,
                ],
            };
            if (*p).entry_seq == seq1 {
                break;
            }
        }
        frame
    }
}

fn copy_user_string_array(
    ptr: u64,
) -> Result<alloc::vec::Vec<alloc::string::String>, i64> {
    let mut out = alloc::vec::Vec::new();
    if ptr == 0 {
        return Ok(out);
    }
    loop {
        if out.len() >= 32 {
            return Err(-posix::E2BIG);
        }
        let mut raw = [0u8; 8];
        uaccess::copy_from_user(ptr + (out.len() as u64) * 8, &mut raw)?;
        let sp = u64::from_le_bytes(raw);
        if sp == 0 {
            break;
        }
        let mut buf = [0u8; 256];
        let len = uaccess::copy_str_from_user(sp, &mut buf)?;
        let s = core::str::from_utf8(&buf[..len]).map_err(|_| -posix::EINVAL)?;
        out.push(alloc::string::String::from(s));
    }
    Ok(out)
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

    let cpu = cpu_id.min(crate::kernel::task::MAX_CPUS - 1);
    let stack_top = crate::arch::x86_64::gdt::get_default_stack_top(cpu);
    unsafe {
        PER_CPU_SYSCALL[cpu].kernel_rsp = stack_top;
        PER_CPU_SYSCALL[cpu].user_rsp = 0;
        wrmsr(MSR_KERNEL_GS_BASE, &raw const PER_CPU_SYSCALL[cpu] as u64);
    }
}

pub fn set_per_cpu_kernel_stack(cpu: usize, stack_top: u64) {
    let cpu = cpu.min(crate::kernel::task::MAX_CPUS - 1);
    unsafe {
        PER_CPU_SYSCALL[cpu].kernel_rsp = stack_top;
    }
}

pub fn ensure_user_gs_base(cpu: usize) {
    let cpu_idx = cpu.min(crate::kernel::task::MAX_CPUS - 1);
    let per_cpu_ptr = unsafe { &raw const PER_CPU_SYSCALL[cpu_idx] as u64 };
    wrmsr(MSR_KERNEL_GS_BASE, per_cpu_ptr);
    wrmsr(0xC0000101, 0);
}

#[unsafe(no_mangle)]
pub extern "C" fn prepare_user_entry() {
    let cpu = crate::kernel::smp::get_cpu_id().min(crate::kernel::task::MAX_CPUS - 1);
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
    crate::kernel::task::syscall_enter();
    let result = syscall_dispatch_inner(sys_no, a1, a2, a3, a4, a5, a6);
    crate::kernel::task::syscall_exit_check();
    result
}

fn syscall_dispatch_inner(
    sys_no: u64,
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
    a6: u64,
) -> i64 {
    // Enforce SeccompAegis BEFORE all dispatch paths (native, app_runtime, and POSIX)
    let cg_id = crate::kernel::task::current_cgroup_id();
    if let Err(e) = crate::kernel::containers::check_syscall(cg_id, sys_no) {
        return e;
    }
    if let Some((id, native)) = crate::kernel::task::current_native() {
        if sys_no >= crate::kernel::app_runtime::SYS_ABI_VERSION
            && sys_no <= crate::kernel::app_runtime::SYS_AUDIO_PCM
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

        // POSIX 4/6: sys_stat / sys_lstat(path, statbuf)
        SYS_STAT | SYS_LSTAT => {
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

        // POSIX 15: sys_rt_sigreturn — deliberately ENOSYS for now: the
        // kernel does not yet set up signal-delivery frames on user stacks
        // (sigaction stores handlers, but nothing transfers control to them),
        // so no valid caller of rt_sigreturn can exist yet. Implementing
        // delivery (frame push + restorer handling on the syscall-return
        // path) is a separate subsystem; see STATUS notes.
        SYS_RT_SIGRETURN => SIGRETURN_SENTINEL,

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

        // POSIX 19: sys_readv(fd, iov, iovcnt)
        SYS_READV => {
            let fd = a1 as usize;
            let iovcnt = a3 as usize;
            if iovcnt == 0 {
                return 0;
            }
            if iovcnt > MAX_IOV {
                return -posix::EINVAL;
            }
            let mut iovs = [IoVec::default(); MAX_IOV];
            let bytes = unsafe {
                core::slice::from_raw_parts_mut(
                    iovs.as_mut_ptr() as *mut u8,
                    iovcnt * core::mem::size_of::<IoVec>(),
                )
            };
            if let Err(e) = uaccess::copy_from_user(a2, bytes) {
                return e;
            }
            let mut total: i64 = 0;
            for iov in iovs[..iovcnt].iter() {
                if iov.len == 0 {
                    continue;
                }
                let n = copy_to_user_chunks(iov.base, iov.len as usize, |buf| {
                    posix::posix_read(fd, buf)
                });
                if n < 0 {
                    return if total > 0 { total } else { n };
                }
                total += n;
                if (n as usize) < iov.len as usize {
                    break;
                }
            }
            total
        }

        // POSIX 20: sys_writev(fd, iov, iovcnt)
        SYS_WRITEV => {
            let fd = a1 as usize;
            let iovcnt = a3 as usize;
            if iovcnt == 0 {
                return 0;
            }
            if iovcnt > MAX_IOV {
                return -posix::EINVAL;
            }
            let mut iovs = [IoVec::default(); MAX_IOV];
            let bytes = unsafe {
                core::slice::from_raw_parts_mut(
                    iovs.as_mut_ptr() as *mut u8,
                    iovcnt * core::mem::size_of::<IoVec>(),
                )
            };
            if let Err(e) = uaccess::copy_from_user(a2, bytes) {
                return e;
            }
            let mut total: i64 = 0;
            for iov in iovs[..iovcnt].iter() {
                if iov.len == 0 {
                    continue;
                }
                let n = copy_from_user_chunks(iov.base, iov.len as usize, |buf| {
                    posix::posix_write(fd, buf)
                });
                if n < 0 {
                    return if total > 0 { total } else { n };
                }
                total += n;
                if (n as usize) < iov.len as usize {
                    break;
                }
            }
            total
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

        // Linux 186: sys_gettid
        SYS_GETTID => posix::posix_gettid(),

        // Linux 218: sys_set_tid_address(tidptr)
        SYS_SET_TID_ADDRESS => match posix::posix_set_tid_address(a1) {
            Ok(tid) => tid,
            Err(e) => e,
        },

        // POSIX 41: sys_socket(domain, type, protocol)
        SYS_SOCKET => match posix::posix_socket(a1 as i32, a2 as i32) {
            Ok(fd) => fd as i64,
            Err(e) => e,
        },

        // POSIX 42: sys_connect(fd, addr, addrlen)
        SYS_CONNECT => {
            let len = (a3 as usize).min(110);
            if len < 3 {
                return -posix::EINVAL;
            }
            let mut kaddr = [0u8; 110];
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
            let len = (a3 as usize).min(110);
            if len < 3 {
                return -posix::EINVAL;
            }
            let mut kaddr = [0u8; 110];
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
            Ok((new_fd, sa, sa_len)) => {
                if a2 != 0 {
                    if let Err(e) = uaccess::copy_to_user(&sa[..sa_len as usize], a2) {
                        let _ = posix::posix_close(new_fd as usize);
                        return e;
                    }
                    if a3 != 0 {
                        if let Err(e) = uaccess::copy_to_user(&sa_len.to_le_bytes(), a3) {
                            let _ = posix::posix_close(new_fd as usize);
                            return e;
                        }
                    }
                }
                new_fd as i64
            }
            Err(e) => e,
        },

        // POSIX 50: sys_listen(fd, backlog)
        SYS_FLOCK | SYS_FADVISE64 => 0,
        SYS_SIGALTSTACK => {
            // Return SS_DISABLE (2) if old_ss (a2) is requested
            if a2 != 0 {
                let mut old_ss = [0u8; 24]; // stack_t: void* ss_sp (8), int ss_flags (4+4 pad), size_t ss_size (8)
                old_ss[8..12].copy_from_slice(&2i32.to_le_bytes()); // SS_DISABLE
                if let Err(e) = uaccess::copy_to_user(&old_ss, a2) {
                    return e;
                }
            }
            0
        }
        SYS_STATFS | SYS_FSTATFS => {
            // Linux x86_64 struct statfs is 120 bytes
            if a2 != 0 {
                let mut stfs = [0u8; 120];
                let f_type: i64 = 0xAE61_5F54u32 as i64; // AegisFS magic
                let f_bsize: i64 = 4096;
                let f_blocks: u64 = 20_480; // 80 MiB default volume
                let f_bfree: u64 = 8_192;
                let f_bavail: u64 = 8_192;
                let f_files: u64 = 65_536;
                let f_ffree: u64 = 60_000;
                let f_namelen: i64 = 255;
                stfs[0..8].copy_from_slice(&f_type.to_le_bytes());
                stfs[8..16].copy_from_slice(&f_bsize.to_le_bytes());
                stfs[16..24].copy_from_slice(&f_blocks.to_le_bytes());
                stfs[24..32].copy_from_slice(&f_bfree.to_le_bytes());
                stfs[32..40].copy_from_slice(&f_bavail.to_le_bytes());
                stfs[40..48].copy_from_slice(&f_files.to_le_bytes());
                stfs[48..56].copy_from_slice(&f_ffree.to_le_bytes());
                stfs[64..72].copy_from_slice(&f_namelen.to_le_bytes());
                if let Err(e) = uaccess::copy_to_user(&stfs, a2) {
                    return e;
                }
            }
            0
        }
        SYS_GETPRIORITY => 20, // Linux returns 20 - nice (nice 0 => 20)
        SYS_SETPRIORITY => 0,
        SYS_EPOLL_PWAIT => {
            // epoll_pwait(epfd, events, maxevents, timeout, sigmask, sigsetsize)
            let epfd = a1 as usize;
            let ev_ptr = a2;
            let max_ev = (a3 as usize).min(posix::MAX_EPOLL_WATCHES);
            let timeout = a4 as i32;
            if max_ev == 0 {
                return -posix::EINVAL;
            }
            let mut kev = [(0u32, 0u64); posix::MAX_EPOLL_WATCHES];
            match posix::posix_epoll_wait(epfd, &mut kev[..max_ev], timeout) {
                Ok(n) => {
                    for i in 0..n {
                        let mut raw = [0u8; 12];
                        raw[0..4].copy_from_slice(&kev[i].0.to_le_bytes());
                        raw[4..12].copy_from_slice(&kev[i].1.to_le_bytes());
                        if let Err(e) = uaccess::copy_to_user(&raw, ev_ptr + (i as u64) * 12) {
                            return e;
                        }
                    }
                    n as i64
                }
                Err(e) => e,
            }
        }
        SYS_ACCEPT4 => {
            // accept4(fd, addr, addrlen, flags)
            match posix::posix_accept(a1 as usize) {
                Ok((new_fd, sa, sa_len)) => {
                    if a2 != 0 {
                        if let Err(e) = uaccess::copy_to_user(&sa[..sa_len as usize], a2) {
                            let _ = posix::posix_close(new_fd);
                            return e;
                        }
                        if a3 != 0 {
                            if let Err(e) = uaccess::copy_to_user(&sa_len.to_le_bytes(), a3) {
                                let _ = posix::posix_close(new_fd);
                                return e;
                            }
                        }
                    }
                    new_fd as i64
                }
                Err(e) => e,
            }
        }
        SYS_CHOWN | SYS_FCHOWN => 0,
        SYS_GETTIMEOFDAY => {
            if a1 != 0 {
                let ticks = crate::kernel::task::SCHED.lock().ticks;
                let tv_sec = (ticks / 100) as i64;
                let tv_usec = ((ticks % 100) * 10_000) as i64;
                let mut buf = [0u8; 16];
                buf[0..8].copy_from_slice(&tv_sec.to_le_bytes());
                buf[8..16].copy_from_slice(&tv_usec.to_le_bytes());
                if let Err(e) = uaccess::copy_to_user(&buf, a1) {
                    return e;
                }
            }
            if a2 != 0 {
                let tz = [0u8; 8];
                if let Err(e) = uaccess::copy_to_user(&tz, a2) {
                    return e;
                }
            }
            0
        }
        SYS_GETRLIMIT => {
            // struct rlimit { u64 rlim_cur, u64 rlim_max }
            let (cur, max): (u64, u64) = match a1 as u32 {
                3 => (8 * 1024 * 1024, 16 * 1024 * 1024), // RLIMIT_STACK
                7 => (posix::MAX_FD_PER_TASK as u64, posix::MAX_FD_PER_TASK as u64), // RLIMIT_NOFILE
                _ => (u64::MAX, u64::MAX),
            };
            let mut buf = [0u8; 16];
            buf[0..8].copy_from_slice(&cur.to_le_bytes());
            buf[8..16].copy_from_slice(&max.to_le_bytes());
            if let Err(e) = uaccess::copy_to_user(&buf, a2) {
                return e;
            }
            0
        }
        SYS_PRLIMIT64 => {
            // prlimit64(pid, resource, new_rlim, old_rlim)
            if a4 != 0 {
                let (cur, max): (u64, u64) = match a2 as u32 {
                    3 => (8 * 1024 * 1024, 16 * 1024 * 1024),
                    7 => (posix::MAX_FD_PER_TASK as u64, posix::MAX_FD_PER_TASK as u64),
                    _ => (u64::MAX, u64::MAX),
                };
                let mut buf = [0u8; 16];
                buf[0..8].copy_from_slice(&cur.to_le_bytes());
                buf[8..16].copy_from_slice(&max.to_le_bytes());
                if let Err(e) = uaccess::copy_to_user(&buf, a4) {
                    return e;
                }
            }
            0
        }
        SYS_GETRUSAGE => {
            // struct rusage is 144 bytes on x86_64 Linux
            if a2 != 0 {
                let ru = [0u8; 144];
                if let Err(e) = uaccess::copy_to_user(&ru, a2) {
                    return e;
                }
            }
            0
        }
        SYS_SYNC => {
            let _ = crate::kernel::storage::sync();
            0
        }
        SYS_TKILL => match posix::posix_kill(a1 as i32, a2 as i32) {
            Ok(()) => 0,
            Err(e) => e,
        },
        SYS_TGKILL => match posix::posix_kill(a2 as i32, a3 as i32) {
            Ok(()) => 0,
            Err(e) => e,
        },
        SYS_SET_ROBUST_LIST => {
            // Validate struct robust_list_head size (24 bytes on x86_64)
            if a2 != 24 {
                return -posix::EINVAL;
            }
            0
        }
        SYS_MREMAP => {
            const MREMAP_MAYMOVE: u64 = 1;
            let old_addr = a1;
            let old_len = a2 as usize;
            let new_len = a3 as usize;
            let flags = a4;
            if new_len <= old_len {
                old_addr as i64
            } else if (flags & MREMAP_MAYMOVE) == 0 {
                -posix::ENOMEM
            } else {
                match posix::posix_mmap(0, new_len, 3, 0x22, -1, 0) {
                    Ok(new_addr) => {
                        let mut off = 0usize;
                        let mut tmp = [0u8; 4096];
                        while off < old_len {
                            let chunk = (old_len - off).min(tmp.len());
                            if uaccess::copy_from_user(old_addr + off as u64, &mut tmp[..chunk]).is_err()
                                || uaccess::copy_to_user(&tmp[..chunk], new_addr + off as u64).is_err()
                            {
                                let _ = posix::posix_munmap(new_addr, new_len);
                                return -posix::EFAULT;
                            }
                            off += chunk;
                        }
                        let _ = posix::posix_munmap(old_addr, old_len);
                        new_addr as i64
                    }
                    Err(e) => e,
                }
            }
        }
        SYS_MSYNC => 0,
        SYS_MADVISE => match posix::posix_madvise(a1, a2 as usize, a3 as i32) {
            Ok(v) => v,
            Err(e) => e,
        },
        SYS_SENDFILE => match posix::posix_copy_fd_range(a2 as usize, a1 as usize, a4 as usize) {
            Ok(n) => n as i64,
            Err(e) => e,
        },
        SYS_COPY_FILE_RANGE => match posix::posix_copy_fd_range(a1 as usize, a3 as usize, a5 as usize) {
            Ok(n) => n as i64,
            Err(e) => e,
        },
        SYS_PRCTL => match posix::posix_prctl(a1 as i32, a2) {
            Ok(v) => v,
            Err(e) => e,
        },
        SYS_MEMFD_CREATE => {
            let mut nbuf = [0u8; 64];
            match uaccess::copy_str_from_user(a1, &mut nbuf) {
                Ok(len) => match core::str::from_utf8(&nbuf[..len]) {
                    Ok(name) => match posix::posix_memfd_create(name, a2 as u32) {
                        Ok(fd) => fd as i64,
                        Err(e) => e,
                    },
                    Err(_) => -posix::EINVAL,
                },
                Err(e) => e,
            }
        }
        SYS_SOCKETPAIR => match posix::posix_socketpair(a1 as i32, a2 as i32) {
            Ok((f0, f1)) => {
                let sv = [f0 as i32, f1 as i32];
                let bytes = unsafe { core::slice::from_raw_parts(sv.as_ptr() as *const u8, 8) };
                if let Err(e) = uaccess::copy_to_user(bytes, a4) {
                    let _ = posix::posix_close(f0);
                    let _ = posix::posix_close(f1);
                    return e;
                }
                0
            }
            Err(e) => e,
        },
        SYS_LISTEN => match posix::posix_listen(a1 as usize, a2 as i32) {
            Ok(()) => 0,
            Err(e) => e,
        },

        // POSIX 51: sys_getsockname(fd, addr, addrlen)
        SYS_GETSOCKNAME => match posix::posix_getsockname(a1 as usize) {
            Ok((sa, sa_len)) => {
                if let Err(e) = uaccess::copy_to_user(&sa[..sa_len as usize], a2) {
                    return e;
                }
                if a3 != 0 {
                    let _ = uaccess::copy_to_user(&sa_len.to_le_bytes(), a3);
                }
                0
            }
            Err(e) => e,
        },

        // POSIX 52: sys_getpeername(fd, addr, addrlen)
        SYS_GETPEERNAME => match posix::posix_getpeername(a1 as usize) {
            Ok((sa, sa_len)) => {
                if let Err(e) = uaccess::copy_to_user(&sa[..sa_len as usize], a2) {
                    return e;
                }
                if a3 != 0 {
                    let _ = uaccess::copy_to_user(&sa_len.to_le_bytes(), a3);
                }
                0
            }
            Err(e) => e,
        },

        // POSIX 44: sys_sendto(fd, buf, len, flags, dest, addrlen)
        SYS_SENDTO => {
            let mut addr_buf = [0u8; 28];
            let mut addr_len = 0usize;
            if a5 != 0 {
                addr_len = (a6 as usize).min(28);
                if addr_len > 0 && addr_len < 8 {
                    return -posix::EINVAL;
                }
                if addr_len > 0 {
                    if let Err(e) = uaccess::copy_from_user(a5, &mut addr_buf[..addr_len]) {
                        return e;
                    }
                }
            }
            let addr: Option<&[u8]> = if addr_len > 0 {
                Some(&addr_buf[..addr_len])
            } else {
                None
            };
            let fd = a1 as usize;
            let dontwait = a4 & MSG_DONTWAIT as u64 != 0;
            copy_from_user_chunks(a2, a3 as usize, |buf| {
                posix::posix_sendto(fd, buf, addr, dontwait)
            })
        }

        // POSIX 45: sys_recvfrom(fd, buf, len, flags, src, srclen)
        SYS_RECVFROM => {
            let fd = a1 as usize;
            let dontwait = a4 & MSG_DONTWAIT as u64 != 0;
            let mut captured = [0u8; 28];
            let mut captured_len = 0u32;
            let mut have_addr = false;
            let total = copy_to_user_chunks(a2, a3 as usize, |buf| {
                match posix::posix_recvfrom(fd, buf, dontwait) {
                    Ok((n, sa, sa_len)) => {
                        if !have_addr {
                            captured = sa;
                            captured_len = sa_len;
                            have_addr = true;
                        }
                        Ok(n)
                    }
                    Err(e) => Err(e),
                }
            });
            if total < 0 {
                return total;
            }
            if a5 != 0 && have_addr {
                if let Err(e) = uaccess::copy_to_user(&captured[..captured_len as usize], a5) {
                    return e;
                }
                if a6 != 0 {
                    if let Err(e) = uaccess::copy_to_user(&captured_len.to_le_bytes(), a6) {
                        return e;
                    }
                }
            }
            total
        }

        // POSIX 46: sys_sendmsg(fd, msg, flags)
        SYS_SENDMSG => {
            let mut hdr = MsgHdr::default();
            let hdr_bytes = unsafe {
                core::slice::from_raw_parts_mut(
                    &mut hdr as *mut MsgHdr as *mut u8,
                    core::mem::size_of::<MsgHdr>(),
                )
            };
            if let Err(e) = uaccess::copy_from_user(a2, hdr_bytes) {
                return e;
            }
            let mut addr_buf = [0u8; 16];
            let mut addr_len = 0usize;
            if hdr.name != 0 {
                addr_len = (hdr.namelen as usize).min(16);
                if addr_len > 0 {
                    if let Err(e) = uaccess::copy_from_user(hdr.name, &mut addr_buf[..addr_len]) {
                        return e;
                    }
                }
            }
            let addr: Option<&[u8]> = if addr_len > 0 {
                Some(&addr_buf[..addr_len])
            } else {
                None
            };
            let iovcnt = hdr.iovlen as usize;
            if iovcnt > MAX_IOV {
                return -posix::EINVAL;
            }
            let mut iovs = [IoVec::default(); MAX_IOV];
            if iovcnt > 0 {
                let bytes = unsafe {
                    core::slice::from_raw_parts_mut(
                        iovs.as_mut_ptr() as *mut u8,
                        iovcnt * core::mem::size_of::<IoVec>(),
                    )
                };
                if let Err(e) = uaccess::copy_from_user(hdr.iov, bytes) {
                    return e;
                }
            }
            let fd = a1 as usize;
            // SCM_RIGHTS: collect passed fds up front (references released
            // on any failure; ownership moves to the socket queue after a
            // successful data send). Other control types are ignored.
            let mut pass_numbers: alloc::vec::Vec<i32> = alloc::vec::Vec::new();
            if hdr.control != 0 && hdr.controllen > 0 {
                let clen = (hdr.controllen as usize).min(128);
                let mut cbuf = [0u8; 128];
                if let Err(e) = uaccess::copy_from_user(hdr.control, &mut cbuf[..clen]) {
                    return e;
                }
                let mut off = 0usize;
                while clen >= 16 && off <= clen - 16 {
                    let cl =
                        u64::from_le_bytes(cbuf[off..off + 8].try_into().unwrap()) as usize;
                    if cl < 16 {
                        break;
                    }
                    // Every cmsg field below is read from cbuf, so the
                    // declared cmsg_len must stay inside the bytes actually
                    // copied (clen <= 128) before any of them are indexed.
                    let cmsg_end = match off.checked_add(cl) {
                        Some(end) if end <= clen => end,
                        _ => return -posix::EINVAL,
                    };
                    let level =
                        i32::from_le_bytes(cbuf[off + 8..off + 12].try_into().unwrap());
                    let ctype =
                        i32::from_le_bytes(cbuf[off + 12..off + 16].try_into().unwrap());
                    if level == 1 && ctype == 1 {
                        // SOL_SOCKET / SCM_RIGHTS
                        let nfds = (cl - 16) / 4;
                        for i in 0..nfds {
                            if pass_numbers.len() >= 8 {
                                return -posix::EINVAL;
                            }
                            let base = off + 16 + i * 4;
                            if base + 4 > cmsg_end {
                                return -posix::EINVAL;
                            }
                            pass_numbers.push(i32::from_le_bytes(
                                cbuf[base..base + 4].try_into().unwrap(),
                            ));
                        }
                    }
                    let advance = match cl.checked_add(7) {
                        Some(v) => v & !7,
                        None => return -posix::EINVAL,
                    };
                    off = match off.checked_add(advance) {
                        Some(next) => next,
                        None => return -posix::EINVAL,
                    };
                }
            }
            let mut pass_descs: alloc::vec::Vec<usize> = alloc::vec::Vec::new();
            if !pass_numbers.is_empty() {
                match posix::posix_collect_pass_fds(&pass_numbers) {
                    Ok(d) => pass_descs = d,
                    Err(e) => return e,
                }
            }
            let dontwait = a3 & MSG_DONTWAIT as u64 != 0;
            let mut total: i64 = 0;
            for iov in iovs[..iovcnt].iter() {
                if iov.len == 0 {
                    continue;
                }
                let n = copy_from_user_chunks(iov.base, iov.len as usize, |buf| {
                    posix::posix_sendto(fd, buf, addr, dontwait)
                });
                if n < 0 {
                    posix::posix_release_pass_refs(&pass_descs);
                    return if total > 0 { total } else { n };
                }
                total += n;
                if (n as usize) < iov.len as usize {
                    break;
                }
            }
            if total >= 0 && !pass_descs.is_empty() {
                // Ownership of the collected references moves to the queue.
                if let Err(e) = posix::posix_queue_pass_fds(fd, &pass_descs) {
                    return e;
                }
            }
            total
        }

        // POSIX 47: sys_recvmsg(fd, msg, flags)
        SYS_RECVMSG => {
            let mut hdr = MsgHdr::default();
            let hdr_bytes = unsafe {
                core::slice::from_raw_parts_mut(
                    &mut hdr as *mut MsgHdr as *mut u8,
                    core::mem::size_of::<MsgHdr>(),
                )
            };
            if let Err(e) = uaccess::copy_from_user(a2, hdr_bytes) {
                return e;
            }
            let iovcnt = hdr.iovlen as usize;
            if iovcnt > MAX_IOV {
                return -posix::EINVAL;
            }
            let mut iovs = [IoVec::default(); MAX_IOV];
            if iovcnt > 0 {
                let bytes = unsafe {
                    core::slice::from_raw_parts_mut(
                        iovs.as_mut_ptr() as *mut u8,
                        iovcnt * core::mem::size_of::<IoVec>(),
                    )
                };
                if let Err(e) = uaccess::copy_from_user(hdr.iov, bytes) {
                    return e;
                }
            }
            let fd = a1 as usize;
            let dontwait = a3 & MSG_DONTWAIT as u64 != 0;
            let mut captured = [0u8; 28];
            let mut captured_len = 0u32;
            let mut have_addr = false;
            let mut total: i64 = 0;
            for iov in iovs[..iovcnt].iter() {
                if iov.len == 0 {
                    continue;
                }
                let n = copy_to_user_chunks(iov.base, iov.len as usize, |buf| {
                    match posix::posix_recvfrom(fd, buf, dontwait) {
                        Ok((n, sa, sa_len)) => {
                            if !have_addr {
                                captured = sa;
                                captured_len = sa_len;
                                have_addr = true;
                            }
                            Ok(n)
                        }
                        Err(e) => Err(e),
                    }
                });
                if n < 0 {
                    return if total > 0 { total } else { n };
                }
                total += n;
                if (n as usize) < iov.len as usize {
                    break;
                }
            }
            // SCM_RIGHTS: install any queued passed fds and report them in
            // the control buffer; without a control buffer they are closed
            // again (Linux discards fds received without msg_control space).
            if total >= 0 {
                if let Ok(sid) = posix::posix_socket_id(fd) {
                    let mut raw_descs = [0usize; 8];
                    let nd = crate::net::socket::take_pass_fds(sid, &mut raw_descs);
                    if nd > 0 {
                        let installed = posix::posix_install_passed_fds(&raw_descs[..nd]);
                        let mut delivered = false;
                        if hdr.control != 0 && !installed.is_empty() {
                            let need = 16 + installed.len() * 4;
                            let aligned = (need + 7) & !7;
                            if (hdr.controllen as usize) >= need {
                                let mut cmsg = [0u8; 128];
                                cmsg[0..8].copy_from_slice(&(need as u64).to_le_bytes());
                                cmsg[8..12].copy_from_slice(&1i32.to_le_bytes());
                                cmsg[12..16].copy_from_slice(&1i32.to_le_bytes());
                                for (i, f) in installed.iter().enumerate() {
                                    cmsg[16 + i * 4..20 + i * 4]
                                        .copy_from_slice(&f.to_le_bytes());
                                }
                                if let Err(e) =
                                    uaccess::copy_to_user(&cmsg[..need], hdr.control)
                                {
                                    return e;
                                }
                                let controllen_ptr = match user_ptr_add(a2, 40) {
                                    Ok(p) => p,
                                    Err(e) => return e,
                                };
                                if let Err(e) = uaccess::copy_to_user(
                                    &(aligned as u64).to_le_bytes(),
                                    controllen_ptr,
                                ) {
                                    return e;
                                }
                                delivered = true;
                            } else {
                                let controllen_ptr = match user_ptr_add(a2, 40) {
                                    Ok(p) => p,
                                    Err(e) => return e,
                                };
                                if let Err(e) = uaccess::copy_to_user(
                                    &(aligned as u64).to_le_bytes(),
                                    controllen_ptr,
                                ) {
                                    return e;
                                }
                            }
                        }
                        if !delivered {
                            for f in installed {
                                let _ = posix::posix_close(f as usize);
                            }
                        }
                    }
                }
            }
            if hdr.name != 0 && have_addr {
                if let Err(e) =
                    uaccess::copy_to_user(&captured[..captured_len as usize], hdr.name)
                {
                    return e;
                }
                let namelen_ptr = match user_ptr_add(a2, 8) {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                if let Err(e) = uaccess::copy_to_user(&captured_len.to_le_bytes(), namelen_ptr) {
                    return e;
                }
            }
            let zero_flags = 0i32.to_le_bytes();
            let flags_ptr = match user_ptr_add(a2, 48) {
                Ok(p) => p,
                Err(e) => return e,
            };
            if let Err(e) = uaccess::copy_to_user(&zero_flags, flags_ptr) {
                return e;
            }
            total
        }

        // POSIX 48: sys_shutdown(fd, how)
        SYS_SHUTDOWN => match posix::posix_shutdown(a1 as usize, a2 as i32) {
            Ok(()) => 0,
            Err(e) => e,
        },

        // POSIX 54: sys_setsockopt(fd, level, name, optval, optlen)
        SYS_SETSOCKOPT => {
            let optlen = (a5 as usize).min(16);
            let mut optval = [0u8; 16];
            if optlen > 0 {
                if let Err(e) = uaccess::copy_from_user(a4, &mut optval[..optlen]) {
                    return e;
                }
            }
            match posix::posix_setsockopt(
                a1 as usize,
                a2 as i32,
                a3 as i32,
                &optval[..optlen],
            ) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        // POSIX 55: sys_getsockopt(fd, level, name, optval, optlen)
        SYS_GETSOCKOPT => {
            let (bytes, ret_len) = match posix::posix_getsockopt(a1 as usize, a2 as i32, a3 as i32) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let cap = if a5 != 0 {
                let mut raw = [0u8; 4];
                match uaccess::copy_from_user(a5, &mut raw) {
                    Ok(()) => u32::from_le_bytes(raw) as usize,
                    Err(e) => return e,
                }
            } else {
                ret_len
            };
            let n = cap.min(ret_len);
            if let Err(e) = uaccess::copy_to_user(&bytes[..n], a4) {
                return e;
            }
            if a5 != 0 {
                let out_len = (ret_len as u32).to_le_bytes();
                if let Err(e) = uaccess::copy_to_user(&out_len, a5) {
                    return e;
                }
            }
            0
        }

        // Linux 56: sys_clone(flags, child_stack, ptid, ctid, tls)
        // Legacy Aegis64 shape: sys_clone(CLONE_VM|CLONE_THREAD, child_rsp, entry_rip, clear_child_tid, fs_base)
        SYS_CLONE => {
            const CLONE_VM: u64 = 0x0000_0100;
            const CLONE_FS: u64 = 0x0000_0200;
            const CLONE_FILES: u64 = 0x0000_0400;
            const CLONE_SIGHAND: u64 = 0x0000_0800;
            const CLONE_THREAD: u64 = 0x0001_0000;
            const CLONE_SYSVSEM: u64 = 0x0004_0000;
            const CLONE_SETTLS: u64 = 0x0008_0000;
            const CLONE_PARENT_SETTID: u64 = 0x0010_0000;
            const CLONE_CHILD_CLEARTID: u64 = 0x0020_0000;
            const CLONE_DETACHED: u64 = 0x0040_0000;
            const CLONE_CHILD_SETTID: u64 = 0x0100_0000;

            const CLONE_LEGACY_SUPPORTED: u64 = CLONE_VM | CLONE_THREAD;
            const CLONE_LINUX_REQUIRED: u64 = CLONE_VM | CLONE_THREAD;
            const CLONE_LINUX_SUPPORTED: u64 = CLONE_VM
                | CLONE_FS
                | CLONE_FILES
                | CLONE_SIGHAND
                | CLONE_THREAD
                | CLONE_SYSVSEM
                | CLONE_SETTLS
                | CLONE_PARENT_SETTID
                | CLONE_CHILD_CLEARTID
                | CLONE_DETACHED
                | CLONE_CHILD_SETTID;

            if a1 == CLONE_LEGACY_SUPPORTED {
                match crate::kernel::task::spawn_user_thread(a3, a2, a5, a4) {
                    Ok(tid) => tid as i64,
                    Err(e) => e,
                }
            } else if (a1 & CLONE_LINUX_REQUIRED) == CLONE_LINUX_REQUIRED
                && (a1 & !CLONE_LINUX_SUPPORTED) == 0
            {
                let frame = current_fork_frame();
                if frame.rip == 0 {
                    -posix::ENOSYS
                } else if frame.cr3 != crate::arch::x86_64::cpu::read_cr3() {
                    -posix::EAGAIN
                } else {
                    let fs_base_override = if (a1 & CLONE_SETTLS) != 0 { Some(a5) } else { None };
                    let ptid = if (a1 & CLONE_PARENT_SETTID) != 0 { a3 } else { 0 };
                    let ctid = if (a1 & CLONE_CHILD_SETTID) != 0 { a4 } else { 0 };
                    let clear_tid = if (a1 & CLONE_CHILD_CLEARTID) != 0 { a4 } else { 0 };
                    match crate::kernel::task::spawn_linux_clone_thread(
                        frame.rip,
                        a2,
                        &frame.callee_saved,
                        a6,
                        fs_base_override,
                        ptid,
                        ctid,
                        clear_tid,
                    ) {
                        Ok(tid) => tid as i64,
                        Err(e) => e,
                    }
                }
            } else {
                -posix::EINVAL
            }
        }

        // POSIX 57: sys_fork (snapshot the captured user frame first, before
        // any allocation could let another task's syscall overwrite it)
        SYS_FORK | SYS_VFORK => {
            let frame = current_fork_frame();
            match posix::posix_fork_with_frame(frame) {
                Ok(child_pid) => child_pid as i64,
                Err(e) => e,
            }
        }

        // POSIX 59: sys_execve(filename, argv, envp)
        SYS_EXECVE => {
            let mut path_buf = [0u8; 256];
            let path_len = match uaccess::copy_str_from_user(a1, &mut path_buf) {
                Ok(len) => len,
                Err(e) => return e,
            };
            let path = match core::str::from_utf8(&path_buf[..path_len]) {
                Ok(p) => p,
                Err(_) => return -posix::EINVAL,
            };
            let argv_owned = match copy_user_string_array(a2) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let envp_owned = match copy_user_string_array(a3) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let argv_refs: alloc::vec::Vec<&str> =
                argv_owned.iter().map(|s| s.as_str()).collect();
            let envp_refs: alloc::vec::Vec<&str> =
                envp_owned.iter().map(|s| s.as_str()).collect();
            match posix::posix_execve_image(path, &argv_refs, &envp_refs) {
                Ok(handoff) => {
                    prepare_user_entry();
                    crate::mm::vmm::switch_pml4(
                        handoff.new_cr3 as *mut crate::mm::vmm::PageTable,
                    );
                    wrmsr(0xC000_0100, 0); // FS_BASE reset for the new image
                    if handoff.destroy_old {
                        crate::mm::vmm::destroy_pml4(
                            handoff.old_cr3 as *mut crate::mm::vmm::PageTable,
                        );
                    }
                    unsafe {
                        crate::kernel::task::enter_user_mode(handoff.entry, handoff.rsp)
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

        // POSIX 74/75: sys_fsync / sys_fdatasync(fd)
        SYS_FSYNC | SYS_FDATASYNC => match posix::posix_fsync(a1 as usize) {
            Ok(()) => 0,
            Err(e) => e,
        },

        // Linux 90/91: sys_chmod / sys_fchmod
        SYS_CHMOD => {
            let mut path_buf = [0u8; 256];
            match uaccess::copy_str_from_user(a1, &mut path_buf) {
                Ok(len) => match core::str::from_utf8(&path_buf[..len]) {
                    Ok(path) => match posix::posix_chmod(path, a2 as u32) {
                        Ok(()) => 0,
                        Err(e) => e,
                    },
                    Err(_) => -posix::EINVAL,
                },
                Err(e) => e,
            }
        }
        SYS_FCHMOD => match posix::posix_fchmod(a1 as usize, a2 as u32) {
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

        // Linux 257: sys_openat(dirfd, path, flags, mode)
        SYS_OPENAT => {
            let mut path_buf = [0u8; 256];
            match uaccess::copy_str_from_user(a2, &mut path_buf) {
                Ok(len) => match core::str::from_utf8(&path_buf[..len]) {
                    Ok(path) => match posix::posix_openat(a1 as i32, path, a3 as u32, a4 as u32) {
                        Ok(fd) => fd as i64,
                        Err(e) => e,
                    },
                    Err(_) => -posix::EINVAL,
                },
                Err(e) => e,
            }
        }

        // Linux 262: sys_newfstatat(dirfd, path, buf, flags)
        SYS_NEWFSTATAT => {
            let mut path_buf = [0u8; 256];
            match uaccess::copy_str_from_user(a2, &mut path_buf) {
                Ok(len) => match core::str::from_utf8(&path_buf[..len]) {
                    Ok(path) => {
                        let mut statbuf = PosixStat::default();
                        match posix::posix_newfstatat(a1 as i32, path, &mut statbuf, a4 as u32) {
                            Ok(()) => {
                                let slice = unsafe {
                                    core::slice::from_raw_parts(
                                        &statbuf as *const PosixStat as *const u8,
                                        core::mem::size_of::<PosixStat>(),
                                    )
                                };
                                match uaccess::copy_to_user(slice, a3) {
                                    Ok(()) => 0,
                                    Err(e) => e,
                                }
                            }
                            Err(e) => e,
                        }
                    }
                    Err(_) => -posix::EINVAL,
                },
                Err(e) => e,
            }
        }

        // Linux 269: sys_faccessat(dirfd, path, mode, flags)
        SYS_FACCESSAT => {
            let mut path_buf = [0u8; 256];
            match uaccess::copy_str_from_user(a2, &mut path_buf) {
                Ok(len) => match core::str::from_utf8(&path_buf[..len]) {
                    Ok(path) => {
                        match posix::posix_faccessat(a1 as i32, path, a3 as i32, a4 as u32) {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    }
                    Err(_) => -posix::EINVAL,
                },
                Err(e) => e,
            }
        }

        // Linux 332: sys_statx(dirfd, path, flags, mask, buf)
        SYS_STATX => {
            let mut path_buf = [0u8; 256];
            match uaccess::copy_str_from_user(a2, &mut path_buf) {
                Ok(len) => match core::str::from_utf8(&path_buf[..len]) {
                    Ok(path) => {
                        let mut out = posix::PosixStatx::default();
                        match posix::posix_statx(
                            a1 as i32,
                            path,
                            a3 as u32,
                            a4 as u32,
                            &mut out,
                        ) {
                            Ok(()) => {
                                let slice = unsafe {
                                    core::slice::from_raw_parts(
                                        &out as *const posix::PosixStatx as *const u8,
                                        core::mem::size_of::<posix::PosixStatx>(),
                                    )
                                };
                                match uaccess::copy_to_user(slice, a5) {
                                    Ok(()) => 0,
                                    Err(e) => e,
                                }
                            }
                            Err(e) => e,
                        }
                    }
                    Err(_) => -posix::EINVAL,
                },
                Err(e) => e,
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

        // Linux 203/204: sys_sched_setaffinity / sys_sched_getaffinity
        SYS_SCHED_SETAFFINITY => {
            let size = (a2 as usize).min(8);
            if size == 0 {
                return -posix::EINVAL;
            }
            let mut raw = [0u8; 8];
            if let Err(e) = uaccess::copy_from_user(a3, &mut raw[..size]) {
                return e;
            }
            match posix::posix_sched_setaffinity(a1 as i32, u64::from_le_bytes(raw)) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }
        SYS_SCHED_GETAFFINITY => {
            let size = (a2 as usize).min(8);
            match posix::posix_sched_getaffinity(a1 as i32) {
                Ok(mask) => {
                    let raw = mask.to_le_bytes();
                    match uaccess::copy_to_user(&raw[..size], a3) {
                        Ok(()) => size as i64,
                        Err(e) => e,
                    }
                }
                Err(e) => e,
            }
        }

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
            let dirp = a2;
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
            const TIMER_ABSTIME: u64 = 1;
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
            if req.tv_sec < 0 || req.tv_nsec < 0 || req.tv_nsec >= 1_000_000_000 {
                return -posix::EINVAL;
            }
            let to_sleep = if a2 & TIMER_ABSTIME != 0 {
                // Absolute deadline on clock_id: sleep until it, or return
                // immediately if it has already passed. Compute the delta in
                // i128 so a past deadline never wraps into a positive sleep.
                let mut now = Timespec::default();
                if let Err(e) = posix::posix_clock_gettime(a1 as i32, &mut now) {
                    return e;
                }
                let delta_ns = (req.tv_sec as i128 - now.tv_sec as i128)
                    .saturating_mul(1_000_000_000)
                    .saturating_add(req.tv_nsec as i128 - now.tv_nsec as i128);
                if delta_ns <= 0 {
                    return 0;
                }
                Timespec {
                    tv_sec: (delta_ns / 1_000_000_000) as i64,
                    tv_nsec: (delta_ns % 1_000_000_000) as i64,
                }
            } else {
                req
            };
            match posix::posix_nanosleep(&to_sleep, None) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        // Linux 271: sys_ppoll(fds, nfds, timeout, sigmask, sigsetsize)
        SYS_PPOLL => {
            let nfds = (a2 as usize).min(32);
            let timeout_ms: i32 = if a3 == 0 {
                -1
            } else {
                let mut ts = Timespec::default();
                let slice = unsafe {
                    core::slice::from_raw_parts_mut(
                        &mut ts as *mut Timespec as *mut u8,
                        core::mem::size_of::<Timespec>(),
                    )
                };
                if let Err(e) = uaccess::copy_from_user(a3, slice) {
                    return e;
                }
                if ts.tv_sec < 0 || ts.tv_nsec < 0 || ts.tv_nsec >= 1_000_000_000 {
                    return -posix::EINVAL;
                }
                let ms = ts
                    .tv_sec
                    .saturating_mul(1000)
                    .saturating_add(ts.tv_nsec / 1_000_000);
                ms.min(i32::MAX as i64) as i32
            };
            if a4 != 0 {
                let mut mask = [0u8; 8];
                if let Err(e) = uaccess::copy_from_user(a4, &mut mask) {
                    return e;
                }
            }
            if nfds == 0 {
                return match posix::posix_poll(&mut [], timeout_ms) {
                    Ok(n) => n,
                    Err(e) => e,
                };
            }
            let mut kfds = [PollFd::default(); 32];
            let byte_len = nfds * core::mem::size_of::<PollFd>();
            let slice = unsafe {
                core::slice::from_raw_parts_mut(kfds.as_mut_ptr() as *mut u8, byte_len)
            };
            if let Err(e) = uaccess::copy_from_user(a1, slice) {
                return e;
            }
            match posix::posix_poll(&mut kfds[..nfds], timeout_ms) {
                Ok(n) => {
                    let out_slice = unsafe {
                        core::slice::from_raw_parts(kfds.as_ptr() as *const u8, byte_len)
                    };
                    if let Err(e) = uaccess::copy_to_user(out_slice, a1) {
                        return e;
                    }
                    n
                }
                Err(e) => e,
            }
        }

        // Linux 270: sys_pselect6(nfds, read, write, except, timeout, sigmask)
        SYS_PSELECT6 => {
            let nfds = (a1 as usize).min(32);
            let timeout_ms: i32 = if a5 == 0 {
                -1
            } else {
                let mut ts = Timespec::default();
                let slice = unsafe {
                    core::slice::from_raw_parts_mut(
                        &mut ts as *mut Timespec as *mut u8,
                        core::mem::size_of::<Timespec>(),
                    )
                };
                if let Err(e) = uaccess::copy_from_user(a5, slice) {
                    return e;
                }
                if ts.tv_sec < 0 || ts.tv_nsec < 0 || ts.tv_nsec >= 1_000_000_000 {
                    return -posix::EINVAL;
                }
                let ms = ts
                    .tv_sec
                    .saturating_mul(1000)
                    .saturating_add(ts.tv_nsec / 1_000_000);
                ms.min(i32::MAX as i64) as i32
            };
            let mut read_bits: u64 = 0;
            let mut write_bits: u64 = 0;
            let mut except_bits: u64 = 0;
            let mut raw = [0u8; 8];
            if a2 != 0 {
                if let Err(e) = uaccess::copy_from_user(a2, &mut raw) {
                    return e;
                }
                read_bits = u64::from_le_bytes(raw);
            }
            if a3 != 0 {
                if let Err(e) = uaccess::copy_from_user(a3, &mut raw) {
                    return e;
                }
                write_bits = u64::from_le_bytes(raw);
            }
            if a4 != 0 {
                if let Err(e) = uaccess::copy_from_user(a4, &mut raw) {
                    return e;
                }
                except_bits = u64::from_le_bytes(raw);
            }
            let mut kfds = [PollFd::default(); 32];
            for i in 0..nfds {
                kfds[i].fd = i as i32;
                if read_bits & (1u64 << i) != 0 {
                    kfds[i].events |= posix::POLLIN;
                }
                if write_bits & (1u64 << i) != 0 {
                    kfds[i].events |= posix::POLLOUT;
                }
                if except_bits & (1u64 << i) != 0 {
                    kfds[i].events |= posix::POLLPRI;
                }
            }
            let ready = match posix::posix_poll(&mut kfds[..nfds], timeout_ms) {
                Ok(n) => n,
                Err(e) => return e,
            };
            let mut out_read: u64 = 0;
            let mut out_write: u64 = 0;
            let mut out_except: u64 = 0;
            for i in 0..nfds {
                let rev = kfds[i].revents;
                if rev & (posix::POLLIN | posix::POLLERR | posix::POLLHUP) != 0 {
                    out_read |= 1u64 << i;
                }
                if rev & (posix::POLLOUT | posix::POLLERR | posix::POLLHUP) != 0 {
                    out_write |= 1u64 << i;
                }
                if rev & posix::POLLPRI != 0 {
                    out_except |= 1u64 << i;
                }
            }
            if a2 != 0 {
                if let Err(e) = uaccess::copy_to_user(&out_read.to_le_bytes(), a2) {
                    return e;
                }
            }
            if a3 != 0 {
                if let Err(e) = uaccess::copy_to_user(&out_write.to_le_bytes(), a3) {
                    return e;
                }
            }
            if a4 != 0 {
                if let Err(e) = uaccess::copy_to_user(&out_except.to_le_bytes(), a4) {
                    return e;
                }
            }
            ready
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

        // Linux 291: sys_epoll_create1(flags)
        SYS_EPOLL_CREATE1 => match posix::posix_epoll_create1(a1 as u32) {
            Ok(fd) => fd as i64,
            Err(e) => e,
        },

        // Linux 233: sys_epoll_ctl(epfd, op, fd, event)
        SYS_EPOLL_CTL => {
            let op = a2 as i32;
            let event = if op == posix::EPOLL_CTL_DEL {
                None
            } else {
                if a4 == 0 {
                    return -posix::EINVAL;
                }
                let mut raw = [0u8; 12];
                if let Err(e) = uaccess::copy_from_user(a4, &mut raw) {
                    return e;
                }
                let events = u32::from_le_bytes(raw[0..4].try_into().unwrap());
                let data = u64::from_le_bytes(raw[4..12].try_into().unwrap());
                Some((events, data))
            };
            match posix::posix_epoll_ctl(a1 as usize, op, a3 as usize, event) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        // Linux 232: sys_epoll_wait(epfd, events, maxevents, timeout)
        SYS_EPOLL_WAIT => {
            let maxevents = (a3 as usize).min(posix::MAX_EPOLL_WATCHES);
            if maxevents == 0 {
                return -posix::EINVAL;
            }
            let mut out = [(0u32, 0u64); posix::MAX_EPOLL_WATCHES];
            match posix::posix_epoll_wait(a1 as usize, &mut out[..maxevents], a4 as i32) {
                Ok(count) => {
                    for i in 0..count {
                        let mut rec = [0u8; 12];
                        rec[0..4].copy_from_slice(&out[i].0.to_le_bytes());
                        rec[4..12].copy_from_slice(&out[i].1.to_le_bytes());
                        let ev_ptr = match user_ptr_add(a2, (i as u64) * 12) {
                            Ok(p) => p,
                            Err(e) => return e,
                        };
                        if let Err(e) = uaccess::copy_to_user(&rec, ev_ptr) {
                            return e;
                        }
                    }
                    count as i64
                }
                Err(e) => e,
            }
        }

        // Linux 290: sys_eventfd2(initval, flags)
        SYS_EVENTFD2 => match posix::posix_eventfd2(a1 as u32, a2 as u32) {
            Ok(fd) => fd as i64,
            Err(e) => e,
        },

        // Linux 283: sys_timerfd_create(clockid, flags)
        SYS_TIMERFD_CREATE => match posix::posix_timerfd_create(a1 as i32, a2 as u32) {
            Ok(fd) => fd as i64,
            Err(e) => e,
        },

        // Linux 286: sys_timerfd_settime(fd, flags, new, old)
        SYS_TIMERFD_SETTIME => {
            let mut its = Itimerspec::default();
            let slice = unsafe {
                core::slice::from_raw_parts_mut(
                    &mut its as *mut Itimerspec as *mut u8,
                    core::mem::size_of::<Itimerspec>(),
                )
            };
            if let Err(e) = uaccess::copy_from_user(a3, slice) {
                return e;
            }
            let mut old_remaining = Timespec::default();
            let mut old_interval = Timespec::default();
            match posix::posix_timerfd_settime(
                a1 as usize,
                a2 as u32,
                &its.value,
                &its.interval,
                &mut old_remaining,
                &mut old_interval,
            ) {
                Ok(()) => {
                    if a4 != 0 {
                        let old = Itimerspec {
                            interval: old_interval,
                            value: old_remaining,
                        };
                        let slice = unsafe {
                            core::slice::from_raw_parts(
                                &old as *const Itimerspec as *const u8,
                                core::mem::size_of::<Itimerspec>(),
                            )
                        };
                        if let Err(e) = uaccess::copy_to_user(slice, a4) {
                            return e;
                        }
                    }
                    0
                }
                Err(e) => e,
            }
        }

        // Linux 287: sys_timerfd_gettime(fd, buf)
        SYS_TIMERFD_GETTIME => {
            let mut remaining = Timespec::default();
            let mut interval = Timespec::default();
            match posix::posix_timerfd_gettime(a1 as usize, &mut remaining, &mut interval) {
                Ok(()) => {
                    let its = Itimerspec {
                        interval,
                        value: remaining,
                    };
                    let slice = unsafe {
                        core::slice::from_raw_parts(
                            &its as *const Itimerspec as *const u8,
                            core::mem::size_of::<Itimerspec>(),
                        )
                    };
                    match uaccess::copy_to_user(slice, a2) {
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

        SYS_READLINK => {
            let mut path_buf = [0u8; 256];
            match uaccess::copy_str_from_user(a1, &mut path_buf) {
                Ok(len) => {
                    let path = core::str::from_utf8(&path_buf[..len]).unwrap_or("");
                    let buf_ptr = a2;
                    let buf_sz = a3 as usize;
                    if buf_sz == 0 {
                        -posix::EINVAL
                    } else if path == "/proc/self/exe" && crate::fs::tar_mount::is_mounted() {
                        let target = b"/lo/program/soffice.bin";
                        let n = target.len().min(buf_sz);
                        match uaccess::copy_to_user(&target[..n], buf_ptr) {
                            Ok(()) => n as i64,
                            Err(e) => e,
                        }
                    } else if let Some(target) = crate::fs::vfs::readlink(path) {
                        let bytes = target.as_bytes();
                        let n = bytes.len().min(buf_sz);
                        match uaccess::copy_to_user(&bytes[..n], buf_ptr) {
                            Ok(()) => n as i64,
                            Err(e) => e,
                        }
                    } else if crate::fs::vfs::file_size(path).is_ok()
                        || crate::fs::vfs::is_directory(path)
                    {
                        -posix::EINVAL
                    } else {
                        -posix::ENOENT
                    }
                }
                Err(e) => e,
            }
        }

        _ => -posix::ENOSYS,
    }
}

/// Internal sentinel returned by `SYS_RT_SIGRETURN` so `syscall_signal_hook`
/// restores the saved `UserSigFrame` directly into the `SyscallFrame`.
const SIGRETURN_SENTINEL: i64 = -0x5160_BEEFi64;

/// Exact layout of registers saved on the kernel stack by `syscall_entry.s`.
#[repr(C)]
pub struct SyscallFrame {
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub rbx: u64,
    pub rbp: u64,
    pub rip: u64,
    pub rflags: u64,
    pub user_rsp: u64,
}

#[unsafe(no_mangle)]
pub extern "C" fn syscall_signal_hook(ret_val: i64, frame_ptr: *mut SyscallFrame) -> i64 {
    if frame_ptr.is_null() {
        return ret_val;
    }
    let frame = unsafe { &mut *frame_ptr };

    // 1. Handle SYS_RT_SIGRETURN: restore UserSigFrame from user stack.
    if ret_val == SIGRETURN_SENTINEL {
        // When `ret` popped `restorer_rip` (8 bytes), user_rsp points to `magic` (offset 8 of UserSigFrame).
        let frame_base = frame.user_rsp.saturating_sub(8);
        let mut sig_frame = core::mem::MaybeUninit::<posix::UserSigFrame>::zeroed();
        let bytes = unsafe {
            core::slice::from_raw_parts_mut(
                sig_frame.as_mut_ptr() as *mut u8,
                core::mem::size_of::<posix::UserSigFrame>(),
            )
        };
        if uaccess::copy_from_user(frame_base, bytes).is_err() {
            return -posix::EFAULT;
        }
        let sf = unsafe { sig_frame.assume_init() };
        if sf.magic != posix::SIGFRAME_MAGIC {
            return -posix::EINVAL;
        }
        frame.rdi = sf.rdi;
        frame.rsi = sf.rsi;
        frame.rdx = sf.rdx;
        frame.r8 = sf.r8;
        frame.r9 = sf.r9;
        frame.r10 = sf.r10;
        frame.r12 = sf.r12;
        frame.r13 = sf.r13;
        frame.r14 = sf.r14;
        frame.r15 = sf.r15;
        frame.rbx = sf.rbx;
        frame.rbp = sf.rbp;
        frame.rip = sf.rip;
        frame.rflags = sf.rflags;
        frame.user_rsp = sf.rsp;
        posix::restore_signal_mask(sf.saved_sigmask);
        return sf.rax as i64;
    }

    // 2. Deliver any pending unmasked signal on return to Ring 3.
    if let Some((sig, handler, restorer, _act_mask, old_mask)) = posix::dequeue_pending_signal() {
        if handler == 1 {
            // SIG_IGN
            return ret_val;
        }
        if handler == 0 {
            // SIG_DFL
            if posix::signal_default_terminates(sig) {
                crate::kernel::task::exit_with_code(128 + sig as i32);
            }
            return ret_val;
        }
        if handler >= 0x1000 && (handler >> 47) == 0 {
            let frame_size = core::mem::size_of::<posix::UserSigFrame>() as u64;
            // Respect 128-byte System V red zone and align so RSP+8 is 16-byte aligned at handler entry.
            let new_rsp = (frame.user_rsp.saturating_sub(128 + frame_size)) & !0xFu64;
            let tramp_addr = new_rsp + (core::mem::offset_of!(posix::UserSigFrame, trampoline) as u64);
            let effective_restorer = if restorer >= 0x1000 && (restorer >> 47) == 0 {
                restorer
            } else {
                tramp_addr
            };
            // x86_64: mov eax, 15 (SYS_RT_SIGRETURN); syscall
            let mut trampoline = [0x90u8; 16];
            trampoline[0..5].copy_from_slice(&[0xB8, 0x0F, 0x00, 0x00, 0x00]); // mov eax, 15
            trampoline[5..7].copy_from_slice(&[0x0F, 0x05]); // syscall

            let sf = posix::UserSigFrame {
                restorer_rip: effective_restorer,
                magic: posix::SIGFRAME_MAGIC,
                signum: sig as u64,
                saved_sigmask: old_mask,
                rax: ret_val as u64,
                rdi: frame.rdi,
                rsi: frame.rsi,
                rdx: frame.rdx,
                r8: frame.r8,
                r9: frame.r9,
                r10: frame.r10,
                r12: frame.r12,
                r13: frame.r13,
                r14: frame.r14,
                r15: frame.r15,
                rbx: frame.rbx,
                rbp: frame.rbp,
                rip: frame.rip,
                rflags: frame.rflags,
                rsp: frame.user_rsp,
                trampoline,
            };
            let bytes = unsafe {
                core::slice::from_raw_parts(
                    &sf as *const posix::UserSigFrame as *const u8,
                    core::mem::size_of::<posix::UserSigFrame>(),
                )
            };
            if uaccess::copy_to_user(bytes, new_rsp).is_ok() {
                frame.user_rsp = new_rsp;
                frame.rip = handler;
                frame.rdi = sig as u64;
                frame.rsi = 0;
                frame.rdx = new_rsp;
                return 0;
            } else {
                // Unwritable user stack during signal delivery => fatal SIGSEGV
                crate::kernel::task::exit_with_code(128 + 11);
            }
        }
    }

    ret_val
}
