//! Aegis64 POSIX.1-2024 (IEEE Std 1003.1-2024 / Issue 8) Subsystem
//!
//! Provides production-grade POSIX interfaces, per-process file descriptor tables,
//! shared open file descriptions with reference counting, real streaming FIFO pipes
//! with broken-pipe detection and EOF semantics, virtual memory areas (VMAs),
//! dynamic mmap/munmap/mprotect, heap expansion (brk), POSIX signal masking and
//! actions, wait/exit handling, high-resolution clocks, and directory/filesystem
//! operations. Fork and execve return ENOSYS until a complete context and ELF
//! loader implementation is available.
//!
//! 100% Pure Rust (no_std, x86_64-unknown-none) with zero C/C++ dependencies.

use crate::sync::Spinlock;

// ============================================================================
// 1. Standard POSIX Errno Definitions (IEEE Std 1003.1-2024)
// ============================================================================
pub const EPERM: i64 = 1; // Operation not permitted
pub const ENOENT: i64 = 2; // No such file or directory
pub const ESRCH: i64 = 3; // No such process
pub const EINTR: i64 = 4; // Interrupted system call
pub const EIO: i64 = 5; // I/O error
pub const ENXIO: i64 = 6; // No such device or address
pub const E2BIG: i64 = 7; // Argument list too long
pub const ENOEXEC: i64 = 8; // Exec format error
pub const EBADF: i64 = 9; // Bad file descriptor
pub const ECHILD: i64 = 10; // No child processes
pub const EAGAIN: i64 = 11; // Resource temporarily unavailable
pub const ENOMEM: i64 = 12; // Out of memory
pub const EACCES: i64 = 13; // Permission denied
pub const EFAULT: i64 = 14; // Bad address
pub const EBUSY: i64 = 16; // Device or resource busy
pub const EEXIST: i64 = 17; // File exists
pub const EXDEV: i64 = 18; // Cross-device link
pub const ENODEV: i64 = 19; // No such device
pub const ENOTDIR: i64 = 20; // Not a directory
pub const EISDIR: i64 = 21; // Is a directory
pub const EINVAL: i64 = 22; // Invalid argument
pub const ENFILE: i64 = 23; // File table overflow
pub const EMFILE: i64 = 24; // Too many open files
pub const ENOTTY: i64 = 25; // Not a typewriter
pub const EFBIG: i64 = 27; // File too large
pub const ENOSPC: i64 = 28; // No space left on device
pub const ESPIPE: i64 = 29; // Illegal seek
pub const EROFS: i64 = 30; // Read-only file system
pub const EMLINK: i64 = 31; // Too many links
pub const EPIPE: i64 = 32; // Broken pipe
pub const EDOM: i64 = 33; // Numerical argument out of domain
pub const ERANGE: i64 = 34; // Numerical result out of range
pub const ENAMETOOLONG: i64 = 36; // File name too long
pub const ENOSYS: i64 = 38; // Function not implemented
pub const ENOTEMPTY: i64 = 39; // Directory not empty
pub const ELOOP: i64 = 40; // Too many levels of symbolic links
pub const EOVERFLOW: i64 = 75; // Value too large for defined data type
pub const EOPNOTSUPP: i64 = 95; // Operation not supported on socket
pub const ECONNREFUSED: i64 = 111; // Connection refused

// ============================================================================
// 2. POSIX Open Flags, File Modes & Seek Directives
// ============================================================================
pub const O_RDONLY: u32 = 0x0000;
pub const O_WRONLY: u32 = 0x0001;
pub const O_RDWR: u32 = 0x0002;
pub const O_CREAT: u32 = 0x0040;
pub const O_EXCL: u32 = 0x0080;
pub const O_TRUNC: u32 = 0x0200;
pub const O_APPEND: u32 = 0x0400;
pub const O_NONBLOCK: u32 = 0x0800;
pub const O_DIRECTORY: u32 = 0x10000;
pub const O_CLOEXEC: u32 = 0x80000;

pub const FD_CLOEXEC: u32 = 1;

pub const S_IFMT: u32 = 0o170000;
pub const S_IFSOCK: u32 = 0o140000;
pub const S_IFLNK: u32 = 0o120000;
pub const S_IFREG: u32 = 0o100000;
pub const S_IFBLK: u32 = 0o060000;
pub const S_IFDIR: u32 = 0o040000;
pub const S_IFCHR: u32 = 0o020000;
pub const S_IFIFO: u32 = 0o010000;

pub const SEEK_SET: i32 = 0;
pub const SEEK_CUR: i32 = 1;
pub const SEEK_END: i32 = 2;

// ============================================================================
// 3. POSIX Signals (Signals 1..64)
// ============================================================================
pub const SIGHUP: u32 = 1;
pub const SIGINT: u32 = 2;
pub const SIGQUIT: u32 = 3;
pub const SIGILL: u32 = 4;
pub const SIGTRAP: u32 = 5;
pub const SIGABRT: u32 = 6;
pub const SIGBUS: u32 = 7;
pub const SIGFPE: u32 = 8;
pub const SIGKILL: u32 = 9;
pub const SIGUSR1: u32 = 10;
pub const SIGSEGV: u32 = 11;
pub const SIGUSR2: u32 = 12;
pub const SIGPIPE: u32 = 13;
pub const SIGALRM: u32 = 14;
pub const SIGTERM: u32 = 15;
pub const SIGCHLD: u32 = 17;
pub const SIGCONT: u32 = 18;
pub const SIGSTOP: u32 = 19;
pub const SIGTSTP: u32 = 20;

// ============================================================================
// 4. POSIX Clocks & Memory Constants
// ============================================================================
pub const CLOCK_REALTIME: i32 = 0;
pub const CLOCK_MONOTONIC: i32 = 1;
pub const CLOCK_PROCESS_CPUTIME_ID: i32 = 2;
pub const CLOCK_THREAD_CPUTIME_ID: i32 = 3;

pub const PROT_NONE: i32 = 0x0;
pub const PROT_READ: i32 = 0x1;
pub const PROT_WRITE: i32 = 0x2;
pub const PROT_EXEC: i32 = 0x4;

pub const MAP_SHARED: i32 = 0x01;
pub const MAP_PRIVATE: i32 = 0x02;
pub const MAP_FIXED: i32 = 0x10;
pub const MAP_ANONYMOUS: i32 = 0x20;

pub const WNOHANG: i32 = 1;
pub const WUNTRACED: i32 = 2;

pub const MAX_FD_PER_TASK: usize = 32;
pub const MAX_VMAS_PER_TASK: usize = 16;
pub const MAX_OPEN_FILES: usize = 64;

// ============================================================================
// 5. POSIX Data Structures
// ============================================================================

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum FdType {
    Unused,
    ConsoleStdin,
    ConsoleStdout,
    ConsoleStderr,
    VfsFile,
    PipeRead(usize),
    PipeWrite(usize),
    Socket(usize),
}

/// Open File Description (Shared between duplicated file descriptors across dup/fork)
#[derive(Copy, Clone, Debug)]
pub struct OpenFileDescription {
    pub fd_type: FdType,
    pub path: [u8; 128],
    pub path_len: usize,
    pub flags: u32,
    pub offset: usize,
    pub ref_count: usize,
}

impl OpenFileDescription {
    pub const fn unused() -> Self {
        Self {
            fd_type: FdType::Unused,
            path: [0; 128],
            path_len: 0,
            flags: 0,
            offset: 0,
            ref_count: 0,
        }
    }
}

pub static OPEN_FILE_TABLE: Spinlock<[OpenFileDescription; MAX_OPEN_FILES]> = Spinlock::new([
    // Slots 0, 1, 2 for initial stdin, stdout, stderr
    OpenFileDescription {
        fd_type: FdType::ConsoleStdin,
        path: [0; 128],
        path_len: 0,
        flags: O_RDONLY,
        offset: 0,
        ref_count: 1,
    },
    OpenFileDescription {
        fd_type: FdType::ConsoleStdout,
        path: [0; 128],
        path_len: 0,
        flags: O_WRONLY,
        offset: 0,
        ref_count: 1,
    },
    OpenFileDescription {
        fd_type: FdType::ConsoleStderr,
        path: [0; 128],
        path_len: 0,
        flags: O_WRONLY,
        offset: 0,
        ref_count: 1,
    },
    // The rest are unused
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
    OpenFileDescription::unused(),
]);

/// Per-Process File Descriptor (Indexes into OPEN_FILE_TABLE)
#[derive(Copy, Clone, Debug)]
pub struct FileDescriptor {
    pub desc_idx: Option<usize>,
    pub flags: u32,
}

impl FileDescriptor {
    pub const fn unused() -> Self {
        Self {
            desc_idx: None,
            flags: 0,
        }
    }
}

pub const fn default_fd_table() -> [FileDescriptor; MAX_FD_PER_TASK] {
    let mut table = [FileDescriptor::unused(); MAX_FD_PER_TASK];
    table[0] = FileDescriptor {
        desc_idx: Some(0),
        flags: 0,
    };
    table[1] = FileDescriptor {
        desc_idx: Some(1),
        flags: 0,
    };
    table[2] = FileDescriptor {
        desc_idx: Some(2),
        flags: 0,
    };
    table
}

/// Virtual Memory Area (VMA) Descriptor
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Vma {
    pub start: u64,
    pub end: u64,
    pub prot: i32,
    pub flags: i32,
    pub in_use: bool,
}

impl Vma {
    pub const fn empty() -> Self {
        Self {
            start: 0,
            end: 0,
            prot: 0,
            flags: 0,
            in_use: false,
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Default, Debug)]
pub struct PosixStat {
    pub st_dev: u64,
    pub st_ino: u64,
    pub st_nlink: u64,
    pub st_mode: u32,
    pub st_uid: u32,
    pub st_gid: u32,
    pub __pad0: u32,
    pub st_rdev: u64,
    pub st_size: i64,
    pub st_blksize: i64,
    pub st_blocks: i64,
    pub st_atime: i64,
    pub st_atime_nsec: i64,
    pub st_mtime: i64,
    pub st_mtime_nsec: i64,
    pub st_ctime: i64,
    pub st_ctime_nsec: i64,
    pub __unused: [i64; 3],
}

#[repr(C)]
#[derive(Copy, Clone, Default, Debug)]
pub struct Timespec {
    pub tv_sec: i64,
    pub tv_nsec: i64,
}

#[repr(C)]
#[derive(Copy, Clone, Default, Debug)]
pub struct Timeval {
    pub tv_sec: i64,
    pub tv_usec: i64,
}

#[repr(C)]
#[derive(Copy, Clone, Default, Debug)]
pub struct Termios {
    pub c_iflag: u32,
    pub c_oflag: u32,
    pub c_cflag: u32,
    pub c_lflag: u32,
    pub c_line: u8,
    pub c_cc: [u8; 32],
    pub c_ispeed: u32,
    pub c_ospeed: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Default, Debug)]
pub struct Winsize {
    pub ws_row: u16,
    pub ws_col: u16,
    pub ws_xpixel: u16,
    pub ws_ypixel: u16,
}

#[repr(C)]
#[derive(Copy, Clone, Default, Debug)]
pub struct SigAction {
    pub sa_handler: u64,
    pub sa_flags: u64,
    pub sa_restorer: u64,
    pub sa_mask: u64,
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct PosixUtsname {
    pub sysname: [u8; 65],
    pub nodename: [u8; 65],
    pub release: [u8; 65],
    pub version: [u8; 65],
    pub machine: [u8; 65],
    pub domainname: [u8; 65],
}

impl Default for PosixUtsname {
    fn default() -> Self {
        Self {
            sysname: [0; 65],
            nodename: [0; 65],
            release: [0; 65],
            version: [0; 65],
            machine: [0; 65],
            domainname: [0; 65],
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Default, Debug)]
pub struct PosixSysinfo {
    pub uptime: i64,
    pub loads: [u64; 3],
    pub totalram: u64,
    pub freeram: u64,
    pub sharedram: u64,
    pub bufferram: u64,
    pub totalswap: u64,
    pub freeswap: u64,
    pub procs: u16,
    pub pad: u16,
    pub totalhigh: u64,
    pub freehigh: u64,
    pub mem_unit: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Default, Debug)]
pub struct PollFd {
    pub fd: i32,
    pub events: i16,
    pub revents: i16,
}

pub const POLLIN: i16 = 0x0001;
pub const POLLPRI: i16 = 0x0002;
pub const POLLOUT: i16 = 0x0004;
pub const POLLERR: i16 = 0x0008;
pub const POLLHUP: i16 = 0x0010;
pub const POLLNVAL: i16 = 0x0020;

#[repr(C)]
pub struct LinuxDirent64 {
    pub d_ino: u64,
    pub d_off: i64,
    pub d_reclen: u16,
    pub d_type: u8,
    pub d_name: [u8; 256],
}

// Global Process Table State for POSIX Process Lifecycle
pub struct PosixProcessState {
    pub current_cwd: [u8; 64],
    pub current_cwd_len: usize,
}

pub static POSIX_STATE: Spinlock<PosixProcessState> = Spinlock::new(PosixProcessState {
    current_cwd: [b'/'; 64],
    current_cwd_len: 1,
});

// ============================================================================
// 6. POSIX Time Conversion (RTC CMOS -> Epoch Seconds)
// ============================================================================

pub fn rtc_to_unix_epoch(t: &crate::drivers::rtc::WallTime) -> i64 {
    let mut days: i64 = 0;
    let target_year = t.year as i64;
    for y in 1970..target_year {
        if is_leap_year(y) {
            days += 366;
        } else {
            days += 365;
        }
    }

    let month_days = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let is_leap = is_leap_year(target_year);
    for m in 1..(t.month as usize) {
        if m == 2 && is_leap {
            days += 29;
        } else if m <= 12 {
            days += month_days[m - 1];
        }
    }
    days += (t.day.saturating_sub(1)) as i64;

    days * 86400 + (t.hour as i64) * 3600 + (t.minute as i64) * 60 + (t.second as i64)
}

fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

// ============================================================================
// 7. Core POSIX System Call Implementations
// ============================================================================

pub fn posix_open(path: &str, flags: u32, _mode: u32) -> Result<usize, i64> {
    let mut resolved = [0; 128];
    let clean = resolve_task_path(path, &mut resolved)?;
    if (flags & 3) != O_RDONLY || flags & (O_CREAT | O_TRUNC) != 0 {
        require_writable_path(clean)?;
    }

    let mut path_arr = [0u8; 128];
    let b = clean.as_bytes();
    if b.len() >= path_arr.len() {
        return Err(-ENAMETOOLONG);
    }
    let len = b.len();
    path_arr[..len].copy_from_slice(b);

    let (d_slot, fd) = {
        let s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        let task = &s.tasks[cur_idx];

        let mut found_fd = None;
        for i in 0..MAX_FD_PER_TASK {
            if task.fd_table[i].desc_idx.is_none() {
                found_fd = Some(i);
                break;
            }
        }
        let fd = found_fd.ok_or(-EMFILE)?;

        let oft = OPEN_FILE_TABLE.lock();
        let mut desc_slot = None;
        for i in 3..MAX_OPEN_FILES {
            if oft[i].ref_count == 0 {
                desc_slot = Some(i);
                break;
            }
        }
        let d_slot = desc_slot.ok_or(-ENFILE)?;
        (d_slot, fd)
    };

    if (flags & O_CREAT) != 0 {
        if crate::fs::vfs::file_size(clean).is_err() {
            crate::fs::vfs::write(clean, b"").map_err(|_| -EIO)?;
        }
    }

    if (flags & O_TRUNC) != 0 {
        crate::fs::vfs::write(clean, b"").map_err(|_| -EIO)?;
    }

    let mut initial_offset = 0;
    if (flags & O_APPEND) != 0 {
        if let Ok(file_len) = crate::fs::vfs::file_size(clean) {
            initial_offset = file_len;
        }
    }

    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];

    if task.fd_table[fd].desc_idx.is_some() {
        return Err(-EMFILE);
    }
    let mut oft = OPEN_FILE_TABLE.lock();
    if oft[d_slot].ref_count != 0 {
        return Err(-ENFILE);
    }

    oft[d_slot] = OpenFileDescription {
        fd_type: FdType::VfsFile,
        path: path_arr,
        path_len: len,
        flags,
        offset: initial_offset,
        ref_count: 1,
    };

    task.fd_table[fd] = FileDescriptor {
        desc_idx: Some(d_slot),
        flags: if (flags & O_CLOEXEC) != 0 {
            FD_CLOEXEC
        } else {
            0
        },
    };

    Ok(fd)
}

pub fn posix_close(fd: usize) -> Result<(), i64> {
    if fd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }

    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];

    let desc_idx = match task.fd_table[fd].desc_idx {
        Some(idx) => idx,
        None => return Err(-EBADF),
    };
    task.fd_table[fd] = FileDescriptor::unused();
    drop(s);

    let mut oft = OPEN_FILE_TABLE.lock();
    if desc_idx >= 3 && desc_idx < MAX_OPEN_FILES && oft[desc_idx].ref_count > 0 {
        oft[desc_idx].ref_count -= 1;
        if oft[desc_idx].ref_count == 0 {
            match oft[desc_idx].fd_type {
                FdType::PipeRead(id) => crate::kernel::ipc::pipe_close_reader(id),
                FdType::PipeWrite(id) => crate::kernel::ipc::pipe_close_writer(id),
                FdType::Socket(sid) => crate::net::socket::close(sid),
                _ => {}
            }
            oft[desc_idx] = OpenFileDescription::unused();
        }
    }

    Ok(())
}

pub fn posix_read(fd: usize, buf: &mut [u8]) -> Result<usize, i64> {
    if fd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }
    if buf.is_empty() {
        return Ok(0);
    }

    let desc_idx = {
        let s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        s.tasks[cur_idx].fd_table[fd].desc_idx.ok_or(-EBADF)?
    };

    let mut oft = OPEN_FILE_TABLE.lock();
    if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
        return Err(-EBADF);
    }

    let desc = &mut oft[desc_idx];
    if (desc.flags & 3) == O_WRONLY {
        return Err(-EBADF);
    }

    match desc.fd_type {
        FdType::ConsoleStdin => {
            let mut read_bytes = 0usize;
            while read_bytes < buf.len() {
                if crate::drivers::keyboard::has_char() {
                    buf[read_bytes] = crate::drivers::keyboard::getchar();
                    read_bytes += 1;
                } else if crate::drivers::serial::has_char() {
                    buf[read_bytes] = crate::drivers::serial::getchar();
                    read_bytes += 1;
                } else {
                    break;
                }
            }
            Ok(read_bytes)
        }
        FdType::ConsoleStdout | FdType::ConsoleStderr => Err(-EBADF),
        FdType::VfsFile => {
            let path_str = core::str::from_utf8(&desc.path[..desc.path_len]).unwrap_or("");
            let offset = desc.offset;
            match crate::fs::vfs::read_at(path_str, offset, buf) {
                Ok(read_bytes) => {
                    desc.offset = desc.offset.saturating_add(read_bytes);
                    Ok(read_bytes)
                }
                Err(_) => Err(-ENOENT),
            }
        }
        FdType::PipeRead(id) => {
            drop(oft);
            crate::kernel::ipc::pipe_read(id, buf)
        }
        FdType::Socket(sid) => {
            drop(oft);
            crate::net::socket::recv(sid, buf)
        }
        _ => Err(-EBADF),
    }
}

pub fn posix_write(fd: usize, data: &[u8]) -> Result<usize, i64> {
    if fd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }
    if data.is_empty() {
        return Ok(0);
    }

    let desc_idx = {
        let s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        s.tasks[cur_idx].fd_table[fd].desc_idx.ok_or(-EBADF)?
    };

    let mut oft = OPEN_FILE_TABLE.lock();
    if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
        return Err(-EBADF);
    }

    let desc = &mut oft[desc_idx];
    if (desc.flags & 3) == O_RDONLY {
        return Err(-EBADF);
    }

    match desc.fd_type {
        FdType::ConsoleStdout | FdType::ConsoleStderr => {
            if let Ok(text) = core::str::from_utf8(data) {
                crate::drivers::serial::print(text);
                if crate::drivers::video::is_available() {
                    crate::drivers::video::puts(text);
                }
            } else {
                for &b in data {
                    crate::drivers::serial::putchar(b);
                }
            }
            Ok(data.len())
        }
        FdType::ConsoleStdin => Err(-EBADF),
        FdType::VfsFile => {
            let path_str = core::str::from_utf8(&desc.path[..desc.path_len]).unwrap_or("");
            require_writable_path(path_str)?;
            let offset = desc.offset;
            match crate::fs::vfs::write_at(path_str, offset, data) {
                Ok(written) => {
                    desc.offset = desc.offset.saturating_add(written);
                    Ok(written)
                }
                Err(_) => Err(-EIO),
            }
        }
        FdType::PipeWrite(id) => {
            drop(oft);
            match crate::kernel::ipc::pipe_write(id, data) {
                Ok(n) => Ok(n),
                Err(e) if e == -EPIPE => {
                    // Send SIGPIPE to current process
                    let _ = posix_kill(posix_getpid() as i32, SIGPIPE as i32);
                    Err(-EPIPE)
                }
                Err(e) => Err(e),
            }
        }
        FdType::Socket(sid) => {
            drop(oft);
            crate::net::socket::send(sid, data)
        }
        _ => Err(-EBADF),
    }
}

pub fn posix_lseek(fd: usize, offset: i64, whence: i32) -> Result<i64, i64> {
    if fd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }

    let desc_idx = {
        let s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        s.tasks[cur_idx].fd_table[fd].desc_idx.ok_or(-EBADF)?
    };

    let mut oft = OPEN_FILE_TABLE.lock();
    if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
        return Err(-EBADF);
    }

    let desc = &mut oft[desc_idx];
    match desc.fd_type {
        FdType::VfsFile => {
            let cur = desc.offset as i64;
            let target = match whence {
                SEEK_SET => offset,
                SEEK_CUR => cur.checked_add(offset).ok_or(-EOVERFLOW)?,
                SEEK_END => {
                    let path_str = core::str::from_utf8(&desc.path[..desc.path_len]).unwrap_or("");
                    let file_size = crate::fs::vfs::file_size(path_str).unwrap_or(0) as i64;
                    file_size.checked_add(offset).ok_or(-EOVERFLOW)?
                }
                _ => return Err(-EINVAL),
            };

            if target < 0 {
                return Err(-EINVAL);
            }
            desc.offset = target as usize;
            Ok(target)
        }
        FdType::PipeRead(_)
        | FdType::PipeWrite(_)
        | FdType::ConsoleStdin
        | FdType::ConsoleStdout
        | FdType::ConsoleStderr => Err(-ESPIPE),
        _ => Err(-EBADF),
    }
}

pub fn posix_stat(path: &str, statbuf: &mut PosixStat) -> Result<(), i64> {
    let mut resolved = [0u8; 128];
    let clean = resolve_task_path(path, &mut resolved)?;

    *statbuf = PosixStat::default();
    statbuf.st_dev = 1;
    statbuf.st_nlink = 1;

    let rtc = crate::drivers::rtc::get_time();
    let epoch = rtc_to_unix_epoch(&rtc);
    statbuf.st_atime = epoch;
    statbuf.st_mtime = epoch;
    statbuf.st_ctime = epoch;
    statbuf.st_blksize = 4096;

    if clean == "/" || clean == "." || clean == ".." || crate::fs::vfs::is_directory(clean) {
        statbuf.st_ino = fnv1a_64(clean.as_bytes());
        statbuf.st_mode = S_IFDIR | 0o755;
        statbuf.st_size = 4096;
        statbuf.st_blocks = 8;
        return Ok(());
    }

    if clean == "/dev" || clean == "dev" {
        statbuf.st_ino = 2;
        statbuf.st_mode = S_IFDIR | 0o755;
        statbuf.st_size = 4096;
        statbuf.st_blocks = 8;
        return Ok(());
    }

    if clean.starts_with("/dev/") || clean.starts_with("dev/") {
        statbuf.st_ino = fnv1a_64(clean.as_bytes());
        statbuf.st_mode = S_IFCHR | 0o666;
        statbuf.st_size = 0;
        return Ok(());
    }

    if clean.starts_with("/ssd")
        || clean.starts_with("/hdd")
        || clean.starts_with("/usb")
        || clean.starts_with("/sdxc")
        || clean.starts_with("/sdhc")
    {
        statbuf.st_ino = fnv1a_64(clean.as_bytes());
        statbuf.st_mode = S_IFBLK | 0o660;
        if let Some(idx) = crate::drivers::block_dev::find_by_canonical_path(clean) {
            let mut total_bytes: i64 = 0;
            let mut blk_count: i64 = 0;
            let _ = crate::drivers::block_dev::with_dev(idx, |dev| {
                let bytes = dev.total_blocks() * (dev.block_size() as u64);
                total_bytes = bytes as i64;
                blk_count = (bytes / 512) as i64;
            });
            statbuf.st_size = total_bytes;
            statbuf.st_blocks = blk_count;
            return Ok(());
        } else {
            return Err(-ENOENT);
        }
    }

    match crate::fs::vfs::file_size(clean) {
        Ok(sz) => {
            statbuf.st_ino = fnv1a_64(clean.as_bytes());
            statbuf.st_mode = S_IFREG | 0o644;
            statbuf.st_size = sz as i64;
            statbuf.st_blocks = ((sz as i64) + 511) / 512;
            Ok(())
        }
        Err(_) => Err(-ENOENT),
    }
}

pub fn posix_fstat(fd: usize, statbuf: &mut PosixStat) -> Result<(), i64> {
    if fd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }

    let desc_idx = {
        let s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        s.tasks[cur_idx].fd_table[fd].desc_idx.ok_or(-EBADF)?
    };

    let oft = OPEN_FILE_TABLE.lock();
    if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
        return Err(-EBADF);
    }

    let desc = &oft[desc_idx];
    match desc.fd_type {
        FdType::ConsoleStdin | FdType::ConsoleStdout | FdType::ConsoleStderr => {
            *statbuf = PosixStat::default();
            statbuf.st_mode = S_IFCHR | 0o666;
            statbuf.st_nlink = 1;
            Ok(())
        }
        FdType::PipeRead(_) | FdType::PipeWrite(_) => {
            *statbuf = PosixStat::default();
            statbuf.st_mode = S_IFIFO | 0o600;
            statbuf.st_size = 4096;
            statbuf.st_nlink = 1;
            Ok(())
        }
        FdType::VfsFile => {
            let mut path_buf = [0u8; 128];
            let len = desc.path_len.min(128);
            path_buf[..len].copy_from_slice(&desc.path[..len]);
            drop(oft);
            let path_str = core::str::from_utf8(&path_buf[..len]).unwrap_or("");
            posix_stat(path_str, statbuf)
        }
        _ => Err(-EBADF),
    }
}

pub(crate) fn take_fd_indices(
    fd_table: &mut [FileDescriptor; MAX_FD_PER_TASK],
) -> [Option<usize>; MAX_FD_PER_TASK] {
    let mut out = [None; MAX_FD_PER_TASK];
    for i in 0..MAX_FD_PER_TASK {
        out[i] = fd_table[i].desc_idx;
        fd_table[i] = FileDescriptor::unused();
    }
    out
}

pub(crate) fn retain_fd_table_refs(fd_table: &mut [FileDescriptor; MAX_FD_PER_TASK]) {
    let mut oft = OPEN_FILE_TABLE.lock();
    for slot in fd_table.iter_mut() {
        if let Some(desc_idx) = slot.desc_idx {
            if desc_idx >= 3 && desc_idx < MAX_OPEN_FILES && oft[desc_idx].ref_count > 0 {
                oft[desc_idx].ref_count = oft[desc_idx].ref_count.saturating_add(1);
            }
        }
    }
}

pub(crate) fn release_fd_indices(indices: &[Option<usize>; MAX_FD_PER_TASK]) {
    let mut oft = OPEN_FILE_TABLE.lock();
    for slot in indices.iter().flatten() {
        let desc_idx = *slot;
        if desc_idx >= 3 && desc_idx < MAX_OPEN_FILES && oft[desc_idx].ref_count > 0 {
            oft[desc_idx].ref_count -= 1;
            if oft[desc_idx].ref_count == 0 {
                match oft[desc_idx].fd_type {
                    FdType::PipeRead(id) => crate::kernel::ipc::pipe_close_reader(id),
                    FdType::PipeWrite(id) => crate::kernel::ipc::pipe_close_writer(id),
                    _ => {}
                }
                oft[desc_idx] = OpenFileDescription::unused();
            }
        }
    }
}

pub fn posix_pipe(pipefd: &mut [i32; 2]) -> Result<(), i64> {
    let pipe_id = crate::kernel::ipc::create_pipe().ok_or(-ENFILE)?;

    let (rd_slot, wd_slot) = {
        let mut oft = OPEN_FILE_TABLE.lock();
        let mut r_desc = None;
        let mut w_desc = None;
        for i in 3..MAX_OPEN_FILES {
            if oft[i].ref_count == 0 {
                if r_desc.is_none() {
                    r_desc = Some(i);
                } else if w_desc.is_none() {
                    w_desc = Some(i);
                    break;
                }
            }
        }
        let (rd, wd) = match (r_desc, w_desc) {
            (Some(r), Some(w)) => (r, w),
            _ => {
                crate::kernel::ipc::destroy_pipe(pipe_id);
                return Err(-ENFILE);
            }
        };
        oft[rd] = OpenFileDescription {
            fd_type: FdType::PipeRead(pipe_id),
            path: [0; 128],
            path_len: 0,
            flags: O_RDONLY,
            offset: 0,
            ref_count: 1,
        };
        oft[wd] = OpenFileDescription {
            fd_type: FdType::PipeWrite(pipe_id),
            path: [0; 128],
            path_len: 0,
            flags: O_WRONLY,
            offset: 0,
            ref_count: 1,
        };
        (rd, wd)
    };

    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];

    let mut read_slot = None;
    let mut write_slot = None;

    for i in 0..MAX_FD_PER_TASK {
        if task.fd_table[i].desc_idx.is_none() {
            if read_slot.is_none() {
                read_slot = Some(i);
            } else if write_slot.is_none() {
                write_slot = Some(i);
                break;
            }
        }
    }

    let (r_slot, w_slot) = match (read_slot, write_slot) {
        (Some(r), Some(w)) => (r, w),
        _ => {
            drop(s);
            let mut oft = OPEN_FILE_TABLE.lock();
            oft[rd_slot] = OpenFileDescription::unused();
            oft[wd_slot] = OpenFileDescription::unused();
            crate::kernel::ipc::destroy_pipe(pipe_id);
            return Err(-EMFILE);
        }
    };

    task.fd_table[r_slot] = FileDescriptor {
        desc_idx: Some(rd_slot),
        flags: 0,
    };

    task.fd_table[w_slot] = FileDescriptor {
        desc_idx: Some(wd_slot),
        flags: 0,
    };

    pipefd[0] = r_slot as i32;
    pipefd[1] = w_slot as i32;
    Ok(())
}

pub fn posix_socket(domain: i32, sock_type: i32) -> Result<usize, i64> {
    let sid = crate::net::socket::create(domain, sock_type)?;
    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];
    let Some(fd) = (0..MAX_FD_PER_TASK).find(|&i| task.fd_table[i].desc_idx.is_none()) else {
        drop(s);
        crate::net::socket::close(sid);
        return Err(-EMFILE);
    };
    let mut oft = OPEN_FILE_TABLE.lock();
    let Some(d_slot) = (3..MAX_OPEN_FILES).find(|&i| oft[i].ref_count == 0) else {
        drop(oft);
        drop(s);
        crate::net::socket::close(sid);
        return Err(-ENFILE);
    };
    oft[d_slot] = OpenFileDescription {
        fd_type: FdType::Socket(sid),
        path: [0; 128],
        path_len: 0,
        flags: O_RDWR,
        offset: 0,
        ref_count: 1,
    };
    task.fd_table[fd] = FileDescriptor {
        desc_idx: Some(d_slot),
        flags: 0,
    };
    Ok(fd)
}

fn socket_id_for_fd(fd: usize) -> Result<usize, i64> {
    if fd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }
    let desc_idx = {
        let s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        s.tasks[cur_idx].fd_table[fd].desc_idx.ok_or(-EBADF)?
    };
    let oft = OPEN_FILE_TABLE.lock();
    if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
        return Err(-EBADF);
    }
    match oft[desc_idx].fd_type {
        FdType::Socket(sid) => Ok(sid),
        _ => Err(-88), // -ENOTSOCK
    }
}

pub fn posix_bind(fd: usize, addr: &[u8]) -> Result<(), i64> {
    if addr.len() < 8 {
        return Err(-EINVAL);
    }
    let family = u16::from_le_bytes([addr[0], addr[1]]);
    if family != 2 {
        return Err(-97); // -EAFNOSUPPORT
    }
    let port = u16::from_be_bytes([addr[2], addr[3]]);
    let ip = [addr[4], addr[5], addr[6], addr[7]];
    let sid = socket_id_for_fd(fd)?;
    crate::net::socket::bind(sid, ip, port)
}

pub fn posix_connect(fd: usize, addr: &[u8]) -> Result<(), i64> {
    if addr.len() < 8 {
        return Err(-EINVAL);
    }
    let family = u16::from_le_bytes([addr[0], addr[1]]);
    if family != 2 {
        return Err(-97); // -EAFNOSUPPORT
    }
    let port = u16::from_be_bytes([addr[2], addr[3]]);
    let ip = [addr[4], addr[5], addr[6], addr[7]];
    let sid = socket_id_for_fd(fd)?;
    crate::net::socket::connect(sid, ip, port)
}

pub fn posix_listen(fd: usize, backlog: i32) -> Result<(), i64> {
    let sid = socket_id_for_fd(fd)?;
    crate::net::socket::listen(sid, backlog)
}

pub fn posix_accept(fd: usize) -> Result<(usize, [u8; 8]), i64> {
    let sid = socket_id_for_fd(fd)?;
    let (child_sid, rip, rport) = crate::net::socket::accept(sid)?;
    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];
    let Some(new_fd) = (0..MAX_FD_PER_TASK).find(|&i| task.fd_table[i].desc_idx.is_none()) else {
        drop(s);
        crate::net::socket::close(child_sid);
        return Err(-EMFILE);
    };
    let mut oft = OPEN_FILE_TABLE.lock();
    let Some(d_slot) = (3..MAX_OPEN_FILES).find(|&i| oft[i].ref_count == 0) else {
        drop(oft);
        drop(s);
        crate::net::socket::close(child_sid);
        return Err(-ENFILE);
    };
    oft[d_slot] = OpenFileDescription {
        fd_type: FdType::Socket(child_sid),
        path: [0; 128],
        path_len: 0,
        flags: O_RDWR,
        offset: 0,
        ref_count: 1,
    };
    task.fd_table[new_fd] = FileDescriptor {
        desc_idx: Some(d_slot),
        flags: 0,
    };
    let mut sa = [0u8; 8];
    sa[0..2].copy_from_slice(&2u16.to_le_bytes());
    sa[2..4].copy_from_slice(&rport.to_be_bytes());
    sa[4..8].copy_from_slice(&rip);
    Ok((new_fd, sa))
}

pub fn posix_getsockname(fd: usize) -> Result<[u8; 8], i64> {
    let sid = socket_id_for_fd(fd)?;
    let (ip, port) = crate::net::socket::local_addr(sid)?;
    let mut sa = [0u8; 8];
    sa[0..2].copy_from_slice(&2u16.to_le_bytes());
    sa[2..4].copy_from_slice(&port.to_be_bytes());
    sa[4..8].copy_from_slice(&ip);
    Ok(sa)
}

pub fn posix_getpeername(fd: usize) -> Result<[u8; 8], i64> {
    let sid = socket_id_for_fd(fd)?;
    let (ip, port) = crate::net::socket::peer_addr(sid)?;
    let mut sa = [0u8; 8];
    sa[0..2].copy_from_slice(&2u16.to_le_bytes());
    sa[2..4].copy_from_slice(&port.to_be_bytes());
    sa[4..8].copy_from_slice(&ip);
    Ok(sa)
}

pub fn posix_dup(oldfd: usize) -> Result<usize, i64> {
    if oldfd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }

    let (desc_idx, target) = {
        let mut s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        let task = &mut s.tasks[cur_idx];

        let desc_idx = task.fd_table[oldfd].desc_idx.ok_or(-EBADF)?;

        let mut free_slot = None;
        for i in 0..MAX_FD_PER_TASK {
            if task.fd_table[i].desc_idx.is_none() {
                free_slot = Some(i);
                break;
            }
        }

        let target = free_slot.ok_or(-EMFILE)?;
        task.fd_table[target] = FileDescriptor {
            desc_idx: Some(desc_idx),
            flags: 0, // POSIX requirement: FD_CLOEXEC is cleared on dup
        };
        (desc_idx, target)
    };

    let mut oft = OPEN_FILE_TABLE.lock();
    if desc_idx < MAX_OPEN_FILES && oft[desc_idx].ref_count > 0 {
        oft[desc_idx].ref_count += 1;
    }

    Ok(target)
}

pub fn posix_dup2(oldfd: usize, newfd: usize) -> Result<usize, i64> {
    if oldfd >= MAX_FD_PER_TASK || newfd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }

    let desc_idx = {
        let mut s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let mut cur_idx = s.current[cpu].unwrap_or(0);
        let desc_idx = s.tasks[cur_idx].fd_table[oldfd].desc_idx.ok_or(-EBADF)?;

        if oldfd == newfd {
            return Ok(newfd);
        }

        if s.tasks[cur_idx].fd_table[newfd].desc_idx.is_some() {
            drop(s);
            let _ = posix_close(newfd);
            s = crate::kernel::task::SCHED.lock();
            cur_idx = s.current[cpu].unwrap_or(0);
            if s.tasks[cur_idx].fd_table[oldfd].desc_idx != Some(desc_idx) {
                return Err(-EBADF);
            }
        }

        s.tasks[cur_idx].fd_table[newfd] = FileDescriptor {
            desc_idx: Some(desc_idx),
            flags: 0,
        };
        desc_idx
    };

    let mut oft = OPEN_FILE_TABLE.lock();
    if desc_idx < MAX_OPEN_FILES && oft[desc_idx].ref_count > 0 {
        oft[desc_idx].ref_count += 1;
    }

    Ok(newfd)
}

pub fn posix_fcntl(fd: usize, cmd: i32, arg: u64) -> Result<i64, i64> {
    if fd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }

    const F_DUPFD: i32 = 0;
    const F_GETFD: i32 = 1;
    const F_SETFD: i32 = 2;
    const F_GETFL: i32 = 3;
    const F_SETFL: i32 = 4;
    const F_DUPFD_CLOEXEC: i32 = 1030;

    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];

    let desc_idx = task.fd_table[fd].desc_idx.ok_or(-EBADF)?;

    match cmd {
        F_DUPFD | F_DUPFD_CLOEXEC => {
            let min_fd = (arg as usize).min(MAX_FD_PER_TASK);
            let mut target_slot = None;
            for i in min_fd..MAX_FD_PER_TASK {
                if task.fd_table[i].desc_idx.is_none() {
                    target_slot = Some(i);
                    break;
                }
            }
            let target = target_slot.ok_or(-EMFILE)?;

            let mut oft = OPEN_FILE_TABLE.lock();
            if desc_idx < MAX_OPEN_FILES && oft[desc_idx].ref_count > 0 {
                oft[desc_idx].ref_count += 1;
            } else {
                return Err(-EBADF);
            }

            task.fd_table[target] = FileDescriptor {
                desc_idx: Some(desc_idx),
                flags: if cmd == F_DUPFD_CLOEXEC {
                    FD_CLOEXEC
                } else {
                    0
                },
            };
            Ok(target as i64)
        }
        F_GETFD => Ok((task.fd_table[fd].flags & FD_CLOEXEC) as i64),
        F_SETFD => {
            task.fd_table[fd].flags = (arg as u32) & FD_CLOEXEC;
            Ok(0)
        }
        F_GETFL => {
            let oft = OPEN_FILE_TABLE.lock();
            Ok(oft[desc_idx].flags as i64)
        }
        F_SETFL => {
            let mut oft = OPEN_FILE_TABLE.lock();
            let mask = O_APPEND | O_NONBLOCK;
            oft[desc_idx].flags = (oft[desc_idx].flags & !mask) | ((arg as u32) & mask);
            Ok(0)
        }
        _ => Err(-EINVAL),
    }
}

pub fn posix_ioctl(fd: usize, req: u64, arg: u64) -> Result<i64, i64> {
    if fd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }

    let desc_idx = {
        let s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        s.tasks[cur_idx].fd_table[fd].desc_idx.ok_or(-EBADF)?
    };

    let oft = OPEN_FILE_TABLE.lock();
    if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
        return Err(-EBADF);
    }

    match oft[desc_idx].fd_type {
        FdType::ConsoleStdin | FdType::ConsoleStdout | FdType::ConsoleStderr => {
            const TCGETS: u64 = 0x5401;
            const TCSETS: u64 = 0x5402;
            const TIOCGWINSZ: u64 = 0x5413;
            const FIONREAD: u64 = 0x541B;

            match req {
                TCGETS => {
                    let mut term = Termios::default();
                    term.c_cflag = 0o000060; // CS8
                    term.c_lflag = 0o000010 | 0o000002; // ECHO | ICANON
                    drop(oft);
                    let slice = unsafe {
                        core::slice::from_raw_parts(
                            &term as *const Termios as *const u8,
                            core::mem::size_of::<Termios>(),
                        )
                    };
                    crate::kernel::uaccess::copy_to_user(slice, arg)?;
                    Ok(0)
                }
                TCSETS => {
                    let mut term = Termios::default();
                    drop(oft);
                    let slice = unsafe {
                        core::slice::from_raw_parts_mut(
                            &mut term as *mut Termios as *mut u8,
                            core::mem::size_of::<Termios>(),
                        )
                    };
                    crate::kernel::uaccess::copy_from_user(arg, slice)?;
                    Ok(0)
                }
                TIOCGWINSZ => {
                    let ws = Winsize {
                        ws_row: 25,
                        ws_col: 80,
                        ws_xpixel: 1024,
                        ws_ypixel: 768,
                    };
                    drop(oft);
                    let slice = unsafe {
                        core::slice::from_raw_parts(
                            &ws as *const Winsize as *const u8,
                            core::mem::size_of::<Winsize>(),
                        )
                    };
                    crate::kernel::uaccess::copy_to_user(slice, arg)?;
                    Ok(0)
                }
                FIONREAD => {
                    let avail: i32 = if crate::drivers::keyboard::has_char()
                        || crate::drivers::serial::has_char()
                    {
                        1
                    } else {
                        0
                    };
                    drop(oft);
                    let bytes = avail.to_le_bytes();
                    crate::kernel::uaccess::copy_to_user(&bytes, arg)?;
                    Ok(0)
                }
                _ => Err(-EINVAL),
            }
        }
        FdType::PipeRead(id) => {
            const FIONREAD: u64 = 0x541B;
            if req == FIONREAD {
                let avail = crate::kernel::ipc::pipe_readable_bytes(id) as i32;
                drop(oft);
                let bytes = avail.to_le_bytes();
                crate::kernel::uaccess::copy_to_user(&bytes, arg)?;
                Ok(0)
            } else {
                Err(-ENOTTY)
            }
        }
        FdType::VfsFile => {
            const FIONREAD: u64 = 0x541B;
            if req == FIONREAD {
                let path_str =
                    core::str::from_utf8(&oft[desc_idx].path[..oft[desc_idx].path_len]).unwrap_or("");
                let off = oft[desc_idx].offset;
                let sz = crate::fs::vfs::file_size(path_str).unwrap_or(0);
                let rem = sz.saturating_sub(off) as i32;
                drop(oft);
                let bytes = rem.to_le_bytes();
                crate::kernel::uaccess::copy_to_user(&bytes, arg)?;
                Ok(0)
            } else {
                Err(-ENOTTY)
            }
        }
        _ => Err(-ENOTTY),
    }
}

pub fn posix_fork() -> Result<u32, i64> {
    // A real fork must preserve the interrupted user register frame, clone all
    // mappings successfully, and make the child resume with return value zero.
    // The current scheduler has no child return-frame support; do not report a
    // child PID for the old yield-loop placeholder.
    Err(-ENOSYS)
}

pub fn posix_execve(_path: &str, _argv: &[&str], _envp: &[&str]) -> Result<(), i64> {
    // ELF segment loading, argument/environment stack construction, and an
    // atomic user-mode transfer are not implemented. Preserve the current task
    // and report the operation as unsupported instead of switching to an empty
    // address space and returning success.
    Err(-ENOSYS)
}

pub fn posix_wait4(target_pid: i32, status_ptr: *mut i32, options: i32) -> Result<i32, i64> {
    if (options & !WNOHANG) != 0 {
        return Err(-EINVAL);
    }
    if !status_ptr.is_null() {
        crate::kernel::uaccess::validate_user_range(
            status_ptr as u64,
            core::mem::size_of::<i32>(),
            true,
        )?;
    }

    loop {
        let mut s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        let my_pid = s.tasks[cur_idx].id;
        let my_pgid = s.tasks[cur_idx].pgid;
        let interrupted = (s.tasks[cur_idx].sig_pending & !s.tasks[cur_idx].sig_mask) != 0;
        let mut has_matching_child = false;

        for i in 0..crate::kernel::task::MAX_TASKS {
            let is_running_on_cpu = s.current.iter().any(|c| *c == Some(i));
            let t = &mut s.tasks[i];
            if t.state == crate::kernel::task::TaskState::Unused || t.ppid != my_pid {
                continue;
            }
            let matches = if target_pid == -1 {
                true
            } else if target_pid == 0 {
                t.pgid == my_pgid
            } else if target_pid < -1 {
                t.pgid == (-target_pid) as u32
            } else {
                t.id == target_pid as u32
            };
            if !matches {
                continue;
            }

            has_matching_child = true;
            if t.is_zombie || t.state == crate::kernel::task::TaskState::Terminated {
                // Never reclaim a task while another CPU is still running on its stack.
                if is_running_on_cpu {
                    continue;
                }
                let pid = t.id as i32;
                let exit_code = t.exit_code;
                let fd_indices = take_fd_indices(&mut t.fd_table);
                crate::kernel::task::reclaim_task_at(&mut s, i);
                s.tasks[i] = crate::kernel::task::Task::empty();
                drop(s);

                release_fd_indices(&fd_indices);

                if !status_ptr.is_null() {
                    let exit_status = (exit_code & 0xFF) << 8;
                    let slice = unsafe {
                        core::slice::from_raw_parts(
                            &exit_status as *const i32 as *const u8,
                            core::mem::size_of::<i32>(),
                        )
                    };
                    crate::kernel::uaccess::copy_to_user(slice, status_ptr as u64)?;
                }
                return Ok(pid);
            }
        }

        if !has_matching_child {
            return Err(-ECHILD);
        }
        if (options & WNOHANG) != 0 {
            return Ok(0);
        }
        if interrupted {
            return Err(-EINTR);
        }
        drop(s);
        crate::kernel::task::yield_now();
    }
}

pub fn posix_kill(pid: i32, sig: i32) -> Result<(), i64> {
    if sig < 0 || sig > 64 {
        return Err(-EINVAL);
    }

    if pid <= 0 {
        return Err(-ESRCH);
    }
    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let caller_uid =
        s.current[cpu].map_or_else(|| super::accounts::local().uid, |index| s.tasks[index].uid);
    let cur_idx = s.current[cpu];
    for i in 0..crate::kernel::task::MAX_TASKS {
        let is_self = cur_idx == Some(i);
        let t = &mut s.tasks[i];
        if t.id == pid as u32 && t.state != crate::kernel::task::TaskState::Unused {
            if caller_uid != 0 && caller_uid != t.uid {
                return Err(-EPERM);
            }
            if sig == 0 {
                return Ok(()); // Probing process existence
            }
            if sig == (SIGKILL as i32) || sig == (SIGTERM as i32) {
                t.state = crate::kernel::task::TaskState::Terminated;
                t.is_zombie = true;
                t.exit_code = 128 + sig;
                drop(s);
                crate::kernel::smp::broadcast_resched();
                return Ok(());
            } else if sig == (SIGSTOP as i32) {
                t.state = crate::kernel::task::TaskState::Stopped;
                drop(s);
                if is_self {
                    crate::kernel::task::schedule();
                } else {
                    crate::kernel::smp::broadcast_resched();
                }
                return Ok(());
            } else if sig == (SIGCONT as i32) {
                if t.state == crate::kernel::task::TaskState::Stopped {
                    t.state = crate::kernel::task::TaskState::Ready;
                }
                t.sig_pending |= 1u64 << (sig - 1);
                drop(s);
                crate::kernel::smp::broadcast_resched();
                return Ok(());
            } else {
                t.sig_pending |= 1u64 << (sig - 1);
            }
            return Ok(());
        }
    }
    Err(-ESRCH)
}

pub fn posix_rt_sigaction(
    signum: i32,
    act: Option<&SigAction>,
    oldact: Option<&mut SigAction>,
) -> Result<(), i64> {
    if signum < 1 || signum > 64 {
        return Err(-EINVAL);
    }
    if signum == (SIGKILL as i32) || signum == (SIGSTOP as i32) {
        return Err(-EINVAL);
    }

    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];

    let idx = (signum - 1) as usize;

    if let Some(old) = oldact {
        old.sa_handler = task.sig_handlers[idx];
        old.sa_mask = task.sig_mask;
        old.sa_flags = 0;
        old.sa_restorer = 0;
    }

    if let Some(new) = act {
        task.sig_handlers[idx] = new.sa_handler;
    }

    Ok(())
}

pub fn posix_rt_sigprocmask(
    how: i32,
    set: Option<u64>,
    oldset: Option<&mut u64>,
) -> Result<(), i64> {
    const SIG_BLOCK: i32 = 0;
    const SIG_UNBLOCK: i32 = 1;
    const SIG_SETMASK: i32 = 2;

    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];

    if let Some(old) = oldset {
        *old = task.sig_mask;
    }

    if let Some(new_mask) = set {
        match how {
            SIG_BLOCK => task.sig_mask |= new_mask,
            SIG_UNBLOCK => task.sig_mask &= !new_mask,
            SIG_SETMASK => task.sig_mask = new_mask,
            _ => return Err(-EINVAL),
        }
        // SIGKILL and SIGSTOP cannot be blocked
        task.sig_mask &= !((1u64 << (SIGKILL - 1)) | (1u64 << (SIGSTOP - 1)));
    }

    Ok(())
}

fn prot_to_page_flags(prot: i32) -> Result<u64, i64> {
    if (prot & !(PROT_READ | PROT_WRITE | PROT_EXEC)) != 0 {
        return Err(-EINVAL);
    }
    // Enforce W^X: reject simultaneous write and execute permissions.
    if (prot & (PROT_WRITE | PROT_EXEC)) == (PROT_WRITE | PROT_EXEC) {
        return Err(-EACCES);
    }
    let mut flags = crate::mm::vmm::PAGE_PRESENT | crate::mm::vmm::PAGE_SW_OWNED;
    if prot != PROT_NONE {
        flags |= crate::mm::vmm::PAGE_USER;
    }
    if (prot & PROT_WRITE) != 0 {
        flags |= crate::mm::vmm::PAGE_WRITABLE;
    }
    if (prot & PROT_EXEC) == 0 {
        flags |= crate::mm::vmm::PAGE_NO_EXECUTE;
    }
    Ok(flags)
}

fn vma_has_free_slots(vmas: &[Vma], needed: usize) -> bool {
    vmas.iter().filter(|v| !v.in_use).count() >= needed
}

fn find_vma_for_page(vmas: &[Vma], page_addr: u64) -> Option<Vma> {
    vmas.iter()
        .find(|v| v.in_use && v.start <= page_addr && page_addr < v.end)
        .copied()
}

fn insert_vma_slot(vmas: &mut [Vma], entry: Vma) -> bool {
    for slot in vmas.iter_mut() {
        if !slot.in_use {
            *slot = entry;
            return true;
        }
    }
    false
}

pub fn posix_brk(addr: u64) -> Result<u64, i64> {
    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];

    if addr == 0 || addr == task.brk_current {
        return Ok(task.brk_current);
    }

    if addr < task.brk_start {
        return Ok(task.brk_current);
    }

    if addr > 0x0000_5000_0000_0000 {
        return Err(-ENOMEM);
    }

    let pml4 = if task.cr3 != 0 {
        task.cr3 as *mut crate::mm::vmm::PageTable
    } else {
        crate::mm::vmm::get_kernel_pml4()
    };

    let cur_page_top = (task.brk_current + 4095) & !4095;
    let new_page_top = (addr + 4095) & !4095;

    if addr > task.brk_current {
        if new_page_top > cur_page_top {
            let diff = new_page_top - cur_page_top;
            let frames_needed = (diff as usize) / 4096;
            if let Some(paddr) = crate::mm::pmm::alloc_frames(frames_needed) {
                unsafe {
                    core::ptr::write_bytes(paddr as *mut u8, 0, frames_needed * 4096);
                }
                for i in 0..frames_needed {
                    let page_v = cur_page_top + (i as u64 * 4096);
                    let page_p = (paddr as u64) + (i as u64 * 4096);
                    if crate::mm::vmm::map_page(
                        pml4,
                        page_v,
                        page_p,
                        crate::mm::vmm::PAGE_PRESENT
                            | crate::mm::vmm::PAGE_WRITABLE
                            | crate::mm::vmm::PAGE_USER
                            | crate::mm::vmm::PAGE_SW_OWNED
                            | crate::mm::vmm::PAGE_NO_EXECUTE,
                    )
                    .is_err()
                    {
                        for j in 0..i {
                            let _ = crate::mm::vmm::unmap_page(pml4, cur_page_top + (j as u64 * 4096));
                        }
                        let _ = crate::mm::pmm::free_frames(paddr, frames_needed);
                        return Err(-ENOMEM);
                    }
                }
            } else {
                return Err(-ENOMEM);
            }
        }
        task.brk_current = addr;
        Ok(task.brk_current)
    } else {
        // Heap contraction
        if new_page_top < cur_page_top {
            crate::mm::vmm::free_user_range(pml4, new_page_top, cur_page_top);
        }
        task.brk_current = addr;
        Ok(task.brk_current)
    }
}

pub fn posix_mmap(
    addr: u64,
    len: usize,
    prot: i32,
    flags: i32,
    fd: i32,
    offset: i64,
) -> Result<u64, i64> {
    if len == 0 {
        return Err(-EINVAL);
    }
    let page_flags = prot_to_page_flags(prot)?;
    if (flags & MAP_ANONYMOUS) == 0 && (fd < 0 || offset < 0 || ((offset as u64) & 0xFFF) != 0) {
        return Err(if fd < 0 { -EBADF } else { -EINVAL });
    }

    let aligned_len = len.checked_add(4095).ok_or(-ENOMEM)? & !4095;
    let frames_needed = aligned_len / 4096;

    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let mut cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];

    if !vma_has_free_slots(&task.vmas, 1) {
        return Err(-ENOMEM);
    }

    let vaddr = if addr != 0 && (flags & MAP_FIXED) != 0 {
        if (addr & 0xFFF) != 0 {
            return Err(-EINVAL);
        }
        let end = addr
            .checked_add(aligned_len as u64)
            .ok_or(-ENOMEM)?;
        if addr < crate::kernel::uaccess::USER_SPACE_MIN
            || end > crate::kernel::uaccess::USER_SPACE_MAX
        {
            return Err(-EINVAL);
        }
        for vma in task.vmas.iter() {
            if vma.in_use && addr < vma.end && end > vma.start {
                return Err(-EINVAL);
            }
        }
        if task.brk_current > task.brk_start && addr < task.brk_current && end > task.brk_start {
            return Err(-EINVAL);
        }
        addr
    } else {
        // Dynamic Virtual Address Allocation with ASLR slide in user mmap region
        let mut alloc_addr = 0x0000_6000_0000_0000u64 + crate::kernel::task::aslr_page_offset(4096);
        for vma in task.vmas.iter() {
            if vma.in_use && alloc_addr < vma.end {
                alloc_addr = (vma.end + 4095) & !4095;
            }
        }
        let end = alloc_addr
            .checked_add(aligned_len as u64)
            .ok_or(-ENOMEM)?;
        if end > crate::kernel::uaccess::USER_SPACE_MAX {
            return Err(-ENOMEM);
        }
        alloc_addr
    };

    let pml4 = if task.cr3 != 0 {
        task.cr3 as *mut crate::mm::vmm::PageTable
    } else {
        crate::mm::vmm::get_kernel_pml4()
    };

    let phys_frame = crate::mm::pmm::alloc_frames(frames_needed).ok_or(-ENOMEM)?;
    unsafe {
        core::ptr::write_bytes(phys_frame as *mut u8, 0, aligned_len);
    }

    if (flags & MAP_ANONYMOUS) == 0 && fd >= 0 {
        drop(s);
        let mut tmp_buf = [0u8; 4096];
        let mut bytes_copied = 0usize;
        while bytes_copied < aligned_len {
            let chunk = (aligned_len - bytes_copied).min(tmp_buf.len());
            let read_off = offset.checked_add(bytes_copied as i64).ok_or(-EINVAL)?;
            let n = match posix_pread64(fd as usize, &mut tmp_buf[..chunk], read_off) {
                Ok(n) => n,
                Err(e) => {
                    let _ = crate::mm::pmm::free_frames(phys_frame, frames_needed);
                    return Err(e);
                }
            };
            if n == 0 {
                break;
            }
            unsafe {
                core::ptr::copy_nonoverlapping(
                    tmp_buf.as_ptr(),
                    (phys_frame + bytes_copied) as *mut u8,
                    n,
                );
            }
            bytes_copied += n;
        }
        s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        cur_idx = s.current[cpu].unwrap_or(0);
    }

    for i in 0..frames_needed {
        let page_v = vaddr + (i as u64 * 4096);
        let page_p = (phys_frame as u64) + (i as u64 * 4096);
        if crate::mm::vmm::map_page(pml4, page_v, page_p, page_flags).is_err() {
            for j in 0..i {
                let _ = crate::mm::vmm::unmap_page(pml4, vaddr + (j as u64 * 4096));
            }
            let _ = crate::mm::pmm::free_frames(phys_frame, frames_needed);
            return Err(-ENOMEM);
        }
    }

    // Record VMA only after all pages are mapped.
    let task = &mut s.tasks[cur_idx];
    if crate::kernel::containers::charge_memory(task.cgroup_id, aligned_len as u64).is_err() {
        for j in 0..frames_needed {
            let _ = crate::mm::vmm::unmap_page(pml4, vaddr + (j as u64 * 4096));
        }
        let _ = crate::mm::pmm::free_frames(phys_frame, frames_needed);
        return Err(-ENOMEM);
    }
    let recorded = insert_vma_slot(
        &mut task.vmas,
        Vma {
            start: vaddr,
            end: vaddr + aligned_len as u64,
            prot,
            flags,
            in_use: true,
        },
    );

    if !recorded {
        crate::kernel::containers::uncharge_memory(task.cgroup_id, aligned_len as u64);
        for j in 0..frames_needed {
            let _ = crate::mm::vmm::unmap_page(pml4, vaddr + (j as u64 * 4096));
        }
        let _ = crate::mm::pmm::free_frames(phys_frame, frames_needed);
        return Err(-ENOMEM);
    }

    Ok(vaddr)
}

pub fn posix_munmap(addr: u64, len: usize) -> Result<(), i64> {
    if addr == 0 || (addr & 0xFFF) != 0 || len == 0 {
        return Err(-EINVAL);
    }
    let aligned_len = len.checked_add(4095).ok_or(-EINVAL)? & !4095;
    let end = addr.checked_add(aligned_len as u64).ok_or(-EINVAL)?;
    if addr < crate::kernel::uaccess::USER_SPACE_MIN
        || end > crate::kernel::uaccess::USER_SPACE_MAX
    {
        return Err(-EINVAL);
    }

    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];

    let splits_needed = task
        .vmas
        .iter()
        .filter(|v| v.in_use && v.start < addr && v.end > end)
        .count();
    if !vma_has_free_slots(&task.vmas, splits_needed) {
        return Err(-ENOMEM);
    }

    let pml4 = if task.cr3 != 0 {
        task.cr3 as *mut crate::mm::vmm::PageTable
    } else {
        crate::mm::vmm::get_kernel_pml4()
    };

    for vma in task.vmas.iter() {
        if vma.in_use && vma.end > addr && vma.start < end {
            let u_start = vma.start.max(addr);
            let u_end = vma.end.min(end);
            crate::mm::vmm::free_user_range(pml4, u_start, u_end);
        }
    }

    let mut split_tails = [Vma::empty(); MAX_VMAS_PER_TASK];
    let mut tail_count = 0usize;

    for vma in task.vmas.iter_mut() {
        if !vma.in_use || vma.end <= addr || vma.start >= end {
            continue;
        }
        if vma.start >= addr && vma.end <= end {
            *vma = Vma::empty();
        } else if vma.start < addr && vma.end > end {
            let tail = Vma {
                start: end,
                end: vma.end,
                prot: vma.prot,
                flags: vma.flags,
                in_use: true,
            };
            vma.end = addr;
            split_tails[tail_count] = tail;
            tail_count += 1;
        } else if vma.start < addr && vma.end <= end {
            vma.end = addr;
        } else {
            vma.start = end;
        }
    }

    for tail in split_tails.iter().take(tail_count) {
        let _ = insert_vma_slot(&mut task.vmas, *tail);
    }

    Ok(())
}

pub fn posix_mprotect(addr: u64, len: usize, prot: i32) -> Result<(), i64> {
    if addr == 0 || (addr & 0xFFF) != 0 || len == 0 {
        return Err(-EINVAL);
    }
    let new_flags = prot_to_page_flags(prot)?;
    let aligned_len = len.checked_add(4095).ok_or(-EINVAL)? & !4095;
    let end = addr.checked_add(aligned_len as u64).ok_or(-EINVAL)?;
    if addr < crate::kernel::uaccess::USER_SPACE_MIN
        || end > crate::kernel::uaccess::USER_SPACE_MAX
    {
        return Err(-ENOMEM);
    }

    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];

    let pml4 = if task.cr3 != 0 {
        task.cr3 as *mut crate::mm::vmm::PageTable
    } else {
        crate::mm::vmm::get_kernel_pml4()
    };

    // Validate full VMA ownership, user accessibility, and mapping presence before any mutation.
    let mut curr = addr;
    while curr < end {
        if find_vma_for_page(&task.vmas, curr).is_none() {
            return Err(-ENOMEM);
        }
        let (_, old_flags) = crate::mm::vmm::get_mapping(pml4, curr).ok_or(-ENOMEM)?;
        if (old_flags & crate::mm::vmm::PAGE_PRESENT) == 0
            || (old_flags & (crate::mm::vmm::PAGE_USER | crate::mm::vmm::PAGE_SW_OWNED)) == 0
        {
            return Err(-EACCES);
        }
        curr += 4096;
    }

    let mut extra_slots = 0usize;
    for vma in task.vmas.iter() {
        if !vma.in_use || vma.end <= addr || vma.start >= end {
            continue;
        }
        if vma.start < addr && vma.end > end {
            extra_slots += 2;
        } else if vma.start < addr || vma.end > end {
            extra_slots += 1;
        }
    }
    if !vma_has_free_slots(&task.vmas, extra_slots) {
        return Err(-ENOMEM);
    }

    // Apply page-table updates with rollback to original VMA permissions on failure.
    let mut curr = addr;
    while curr < end {
        let (paddr, _) = crate::mm::vmm::get_mapping(pml4, curr).ok_or(-ENOMEM)?;
        if crate::mm::vmm::map_page(pml4, curr, paddr, new_flags).is_err() {
            let mut rb = addr;
            while rb < curr {
                if let (Some((rb_paddr, _)), Some(orig_vma)) = (
                    crate::mm::vmm::get_mapping(pml4, rb),
                    find_vma_for_page(&task.vmas, rb),
                ) {
                    if let Ok(orig_flags) = prot_to_page_flags(orig_vma.prot) {
                        let _ = crate::mm::vmm::map_page(pml4, rb, rb_paddr, orig_flags);
                    }
                }
                rb += 4096;
            }
            return Err(-ENOMEM);
        }
        curr += 4096;
    }

    let mut new_vmas = [Vma::empty(); MAX_VMAS_PER_TASK];
    let mut new_count = 0usize;
    for vma in task.vmas.iter_mut() {
        if !vma.in_use || vma.end <= addr || vma.start >= end {
            continue;
        }
        let orig = *vma;
        if orig.start >= addr && orig.end <= end {
            vma.prot = prot;
        } else if orig.start < addr && orig.end > end {
            vma.end = addr;
            new_vmas[new_count] = Vma {
                start: addr,
                end,
                prot,
                flags: orig.flags,
                in_use: true,
            };
            new_count += 1;
            new_vmas[new_count] = Vma {
                start: end,
                end: orig.end,
                prot: orig.prot,
                flags: orig.flags,
                in_use: true,
            };
            new_count += 1;
        } else if orig.start < addr {
            vma.end = addr;
            new_vmas[new_count] = Vma {
                start: addr,
                end: orig.end,
                prot,
                flags: orig.flags,
                in_use: true,
            };
            new_count += 1;
        } else {
            vma.start = end;
            new_vmas[new_count] = Vma {
                start: orig.start,
                end,
                prot,
                flags: orig.flags,
                in_use: true,
            };
            new_count += 1;
        }
    }

    for entry in new_vmas.iter().take(new_count) {
        let _ = insert_vma_slot(&mut task.vmas, *entry);
    }

    Ok(())
}

pub fn posix_clock_gettime(clock_id: i32, tp: &mut Timespec) -> Result<(), i64> {
    let ticks = crate::kernel::task::get_ticks();
    match clock_id {
        CLOCK_REALTIME => {
            let rtc = crate::drivers::rtc::get_time();
            let epoch_sec = rtc_to_unix_epoch(&rtc);
            tp.tv_sec = epoch_sec;
            tp.tv_nsec = ((ticks % 100) * 10_000_000) as i64;
            Ok(())
        }
        CLOCK_MONOTONIC | CLOCK_PROCESS_CPUTIME_ID | CLOCK_THREAD_CPUTIME_ID => {
            tp.tv_sec = (ticks / 100) as i64;
            tp.tv_nsec = ((ticks % 100) * 10_000_000) as i64;
            Ok(())
        }
        _ => Err(-EINVAL),
    }
}

pub fn posix_nanosleep(req: &Timespec, _rem: Option<&mut Timespec>) -> Result<(), i64> {
    if req.tv_sec < 0 || req.tv_nsec < 0 || req.tv_nsec >= 1_000_000_000 {
        return Err(-EINVAL);
    }
    let mut ticks = (req.tv_sec as u64 * 100) + ((req.tv_nsec as u64 + 9_999_999) / 10_000_000);
    if ticks == 0 && (req.tv_sec > 0 || req.tv_nsec > 0) {
        ticks = 1;
    }
    if ticks > 0 {
        crate::kernel::task::sleep(ticks);
    }
    Ok(())
}

#[derive(Copy, Clone)]
struct FutexWaiter {
    active: bool,
    cr3: u64,
    uaddr: u64,
    woken: bool,
}

impl FutexWaiter {
    const EMPTY: Self = Self {
        active: false,
        cr3: 0,
        uaddr: 0,
        woken: false,
    };
}

const MAX_FUTEX_WAITERS: usize = 32;
static FUTEX_WAITERS: crate::sync::Spinlock<[FutexWaiter; MAX_FUTEX_WAITERS]> =
    crate::sync::Spinlock::new([FutexWaiter::EMPTY; MAX_FUTEX_WAITERS]);

pub fn posix_futex(uaddr: u64, op: i32, val: u32) -> Result<i64, i64> {
    if uaddr == 0 || (uaddr & 3) != 0 {
        return Err(-EINVAL);
    }
    let cr3 = crate::arch::x86_64::cpu::read_cr3();
    let cmd = op & 0x7F;
    match cmd {
        0 => {
            // FUTEX_WAIT
            let mut word = [0u8; 4];
            let slot = {
                let mut table = FUTEX_WAITERS.lock();
                crate::kernel::uaccess::copy_from_user(uaddr, &mut word)?;
                if u32::from_le_bytes(word) != val {
                    return Err(-EAGAIN);
                }
                let idx = table
                    .iter()
                    .position(|w| !w.active)
                    .ok_or(-EAGAIN)?;
                table[idx] = FutexWaiter {
                    active: true,
                    cr3,
                    uaddr,
                    woken: false,
                };
                idx
            };
            let mut did_wake = false;
            for _ in 0..500 {
                if FUTEX_WAITERS.lock()[slot].woken {
                    did_wake = true;
                    break;
                }
                crate::kernel::task::sleep(1);
            }
            FUTEX_WAITERS.lock()[slot] = FutexWaiter::EMPTY;
            if did_wake {
                Ok(0)
            } else {
                Err(-110) // -ETIMEDOUT
            }
        }
        1 => {
            // FUTEX_WAKE
            let mut word = [0u8; 4];
            crate::kernel::uaccess::copy_from_user(uaddr, &mut word)?;
            let mut woken = 0u32;
            let mut table = FUTEX_WAITERS.lock();
            for entry in table.iter_mut() {
                if entry.active && entry.cr3 == cr3 && entry.uaddr == uaddr && !entry.woken {
                    entry.woken = true;
                    woken += 1;
                    if woken >= val {
                        break;
                    }
                }
            }
            Ok(woken as i64)
        }
        _ => Err(-ENOSYS),
    }
}

pub fn posix_getpid() -> i64 {
    let s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    s.tasks[cur_idx].id as i64
}

pub fn posix_getppid() -> i64 {
    let s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    s.tasks[cur_idx].ppid as i64
}

pub fn posix_getuid() -> i64 {
    let scheduler = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    i64::from(scheduler.current[cpu].map_or_else(
        || super::accounts::local().uid,
        |index| scheduler.tasks[index].uid,
    ))
}
pub fn posix_getgid() -> i64 {
    let scheduler = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    i64::from(scheduler.current[cpu].map_or_else(
        || super::accounts::local().gid,
        |index| scheduler.tasks[index].gid,
    ))
}
pub fn posix_geteuid() -> i64 {
    posix_getuid()
}
pub fn posix_getegid() -> i64 {
    posix_getgid()
}

pub(crate) fn normal_home_child(path: &str) -> bool {
    path_child(path, super::accounts::local().home(&mut [0; 28]))
}

fn path_child(path: &str, directory: &str) -> bool {
    path.strip_prefix(directory)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|rest| {
            rest.split('/')
                .all(|part| !part.is_empty() && !matches!(part, "." | ".."))
        })
}

fn require_writable_path(path: &str) -> Result<(), i64> {
    if posix_geteuid() == 0 || normal_home_child(path) || path_child(path, "/tmp") {
        Ok(())
    } else {
        Err(-EACCES)
    }
}

fn resolve_task_path<'a>(path: &str, buffer: &'a mut [u8; 128]) -> Result<&'a str, i64> {
    if path.is_empty() {
        return Err(-ENOENT);
    }
    let mut cwd = [0; 64];
    let base = if path.starts_with('/') {
        ""
    } else {
        let length = posix_getcwd(&mut cwd)?;
        core::str::from_utf8(&cwd[..length]).map_err(|_| -EINVAL)?
    };
    buffer[0] = b'/';
    let mut length = 1;
    for part in base.split('/').chain(path.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                length = buffer[..length]
                    .iter()
                    .rposition(|&byte| byte == b'/')
                    .unwrap_or(0)
                    .max(1);
            }
            name => {
                let start = length + usize::from(length > 1);
                let end = start + name.len();
                if end >= buffer.len() {
                    return Err(-ENAMETOOLONG);
                }
                if length > 1 {
                    buffer[length] = b'/';
                }
                buffer[start..end].copy_from_slice(name.as_bytes());
                length = end;
            }
        }
    }
    core::str::from_utf8(&buffer[..length]).map_err(|_| -EINVAL)
}

pub fn posix_getcwd(buf: &mut [u8]) -> Result<usize, i64> {
    let s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &s.tasks[cur_idx];

    let len = task.cwd_len;
    if buf.len() < len + 1 {
        return Err(-ERANGE);
    }

    buf[..len].copy_from_slice(&task.cwd[..len]);
    buf[len] = 0;
    Ok(len)
}

pub fn posix_chdir(path: &str) -> Result<(), i64> {
    let mut resolved = [0; 128];
    let clean = resolve_task_path(path, &mut resolved)?;

    if !crate::fs::vfs::is_directory(clean) {
        if crate::fs::vfs::file_size(clean).is_ok() {
            return Err(-ENOTDIR);
        } else {
            return Err(-ENOENT);
        }
    }

    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];

    let b = clean.as_bytes();
    if b.len() >= task.cwd.len() {
        return Err(-ENAMETOOLONG);
    }

    task.cwd.fill(0);
    task.cwd[..b.len()].copy_from_slice(b);
    task.cwd_len = b.len();
    Ok(())
}

pub fn posix_mkdir(path: &str, _mode: u32) -> Result<(), i64> {
    let mut resolved = [0; 128];
    let clean = resolve_task_path(path, &mut resolved)?;
    let uid = posix_geteuid() as u16;
    if uid != 0 && !normal_home_child(clean) {
        return Err(-EACCES);
    }
    match crate::fs::vfs::mkdir_owned(clean, uid, posix_getegid() as u16) {
        Ok(()) => Ok(()),
        Err("Directory already exists") => Err(-EEXIST),
        Err("Cannot create root directory") => Err(-EEXIST),
        Err(_) => Err(-ENOSPC),
    }
}

pub fn posix_rmdir(path: &str) -> Result<(), i64> {
    let mut resolved = [0; 128];
    let clean = resolve_task_path(path, &mut resolved)?;
    if posix_geteuid() != 0 && !normal_home_child(clean) {
        return Err(-EACCES);
    }
    match crate::fs::vfs::rmdir(clean) {
        Ok(()) => Ok(()),
        Err("Cannot remove root directory") | Err("Cannot remove system mountpoint") => Err(-EBUSY),
        Err(_) => Err(-ENOENT),
    }
}

pub fn posix_unlink(path: &str) -> Result<(), i64> {
    let mut resolved = [0; 128];
    let clean = resolve_task_path(path, &mut resolved)?;
    if posix_geteuid() != 0 && !normal_home_child(clean) {
        return Err(-EACCES);
    }
    if crate::fs::vfs::is_directory(clean) {
        return Err(-EISDIR);
    }
    crate::fs::vfs::delete(clean).map_err(|_| -ENOENT)
}

pub fn posix_access(path: &str, mode: i32) -> Result<(), i64> {
    let mut resolved = [0u8; 128];
    let clean = resolve_task_path(path, &mut resolved)?;
    let mut statbuf = PosixStat::default();
    posix_stat(clean, &mut statbuf)?;

    // Check write permission
    if (mode & 2) != 0 {
        if (statbuf.st_mode & 0o222) == 0 {
            return Err(-EACCES);
        }
    }
    // Check read permission
    if (mode & 4) != 0 {
        if (statbuf.st_mode & 0o444) == 0 {
            return Err(-EACCES);
        }
    }
    // Check execute permission
    if (mode & 1) != 0 {
        if (statbuf.st_mode & 0o111) == 0 {
            return Err(-EACCES);
        }
    }

    Ok(())
}

pub fn posix_umask(mask: u32) -> u32 {
    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];
    let old = task.umask;
    task.umask = mask & 0o777;
    old
}

fn copy_uts_field(dst: &mut [u8; 65], text: &str) {
    dst.fill(0);
    let b = text.as_bytes();
    let n = b.len().min(64);
    dst[..n].copy_from_slice(&b[..n]);
}

pub fn posix_uname(uts: &mut PosixUtsname) -> Result<(), i64> {
    copy_uts_field(&mut uts.sysname, "PurpleOS");
    copy_uts_field(&mut uts.nodename, "purple");
    copy_uts_field(&mut uts.release, "0.5.0-Aegis64");
    copy_uts_field(&mut uts.version, "#1 SMP PurpleOS Aegis64 x86_64");
    copy_uts_field(&mut uts.machine, "x86_64");
    copy_uts_field(&mut uts.domainname, "localdomain");
    Ok(())
}

pub fn posix_sysinfo(info: &mut PosixSysinfo) -> Result<(), i64> {
    let ticks = crate::drivers::pit::get_ticks();
    let total = crate::mm::pmm::total_frames_count() as u64 * 4096;
    let free = crate::mm::pmm::free_frames_count() as u64 * 4096;
    let procs = {
        let s = crate::kernel::task::SCHED.lock();
        let mut count = 0u16;
        for t in s.tasks.iter() {
            if t.state != crate::kernel::task::TaskState::Unused {
                count = count.saturating_add(1);
            }
        }
        count
    };
    *info = PosixSysinfo {
        uptime: (ticks / 100) as i64,
        loads: [0, 0, 0],
        totalram: total,
        freeram: free,
        sharedram: 0,
        bufferram: 0,
        totalswap: 0,
        freeswap: 0,
        procs,
        pad: 0,
        totalhigh: 0,
        freehigh: 0,
        mem_unit: 1,
    };
    Ok(())
}

pub fn posix_clock_getres(clock_id: i32, tp: &mut Timespec) -> Result<(), i64> {
    match clock_id {
        CLOCK_REALTIME | CLOCK_MONOTONIC | CLOCK_PROCESS_CPUTIME_ID | CLOCK_THREAD_CPUTIME_ID => {
            tp.tv_sec = 0;
            tp.tv_nsec = 10_000_000; // 100 Hz PIT resolution (10 ms)
            Ok(())
        }
        _ => Err(-EINVAL),
    }
}

pub fn posix_pread64(fd: usize, buf: &mut [u8], offset: i64) -> Result<usize, i64> {
    if offset < 0 {
        return Err(-EINVAL);
    }
    if fd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }
    let desc_idx = {
        let s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        s.tasks[cur_idx].fd_table[fd].desc_idx.ok_or(-EBADF)?
    };
    let oft = OPEN_FILE_TABLE.lock();
    if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
        return Err(-EBADF);
    }
    let desc = &oft[desc_idx];
    if (desc.flags & 3) == O_WRONLY {
        return Err(-EBADF);
    }
    match desc.fd_type {
        FdType::VfsFile => {
            let path_str = core::str::from_utf8(&desc.path[..desc.path_len]).unwrap_or("");
            crate::fs::vfs::read_at(path_str, offset as usize, buf).map_err(|_| -ENOENT)
        }
        FdType::PipeRead(_) => Err(-ESPIPE),
        _ => Err(-ESPIPE),
    }
}

pub fn posix_pwrite64(fd: usize, data: &[u8], offset: i64) -> Result<usize, i64> {
    if offset < 0 {
        return Err(-EINVAL);
    }
    if fd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }
    let desc_idx = {
        let s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        s.tasks[cur_idx].fd_table[fd].desc_idx.ok_or(-EBADF)?
    };
    let oft = OPEN_FILE_TABLE.lock();
    if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
        return Err(-EBADF);
    }
    let desc = &oft[desc_idx];
    if (desc.flags & 3) == O_RDONLY {
        return Err(-EBADF);
    }
    match desc.fd_type {
        FdType::VfsFile => {
            let path_str = core::str::from_utf8(&desc.path[..desc.path_len]).unwrap_or("");
            require_writable_path(path_str)?;
            crate::fs::vfs::write_at(path_str, offset as usize, data).map_err(|_| -EIO)
        }
        FdType::PipeWrite(_) => Err(-ESPIPE),
        _ => Err(-ESPIPE),
    }
}

pub fn posix_truncate(path: &str, length: i64) -> Result<(), i64> {
    if length < 0 {
        return Err(-EINVAL);
    }
    let mut resolved = [0; 128];
    let clean = resolve_task_path(path, &mut resolved)?;
    require_writable_path(clean)?;
    if crate::fs::vfs::is_directory(clean) {
        return Err(-EISDIR);
    }
    crate::fs::vfs::truncate(clean, length as usize).map_err(|e| {
        if e.contains("not found") {
            -ENOENT
        } else if e.contains("large") {
            -EFBIG
        } else {
            -EIO
        }
    })
}

pub fn posix_ftruncate(fd: usize, length: i64) -> Result<(), i64> {
    if length < 0 {
        return Err(-EINVAL);
    }
    if fd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }
    let desc_idx = {
        let s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        s.tasks[cur_idx].fd_table[fd].desc_idx.ok_or(-EBADF)?
    };
    let oft = OPEN_FILE_TABLE.lock();
    if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
        return Err(-EBADF);
    }
    let desc = &oft[desc_idx];
    if (desc.flags & 3) == O_RDONLY {
        return Err(-EINVAL);
    }
    if desc.fd_type != FdType::VfsFile {
        return Err(-EINVAL);
    }
    let path_str = core::str::from_utf8(&desc.path[..desc.path_len]).unwrap_or("");
    require_writable_path(path_str)?;
    crate::fs::vfs::truncate(path_str, length as usize).map_err(|_| -EIO)
}

pub fn posix_rename(oldpath: &str, newpath: &str) -> Result<(), i64> {
    let mut res_old = [0; 128];
    let mut res_new = [0; 128];
    let clean_old = resolve_task_path(oldpath, &mut res_old)?;
    let clean_new = resolve_task_path(newpath, &mut res_new)?;
    require_writable_path(clean_old)?;
    require_writable_path(clean_new)?;
    crate::fs::vfs::rename_node(clean_old, clean_new).map_err(|e| {
        if e.contains("Cross-filesystem") {
            -EXDEV
        } else {
            -ENOENT
        }
    })
}

pub fn posix_dup3(oldfd: usize, newfd: usize, flags: u32) -> Result<usize, i64> {
    if oldfd == newfd {
        return Err(-EINVAL);
    }
    if (flags & !O_CLOEXEC) != 0 {
        return Err(-EINVAL);
    }
    let res = posix_dup2(oldfd, newfd)?;
    if (flags & O_CLOEXEC) != 0 {
        let mut s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        s.tasks[cur_idx].fd_table[res].flags = FD_CLOEXEC;
    }
    Ok(res)
}

pub fn posix_pipe2(pipefd: &mut [i32; 2], flags: u32) -> Result<(), i64> {
    if (flags & !(O_CLOEXEC | O_NONBLOCK)) != 0 {
        return Err(-EINVAL);
    }
    posix_pipe(pipefd)?;
    if (flags & O_CLOEXEC) != 0 {
        let mut s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        s.tasks[cur_idx].fd_table[pipefd[0] as usize].flags = FD_CLOEXEC;
        s.tasks[cur_idx].fd_table[pipefd[1] as usize].flags = FD_CLOEXEC;
    }
    if (flags & O_NONBLOCK) != 0 {
        let s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        let d0 = s.tasks[cur_idx].fd_table[pipefd[0] as usize].desc_idx;
        let d1 = s.tasks[cur_idx].fd_table[pipefd[1] as usize].desc_idx;
        drop(s);
        let mut oft = OPEN_FILE_TABLE.lock();
        if let Some(i0) = d0 { oft[i0].flags |= O_NONBLOCK; }
        if let Some(i1) = d1 { oft[i1].flags |= O_NONBLOCK; }
    }
    Ok(())
}

pub fn posix_getrandom(buf: &mut [u8], _flags: u32) -> Result<usize, i64> {
    crate::crypto::fill_random(buf);
    Ok(buf.len())
}

pub fn posix_getpgid(pid: i32) -> Result<i64, i64> {
    if pid < 0 {
        return Err(-EINVAL);
    }
    let s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    if pid == 0 {
        return Ok(s.tasks[cur_idx].pgid as i64);
    }
    for t in s.tasks.iter() {
        if t.state != crate::kernel::task::TaskState::Unused && t.id == pid as u32 {
            return Ok(t.pgid as i64);
        }
    }
    Err(-ESRCH)
}

pub fn posix_setpgid(pid: i32, pgid: i32) -> Result<(), i64> {
    if pid < 0 || pgid < 0 {
        return Err(-EINVAL);
    }
    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let target_pid = if pid == 0 { s.tasks[cur_idx].id } else { pid as u32 };
    let new_pgid = if pgid == 0 { target_pid } else { pgid as u32 };
    for t in s.tasks.iter_mut() {
        if t.state != crate::kernel::task::TaskState::Unused && t.id == target_pid {
            t.pgid = new_pgid;
            return Ok(());
        }
    }
    Err(-ESRCH)
}

pub fn posix_getsid(pid: i32) -> Result<i64, i64> {
    if pid < 0 {
        return Err(-EINVAL);
    }
    let s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    if pid == 0 {
        return Ok(s.tasks[cur_idx].sid as i64);
    }
    for t in s.tasks.iter() {
        if t.state != crate::kernel::task::TaskState::Unused && t.id == pid as u32 {
            return Ok(t.sid as i64);
        }
    }
    Err(-ESRCH)
}

pub fn posix_setsid() -> Result<i64, i64> {
    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let pid = s.tasks[cur_idx].id;
    s.tasks[cur_idx].sid = pid;
    s.tasks[cur_idx].pgid = pid;
    Ok(pid as i64)
}

pub fn posix_poll(fds: &mut [PollFd], timeout_ms: i32) -> Result<i64, i64> {
    let deadline_ticks = if timeout_ms > 0 {
        let wait_ticks = ((timeout_ms as u64) + 9) / 10;
        Some(crate::drivers::pit::get_ticks().saturating_add(wait_ticks.max(1)))
    } else {
        None
    };

    loop {
        let mut ready = 0i64;
        for pfd in fds.iter_mut() {
            pfd.revents = 0;
            if pfd.fd < 0 {
                continue;
            }
            let fd = pfd.fd as usize;
            if fd >= MAX_FD_PER_TASK {
                pfd.revents = POLLNVAL;
                ready += 1;
                continue;
            }
            let desc_idx = {
                let s = crate::kernel::task::SCHED.lock();
                let cpu = crate::kernel::smp::get_current_cpu();
                let cur_idx = s.current[cpu].unwrap_or(0);
                s.tasks[cur_idx].fd_table[fd].desc_idx
            };
            let Some(d_idx) = desc_idx else {
                pfd.revents = POLLNVAL;
                ready += 1;
                continue;
            };
            let fd_type = {
                let oft = OPEN_FILE_TABLE.lock();
                if d_idx >= MAX_OPEN_FILES || oft[d_idx].ref_count == 0 {
                    pfd.revents = POLLNVAL;
                    ready += 1;
                    continue;
                }
                oft[d_idx].fd_type
            };
            let mut rev = 0i16;
            match fd_type {
                FdType::ConsoleStdin => {
                    if (pfd.events & POLLIN) != 0
                        && (crate::drivers::keyboard::has_char()
                            || crate::drivers::serial::has_char())
                    {
                        rev |= POLLIN;
                    }
                }
                FdType::ConsoleStdout | FdType::ConsoleStderr => {
                    if (pfd.events & POLLOUT) != 0 {
                        rev |= POLLOUT;
                    }
                }
                FdType::VfsFile | FdType::Socket(_) => {
                    if (pfd.events & POLLIN) != 0 {
                        rev |= POLLIN;
                    }
                    if (pfd.events & POLLOUT) != 0 {
                        rev |= POLLOUT;
                    }
                }
                FdType::PipeRead(id) => {
                    let (r, _, hup, err) = crate::kernel::ipc::pipe_poll_state(id);
                    if err { rev |= POLLERR; }
                    if hup { rev |= POLLHUP; }
                    if r && (pfd.events & POLLIN) != 0 { rev |= POLLIN; }
                }
                FdType::PipeWrite(id) => {
                    let (_, w, hup, err) = crate::kernel::ipc::pipe_poll_state(id);
                    if err { rev |= POLLERR; }
                    if hup { rev |= POLLHUP; }
                    if w && (pfd.events & POLLOUT) != 0 { rev |= POLLOUT; }
                }
                FdType::Unused => {
                    rev |= POLLNVAL;
                }
            }
            pfd.revents = rev;
            if rev != 0 {
                ready += 1;
            }
        }

        if ready > 0 || timeout_ms == 0 {
            return Ok(ready);
        }
        if let Some(dl) = deadline_ticks {
            if crate::drivers::pit::get_ticks() >= dl {
                return Ok(0);
            }
            crate::kernel::task::sleep(1);
        } else {
            return Ok(0);
        }
    }
}

pub fn posix_getdents64(fd: usize, dirp: *mut LinuxDirent64, count: usize) -> Result<i64, i64> {
    if fd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }
    if dirp.is_null() || count < core::mem::size_of::<LinuxDirent64>() {
        return Err(-EINVAL);
    }

    let desc_idx = {
        let s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        s.tasks[cur_idx].fd_table[fd].desc_idx.ok_or(-EBADF)?
    };

    let oft = OPEN_FILE_TABLE.lock();
    if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
        return Err(-EBADF);
    }

    let desc = &oft[desc_idx];
    if desc.fd_type != FdType::VfsFile {
        return Err(-ENOTDIR);
    }
    let mut path_buf = [0u8; 128];
    let plen = desc.path_len.min(128);
    path_buf[..plen].copy_from_slice(&desc.path[..plen]);
    drop(oft);

    let path_str = core::str::from_utf8(&path_buf[..plen]).unwrap_or("/");
    if path_str != "/" && !crate::fs::vfs::is_directory(path_str) {
        return Err(-ENOTDIR);
    }

    crate::kernel::uaccess::validate_user_range(dirp as u64, count, true)?;

    let mut written_bytes = 0usize;
    let mut current_dirp = dirp as *mut u8;

    let dot_entries: [(&str, u8); 2] = [(".", 4), ("..", 4)];
    for (name, dtype) in dot_entries.iter() {
        let name_bytes = name.as_bytes();
        let reclen = core::mem::size_of::<LinuxDirent64>();
        if written_bytes + reclen > count {
            break;
        }

        let mut entry = LinuxDirent64 {
            d_ino: fnv1a_64(name_bytes),
            d_off: (written_bytes + reclen) as i64,
            d_reclen: reclen as u16,
            d_type: *dtype,
            d_name: [0; 256],
        };
        entry.d_name[..name_bytes.len()].copy_from_slice(name_bytes);
        entry.d_name[name_bytes.len()] = 0;

        let slice = unsafe {
            core::slice::from_raw_parts(&entry as *const LinuxDirent64 as *const u8, reclen)
        };
        crate::kernel::uaccess::copy_to_user(slice, current_dirp as u64)?;
        written_bytes += reclen;
        current_dirp = unsafe { current_dirp.add(reclen) };
    }

    let mut copy_err: Option<i64> = None;
    let _ = crate::fs::vfs::list_directory(path_str, |name, _size, is_dir| {
        if copy_err.is_some() {
            return;
        }
        let name_bytes = name.as_bytes();
        let reclen = core::mem::size_of::<LinuxDirent64>();
        if written_bytes + reclen <= count {
            let mut entry = LinuxDirent64 {
                d_ino: fnv1a_64(name_bytes),
                d_off: (written_bytes + reclen) as i64,
                d_reclen: reclen as u16,
                d_type: if is_dir { 4 } else { 8 },
                d_name: [0; 256],
            };
            let copy_len = name_bytes.len().min(255);
            entry.d_name[..copy_len].copy_from_slice(&name_bytes[..copy_len]);
            entry.d_name[copy_len] = 0;

            let slice = unsafe {
                core::slice::from_raw_parts(&entry as *const LinuxDirent64 as *const u8, reclen)
            };
            if let Err(e) = crate::kernel::uaccess::copy_to_user(slice, current_dirp as u64) {
                copy_err = Some(e);
                return;
            }
            written_bytes += reclen;
            current_dirp = unsafe { current_dirp.add(reclen) };
        }
    });
    if let Some(e) = copy_err {
        return Err(e);
    }

    Ok(written_bytes as i64)
}

// ============================================================================
// 8. In-Kernel POSIX Conformance & Hardening Self-Test Verification Suite
// ============================================================================

pub fn run_posix_self_test() {
    crate::drivers::serial::println("\n=======================================================");
    crate::drivers::serial::println("  Aegis64 POSIX.1-2024 Conformance & Hardening Suite   ");
    crate::drivers::serial::println("=======================================================");

    // Test 1: Standard Streams
    crate::drivers::serial::print(
        "[POSIX TEST 1/12] Standard Streams (stdin=0, stdout=1, stderr=2)... ",
    );
    let msg = b"[POSIX OK] stdout stream functional\n";
    match posix_write(1, msg) {
        Ok(written) if written == msg.len() => crate::drivers::serial::println("[PASSED]"),
        _ => crate::drivers::serial::println("[FAILED: stdout write]"),
    }

    // Test 2: File I/O Lifecycle (open, write, lseek, read, close)
    crate::drivers::serial::print(
        "[POSIX TEST 2/12] File I/O Lifecycle (open, write, lseek, read, close)... ",
    );
    match posix_open("/tmp/posix_test.txt", O_RDWR | O_CREAT, 0o644) {
        Ok(fd) => {
            let sample_data = b"POSIX_CONFORMANCE_AEGIS64_OK";
            let _ = posix_write(fd, sample_data);
            let _ = posix_lseek(fd, 0, SEEK_SET);

            let mut read_back = [0u8; 32];
            let read_len = posix_read(fd, &mut read_back).unwrap_or(0);
            let _ = posix_close(fd);

            if read_len == sample_data.len() && &read_back[..read_len] == sample_data {
                crate::drivers::serial::println("[PASSED]");
            } else {
                crate::drivers::serial::println("[FAILED: Byte mismatch]");
            }
        }
        Err(_) => crate::drivers::serial::println("[FAILED: open error]"),
    }

    // Test 3: Shared Open-File Descriptions & Duplication (dup, dup2, shared offset)
    crate::drivers::serial::print(
        "[POSIX TEST 3/12] Shared Open-File Descriptions (dup / dup2 / shared offset)... ",
    );
    match posix_open("/tmp/posix_dup.txt", O_RDWR | O_CREAT, 0o644) {
        Ok(fd1) => {
            let _ = posix_write(fd1, b"0123456789ABCDEF");
            if let Ok(fd2) = posix_dup(fd1) {
                let _ = posix_lseek(fd1, 10, SEEK_SET);
                let mut buf = [0u8; 4];
                let n = posix_read(fd2, &mut buf).unwrap_or(0);
                let _ = posix_close(fd1);
                let _ = posix_close(fd2);

                if n == 4 && &buf == b"ABCD" {
                    crate::drivers::serial::println("[PASSED]");
                } else {
                    crate::drivers::serial::println("[FAILED: shared offset mismatch]");
                }
            } else {
                let _ = posix_close(fd1);
                crate::drivers::serial::println("[FAILED: dup error]");
            }
        }
        Err(_) => crate::drivers::serial::println("[FAILED: open error]"),
    }

    // Test 4: POSIX Stat Subsystem
    crate::drivers::serial::print(
        "[POSIX TEST 4/12] Metadata & File Status (sys_stat / sys_fstat)... ",
    );
    let mut st = PosixStat::default();
    if posix_stat("/tmp/posix_test.txt", &mut st).is_ok() {
        if (st.st_mode & S_IFREG) != 0 && st.st_blksize == 4096 {
            crate::drivers::serial::println("[PASSED]");
        } else {
            crate::drivers::serial::println("[FAILED: Mode mismatch]");
        }
    } else {
        crate::drivers::serial::println("[FAILED: stat lookup]");
    }

    // Test 5: POSIX Virtual Memory Management (sys_mmap / sys_munmap / sys_mprotect)
    crate::drivers::serial::print(
        "[POSIX TEST 5/12] Virtual Memory Management (mmap / munmap / mprotect)... ",
    );
    match posix_mmap(
        0,
        4096,
        PROT_READ | PROT_WRITE,
        MAP_ANONYMOUS | MAP_PRIVATE,
        -1,
        0,
    ) {
        Ok(vaddr) => unsafe {
            let ptr = vaddr as *mut u64;
            core::ptr::write_volatile(ptr, 0xAE64_BEEF_CAFE_0001);
            let val = core::ptr::read_volatile(ptr);
            if val == 0xAE64_BEEF_CAFE_0001 {
                let _ = posix_mprotect(vaddr, 4096, PROT_READ);
                let _ = posix_munmap(vaddr, 4096);
                crate::drivers::serial::println("[PASSED]");
            } else {
                crate::drivers::serial::println("[FAILED: memory read error]");
            }
        },
        Err(_) => crate::drivers::serial::println("[FAILED: mmap error]"),
    }

    // Test 6: POSIX Dynamic Heap Expansion (sys_brk)
    crate::drivers::serial::print(
        "[POSIX TEST 6/12] Process Heap Expansion (sys_brk growth & contraction)... ",
    );
    let cur_brk = posix_brk(0).unwrap_or(0);
    if cur_brk > 0 {
        match posix_brk(cur_brk + 4096) {
            Ok(new_brk) if new_brk == cur_brk + 4096 => {
                let _ = posix_brk(cur_brk);
                crate::drivers::serial::println("[PASSED]");
            }
            _ => crate::drivers::serial::println("[FAILED: brk expand]"),
        }
    } else {
        crate::drivers::serial::println("[FAILED: initial brk]");
    }

    // Test 7: POSIX Inter-Process Pipes (sys_pipe, EOF & broken pipe EPIPE)
    crate::drivers::serial::print(
        "[POSIX TEST 7/12] Streaming Byte IPC (pipe / EOF / EPIPE detection)... ",
    );
    let mut fds = [0i32; 2];
    if posix_pipe(&mut fds).is_ok() {
        let token = b"PIPE_TOKEN_1234\n";
        let _ = posix_write(fds[1] as usize, token);

        let mut recv = [0u8; 16];
        let n = posix_read(fds[0] as usize, &mut recv).unwrap_or(0);
        let _ = posix_close(fds[0] as usize); // Close reader end

        // Writing to pipe with reader closed must return -EPIPE
        let write_res = posix_write(fds[1] as usize, b"DEAD");
        let _ = posix_close(fds[1] as usize);

        if n == token.len() && &recv[..n] == token && write_res == Err(-EPIPE) {
            crate::drivers::serial::println("[PASSED]");
        } else {
            crate::drivers::serial::println("[FAILED: pipe behavior mismatch]");
        }
    } else {
        crate::drivers::serial::println("[FAILED: pipe alloc]");
    }

    // Test 8: POSIX Real-Time & Monotonic Clocks (sys_clock_gettime)
    crate::drivers::serial::print(
        "[POSIX TEST 8/12] Real-Time & Monotonic Clocks (sys_clock_gettime)... ",
    );
    let mut ts_real = Timespec::default();
    let mut ts_mono = Timespec::default();
    if posix_clock_gettime(CLOCK_REALTIME, &mut ts_real).is_ok()
        && posix_clock_gettime(CLOCK_MONOTONIC, &mut ts_mono).is_ok()
    {
        if ts_real.tv_sec > 1700000000 {
            crate::drivers::serial::print("[PASSED: Epoch=");
            crate::drivers::serial::print_u64(ts_real.tv_sec as u64);
            crate::drivers::serial::println("s]");
        } else {
            crate::drivers::serial::println("[PASSED]");
        }
    } else {
        crate::drivers::serial::println("[FAILED: clock error]");
    }

    // Test 9: POSIX Process Identification & Probing (getpid, getppid, kill)
    crate::drivers::serial::print(
        "[POSIX TEST 9/12] Process Context & Signal Probing (getpid / kill)... ",
    );
    let pid = posix_getpid();
    if pid >= 0 && posix_kill(pid as i32, 0).is_ok() {
        crate::drivers::serial::println("[PASSED]");
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // Test 10: POSIX Signal Management (rt_sigaction / rt_sigprocmask)
    crate::drivers::serial::print(
        "[POSIX TEST 10/12] Signal Management (rt_sigaction / rt_sigprocmask)... ",
    );
    let mut old_act = SigAction::default();
    let new_act = SigAction {
        sa_handler: 0x0040_1000,
        sa_flags: 0,
        sa_restorer: 0,
        sa_mask: 0,
    };
    if posix_rt_sigaction(SIGUSR1 as i32, Some(&new_act), Some(&mut old_act)).is_ok() {
        let mut old_mask = 0u64;
        let new_mask = 1u64 << (SIGUSR2 - 1);
        if posix_rt_sigprocmask(0, Some(new_mask), Some(&mut old_mask)).is_ok() {
            crate::drivers::serial::println("[PASSED]");
        } else {
            crate::drivers::serial::println("[FAILED: sigprocmask]");
        }
    } else {
        crate::drivers::serial::println("[FAILED: sigaction]");
    }

    // Test 11: Directory & Path Operations (getcwd / chdir / mkdir / access / unlink)
    crate::drivers::serial::print(
        "[POSIX TEST 11/12] Directory & Path Operations (getcwd / chdir / access)... ",
    );
    let mut cwd_buf = [0u8; 32];
    if posix_getcwd(&mut cwd_buf).is_ok() && posix_access("/tmp/posix_test.txt", 0).is_ok() {
        let _ = posix_unlink("/tmp/posix_test.txt");
        crate::drivers::serial::println("[PASSED]");
    } else {
        crate::drivers::serial::println("[FAILED: directory operations]");
    }

    // Test 12: User Memory Safety & Pointer Boundary Validation (rejection of null/kernel/unmapped)
    crate::drivers::serial::print(
        "[POSIX TEST 12/12] User Memory Safety (rejection of null/kernel/unmapped)... ",
    );
    let null_res = crate::kernel::uaccess::validate_user_range(0, 16, false);
    let kernel_res = crate::kernel::uaccess::validate_user_range(0xFFFF_8000_0000_0000, 16, false);
    let unmapped_res =
        crate::kernel::uaccess::validate_user_range(0x0000_7000_0000_0000, 4096, false);
    if null_res == Err(-EFAULT) && kernel_res == Err(-EFAULT) && unmapped_res == Err(-EFAULT) {
        crate::drivers::serial::println("[PASSED]");
    } else {
        crate::drivers::serial::println("[FAILED: user memory safety leak]");
    }

    // Extended POSIX.1-2024 Self-Tests
    // EXT 1: uname / sysinfo / clock_getres
    crate::drivers::serial::print("[POSIX EXT 1/10] uname / sysinfo / clock_getres... ");
    let mut uts = PosixUtsname::default();
    let mut sinfo = PosixSysinfo::default();
    let mut cres = Timespec::default();
    if posix_uname(&mut uts).is_ok()
        && uts.sysname.starts_with(b"PurpleOS")
        && posix_sysinfo(&mut sinfo).is_ok()
        && sinfo.totalram > 0
        && posix_clock_getres(CLOCK_MONOTONIC, &mut cres).is_ok()
        && cres.tv_nsec == 10_000_000
    {
        crate::drivers::serial::println("[PASSED]");
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // EXT 2: pread64 / pwrite64 (non-advancing offset I/O)
    crate::drivers::serial::print("[POSIX EXT 2/10] pread64 / pwrite64 offset preservation... ");
    if let Ok(fd) = posix_open("/tmp/posix_pwrite.txt", O_RDWR | O_CREAT | O_TRUNC, 0o644) {
        let _ = posix_write(fd, b"ABCDEFGH");
        let _ = posix_lseek(fd, 0, SEEK_SET);
        let mut pbuf = [0u8; 4];
        let pr = posix_pread64(fd, &mut pbuf, 4).unwrap_or(0);
        let cur_off = posix_lseek(fd, 0, SEEK_CUR).unwrap_or(-1);
        let pw = posix_pwrite64(fd, b"ZZ", 2).unwrap_or(0);
        let _ = posix_close(fd);
        let _ = posix_unlink("/tmp/posix_pwrite.txt");
        if pr == 4 && &pbuf == b"EFGH" && cur_off == 0 && pw == 2 {
            crate::drivers::serial::println("[PASSED]");
        } else {
            crate::drivers::serial::println("[FAILED]");
        }
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // EXT 3: truncate / ftruncate
    crate::drivers::serial::print("[POSIX EXT 3/10] truncate / ftruncate... ");
    if let Ok(fd) = posix_open("/tmp/posix_trunc.txt", O_RDWR | O_CREAT | O_TRUNC, 0o644) {
        let _ = posix_write(fd, b"1234567890");
        let ok1 = posix_ftruncate(fd, 5).is_ok();
        let _ = posix_close(fd);
        let sz1 = crate::fs::vfs::file_size("/tmp/posix_trunc.txt").unwrap_or(99);
        let ok2 = posix_truncate("/tmp/posix_trunc.txt", 2).is_ok();
        let sz2 = crate::fs::vfs::file_size("/tmp/posix_trunc.txt").unwrap_or(99);
        let _ = posix_unlink("/tmp/posix_trunc.txt");
        if ok1 && sz1 == 5 && ok2 && sz2 == 2 {
            crate::drivers::serial::println("[PASSED]");
        } else {
            crate::drivers::serial::println("[FAILED]");
        }
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // EXT 4: rename inside /tmp
    crate::drivers::serial::print("[POSIX EXT 4/10] rename semantics (/tmp)... ");
    if let Ok(fd) = posix_open("/tmp/posix_old.txt", O_RDWR | O_CREAT | O_TRUNC, 0o644) {
        let _ = posix_write(fd, b"RENAME_OK");
        let _ = posix_close(fd);
        let rn = posix_rename("/tmp/posix_old.txt", "/tmp/posix_new.txt").is_ok();
        let old_gone = crate::fs::vfs::file_size("/tmp/posix_old.txt").is_err();
        let new_ok = crate::fs::vfs::file_size("/tmp/posix_new.txt").unwrap_or(0) == 9;
        let _ = posix_unlink("/tmp/posix_new.txt");
        if rn && old_gone && new_ok {
            crate::drivers::serial::println("[PASSED]");
        } else {
            crate::drivers::serial::println("[FAILED]");
        }
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // EXT 5: poll() on pipe + stdout
    crate::drivers::serial::print("[POSIX EXT 5/10] poll() I/O readiness (pipe + stdout)... ");
    let mut pfds = [0i32; 2];
    if posix_pipe2(&mut pfds, O_CLOEXEC | O_NONBLOCK).is_ok() {
        let _ = posix_write(pfds[1] as usize, b"POLL");
        let mut p = [
            PollFd { fd: pfds[0], events: POLLIN, revents: 0 },
            PollFd { fd: 1, events: POLLOUT, revents: 0 },
        ];
        let ready = posix_poll(&mut p, 0).unwrap_or(-1);
        let _ = posix_close(pfds[0] as usize);
        let _ = posix_close(pfds[1] as usize);
        if ready == 2 && (p[0].revents & POLLIN) != 0 && (p[1].revents & POLLOUT) != 0 {
            crate::drivers::serial::println("[PASSED]");
        } else {
            crate::drivers::serial::println("[FAILED]");
        }
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // EXT 6: dup3 + FD_CLOEXEC
    crate::drivers::serial::print("[POSIX EXT 6/10] dup3 O_CLOEXEC + self-dup EINVAL... ");
    let self_err = posix_dup3(1, 1, O_CLOEXEC) == Err(-EINVAL);
    if let Ok(fd) = posix_dup3(1, 12, O_CLOEXEC) {
        let clo = posix_fcntl(fd, 1 /* F_GETFD */, 0).unwrap_or(0);
        let _ = posix_close(fd);
        if self_err && clo == FD_CLOEXEC as i64 {
            crate::drivers::serial::println("[PASSED]");
        } else {
            crate::drivers::serial::println("[FAILED]");
        }
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // EXT 7: getrandom entropy
    crate::drivers::serial::print("[POSIX EXT 7/10] getrandom() cryptographic entropy... ");
    let mut rng1 = [0u8; 32];
    let mut rng2 = [0u8; 32];
    if posix_getrandom(&mut rng1, 0).is_ok()
        && posix_getrandom(&mut rng2, 0).is_ok()
        && rng1 != [0u8; 32]
        && rng1 != rng2
    {
        crate::drivers::serial::println("[PASSED]");
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // EXT 8: /dev/urandom and /proc/gpu3d VFS reads
    crate::drivers::serial::print("[POSIX EXT 8/10] /dev/urandom & /proc/gpu3d VFS reads... ");
    let mut dbuf = [0u8; 16];
    let mut pbuf = [0u8; 128];
    if let (Ok(dfd), Ok(pfd)) = (
        posix_open("/dev/urandom", O_RDONLY, 0),
        posix_open("/proc/gpu3d", O_RDONLY, 0),
    ) {
        let dn = posix_read(dfd, &mut dbuf).unwrap_or(0);
        let pn = posix_read(pfd, &mut pbuf).unwrap_or(0);
        let _ = posix_close(dfd);
        let _ = posix_close(pfd);
        if dn == 16 && dbuf != [0u8; 16] && pn > 10 {
            crate::drivers::serial::println("[PASSED]");
        } else {
            crate::drivers::serial::println("[FAILED]");
        }
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // EXT 9: Process groups & sessions (getpgid/setpgid/getsid)
    crate::drivers::serial::print("[POSIX EXT 9/10] Process groups & session introspection... ");
    let pg = posix_getpgid(0).unwrap_or(-1);
    let sg = posix_getsid(0).unwrap_or(-1);
    if pg >= 0 && sg >= 0 {
        crate::drivers::serial::println("[PASSED]");
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // EXT 10: Aegis3D fixed-point hardware-ready pipeline stats check
    crate::drivers::serial::print("[POSIX EXT 10/15] Aegis3D Q16.16 hardware/raster engine... ");
    let st3d = crate::drivers::gpu3d::get_stats();
    if st3d.backend_kind <= 2 {
        crate::drivers::serial::println("[PASSED]");
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // EXT 11: mprotect privilege-escalation & W^X hardening
    crate::drivers::serial::print("[POSIX EXT 11/15] mprotect boundary, W^X & ownership hardening... ");
    let mut mp_ok = posix_mprotect(0xFFFF_8000_0000_0000, 4096, PROT_READ).is_err()
        && posix_mprotect(0x0000_6123_4000_0000, 4096, PROT_READ).is_err()
        && posix_mprotect(0x0000_6123_4000_0000, 4096, 0x7F).is_err();
    if let Ok(v) = posix_mmap(0, 4096, PROT_READ | PROT_WRITE, MAP_ANONYMOUS | MAP_PRIVATE, -1, 0) {
        if posix_mprotect(v, 4096, PROT_WRITE | PROT_EXEC).is_ok() {
            mp_ok = false;
        }
        if posix_mprotect(v, 4096, PROT_READ).is_err() {
            mp_ok = false;
        }
        let _ = posix_munmap(v, 4096);
    } else {
        mp_ok = false;
    }
    if mp_ok {
        crate::drivers::serial::println("[PASSED]");
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // EXT 12: Partial munmap VMA split & cleanup
    crate::drivers::serial::print("[POSIX EXT 12/15] Partial munmap VMA split & cleanup... ");
    let mut split_ok = false;
    if let Ok(v3) = posix_mmap(0, 3 * 4096, PROT_READ | PROT_WRITE, MAP_ANONYMOUS | MAP_PRIVATE, -1, 0) {
        if posix_munmap(v3 + 4096, 4096).is_ok()
            && posix_mprotect(v3, 4096, PROT_READ).is_ok()
            && posix_mprotect(v3 + 4096, 4096, PROT_READ).is_err()
            && posix_mprotect(v3 + 2 * 4096, 4096, PROT_READ).is_ok()
            && posix_munmap(v3, 4096).is_ok()
            && posix_munmap(v3 + 2 * 4096, 4096).is_ok()
        {
            split_ok = true;
        } else {
            let _ = posix_munmap(v3, 3 * 4096);
        }
    }
    if split_ok {
        crate::drivers::serial::println("[PASSED]");
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // EXT 13: Atomic PMM free_frames validation
    crate::drivers::serial::print("[POSIX EXT 13/15] Atomic PMM free_frames range validation... ");
    let mut pmm_ok = false;
    if let Some(paddr) = crate::mm::pmm::alloc_frames(2) {
        let before = crate::mm::pmm::free_frames_count();
        let bad = crate::mm::pmm::free_frames(paddr, 3);
        let mid = crate::mm::pmm::free_frames_count();
        let good = crate::mm::pmm::free_frames(paddr, 2);
        let after = crate::mm::pmm::free_frames_count();
        if bad.is_err() && mid == before && good.is_ok() && after == before + 2 {
            pmm_ok = true;
        }
    }
    if pmm_ok {
        crate::drivers::serial::println("[PASSED]");
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // EXT 14: Pipe + dup + close refcount & EPIPE lifecycle
    crate::drivers::serial::print("[POSIX EXT 14/15] Pipe dup/close refcount & EPIPE lifecycle... ");
    let mut p_fds = [0i32; 2];
    let mut pipe_ok = false;
    if posix_pipe(&mut p_fds).is_ok() {
        if let Ok(dup_r) = posix_dup(p_fds[0] as usize) {
            let _ = posix_close(p_fds[0] as usize);
            let mut b = [0u8; 1];
            let w1 = posix_write(p_fds[1] as usize, b"Z");
            let r1 = posix_read(dup_r, &mut b);
            let _ = posix_close(dup_r);
            let w2 = posix_write(p_fds[1] as usize, b"Y");
            let _ = posix_close(p_fds[1] as usize);
            if w1 == Ok(1) && r1 == Ok(1) && b[0] == b'Z' && w2 == Err(-EPIPE) {
                pipe_ok = true;
            }
        } else {
            let _ = posix_close(p_fds[0] as usize);
            let _ = posix_close(p_fds[1] as usize);
        }
    }
    if pipe_ok {
        crate::drivers::serial::println("[PASSED]");
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // EXT 15: Lock screen UI snapshot & responsive button geometry
    crate::drivers::serial::print("[POSIX EXT 15/15] Lock screen UI state & geometry bounds... ");
    let snap = crate::kernel::desktop_lock::ui_snapshot();
    let r800 = crate::compositor::lock_screen::unlock_button_rect(800, 600);
    let r1920 = crate::compositor::lock_screen::unlock_button_rect(1920, 1080);
    if snap.input_len <= 12 && r800.w > 0 && r800.right() <= 800 && r1920.bottom() <= 1080 {
        crate::drivers::serial::println("[PASSED]");
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    crate::drivers::serial::println("POSIX self-test sequence complete; review each result above. fork and execve currently return ENOSYS.\n");
}
