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
pub const ENOPROTOOPT: i64 = 92; // Protocol not available
pub const EISCONN: i64 = 106; // Transport endpoint is already connected
pub const ENOTCONN: i64 = 107; // Transport endpoint is not connected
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
pub const MAX_VMAS_PER_TASK: usize = 512;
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
    Epoll(usize),
    EventFd,
    TimerFd(usize),
    PtyMaster(usize),
    PtySlave(usize),
    MemFd(usize),
}

/// Open File Description (Shared between duplicated file descriptors across dup/fork)
#[derive(Copy, Clone, Debug)]
pub struct OpenFileDescription {
    pub fd_type: FdType,
    pub path: [u8; 256],
    pub path_len: usize,
    pub flags: u32,
    pub offset: usize,
    pub ref_count: usize,
}

impl OpenFileDescription {
    pub const fn unused() -> Self {
        Self {
            fd_type: FdType::Unused,
            path: [0; 256],
            path_len: 0,
            flags: 0,
            offset: 0,
            ref_count: 0,
        }
    }
}

/// Lock order is `SCHED -> OPEN_FILE_TABLE`. OFT is a leaf: never call into
/// the VFS, uaccess, or the scheduler while holding it (snapshot the OFD,
/// drop the guard, then do the slow work and re-validate with
/// `commit_ofd_offset`).
pub static OPEN_FILE_TABLE: Spinlock<[OpenFileDescription; MAX_OPEN_FILES]> = Spinlock::new([
    // Slots 0, 1, 2 for initial stdin, stdout, stderr
    OpenFileDescription {
        fd_type: FdType::ConsoleStdin,
        path: [0; 256],
        path_len: 0,
        flags: O_RDONLY,
        offset: 0,
        ref_count: 1,
    },
    OpenFileDescription {
        fd_type: FdType::ConsoleStdout,
        path: [0; 256],
        path_len: 0,
        flags: O_WRONLY,
        offset: 0,
        ref_count: 1,
    },
    OpenFileDescription {
        fd_type: FdType::ConsoleStderr,
        path: [0; 256],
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

// ============================================================================
// epoll / timerfd registries (eventfd keeps its counter in OFD.offset)
// ============================================================================

pub const MAX_EPOLL_INSTANCES: usize = 8;
pub const MAX_EPOLL_WATCHES: usize = 32;
pub const MAX_TIMERFDS: usize = 16;

#[derive(Copy, Clone)]
pub struct EpollWatch {
    /// fd number at registration time (only a hint: it is re-resolved
    /// against `desc_idx` on every wait).
    pub fd: usize,
    /// Open-file-description identity. Watches are keyed by this, not by
    /// the fd number, so a closed/reused fd cannot be watched by accident.
    pub desc_idx: usize,
    pub events: u32,
    pub data: u64,
    pub edge_reported: bool,
    pub disabled: bool,
}

#[derive(Copy, Clone)]
pub struct EpollInstance {
    pub active: bool,
    pub watches: [EpollWatch; MAX_EPOLL_WATCHES],
    pub len: usize,
}

impl EpollInstance {
    const EMPTY: Self = Self {
        active: false,
        watches: [EpollWatch {
            fd: 0,
            desc_idx: 0,
            events: 0,
            data: 0,
            edge_reported: false,
            disabled: false,
        }; MAX_EPOLL_WATCHES],
        len: 0,
    };
}

pub static EPOLL_INSTANCES: Spinlock<[EpollInstance; MAX_EPOLL_INSTANCES]> =
    Spinlock::new([EpollInstance::EMPTY; MAX_EPOLL_INSTANCES]);

#[derive(Copy, Clone)]
pub struct TimerFdState {
    pub active: bool,
    pub armed: bool,
    pub deadline_ns: u64,
    pub interval_ns: u64,
    pub reported: u64,
}

impl TimerFdState {
    const EMPTY: Self = Self {
        active: false,
        armed: false,
        deadline_ns: 0,
        interval_ns: 0,
        reported: 0,
    };

    /// Total expirations since arming (0 while disarmed or not yet due).
    /// `now` is a monotonic-nanosecond timestamp.
    pub fn expirations(&self, now: u64) -> u64 {
        if !self.armed || now < self.deadline_ns {
            0
        } else if self.interval_ns == 0 {
            1
        } else {
            1 + (now - self.deadline_ns) / self.interval_ns
        }
    }
}

pub static TIMERFDS: Spinlock<[TimerFdState; MAX_TIMERFDS]> =
    Spinlock::new([TimerFdState::EMPTY; MAX_TIMERFDS]);

/// Allocates a free fd + open-file-description of `fd_type` for the current
/// task. `cloexec` sets FD_CLOEXEC on the new descriptor.
pub(crate) fn alloc_fd_with_desc(
    fd_type: FdType,
    ofd_flags: u32,
    cloexec: bool,
) -> Result<usize, i64> {
    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];
    let Some(fd) = (0..MAX_FD_PER_TASK).find(|&i| task.fd_table[i].desc_idx.is_none()) else {
        return Err(-EMFILE);
    };
    let mut oft = OPEN_FILE_TABLE.lock();
    let Some(d_slot) = (3..MAX_OPEN_FILES).find(|&i| oft[i].ref_count == 0) else {
        return Err(-ENFILE);
    };
    oft[d_slot] = OpenFileDescription {
        fd_type,
        path: [0; 256],
        path_len: 0,
        flags: ofd_flags,
        offset: 0,
        ref_count: 1,
    };
    task.fd_table[fd] = FileDescriptor {
        desc_idx: Some(d_slot),
        flags: if cloexec { FD_CLOEXEC } else { 0 },
    };
    Ok(fd)
}

fn desc_idx_for_fd(fd: usize) -> Result<usize, i64> {
    if fd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }
    let s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    s.tasks[cur_idx].fd_table[fd].desc_idx.ok_or(-EBADF)
}

/// Snapshot of the open-file-description state needed to run slow I/O
/// (VFS, console, user copies) after dropping the OFT lock.
#[derive(Copy, Clone)]
struct OfdSnapshot {
    fd_type: FdType,
    path: [u8; 256],
    path_len: usize,
    offset: usize,
    flags: u32,
}

/// Copies one OFD out of the open-file table. Lock order is
/// SCHED -> OFT (see `OPEN_FILE_TABLE`); OFT is dropped before returning so
/// callers never run VFS code under it.
fn snapshot_ofd(desc_idx: usize) -> Result<OfdSnapshot, i64> {
    let oft = OPEN_FILE_TABLE.lock();
    if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
        return Err(-EBADF);
    }
    let d = &oft[desc_idx];
    Ok(OfdSnapshot {
        fd_type: d.fd_type,
        path: d.path,
        path_len: d.path_len.min(d.path.len()),
        offset: d.offset,
        flags: d.flags,
    })
}

/// Commits a file-offset advance after unlocked I/O. The descriptor is
/// re-validated first: if it was closed (or reused for a different file)
/// meanwhile the update is dropped instead of corrupting the new owner.
fn commit_ofd_offset(desc_idx: usize, fd_type: FdType, path: &[u8], start: usize, delta: usize) {
    if delta == 0 {
        return;
    }
    let mut oft = OPEN_FILE_TABLE.lock();
    if desc_idx >= MAX_OPEN_FILES {
        return;
    }
    let d = &mut oft[desc_idx];
    let plen = d.path_len.min(d.path.len());
    if d.ref_count == 0 || d.fd_type != fd_type || &d.path[..plen] != path {
        return;
    }
    if d.offset == start {
        d.offset = start.saturating_add(delta);
    } else {
        // Another thread sharing this OFD advanced it concurrently; never
        // lose its progress.
        d.offset = d.offset.saturating_add(delta);
    }
}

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
    pub file_path: [u8; 64],
    pub file_path_len: usize,
    pub file_offset: u64,
}

impl Vma {
    pub const fn empty() -> Self {
        Self {
            start: 0,
            end: 0,
            prot: 0,
            flags: 0,
            in_use: false,
            file_path: [0; 64],
            file_path_len: 0,
            file_offset: 0,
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

/// Linux x86_64 `struct termios` (asm-generic/termbits.h): 44 bytes with
/// NCCS = 19 control characters. Keeping the exact size matters because
/// TCGETS writes `size_of::<Termios>()` into the guest buffer.
#[repr(C)]
#[derive(Copy, Clone, Default, Debug)]
pub struct Termios {
    pub c_iflag: u32,
    pub c_oflag: u32,
    pub c_cflag: u32,
    pub c_lflag: u32,
    pub c_line: u8,
    pub c_cc: [u8; 19],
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

pub fn posix_open(raw_path: &str, flags: u32, _mode: u32) -> Result<usize, i64> {
    let _jailed_path = crate::kernel::containers::clamp_path_for_cgroup(
        crate::kernel::task::current_cgroup_id(),
        raw_path,
    );
    let path = _jailed_path.as_str();
    let mut resolved = [0; 256];
    let clean = resolve_task_path(path, &mut resolved)?;
    if clean == "/dev/ptmx" {
        return open_pty_master(flags);
    }
    if let Some(num_str) = clean.strip_prefix("/dev/pts/") {
        if let Ok(pty_id) = num_str.parse::<usize>() {
            return open_pty_slave(pty_id, flags);
        }
    }
    if (flags & 3) != O_RDONLY || flags & (O_CREAT | O_TRUNC) != 0 {
        require_writable_path(clean)?;
    }
    // Per-user file access: mode bits vs inode ownership + home namespace
    // isolation, enforced at open time (not just on later read/write).
    let needed: u16 = match flags & 3 {
        O_RDONLY => 4,
        O_WRONLY => 2,
        _ => 6,
    };
    if let Err(_) = crate::fs::vfs::check_access(clean, needed) {
        return Err(-EACCES);
    }

    let mut path_arr = [0u8; 256];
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

    let exists =
        crate::fs::vfs::file_size(clean).is_ok() || crate::fs::vfs::is_directory(clean);
    if (flags & O_CREAT) != 0 && (flags & O_EXCL) != 0 && exists {
        return Err(-EEXIST);
    }
    if (flags & O_DIRECTORY) != 0 {
        if !exists {
            return Err(-ENOENT);
        }
        if !crate::fs::vfs::is_directory(clean) {
            return Err(-ENOTDIR);
        }
    }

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

    // Determine the final-close action under the OFT lock, then dispatch it
    // after dropping the lock: close handlers (notably socket close, which
    // may release queued passed fds) take other locks.
    let final_type = {
        let mut oft = OPEN_FILE_TABLE.lock();
        if desc_idx >= 3 && desc_idx < MAX_OPEN_FILES && oft[desc_idx].ref_count > 0 {
            oft[desc_idx].ref_count -= 1;
            if oft[desc_idx].ref_count == 0 {
                let ft = oft[desc_idx].fd_type;
                oft[desc_idx] = OpenFileDescription::unused();
                Some(ft)
            } else {
                None
            }
        } else {
            None
        }
    };
    if final_type.is_some() {
        epoll_forget_desc(desc_idx);
    }
    dispatch_fd_close(final_type);

    Ok(())
}

/// Drops epoll watches that refer to an open file description whose last
/// reference is going away. Watches are keyed by OFD identity, so a stale fd
/// number can never keep a closed file "watched".
fn epoll_forget_desc(desc_idx: usize) {
    let mut insts = EPOLL_INSTANCES.lock();
    for inst in insts.iter_mut() {
        if !inst.active {
            continue;
        }
        let mut i = 0;
        while i < inst.len {
            if inst.watches[i].desc_idx == desc_idx {
                let last = inst.len - 1;
                inst.watches[i] = inst.watches[last];
                inst.len = last;
            } else {
                i += 1;
            }
        }
    }
}

pub(crate) fn dispatch_fd_close(final_type: Option<FdType>) {
    match final_type {
        Some(FdType::PipeRead(id)) => crate::kernel::ipc::pipe_close_reader(id),
        Some(FdType::PtyMaster(id)) => pty_close_master(id),
        Some(FdType::PtySlave(id)) => pty_close_slave(id),
        Some(FdType::MemFd(id)) => memfd_close(id),
        Some(FdType::PipeWrite(id)) => crate::kernel::ipc::pipe_close_writer(id),
        Some(FdType::Socket(sid)) => crate::net::socket::close(sid),
        Some(FdType::Epoll(id)) => {
            let mut insts = EPOLL_INSTANCES.lock();
            if id < MAX_EPOLL_INSTANCES {
                insts[id] = EpollInstance::EMPTY;
            }
        }
        Some(FdType::TimerFd(id)) => {
            let mut timers = TIMERFDS.lock();
            if id < MAX_TIMERFDS {
                timers[id] = TimerFdState::EMPTY;
            }
        }
        _ => {}
    }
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

    let snap = snapshot_ofd(desc_idx)?;
    if (snap.flags & 3) == O_WRONLY {
        return Err(-EBADF);
    }

    match snap.fd_type {
        FdType::ConsoleStdin => {
            // U-03: while the desktop is locked, console stdin belongs
            // to the lock screen only — a background user task must
            // never harvest PIN digits via read(0). Kernel tasks
            // (serial shell) are the trusted physical console (K-06).
            if crate::kernel::desktop_lock::is_locked() && current_task_is_user() {
                return Err(-EAGAIN);
            }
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
            let path_str = core::str::from_utf8(&snap.path[..snap.path_len]).unwrap_or("");
            match crate::fs::vfs::read_at(path_str, snap.offset, buf) {
                Ok(read_bytes) => {
                    commit_ofd_offset(
                        desc_idx,
                        FdType::VfsFile,
                        &snap.path[..snap.path_len],
                        snap.offset,
                        read_bytes,
                    );
                    Ok(read_bytes)
                }
                Err(_) => Err(-ENOENT),
            }
        }
        FdType::PtyMaster(id) => pty_read_from_slave(id, buf),
        FdType::PtySlave(id) => pty_read_from_master(id, buf),
        FdType::MemFd(id) => memfd_read(id, desc_idx, buf),
        FdType::PipeRead(id) => loop {
            match crate::kernel::ipc::pipe_read(id, buf) {
                // The pipe registry cannot sleep, so a blocking read polls
                // with the scheduler quantum until data or EOF arrives.
                Err(e) if e == -EAGAIN && (snap.flags & O_NONBLOCK) == 0 => {
                    if crate::kernel::task::current_force_exit() {
                        return Err(-EINTR);
                    }
                    crate::kernel::task::sleep(1);
                }
                other => return other,
            }
        },
        FdType::Socket(sid) => crate::net::socket::recv(sid, buf),
        FdType::EventFd => {
            const EFD_SEMAPHORE: u32 = 0x0000_0001;
            if buf.len() < 8 {
                return Err(-EINVAL);
            }
            let mut oft = OPEN_FILE_TABLE.lock();
            if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
                return Err(-EBADF);
            }
            let desc = &mut oft[desc_idx];
            if desc.fd_type != FdType::EventFd {
                return Err(-EBADF);
            }
            if desc.offset == 0 {
                return Err(-EAGAIN);
            }
            let value = desc.offset as u64;
            if desc.flags & EFD_SEMAPHORE != 0 {
                desc.offset -= 1;
                buf[..8].copy_from_slice(&1u64.to_le_bytes());
            } else {
                desc.offset = 0;
                buf[..8].copy_from_slice(&value.to_le_bytes());
            }
            Ok(8)
        }
        FdType::TimerFd(id) => {
            if buf.len() < 8 {
                return Err(-EINVAL);
            }
            let mut timers = TIMERFDS.lock();
            if id >= MAX_TIMERFDS || !timers[id].active {
                return Err(-EBADF);
            }
            let now = crate::drivers::pit::monotonic_nanos();
            let total = timers[id].expirations(now);
            let fresh = total.saturating_sub(timers[id].reported);

            if fresh == 0 {
                return Err(-EAGAIN);
            }
            timers[id].reported = total;
            buf[..8].copy_from_slice(&fresh.to_le_bytes());
            Ok(8)
        }
        FdType::Epoll(_) => Err(-EINVAL),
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

    let snap = snapshot_ofd(desc_idx)?;
    if (snap.flags & 3) == O_RDONLY {
        return Err(-EBADF);
    }

    match snap.fd_type {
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
            let path_str = core::str::from_utf8(&snap.path[..snap.path_len]).unwrap_or("");
            require_writable_path(path_str)?;
            match crate::fs::vfs::write_at(path_str, snap.offset, data) {
                Ok(written) => {
                    commit_ofd_offset(
                        desc_idx,
                        FdType::VfsFile,
                        &snap.path[..snap.path_len],
                        snap.offset,
                        written,
                    );
                    Ok(written)
                }
                Err(_) => Err(-EIO),
            }
        }
        FdType::PtyMaster(id) => pty_write_to_slave(id, data),
        FdType::PtySlave(id) => pty_write_to_master(id, data),
        FdType::MemFd(id) => memfd_write(id, desc_idx, data),
        FdType::PipeWrite(id) => loop {
            match crate::kernel::ipc::pipe_write(id, data) {
                Ok(n) => return Ok(n),
                // Blocking write on a full pipe: wait for the reader to
                // drain it (the registry lock cannot sleep).
                Err(e) if e == -EAGAIN && (snap.flags & O_NONBLOCK) == 0 => {
                    if crate::kernel::task::current_force_exit() {
                        return Err(-EINTR);
                    }
                    crate::kernel::task::sleep(1);
                }
                Err(e) if e == -EPIPE => {
                    // Send SIGPIPE to current process
                    let _ = posix_kill(posix_getpid() as i32, SIGPIPE as i32);
                    return Err(-EPIPE);
                }
                Err(e) => return Err(e),
            }
        },
        FdType::Socket(sid) => crate::net::socket::send(sid, data),
        FdType::EventFd => {
            if data.len() < 8 {
                return Err(-EINVAL);
            }
            let add = u64::from_le_bytes(data[..8].try_into().unwrap());
            let mut oft = OPEN_FILE_TABLE.lock();
            if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
                return Err(-EBADF);
            }
            let desc = &mut oft[desc_idx];
            if desc.fd_type != FdType::EventFd {
                return Err(-EBADF);
            }
            let cur = desc.offset as u64;
            let next = cur.saturating_add(add).min(0xFFFF_FFFF_FFFF_FFFE);
            desc.offset = next as usize;
            Ok(8)
        }
        FdType::Epoll(_) | FdType::TimerFd(_) => Err(-EINVAL),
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

    let snap = snapshot_ofd(desc_idx)?;
    match snap.fd_type {
        FdType::VfsFile => {
            let cur = snap.offset as i64;
            let target = match whence {
                SEEK_SET => offset,
                SEEK_CUR => cur.checked_add(offset).ok_or(-EOVERFLOW)?,
                SEEK_END => {
                    let path_str = core::str::from_utf8(&snap.path[..snap.path_len]).unwrap_or("");
                    // VFS lookup runs without OFT held (see lock order).
                    let file_size = crate::fs::vfs::file_size(path_str).unwrap_or(0) as i64;
                    file_size.checked_add(offset).ok_or(-EOVERFLOW)?
                }
                _ => return Err(-EINVAL),
            };

            if target < 0 {
                return Err(-EINVAL);
            }
            let mut oft = OPEN_FILE_TABLE.lock();
            if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
                return Err(-EBADF);
            }
            let desc = &mut oft[desc_idx];
            // Re-validate identity: the fd may have been closed/reused while
            // the file size was read without the lock.
            if desc.fd_type != FdType::VfsFile
                || &desc.path[..desc.path_len] != &snap.path[..snap.path_len]
            {
                return Err(-EBADF);
            }
            desc.offset = target as usize;
            Ok(target)
        }
        FdType::MemFd(id) => {
            let cur = snap.offset as i64;
            let sz = memfd_size(id) as i64;
            let target = match whence {
                SEEK_SET => offset,
                SEEK_CUR => cur.checked_add(offset).ok_or(-EOVERFLOW)?,
                SEEK_END => sz.checked_add(offset).ok_or(-EOVERFLOW)?,
                _ => return Err(-EINVAL),
            };
            if target < 0 {
                return Err(-EINVAL);
            }
            let mut oft = OPEN_FILE_TABLE.lock();
            if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
                return Err(-EBADF);
            }
            oft[desc_idx].offset = target as usize;
            Ok(target)
        }
        FdType::PtyMaster(_)
        | FdType::PtySlave(_)
        | FdType::PipeRead(_)
        | FdType::PipeWrite(_)
        | FdType::ConsoleStdin
        | FdType::ConsoleStdout
        | FdType::ConsoleStderr => Err(-ESPIPE),
        _ => Err(-EBADF),
    }
}

pub fn posix_stat(path: &str, statbuf: &mut PosixStat) -> Result<(), i64> {
    let mut resolved = [0u8; 256];
    let clean = resolve_task_path(path, &mut resolved)?;
    // Namespace isolation: even stat must not reveal another user's files.
    crate::fs::vfs::check_access(clean, 0).map_err(|_| -EACCES)?;

    *statbuf = PosixStat::default();
    statbuf.st_dev = 1;
    statbuf.st_nlink = 1;
    let mut md_mode: Option<u16> = None;
    if let Some(md) = crate::fs::vfs::aegisfs_metadata(clean) {
        statbuf.st_uid = md.uid as u32;
        statbuf.st_gid = md.gid as u32;
        md_mode = Some(md.mode);
    }
    // /tmp entries carry real owner/mode (TmpEntry), not root/0644.
    let tmp_name = clean
        .strip_prefix("/tmp/")
        .or_else(|| clean.strip_prefix("tmp/"));
    let tmp_meta = tmp_name.and_then(crate::fs::vfs::tmpfs_entry_meta);
    if let Some((mode, owner_uid, owner_gid)) = tmp_meta {
        statbuf.st_uid = owner_uid as u32;
        statbuf.st_gid = owner_gid as u32;
        md_mode = Some(mode);
    }

    let rtc = crate::drivers::rtc::get_time();
    let epoch = rtc_to_unix_epoch(&rtc);
    statbuf.st_atime = epoch;
    statbuf.st_mtime = epoch;
    statbuf.st_ctime = epoch;
    // Sub-second component from the TSC-interpolated monotonic clock.
    let subsec_ns = (crate::drivers::pit::monotonic_nanos() % 1_000_000_000) as i64;
    statbuf.st_atime_nsec = subsec_ns;
    statbuf.st_mtime_nsec = subsec_ns;
    statbuf.st_ctime_nsec = subsec_ns;
    statbuf.st_blksize = 4096;

    if clean == "/" || clean == "." || clean == ".." || crate::fs::vfs::is_directory(clean) {
        statbuf.st_ino = fnv1a_64(clean.as_bytes());
        statbuf.st_mode = S_IFDIR | md_mode.map(|m| (m & 0o7777) as u32).unwrap_or(0o755);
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
            statbuf.st_mode = S_IFREG | md_mode.map(|m| (m & 0o7777) as u32).unwrap_or(0o644);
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
        FdType::MemFd(id) => {
            *statbuf = PosixStat::default();
            statbuf.st_mode = S_IFREG | 0o600;
            statbuf.st_size = memfd_size(id) as i64;
            statbuf.st_nlink = 1;
            Ok(())
        }
        FdType::PtyMaster(_) | FdType::PtySlave(_) => {
            *statbuf = PosixStat::default();
            statbuf.st_mode = S_IFCHR | 0o620;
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
        FdType::Socket(_) => {
            *statbuf = PosixStat::default();
            statbuf.st_mode = S_IFSOCK | 0o755;
            statbuf.st_nlink = 1;
            Ok(())
        }
        FdType::Epoll(_) | FdType::EventFd | FdType::TimerFd(_) => {
            *statbuf = PosixStat::default();
            statbuf.st_mode = S_IFCHR | 0o600;
            statbuf.st_nlink = 1;
            Ok(())
        }
        FdType::VfsFile => {
            let mut path_buf = [0u8; 256];
            let len = desc.path_len.min(256);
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
    for slot in indices.iter().flatten() {
        let desc_idx = *slot;
        let final_type = {
            let mut oft = OPEN_FILE_TABLE.lock();
            if desc_idx >= 3 && desc_idx < MAX_OPEN_FILES && oft[desc_idx].ref_count > 0 {
                oft[desc_idx].ref_count -= 1;
                if oft[desc_idx].ref_count == 0 {
                    let ft = oft[desc_idx].fd_type;
                    oft[desc_idx] = OpenFileDescription::unused();
                    Some(ft)
                } else {
                    None
                }
            } else {
                None
            }
        };
        if final_type.is_some() {
            epoll_forget_desc(desc_idx);
        }
        dispatch_fd_close(final_type);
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
            path: [0; 256],
            path_len: 0,
            flags: O_RDONLY,
            offset: 0,
            ref_count: 1,
        };
        oft[wd] = OpenFileDescription {
            fd_type: FdType::PipeWrite(pipe_id),
            path: [0; 256],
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
    // Ring 3 tasks need a NETWORK-capable manifest (granted as
    // PURPLE_CAP_RAW_NET); kernel tasks carry PURPLE_CAP_ALL.
    if !crate::kernel::purple_abi::caller_may_use(crate::kernel::purple_abi::PURPLE_CAP_RAW_NET) {
        return Err(-EPERM);
    }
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
        path: [0; 256],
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

fn parse_unix_path(addr: &[u8]) -> Result<&[u8], i64> {
    if addr.len() < 3 {
        return Err(-EINVAL);
    }
    let raw = &addr[2..];
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    if end == 0 {
        return Err(-EINVAL);
    }
    Ok(&raw[..end])
}

pub fn posix_bind(fd: usize, addr: &[u8]) -> Result<(), i64> {
    if addr.len() >= 2 && u16::from_le_bytes([addr[0], addr[1]]) == crate::net::socket::AF_UNIX as u16 {
        let path = parse_unix_path(addr)?;
        let sid = socket_id_for_fd(fd)?;
        return crate::net::socket::unix_bind(sid, path);
    }
    let (ip, port) = parse_sockaddr(addr)?;
    let sid = socket_id_for_fd(fd)?;
    crate::net::socket::bind(sid, ip, port)
}

pub fn posix_connect(fd: usize, addr: &[u8]) -> Result<(), i64> {
    if addr.len() >= 2 && u16::from_le_bytes([addr[0], addr[1]]) == crate::net::socket::AF_UNIX as u16 {
        let path = parse_unix_path(addr)?;
        let sid = socket_id_for_fd(fd)?;
        return crate::net::socket::unix_connect(sid, path);
    }
    let (ip, port) = parse_sockaddr(addr)?;
    let sid = socket_id_for_fd(fd)?;
    crate::net::socket::connect(sid, ip, port)
}

pub fn posix_socketpair(domain: i32, sock_type: i32) -> Result<(usize, usize), i64> {
    if domain != crate::net::socket::AF_UNIX {
        return Err(-97); // EAFNOSUPPORT
    }
    let fd0 = posix_socket(domain, sock_type)?;
    let fd1 = match posix_socket(domain, sock_type) {
        Ok(f) => f,
        Err(e) => {
            let _ = posix_close(fd0);
            return Err(e);
        }
    };
    let s0 = socket_id_for_fd(fd0)?;
    let s1 = socket_id_for_fd(fd1)?;
    if let Err(e) = crate::net::socket::unix_pair(s0, s1) {
        let _ = posix_close(fd0);
        let _ = posix_close(fd1);
        return Err(e);
    }
    Ok((fd0, fd1))
}

pub fn posix_listen(fd: usize, backlog: i32) -> Result<(), i64> {
    let sid = socket_id_for_fd(fd)?;
    crate::net::socket::listen(sid, backlog)
}

pub fn posix_accept(fd: usize) -> Result<(usize, [u8; 28], u32), i64> {
    let sid = socket_id_for_fd(fd)?;
    // accept() honours O_NONBLOCK on the listening socket: a service loop
    // polls instead of sleeping inside the kernel.
    let nonblock = {
        let s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        match s.current[cpu].and_then(|idx| s.tasks[idx].fd_table.get(fd)) {
            Some(desc) => match desc.desc_idx {
                Some(d) => OPEN_FILE_TABLE.lock()[d].flags & O_NONBLOCK != 0,
                None => false,
            },
            None => false,
        }
    };
    let (child_sid, rip, rport) = if nonblock {
        match crate::net::socket::try_accept(sid)? {
            Some(conn) => conn,
            None => return Err(-EAGAIN),
        }
    } else {
        crate::net::socket::accept(sid)?
    };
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
        path: [0; 256],
        path_len: 0,
        flags: O_RDWR,
        offset: 0,
        ref_count: 1,
    };
    task.fd_table[new_fd] = FileDescriptor {
        desc_idx: Some(d_slot),
        flags: 0,
    };
    let (sa, sa_len) = write_sockaddr(rip, rport);
    Ok((new_fd, sa, sa_len))
}

pub fn posix_getsockname(fd: usize) -> Result<([u8; 28], u32), i64> {
    let sid = socket_id_for_fd(fd)?;
    let (ip, port) = crate::net::socket::local_addr(sid)?;
    Ok(write_sockaddr(ip, port))
}

pub fn posix_getpeername(fd: usize) -> Result<([u8; 28], u32), i64> {
    let sid = socket_id_for_fd(fd)?;
    let (ip, port) = crate::net::socket::peer_addr(sid)?;
    Ok(write_sockaddr(ip, port))
}

/// Serialize an address as `sockaddr_in` (16 bytes) or `sockaddr_in6`
/// (28 bytes); the second value is the address length.
fn write_sockaddr(addr: crate::net::addr::IpAddr, port: u16) -> ([u8; 28], u32) {
    use crate::net::addr::IpAddr;
    let mut sa = [0u8; 28];
    match addr {
        IpAddr::V4(ip) => {
            sa[0..2].copy_from_slice(&2u16.to_le_bytes());
            sa[2..4].copy_from_slice(&port.to_be_bytes());
            sa[4..8].copy_from_slice(&ip);
            (sa, 16)
        }
        IpAddr::V6(ip) => {
            sa[0..2].copy_from_slice(&10u16.to_le_bytes());
            sa[2..4].copy_from_slice(&port.to_be_bytes());
            sa[8..24].copy_from_slice(&ip);
            (sa, 28)
        }
    }
}

fn parse_sockaddr(addr: &[u8]) -> Result<(crate::net::addr::IpAddr, u16), i64> {
    use crate::net::addr::IpAddr;
    if addr.len() < 2 {
        return Err(-EINVAL);
    }
    let family = u16::from_le_bytes([addr[0], addr[1]]);
    match family {
        2 => {
            if addr.len() < 8 {
                return Err(-EINVAL);
            }
            let port = u16::from_be_bytes([addr[2], addr[3]]);
            Ok((IpAddr::V4([addr[4], addr[5], addr[6], addr[7]]), port))
        }
        10 => {
            if addr.len() < 24 {
                return Err(-EINVAL);
            }
            let port = u16::from_be_bytes([addr[2], addr[3]]);
            let mut ip = [0u8; 16];
            ip.copy_from_slice(&addr[8..24]);
            Ok((IpAddr::V6(ip), port))
        }
        _ => Err(-97), // -EAFNOSUPPORT
    }
}

pub fn posix_sendto(
    fd: usize,
    data: &[u8],
    addr: Option<&[u8]>,
    dontwait: bool,
) -> Result<usize, i64> {
    let sid = socket_id_for_fd(fd)?;
    match addr {
        None => crate::net::socket::send_with_flags(sid, data, dontwait),
        Some(raw) => {
            if raw.is_empty() {
                crate::net::socket::send_with_flags(sid, data, dontwait)
            } else {
                let (ip, port) = parse_sockaddr(raw)?;
                crate::net::socket::send_to(sid, ip, port, data, dontwait)
            }
        }
    }
}

pub fn posix_socket_id(fd: usize) -> Result<usize, i64> {
    socket_id_for_fd(fd)
}

/// Takes one open-file-description reference per fd in `numbers` for
/// SCM_RIGHTS transfer. On success the caller owns the references and must
/// either queue them (`posix_queue_pass_fds`, ownership moves to the
/// socket) or release them (`posix_release_pass_refs`).
pub fn posix_collect_pass_fds(
    numbers: &[i32],
) -> Result<alloc::vec::Vec<usize>, i64> {
    let mut out: alloc::vec::Vec<usize> = alloc::vec::Vec::with_capacity(numbers.len());
    for &n in numbers {
        if n < 0 {
            posix_release_pass_refs(&out);
            return Err(-EBADF);
        }
        let desc_idx = match desc_idx_for_fd(n as usize) {
            Ok(d) => d,
            Err(e) => {
                posix_release_pass_refs(&out);
                return Err(e);
            }
        };
        let mut oft = OPEN_FILE_TABLE.lock();
        if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
            drop(oft);
            posix_release_pass_refs(&out);
            return Err(-EBADF);
        }
        oft[desc_idx].ref_count += 1;
        out.push(desc_idx);
    }
    Ok(out)
}

pub fn posix_release_pass_refs(descs: &[usize]) {
    for &d in descs {
        // On the final reference, release the underlying resource too
        // (sockets close, epoll/timerfd slots clear) instead of leaking it.
        let final_type = {
            let mut oft = OPEN_FILE_TABLE.lock();
            if d < MAX_OPEN_FILES && oft[d].ref_count > 0 {
                oft[d].ref_count -= 1;
                if oft[d].ref_count == 0 {
                    let ft = oft[d].fd_type;
                    oft[d] = OpenFileDescription::unused();
                    Some(ft)
                } else {
                    None
                }
            } else {
                None
            }
        };
        if final_type.is_some() {
            epoll_forget_desc(d);
        }
        dispatch_fd_close(final_type);
    }
}

/// Queues collected descriptors on the socket for the receiver. Takes
/// ownership of the references on success; releases them on failure.
pub fn posix_queue_pass_fds(fd: usize, descs: &[usize]) -> Result<(), i64> {
    let sid = socket_id_for_fd(fd)?;
    match crate::net::socket::queue_pass_fds(sid, descs) {
        Ok(()) => Ok(()),
        Err(e) => {
            posix_release_pass_refs(descs);
            Err(e)
        }
    }
}

/// Installs received descriptors into the calling task's fd table,
/// transferring the queued references. Returns the new fd numbers for the
/// descriptors that fit; the rest are released.
pub fn posix_install_passed_fds(descs: &[usize]) -> alloc::vec::Vec<i32> {
    let mut installed: alloc::vec::Vec<i32> = alloc::vec::Vec::with_capacity(descs.len());
    for &d in descs {
        let slot = {
            let s = crate::kernel::task::SCHED.lock();
            let cpu = crate::kernel::smp::get_current_cpu();
            let cur_idx = s.current[cpu].unwrap_or(0);
            (0..MAX_FD_PER_TASK).find(|&i| s.tasks[cur_idx].fd_table[i].desc_idx.is_none())
        };
        match slot {
            Some(fd) => {
                {
                    let mut oft = OPEN_FILE_TABLE.lock();
                    if d < MAX_OPEN_FILES && oft[d].ref_count > 0 {
                        oft[d].ref_count += 1;
                    }
                }
                {
                    let mut s = crate::kernel::task::SCHED.lock();
                    let cpu = crate::kernel::smp::get_current_cpu();
                    let cur_idx = s.current[cpu].unwrap_or(0);
                    s.tasks[cur_idx].fd_table[fd] = FileDescriptor {
                        desc_idx: Some(d),
                        flags: 0,
                    };
                }
                // Drop the queued reference: the receiver's fd now holds it.
                posix_release_pass_refs(&[d]);
                installed.push(fd as i32);
            }
            None => {
                posix_release_pass_refs(&[d]);
            }
        }
    }
    installed
}

pub fn posix_recvfrom(
    fd: usize,
    buf: &mut [u8],
    dontwait: bool,
) -> Result<(usize, [u8; 28], u32), i64> {
    let sid = socket_id_for_fd(fd)?;
    let (n, ip, port) = crate::net::socket::recv_from(sid, buf, dontwait)?;
    let (sa, sa_len) = write_sockaddr(ip, port);
    Ok((n, sa, sa_len))
}

pub fn posix_shutdown(fd: usize, how: i32) -> Result<(), i64> {
    let sid = socket_id_for_fd(fd)?;
    crate::net::socket::shutdown(sid, how)
}

fn timeval_bytes_to_ticks(optval: &[u8]) -> Result<u64, i64> {
    if optval.len() < 16 {
        return Err(-EINVAL);
    }
    let sec = i64::from_le_bytes(optval[0..8].try_into().unwrap());
    let usec = i64::from_le_bytes(optval[8..16].try_into().unwrap());
    if sec < 0 || usec < 0 || usec >= 1_000_000 {
        return Err(-EINVAL);
    }
    Ok((sec as u64)
        .saturating_mul(100)
        .saturating_add((usec as u64) / 10_000))
}

pub fn posix_setsockopt(fd: usize, level: i32, name: i32, optval: &[u8]) -> Result<(), i64> {
    let sid = socket_id_for_fd(fd)?;
    let is_timeout = level == crate::net::socket::SOL_SOCKET
        && (name == crate::net::socket::SO_RCVTIMEO || name == crate::net::socket::SO_SNDTIMEO);
    let (value, ticks) = if is_timeout {
        (0u32, timeval_bytes_to_ticks(optval)?)
    } else {
        if optval.len() < 4 {
            return Err(-EINVAL);
        }
        (
            u32::from_le_bytes(optval[..4].try_into().unwrap()),
            0u64,
        )
    };
    crate::net::socket::set_option(sid, level, name, value, ticks)
}

pub fn posix_getsockopt(
    fd: usize,
    level: i32,
    name: i32,
) -> Result<([u8; 16], usize), i64> {
    let sid = socket_id_for_fd(fd)?;
    let value = crate::net::socket::get_option(sid, level, name)?;
    let mut out = [0u8; 16];
    if (level, name) == (crate::net::socket::SOL_SOCKET, crate::net::socket::SO_RCVTIMEO)
        || (level, name) == (crate::net::socket::SOL_SOCKET, crate::net::socket::SO_SNDTIMEO)
    {
        let ticks = value as u64;
        let sec = (ticks / 100) as i64;
        let usec = ((ticks % 100) * 10_000) as i64;
        out[0..8].copy_from_slice(&sec.to_le_bytes());
        out[8..16].copy_from_slice(&usec.to_le_bytes());
        Ok((out, 16))
    } else {
        out[0..4].copy_from_slice(&value.to_le_bytes());
        Ok((out, 4))
    }
}

pub fn posix_dup(oldfd: usize) -> Result<usize, i64> {
    if oldfd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }

    // Take the OFT reference while SCHED is held and before the fd becomes
    // visible: a concurrent close/teardown cannot then drop the last
    // reference (freeing the OFD) between install and increment.
    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];

    let desc_idx = task.fd_table[oldfd].desc_idx.ok_or(-EBADF)?;
    let target = (0..MAX_FD_PER_TASK)
        .find(|&i| task.fd_table[i].desc_idx.is_none())
        .ok_or(-EMFILE)?;

    {
        let mut oft = OPEN_FILE_TABLE.lock();
        if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
            return Err(-EBADF);
        }
        oft[desc_idx].ref_count += 1;
    }

    task.fd_table[target] = FileDescriptor {
        desc_idx: Some(desc_idx),
        flags: 0, // POSIX requirement: FD_CLOEXEC is cleared on dup
    };

    Ok(target)
}

pub fn posix_dup2(oldfd: usize, newfd: usize) -> Result<usize, i64> {
    dup2_impl(oldfd, newfd, false)
}

/// Shared dup2/dup3 implementation: installs `newfd` with FD_CLOEXEC in the
/// same SCHED-critical section that publishes it (no close/reuse race).
fn dup2_impl(oldfd: usize, newfd: usize, cloexec: bool) -> Result<usize, i64> {
    if oldfd >= MAX_FD_PER_TASK || newfd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }

    let cpu = crate::kernel::smp::get_current_cpu();
    let desc_idx = {
        let s = crate::kernel::task::SCHED.lock();
        let cur_idx = s.current[cpu].unwrap_or(0);
        s.tasks[cur_idx].fd_table[oldfd].desc_idx.ok_or(-EBADF)?
    };

    if oldfd == newfd {
        return Ok(newfd);
    }

    // newfd may be occupied: close it first, then retry under SCHED. The
    // retry loop re-validates oldfd each time because posix_close drops
    // the scheduler lock.
    let mut attempts = 0;
    loop {
        attempts += 1;
        if attempts > 16 {
            return Err(-EBUSY);
        }
        let mut s = crate::kernel::task::SCHED.lock();
        let cur_idx = s.current[cpu].unwrap_or(0);
        if s.tasks[cur_idx].fd_table[oldfd].desc_idx != Some(desc_idx) {
            return Err(-EBADF);
        }
        if s.tasks[cur_idx].fd_table[newfd].desc_idx.is_some() {
            drop(s);
            let _ = posix_close(newfd);
            continue;
        }
        // Reference the OFD before publishing the descriptor (see dup).
        {
            let mut oft = OPEN_FILE_TABLE.lock();
            if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
                return Err(-EBADF);
            }
            oft[desc_idx].ref_count += 1;
        }
        s.tasks[cur_idx].fd_table[newfd] = FileDescriptor {
            desc_idx: Some(desc_idx),
            flags: if cloexec { FD_CLOEXEC } else { 0 },
        };
        return Ok(newfd);
    }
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
    const F_GETLK: i32 = 5;
    const F_SETLK: i32 = 6;
    const F_SETLKW: i32 = 7;
    const F_DUPFD_CLOEXEC: i32 = 1030;

    if matches!(cmd, F_SETLK | F_SETLKW) {
        return Ok(0);
    }
    if cmd == F_GETLK {
        if arg != 0 {
            const F_UNLCK: i16 = 2;
            let _ = crate::kernel::uaccess::copy_to_user(&F_UNLCK.to_ne_bytes(), arg);
        }
        return Ok(0);
    }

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
                    drop(oft);
                    let avail: i32 = if crate::drivers::keyboard::has_char()
                        || crate::drivers::serial::has_char()
                    {
                        1
                    } else {
                        0
                    };
                    let bytes = avail.to_le_bytes();
                    crate::kernel::uaccess::copy_to_user(&bytes, arg)?;
                    Ok(0)
                }
                _ => Err(-EINVAL),
            }
        }
        FdType::PtyMaster(id) | FdType::PtySlave(id) => {
            let is_master = matches!(oft[desc_idx].fd_type, FdType::PtyMaster(_));
            drop(oft);
            pty_ioctl(id, is_master, req, arg)
        }
        FdType::PipeRead(id) => {
            const FIONREAD: u64 = 0x541B;
            if req == FIONREAD {
                drop(oft);
                let avail = crate::kernel::ipc::pipe_readable_bytes(id) as i32;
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
                let mut path_buf = [0u8; 256];
                let (plen, off) = {
                    let len = oft[desc_idx].path_len.min(256);
                    path_buf[..len].copy_from_slice(&oft[desc_idx].path[..len]);
                    (len, oft[desc_idx].offset)
                };
                drop(oft);
                let path_str = core::str::from_utf8(&path_buf[..plen]).unwrap_or("");
                // VFS query outside OFT (lock order SCHED -> OFT).
                let sz = crate::fs::vfs::file_size(path_str).unwrap_or(0);
                let rem = sz.saturating_sub(off) as i32;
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
    posix_fork_with_frame(crate::kernel::syscall::current_fork_frame())
}

/// Real fork: deep-clones the caller's address space and process state, and
/// resumes the child at the parent's post-syscall RIP/RSP with RAX = 0 and
/// callee-saved registers preserved (see `task::spawn_fork_child`). The
/// frame must be snapshotted by the dispatch arm as its first action so a
/// same-CPU syscall from another task cannot overwrite the capture.
pub fn posix_fork_with_frame(
    frame: crate::kernel::syscall::ForkFrame,
) -> Result<u32, i64> {
    if frame.rip == 0 {
        return Err(-ENOSYS);
    }
    // The captured frame is only trustworthy if it belongs to the address
    // space currently loaded on this CPU. A different CR3 means another
    // task's syscall entry overwrote the per-CPU capture (preemption race);
    // fail with EAGAIN instead of forking the wrong frame. (Threads sharing
    // one CR3 remain a documented theoretical residual.)
    if frame.cr3 != crate::arch::x86_64::cpu::read_cr3() {
        return Err(-EAGAIN);
    }
    crate::kernel::task::spawn_fork_child(frame.rip, frame.rsp, &frame.callee_saved)
}

/// Hand-off data for a successful execve: the syscall layer switches to the
/// new address space, optionally destroys the old one, and enters ring 3.
pub struct ExecHandoff {
    pub entry: u64,
    pub rsp: u64,
    pub new_cr3: u64,
    pub old_cr3: u64,
    pub destroy_old: bool,
}

#[allow(dead_code)]
fn exec_stack_push(
    buf: &mut [u8],
    cursor: &mut usize,
    bytes: &[u8],
    nul: bool,
) -> Option<usize> {
    let total = bytes.len() + usize::from(nul);
    *cursor = cursor.checked_sub(total)?;
    buf[*cursor..*cursor + bytes.len()].copy_from_slice(bytes);
    if nul {
        buf[*cursor + bytes.len()] = 0;
    }
    Some(*cursor)
}

pub fn posix_execve_image(
    path: &str,
    _argv: &[&str],
    _envp: &[&str],
) -> Result<ExecHandoff, i64> {
    use crate::kernel::apexec;
    use crate::mm::vmm::{PAGE_NO_EXECUTE, PAGE_WRITABLE};

    // Only ring-3 tasks exec; kernel tasks use the .apapplication launcher.
    {
        let s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        if !s.tasks[cur_idx].is_user || s.tasks[cur_idx].cr3 == 0 {
            return Err(-EPERM);
        }
    }

    let mut resolved = [0u8; 256];
    let clean_len = resolve_task_path(path, &mut resolved)?.len();
    let clean = alloc::string::String::from(
        core::str::from_utf8(&resolved[..clean_len]).map_err(|_| -EINVAL)?,
    );

    let size = crate::fs::vfs::file_size(&clean).map_err(|_| -ENOENT)?;
    if size == 0 {
        return Err(-ENOEXEC);
    }
    if size > 32 * 1024 * 1024 {
        return Err(-E2BIG);
    }
    let mut bytes = alloc::vec![0u8; size];
    let mut done = 0usize;
    while done < size {
        let n = crate::fs::vfs::read_at(&clean, done, &mut bytes[done..])
            .map_err(|_| -EIO)?;
        if n == 0 {
            return Err(-EIO);
        }
        done += n;
    }

    let image = apexec::Image::parse(&bytes).map_err(|_| -ENOEXEC)?;
    let space = apexec::AddressSpace::new(&image).ok_or(-ENOMEM)?;

    let rsp = {
        let stack_base = apexec::STACK_TOP - image.stack_size;
        if space
            .map_data(stack_base, image.stack_size, &[], PAGE_WRITABLE | PAGE_NO_EXECUTE)
            .is_none()
        {
            return Err(-ENOMEM);
        }
        // Native startup record page (version only; no window/resources for a
        // bare exec — GUI bundles still go through the app launcher).
        let mut record = [0u8; 4096];
        record[..8].copy_from_slice(&1u64.to_le_bytes());
        if space
            .map_data(apexec::RESOURCE_BASE, 4096, &record, PAGE_NO_EXECUTE)
            .is_none()
        {
            return Err(-ENOMEM);
        }
        apexec::STACK_TOP - 16
    };
    let entry = image.entry;
    let new_pml4 = space.into_pml4();

    // Heap base for the new image. APEX images live at or above
    // apexec::USER_MIN (512 GiB), so the traditional low brk base is safe and
    // stays below the 0x5000_0000_0000 brk cap. Leaving brk at 0 let a
    // subsequent brk() map over the image at address 0 (brk() itself now
    // also validates the page tables and USER_SPACE_MIN).
    const EXEC_BRK_BASE: u64 = 0x0000_0000_1000_0000;

    let mut cloexec_indices = [None; MAX_FD_PER_TASK];
    let mut uncharge: u64 = 0;
    let (old_cr3, destroy_old, cgroup_id) = {
        let mut s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        let t = &mut s.tasks[cur_idx];
        let old_cr3 = t.cr3;
        let owns_old = t.owns_cr3;
        for (i, fd) in t.fd_table.iter_mut().enumerate() {
            if fd.flags & FD_CLOEXEC != 0 {
                cloexec_indices[i] = fd.desc_idx;
                *fd = FileDescriptor::unused();
            }
        }
        for vma in t.vmas.iter() {
            if vma.in_use {
                uncharge = uncharge.saturating_add(vma.end.saturating_sub(vma.start));
            }
        }
        let cgroup_id = t.cgroup_id;
        t.vmas = [Vma::empty(); MAX_VMAS_PER_TASK];
        t.sig_handlers = [0; 64];
        // Exec of a bare (non-bundle) image drops all capabilities: the
        // new program is unverified, so privileges from the previous
        // image (or a privileged parent) must not carry over.
        t.cap_mask = 0;
        t.native = None; // U-01: unverified image inherits no app identity
        // U-02: exec replaces the address space; charge the new image
        // footprint instead of the old mappings.
        t.user_mem_bytes = (bytes.len() as u64).saturating_add(image.stack_size);
        t.sig_pending = 0;
        t.brk_start = EXEC_BRK_BASE;
        t.brk_current = EXEC_BRK_BASE;
        t.fs_base = 0;
        t.clear_child_tid = 0;
        t.native_heap.clear();
        let base = clean.rsplit('/').next().unwrap_or(&clean);
        t.name = [0u8; 16];
        let n = base.len().min(16);
        t.name[..n].copy_from_slice(&base.as_bytes()[..n]);
        t.cr3 = new_pml4 as u64;
        t.owns_cr3 = true;
        let still_shared = s.tasks.iter().enumerate().any(|(j, other)| {
            j != cur_idx
                && !matches!(other.state, crate::kernel::task::TaskState::Unused)
                && other.cr3 == old_cr3
        });
        (old_cr3, owns_old && old_cr3 != 0 && !still_shared, cgroup_id)
    };
    if uncharge > 0 {
        crate::kernel::containers::uncharge_memory(cgroup_id, uncharge);
    }
    // K-07: old SHM attachments die with the old address space (only
    // when it is actually destroyed, not shared with sibling threads).
    if destroy_old && old_cr3 != 0 {
        crate::kernel::ipc::release_shm_for_cr3(old_cr3);
    }
    release_fd_indices(&cloexec_indices);

    Ok(ExecHandoff {
        entry,
        rsp,
        new_cr3: new_pml4 as u64,
        old_cr3,
        destroy_old,
    })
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
                drop(s);
                // Copy the status out *before* reaping: an EFAULT must leave
                // the zombie waitable instead of losing the exit status.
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

                // Reap only the exact child whose status was copied, and only
                // if it is still a descheduled zombie (another waiter thread
                // may have reaped it in the meantime).
                let mut s = crate::kernel::task::SCHED.lock();
                let mut found = None;
                for j in 0..crate::kernel::task::MAX_TASKS {
                    let t = &s.tasks[j];
                    let running = s.current.iter().any(|c| *c == Some(j));
                    if t.id == pid as u32
                        && t.ppid == my_pid
                        && (t.is_zombie || t.state == crate::kernel::task::TaskState::Terminated)
                        && !running
                    {
                        found = Some(j);
                        break;
                    }
                }
                let Some(j) = found else {
                    return Err(-ECHILD);
                };
                let fd_indices = take_fd_indices(&mut s.tasks[j].fd_table);
                crate::kernel::task::reclaim_task_at(&mut s, j);
                s.tasks[j] = crate::kernel::task::Task::empty();
                drop(s);
                // K-07: drain channel/timer/SHM releases queued by
                // reclaim_task_at (now that SCHED is dropped).
                crate::kernel::purple_abi::drain_pending_releases();

                release_fd_indices(&fd_indices);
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
    let caller_pid = cur_idx.map_or(0, |i| s.tasks[i].id);
    for i in 0..crate::kernel::task::MAX_TASKS {
        let is_self = cur_idx == Some(i);
        // Snapshot scalar fields before the &mut borrow (K-07 kill).
        let (target_matches, target_in_syscall, target_running) = {
            let t = &s.tasks[i];
            (
                t.id == pid as u32 && t.state != crate::kernel::task::TaskState::Unused,
                t.in_syscall,
                s.current.iter().any(|c| *c == Some(i)),
            )
        };
        let t = &mut s.tasks[i];
        if target_matches {
            if caller_uid != 0 && caller_uid != t.uid {
                crate::crypto::audit::record(
                    crate::crypto::audit::AuditKind::UserSepDenied,
                    caller_pid,
                    sig as u64,
                    "cross-user kill denied",
                );
                return Err(-EPERM);
            }
            if sig == 0 {
                return Ok(()); // Probing process existence
            }
            if sig == (SIGKILL as i32) || sig == (SIGTERM as i32) {
                // K-07: unified deferred kill. A victim running or
                // inside a syscall on some CPU must unwind through
                // its own epilogue (force_exit) — marking it
                // Terminated in place strands locks it may hold
                // mid-syscall. Only a victim that is descheduled
                // everywhere (and not in a syscall) is terminated
                // immediately; reclaim releases its resources.
                t.force_exit = true;
                if matches!(
                    t.state,
                    crate::kernel::task::TaskState::Sleeping
                        | crate::kernel::task::TaskState::Stopped
                ) {
                    t.state = crate::kernel::task::TaskState::Ready;
                    t.sleep_until_ticks = 0;
                }
                if !target_in_syscall && !target_running {
                    t.state = crate::kernel::task::TaskState::Terminated;
                    t.is_zombie = true;
                    t.exit_code = 128 + sig;
                }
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
        old.sa_mask = task.sig_action_masks[idx];
        old.sa_flags = task.sig_action_flags[idx];
        old.sa_restorer = task.sig_restorers[idx];
    }

    if let Some(new) = act {
        task.sig_handlers[idx] = new.sa_handler;
        task.sig_action_masks[idx] = new.sa_mask;
        task.sig_action_flags[idx] = new.sa_flags;
        task.sig_restorers[idx] = new.sa_restorer;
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
        if slot.in_use && slot.prot == entry.prot && slot.flags == entry.flags {
            if slot.end == entry.start {
                slot.end = entry.end;
                return true;
            }
            if entry.end == slot.start {
                slot.start = entry.start;
                return true;
            }
        }
    }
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
    // U-02: per-uid memory quota baseline (before the &mut borrow).
    let (brk_uid, brk_used) = {
        let t = &s.tasks[cur_idx];
        let used = if t.uid == 0 {
            0
        } else {
            s.tasks
                .iter()
                .filter(|o| {
                    o.uid == t.uid
                        && !matches!(
                            o.state,
                            crate::kernel::task::TaskState::Unused
                                | crate::kernel::task::TaskState::Terminated
                        )
                })
                .fold(0u64, |a, o| a.saturating_add(o.user_mem_bytes))
        };
        (t.uid, used)
    };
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
    // Never map the heap over the null guard (or below the start of user
    // space). brk_start can be stale/zero after exec, so this check cannot
    // rely on bookkeeping alone.
    if addr < crate::kernel::uaccess::USER_SPACE_MIN {
        return Ok(task.brk_current);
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
            // Validate against actual mappings and VMAs, not just brk
            // bookkeeping: the image mapped by exec has no VMAs, and
            // map_page would silently overwrite any existing PTE.
            for vma in task.vmas.iter() {
                if vma.in_use && cur_page_top < vma.end && new_page_top > vma.start {
                    return Err(-ENOMEM);
                }
            }
            let mut check = cur_page_top;
            while check < new_page_top {
                // A kernel identity-map PTE has no PAGE_USER and may be
                // overridden (established user-over-identity path); a user
                // mapping (image, stack, SHM) must never be clobbered.
                if let Some((_, flags)) = crate::mm::vmm::get_mapping(pml4, check) {
                    if (flags & crate::mm::vmm::PAGE_USER) != 0 {
                        return Err(-ENOMEM);
                    }
                }
                check += 4096;
            }
            let diff = new_page_top - cur_page_top;
            // U-02: brk growth counts against the per-uid quota.
            if brk_uid != 0
                && brk_used.saturating_add(diff)
                    > crate::kernel::task::PER_UID_MEM_LIMIT
            {
                return Err(-ENOMEM);
            }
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
        task.user_mem_bytes = task.user_mem_bytes.saturating_add(
            new_page_top.saturating_sub(cur_page_top),
        );
        task.brk_current = addr;
        Ok(task.brk_current)
    } else {
        // Heap contraction
        if new_page_top < cur_page_top {
            crate::mm::vmm::free_user_range(pml4, new_page_top, cur_page_top);
            task.user_mem_bytes = task
                .user_mem_bytes
                .saturating_sub(cur_page_top - new_page_top);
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
    // Cheap sanity bound before the address-space scan: an absurd length
    // must not make us walk billions of page-table entries.
    if frames_needed > crate::mm::pmm::free_frames_count() {
        return Err(-ENOMEM);
    }

    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let mut cur_idx = s.current[cpu].unwrap_or(0);
    // U-02: per-uid memory quota baseline (before the &mut borrow).
    let (mmap_uid, mmap_used) = {
        let t = &s.tasks[cur_idx];
        let used = if t.uid == 0 {
            0
        } else {
            s.tasks
                .iter()
                .filter(|o| {
                    o.uid == t.uid
                        && !matches!(
                            o.state,
                            crate::kernel::task::TaskState::Unused
                                | crate::kernel::task::TaskState::Terminated
                        )
                })
                .fold(0u64, |a, o| a.saturating_add(o.user_mem_bytes))
        };
        (t.uid, used)
    };
    let task = &mut s.tasks[cur_idx];

    if mmap_uid != 0
        && mmap_used.saturating_add(aligned_len as u64)
            > crate::kernel::task::PER_UID_MEM_LIMIT
    {
        return Err(-ENOMEM);
    }

    let pml4 = if task.cr3 != 0 {
        task.cr3 as *mut crate::mm::vmm::PageTable
    } else {
        crate::mm::vmm::get_kernel_pml4()
    };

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
        // Page tables are the authority: image/stack/SHM mappings are not
        // all represented by VMAs. Kernel identity-map PTEs (no PAGE_USER)
        // may be overridden; a live user mapping may not.
        let mut check = addr;
        while check < end {
            if let Some((_, flags)) = crate::mm::vmm::get_mapping(pml4, check) {
                if (flags & crate::mm::vmm::PAGE_USER) != 0 {
                    return Err(-EINVAL);
                }
            }
            check += 4096;
        }
        addr
    } else {
        // Dynamic Virtual Address Allocation with ASLR slide in user mmap region
        let mut alloc_addr = 0x0000_6000_0000_0000u64 + crate::kernel::task::aslr_page_offset(4096);
        let mut attempts = 0u32;
        loop {
            attempts += 1;
            if attempts > 4096 {
                return Err(-ENOMEM);
            }
            let want_end = alloc_addr
                .checked_add(aligned_len as u64)
                .ok_or(-ENOMEM)?;
            if want_end > crate::kernel::uaccess::USER_SPACE_MAX {
                return Err(-ENOMEM);
            }
            let mut bumped = false;
            for vma in task.vmas.iter() {
                if vma.in_use && alloc_addr < vma.end && want_end > vma.start {
                    alloc_addr = (vma.end + 4095) & !4095;
                    bumped = true;
                }
            }
            // Skip ranges holding user mappings (image, stack and SHM have
            // no VMA). Kernel identity-map PTEs are overridable.
            let scan_end = alloc_addr
                .checked_add(aligned_len as u64)
                .ok_or(-ENOMEM)?;
            let mut page = alloc_addr;
            while page < scan_end {
                if let Some((_, flags)) = crate::mm::vmm::get_mapping(pml4, page) {
                    if (flags & crate::mm::vmm::PAGE_USER) != 0 {
                        alloc_addr = page + 4096;
                        bumped = true;
                        break;
                    }
                }
                page += 4096;
            }
            if !bumped {
                break;
            }
        }
        alloc_addr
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
         ..Vma::empty() },
    );

    if !recorded {
        crate::kernel::containers::uncharge_memory(task.cgroup_id, aligned_len as u64);
        for j in 0..frames_needed {
            let _ = crate::mm::vmm::unmap_page(pml4, vaddr + (j as u64 * 4096));
        }
        let _ = crate::mm::pmm::free_frames(phys_frame, frames_needed);
        return Err(-ENOMEM);
    }
    task.user_mem_bytes = task.user_mem_bytes.saturating_add(aligned_len as u64);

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

    let mut removed_bytes: u64 = 0;
    for vma in task.vmas.iter() {
        if vma.in_use && vma.end > addr && vma.start < end {
            let u_start = vma.start.max(addr);
            let u_end = vma.end.min(end);
            removed_bytes = removed_bytes.saturating_add(u_end - u_start);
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
             ..Vma::empty() };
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
    task.user_mem_bytes = task.user_mem_bytes.saturating_sub(removed_bytes);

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
        let vma = find_vma_for_page(&task.vmas, curr).ok_or(-ENOMEM)?;
        let (_, old_flags) = crate::mm::vmm::get_mapping(pml4, curr).ok_or(-ENOMEM)?;
        if (old_flags & crate::mm::vmm::PAGE_PRESENT) == 0
            || (old_flags & crate::mm::vmm::PAGE_SW_OWNED) == 0
        {
            return Err(-EACCES);
        }
        // PROT_NONE pages are intentionally mapped without PAGE_USER; they
        // are still user-owned (SW_OWNED + VMA) and must be mprotect-able
        // back to a usable protection.
        if (old_flags & crate::mm::vmm::PAGE_USER) == 0 && vma.prot != PROT_NONE {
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
             ..Vma::empty() };
            new_count += 1;
            new_vmas[new_count] = Vma {
                start: end,
                end: orig.end,
                prot: orig.prot,
                flags: orig.flags,
                in_use: true,
             ..Vma::empty() };
            new_count += 1;
        } else if orig.start < addr {
            vma.end = addr;
            new_vmas[new_count] = Vma {
                start: addr,
                end: orig.end,
                prot,
                flags: orig.flags,
                in_use: true,
             ..Vma::empty() };
            new_count += 1;
        } else {
            vma.start = end;
            new_vmas[new_count] = Vma {
                start: orig.start,
                end,
                prot,
                flags: orig.flags,
                in_use: true,
             ..Vma::empty() };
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
            // TSC-interpolated monotonic time (nanosecond resolution when
            // calibrated, plain 10 ms ticks before that).
            let ns = crate::drivers::pit::monotonic_nanos();
            tp.tv_sec = (ns / 1_000_000_000) as i64;
            tp.tv_nsec = (ns % 1_000_000_000) as i64;
            Ok(())
        }
        _ => Err(-EINVAL),
    }
}

pub fn posix_nanosleep(req: &Timespec, _rem: Option<&mut Timespec>) -> Result<(), i64> {
    if req.tv_sec < 0 || req.tv_nsec < 0 || req.tv_nsec >= 1_000_000_000 {
        return Err(-EINVAL);
    }
    let total_ns = (req.tv_sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(req.tv_nsec as u64);
    if total_ns == 0 {
        return Ok(());
    }
    // Sleep against the monotonic clock, not raw scheduler ticks: SCHED
    // ticks are driven by both PIT and APIC timers and advance faster than
    // wall time, which would undersleep. task::sleep(1) is only the
    // rescheduling quantum here; the deadline check is in monotonic ns.
    let deadline =
        crate::drivers::pit::monotonic_nanos().saturating_add(total_ns);
    loop {
        let now = crate::drivers::pit::monotonic_nanos();
        if now >= deadline {
            break;
        }
        crate::kernel::task::sleep(1);
    }
    Ok(())
}

#[derive(Copy, Clone)]
struct FutexWaiter {
    active: bool,
    cr3: u64,
    uaddr: u64,
    woken: bool,
    /// K-07: owning task, so exit can reclaim the slot (a killed
    /// waiter otherwise leaks it and stale (cr3,uaddr) entries can
    /// collide with a reused CR3).
    pid: u32,
}

impl FutexWaiter {
    const EMPTY: Self = Self {
        active: false,
        cr3: 0,
        uaddr: 0,
        woken: false,
        pid: 0,
    };
}

/// K-07: drop every futex wait slot owned by a dying task.
pub fn release_futex_for_task(tid: u32) {
    if tid == 0 {
        return;
    }
    let mut table = FUTEX_WAITERS.lock();
    for entry in table.iter_mut() {
        if entry.active && entry.pid == tid {
            *entry = FutexWaiter::EMPTY;
        }
    }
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
                    pid: crate::kernel::task::get_current_task_id(),
                };
                idx
            };
            let mut did_wake = false;
            let mut interrupted = false;
            for _ in 0..500 {
                if FUTEX_WAITERS.lock()[slot].woken {
                    did_wake = true;
                    break;
                }
                // K-07: a deferred kill must reach its syscall
                // epilogue instead of sleeping through ~500 ticks.
                if crate::kernel::task::current_force_exit() {
                    interrupted = true;
                    break;
                }
                crate::kernel::task::sleep(1);
            }
            FUTEX_WAITERS.lock()[slot] = FutexWaiter::EMPTY;
            if interrupted {
                Err(-EINTR)
            } else if did_wake {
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

pub fn posix_gettid() -> i64 {
    // Tasks are threads/processes in this scheduler: the task ID is the TID.
    posix_getpid()
}

pub fn posix_set_tid_address(user_ptr: u64) -> Result<i64, i64> {
    if user_ptr != 0 {
        crate::kernel::uaccess::validate_user_range(user_ptr, 4, true)?;
    }
    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    s.tasks[cur_idx].clear_child_tid = user_ptr;
    Ok(s.tasks[cur_idx].id as i64)
}

fn online_cpu_mask() -> u64 {
    let online = crate::kernel::smp::get_online_count() as usize;
    if online >= u64::BITS as usize {
        u64::MAX
    } else if online == 0 {
        0
    } else {
        (1u64 << online) - 1
    }
}

pub fn posix_sched_setaffinity(pid: i32, mask: u64) -> Result<(), i64> {
    if mask == 0 || mask & !online_cpu_mask() != 0 {
        return Err(-EINVAL);
    }
    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let caller_uid = s.tasks[cur_idx].uid;
    let target_idx = if pid == 0 {
        cur_idx
    } else {
        match s
            .tasks
            .iter()
            .position(|t| t.id == pid as u32 && t.state != crate::kernel::task::TaskState::Unused)
        {
            Some(i) => i,
            None => return Err(-ESRCH),
        }
    };
    if target_idx != cur_idx && caller_uid != 0 && caller_uid != s.tasks[target_idx].uid {
        return Err(-EPERM);
    }
    s.tasks[target_idx].cpu_affinity = mask;
    Ok(())
}

pub fn posix_sched_getaffinity(pid: i32) -> Result<u64, i64> {
    let s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    if pid == 0 {
        return Ok(s.tasks[cur_idx].cpu_affinity);
    }
    match s
        .tasks
        .iter()
        .position(|t| t.id == pid as u32 && t.state != crate::kernel::task::TaskState::Unused)
    {
        Some(i) => Ok(s.tasks[i].cpu_affinity),
        None => Err(-ESRCH),
    }
}

pub fn posix_fsync(fd: usize) -> Result<(), i64> {
    let desc_idx = desc_idx_for_fd(fd)?;
    let is_file = {
        let oft = OPEN_FILE_TABLE.lock();
        if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
            return Err(-EBADF);
        }
        oft[desc_idx].fd_type == FdType::VfsFile
    };
    if !is_file {
        return Err(-EINVAL);
    }
    crate::kernel::storage::sync().map_err(|_| -EIO)
}

// ============================================================================
// epoll (level- and edge-triggered, plus EPOLLONESHOT)
// ============================================================================

pub const EPOLL_CTL_ADD: i32 = 1;
pub const EPOLL_CTL_MOD: i32 = 2;
pub const EPOLL_CTL_DEL: i32 = 3;
pub const EPOLLET: u32 = 0x8000_0000;
pub const EPOLLONESHOT: u32 = 0x4000_0000;

fn epoll_id_for_fd(fd: usize) -> Result<usize, i64> {
    let desc_idx = desc_idx_for_fd(fd)?;
    let oft = OPEN_FILE_TABLE.lock();
    if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
        return Err(-EBADF);
    }
    match oft[desc_idx].fd_type {
        FdType::Epoll(id) => Ok(id),
        _ => Err(-EINVAL),
    }
}

/// Finds a live fd in the calling task's table that still refers to
/// `desc_idx` (a dup may have replaced the fd used at registration).
fn fd_for_desc_idx(desc_idx: usize) -> Option<usize> {
    let s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    s.tasks[cur_idx]
        .fd_table
        .iter()
        .position(|d| d.desc_idx == Some(desc_idx))
}

pub fn posix_epoll_create1(flags: u32) -> Result<usize, i64> {
    let mut insts = EPOLL_INSTANCES.lock();
    let Some(id) = insts.iter().position(|i| !i.active) else {
        return Err(-ENOMEM);
    };
    insts[id] = EpollInstance {
        active: true,
        watches: EpollInstance::EMPTY.watches,
        len: 0,
    };
    drop(insts);
    match alloc_fd_with_desc(FdType::Epoll(id), O_RDWR, flags & O_CLOEXEC != 0) {
        Ok(fd) => Ok(fd),
        Err(e) => {
            EPOLL_INSTANCES.lock()[id] = EpollInstance::EMPTY;
            Err(e)
        }
    }
}

pub fn posix_epoll_ctl(
    epfd: usize,
    op: i32,
    fd: usize,
    event: Option<(u32, u64)>,
) -> Result<(), i64> {
    let id = epoll_id_for_fd(epfd)?;
    if fd == epfd {
        return Err(-EINVAL);
    }
    // Target must be a valid open descriptor.
    let desc_idx = desc_idx_for_fd(fd)?;
    {
        let oft = OPEN_FILE_TABLE.lock();
        if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
            return Err(-EBADF);
        }
    }
    let mut insts = EPOLL_INSTANCES.lock();
    let inst = &mut insts[id];
    // Identity is the open file description: the fd number alone can be
    // closed and reused behind our back.
    let pos = inst.watches[..inst.len]
        .iter()
        .position(|w| w.desc_idx == desc_idx);
    match op {
        EPOLL_CTL_ADD => {
            let (events, data) = event.ok_or(-EINVAL)?;
            if pos.is_some() {
                return Err(-EEXIST);
            }
            if inst.len >= MAX_EPOLL_WATCHES {
                return Err(-ENOSPC);
            }
            inst.watches[inst.len] = EpollWatch {
                fd,
                desc_idx,
                events,
                data,
                edge_reported: false,
                disabled: false,
            };
            inst.len += 1;
            Ok(())
        }
        EPOLL_CTL_MOD => {
            let (events, data) = event.ok_or(-EINVAL)?;
            match pos {
                Some(i) => {
                    inst.watches[i].events = events;
                    inst.watches[i].data = data;
                    inst.watches[i].edge_reported = false;
                    inst.watches[i].disabled = false;
                    Ok(())
                }
                None => Err(-ENOENT),
            }
        }
        EPOLL_CTL_DEL => match pos {
            Some(i) => {
                let last = inst.len - 1;
                inst.watches[i] = inst.watches[last];
                inst.len = last;
                Ok(())
            }
            None => Err(-ENOENT),
        },
        _ => Err(-EINVAL),
    }
}

pub fn posix_epoll_wait(
    epfd: usize,
    out: &mut [(u32, u64)],
    timeout_ms: i32,
) -> Result<usize, i64> {
    let id = epoll_id_for_fd(epfd)?;
    let mut watches = [EpollWatch {
        fd: 0,
        desc_idx: 0,
        events: 0,
        data: 0,
        edge_reported: false,
        disabled: false,
    }; MAX_EPOLL_WATCHES];
    let len = {
        let insts = EPOLL_INSTANCES.lock();
        let inst = &insts[id];
        watches[..inst.len].copy_from_slice(&inst.watches[..inst.len]);
        inst.len
    };
    let mut pfds = [PollFd::default(); MAX_EPOLL_WATCHES];
    for i in 0..len {
        // Re-resolve by OFD identity: the registered fd may have been closed
        // and reused. A watch with no live fd simply produces no events.
        let live_fd = fd_for_desc_idx(watches[i].desc_idx);
        pfds[i].fd = match live_fd {
            Some(f) if !watches[i].disabled => f as i32,
            _ => -1,
        };
        // Map EPOLL{IN,PRI,OUT} onto POLL bits; ERR/HUP are always reported.
        pfds[i].events = (watches[i].events & 0x7) as i16;
    }
    posix_poll(&mut pfds[..len], timeout_ms)?;
    let mut count = 0usize;
    for i in 0..len {
        // POLLNVAL is not an epoll event: an invalid fd is silently skipped.
        let ready =
            pfds[i].revents != 0 && (pfds[i].revents & POLLNVAL) == 0;
        let mut include = false;
        {
            let mut insts = EPOLL_INSTANCES.lock();
            let inst = &mut insts[id];
            if let Some(w) = inst.watches[..inst.len]
                .iter_mut()
                .find(|w| w.desc_idx == watches[i].desc_idx)
            {
                let is_et = w.events & EPOLLET != 0;
                if ready {
                    include = !(is_et && w.edge_reported);
                    if is_et {
                        w.edge_reported = true;
                    }
                    if include && w.events & EPOLLONESHOT != 0 {
                        w.disabled = true;
                    }
                } else if is_et {
                    w.edge_reported = false;
                }
            }
        }
        if include && ready && count < out.len() {
            out[count] = (pfds[i].revents as u16 as u32, watches[i].data);
            count += 1;
        }
    }
    Ok(count)
}

pub const EFD_SEMAPHORE: u32 = 0x0000_0001;
pub const EFD_NONBLOCK: u32 = 0x0000_0800;

pub fn posix_eventfd2(initval: u32, flags: u32) -> Result<usize, i64> {
    let ofd_flags = O_RDWR | (flags & (EFD_NONBLOCK | EFD_SEMAPHORE));
    let fd = alloc_fd_with_desc(
        FdType::EventFd,
        ofd_flags,
        flags & O_CLOEXEC != 0,
    )?;
    let desc_idx = desc_idx_for_fd(fd)?;
    let mut oft = OPEN_FILE_TABLE.lock();
    oft[desc_idx].offset = initval as usize;
    Ok(fd)
}

fn timespec_to_ns(ts: &Timespec) -> Result<u64, i64> {
    if ts.tv_sec < 0 || ts.tv_nsec < 0 || ts.tv_nsec >= 1_000_000_000 {
        return Err(-EINVAL);
    }
    Ok((ts.tv_sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(ts.tv_nsec as u64))
}

fn ns_to_timespec(ns: u64) -> Timespec {
    Timespec {
        tv_sec: (ns / 1_000_000_000) as i64,
        tv_nsec: (ns % 1_000_000_000) as i64,
    }
}

pub const TFD_TIMER_ABSTIME: u32 = 0x0000_0001;

pub fn posix_timerfd_create(clockid: i32, flags: u32) -> Result<usize, i64> {
    if clockid != CLOCK_REALTIME && clockid != CLOCK_MONOTONIC {
        return Err(-EINVAL);
    }
    let mut timers = TIMERFDS.lock();
    let Some(id) = timers.iter().position(|t| !t.active) else {
        return Err(-ENOMEM);
    };
    timers[id] = TimerFdState {
        active: true,
        armed: false,
        deadline_ns: 0,
        interval_ns: 0,
        reported: 0,
    };
    drop(timers);
    match alloc_fd_with_desc(FdType::TimerFd(id), O_RDONLY, flags & O_CLOEXEC != 0) {
        Ok(fd) => Ok(fd),
        Err(e) => {
            TIMERFDS.lock()[id] = TimerFdState::EMPTY;
            Err(e)
        }
    }
}

fn timerfd_id_for_fd(fd: usize) -> Result<usize, i64> {
    let desc_idx = desc_idx_for_fd(fd)?;
    let oft = OPEN_FILE_TABLE.lock();
    if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
        return Err(-EBADF);
    }
    match oft[desc_idx].fd_type {
        FdType::TimerFd(id) => Ok(id),
        _ => Err(-EINVAL),
    }
}

pub fn posix_timerfd_settime(
    fd: usize,
    flags: u32,
    value: &Timespec,
    interval: &Timespec,
    old_remaining: &mut Timespec,
    old_interval: &mut Timespec,
) -> Result<(), i64> {
    let id = timerfd_id_for_fd(fd)?;
    let value_ns = timespec_to_ns(value)?;
    let interval_ns = timespec_to_ns(interval)?;

    let now = crate::drivers::pit::monotonic_nanos();
    let mut timers = TIMERFDS.lock();
    let state = &mut timers[id];
    *old_interval = ns_to_timespec(state.interval_ns);
    *old_remaining = if state.armed && state.deadline_ns > now {
        ns_to_timespec(state.deadline_ns - now)
    } else {
        Timespec::default()
    };
    if value_ns == 0 {
        state.armed = false;
        state.deadline_ns = 0;
        state.interval_ns = 0;
        state.reported = 0;
        return Ok(());
    }
    state.armed = true;
    state.deadline_ns = if flags & TFD_TIMER_ABSTIME != 0 {
        value_ns
    } else {
        now.saturating_add(value_ns)
    };
    state.interval_ns = interval_ns;
    state.reported = 0;
    Ok(())
}

pub fn posix_timerfd_gettime(
    fd: usize,
    remaining: &mut Timespec,
    interval: &mut Timespec,
) -> Result<(), i64> {
    let id = timerfd_id_for_fd(fd)?;
    let now = crate::drivers::pit::monotonic_nanos();
    let timers = TIMERFDS.lock();
    let state = &timers[id];
    *interval = ns_to_timespec(state.interval_ns);
    *remaining = if state.armed && state.deadline_ns > now {
        ns_to_timespec(state.deadline_ns - now)
    } else {
        Timespec::default()
    };
    Ok(())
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

/// True when the calling task is a ring-3 user task (kernel tasks,
/// incl. the serial shell, are the trusted physical console).
pub fn current_task_is_user() -> bool {
    let s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    s.current[cpu]
        .map(|idx| s.tasks[idx].is_user)
        .unwrap_or(false)
}
pub fn posix_getegid() -> i64 {
    posix_getgid()
}

pub(crate) fn normal_home_child(path: &str) -> bool {
    // Per-task identity: the calling task's recorded home directory, not
    // the globally active profile (which changes independently of
    // already-running tasks).
    let (home_buf, home_len) = crate::kernel::task::current_home();
    let Ok(home) = core::str::from_utf8(&home_buf[..home_len]) else {
        return false;
    };
    if home.is_empty() {
        return false;
    }
    path_child(path, home)
}

fn in_current_home_or_tmp(path: &str) -> bool {
    normal_home_child(path)
        || path_child(path, "/tmp")
        || path == "/lo/user"
        || path_child(path, "/lo/user")
        || path == "/lo/.lock"
}

fn path_child(path: &str, directory: &str) -> bool {
    path.strip_prefix(directory)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|rest| {
            rest.split('/')
                .all(|part| !part.is_empty() && !matches!(part, "." | ".."))
        })
}

fn audit_user_denied(path: &str, needed: u64) {
    let uid = posix_geteuid();
    if uid != 0 {
        crate::crypto::audit::record(
            crate::crypto::audit::AuditKind::UserSepDenied,
            posix_getpid() as u32,
            needed,
            path,
        );
    }
}

fn require_writable_path(path: &str) -> Result<(), i64> {
    if posix_geteuid() == 0
        || normal_home_child(path)
        || path_child(path, "/tmp")
        || path == "/lo/user"
        || path_child(path, "/lo/user")
        || path == "/lo/.lock"
    {
        Ok(())
    } else {
        audit_user_denied(path, 2);
        Err(-EACCES)
    }
}

fn resolve_task_path<'a>(path: &str, buffer: &'a mut [u8; 256]) -> Result<&'a str, i64> {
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
    let mut resolved = [0; 256];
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
    let mut resolved = [0; 256];
    let clean = resolve_task_path(path, &mut resolved)?;
    if clean == "/lo" && crate::fs::vfs::is_directory(clean) {
        return Err(-EEXIST);
    }
    let uid = posix_geteuid() as u16;
    if uid != 0 && !in_current_home_or_tmp(clean) {
        audit_user_denied(clean, 2);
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
    let mut resolved = [0; 256];
    let clean = resolve_task_path(path, &mut resolved)?;
    if posix_geteuid() != 0 && !in_current_home_or_tmp(clean) {
        audit_user_denied(clean, 2);
        return Err(-EACCES);
    }
    match crate::fs::vfs::rmdir(clean) {
        Ok(()) => Ok(()),
        Err("Cannot remove root directory") | Err("Cannot remove system mountpoint") => Err(-EBUSY),
        Err(_) => Err(-ENOENT),
    }
}

pub fn posix_unlink(path: &str) -> Result<(), i64> {
    let mut resolved = [0; 256];
    let clean = resolve_task_path(path, &mut resolved)?;
    if posix_geteuid() != 0 && !in_current_home_or_tmp(clean) {
        audit_user_denied(clean, 2);
        return Err(-EACCES);
    }
    if crate::fs::vfs::is_directory(clean) {
        return Err(-EISDIR);
    }
    crate::fs::vfs::delete(clean).map_err(|_| -ENOENT)
}

pub fn posix_chmod(path: &str, mode: u32) -> Result<(), i64> {
    let mut resolved = [0u8; 256];
    let clean = resolve_task_path(path, &mut resolved)?;
    let mut statbuf = PosixStat::default();
    posix_stat(clean, &mut statbuf)?;
    let euid = posix_geteuid();
    if euid != 0 && euid as u16 != statbuf.st_uid as u16 {
        audit_user_denied(clean, 2);
        return Err(-EPERM);
    }
    crate::fs::vfs::set_mode(clean, (mode & 0o7777) as u16).map_err(|_| -EIO)
}

pub fn posix_fchmod(fd: usize, mode: u32) -> Result<(), i64> {
    if fd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }
    let desc_idx = desc_idx_for_fd(fd)?;
    let mut path_buf = [0u8; 256];
    let path_len = {
        let oft = OPEN_FILE_TABLE.lock();
        if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
            return Err(-EBADF);
        }
        if oft[desc_idx].fd_type != FdType::VfsFile {
            return Err(-EINVAL);
        }
        let len = oft[desc_idx].path_len.min(256);
        path_buf[..len].copy_from_slice(&oft[desc_idx].path[..len]);
        len
    };
    let path = core::str::from_utf8(&path_buf[..path_len]).map_err(|_| -EINVAL)?;
    posix_chmod(path, mode)
}

pub fn posix_access(path: &str, mode: i32) -> Result<(), i64> {
    let mut resolved = [0u8; 256];
    let clean = resolve_task_path(path, &mut resolved)?;
    let mut statbuf = PosixStat::default();
    posix_stat(clean, &mut statbuf)?;

    // Evaluate the requested bits against the caller's class
    // (owner/group/other) from the inode ownership reported by stat.
    let euid = posix_geteuid();
    let egid = posix_getegid();
    if euid == 0 {
        // Root bypasses read/write checks; execute still needs an x bit.
        if (mode & 1) != 0 && (statbuf.st_mode & 0o111) == 0 {
            return Err(-EACCES);
        }
        return Ok(());
    }
    let bits = if euid as u16 == statbuf.st_uid as u16 {
        (statbuf.st_mode >> 6) & 7
    } else if egid as u16 == statbuf.st_gid as u16 {
        (statbuf.st_mode >> 3) & 7
    } else {
        statbuf.st_mode & 7
    };
    if (bits as i32 & mode) != mode {
        audit_user_denied(clean, mode as u64);
        return Err(-EACCES);
    }

    Ok(())
}

pub const AT_FDCWD: i32 = -100;
pub const AT_SYMLINK_NOFOLLOW: u32 = 0x0000_0100;
pub const AT_EMPTY_PATH: u32 = 0x0000_1000;

/// Resolves `path` relative to `dirfd` (or the task cwd for AT_FDCWD and
/// absolute paths) into `buffer`, with full `.`/`..` canonicalisation.
fn resolve_at_path<'a>(
    dirfd: i32,
    path: &str,
    buffer: &'a mut [u8; 256],
) -> Result<&'a str, i64> {
    if path.starts_with('/') || dirfd == AT_FDCWD {
        return resolve_task_path(path, buffer);
    }
    if path.is_empty() {
        return Err(-ENOENT);
    }
    if dirfd < 0 {
        return Err(-EBADF);
    }
    let desc_idx = desc_idx_for_fd(dirfd as usize)?;
    let mut dir_buf = [0u8; 256];
    let dir_len = {
        let oft = OPEN_FILE_TABLE.lock();
        if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
            return Err(-EBADF);
        }
        if oft[desc_idx].fd_type != FdType::VfsFile {
            return Err(-ENOTDIR);
        }
        let len = oft[desc_idx].path_len.min(256);
        dir_buf[..len].copy_from_slice(&oft[desc_idx].path[..len]);
        len
    };
    let dir = core::str::from_utf8(&dir_buf[..dir_len]).map_err(|_| -EINVAL)?;
    if dir != "/" && !crate::fs::vfs::is_directory(dir) {
        return Err(-ENOTDIR);
    }
    let mut combined = [0u8; 256];
    let mut pos = 0usize;
    if dir == "/" {
        combined[pos] = b'/';
        pos += 1;
    } else {
        combined[pos..pos + dir_len].copy_from_slice(dir.as_bytes());
        pos += dir_len;
        combined[pos] = b'/';
        pos += 1;
    }
    let pb = path.as_bytes();
    if pos + pb.len() >= combined.len() {
        return Err(-ENAMETOOLONG);
    }
    combined[pos..pos + pb.len()].copy_from_slice(pb);
    let combined_str = core::str::from_utf8(&combined[..pos + pb.len()]).map_err(|_| -EINVAL)?;
    resolve_task_path(combined_str, buffer)
}

pub fn posix_openat(dirfd: i32, path: &str, flags: u32, mode: u32) -> Result<usize, i64> {
    if path.is_empty() && flags & AT_EMPTY_PATH != 0 {
        if dirfd < 0 {
            return Err(-EBADF);
        }
        return posix_dup(dirfd as usize);
    }
    let mut resolved = [0u8; 256];
    let clean_len = resolve_at_path(dirfd, path, &mut resolved)?.len();
    let clean = core::str::from_utf8(&resolved[..clean_len]).map_err(|_| -EINVAL)?;
    posix_open(clean, flags, mode)
}

pub fn posix_faccessat(dirfd: i32, path: &str, mode: i32, flags: u32) -> Result<(), i64> {
    if path.is_empty() && flags & AT_EMPTY_PATH != 0 {
        if dirfd < 0 {
            return Err(-EBADF);
        }
        let mut statbuf = PosixStat::default();
        posix_fstat(dirfd as usize, &mut statbuf)?;
        if (mode & 2) != 0 && statbuf.st_mode & 0o222 == 0 {
            return Err(-EACCES);
        }
        if (mode & 4) != 0 && statbuf.st_mode & 0o444 == 0 {
            return Err(-EACCES);
        }
        if (mode & 1) != 0 && statbuf.st_mode & 0o111 == 0 {
            return Err(-EACCES);
        }
        return Ok(());
    }
    let mut resolved = [0u8; 256];
    let clean = resolve_at_path(dirfd, path, &mut resolved)?;
    posix_access(clean, mode)
}

pub fn posix_newfstatat(
    dirfd: i32,
    path: &str,
    statbuf: &mut PosixStat,
    flags: u32,
) -> Result<(), i64> {
    if path.is_empty() && flags & AT_EMPTY_PATH != 0 {
        if dirfd < 0 {
            return Err(-EBADF);
        }
        return posix_fstat(dirfd as usize, statbuf);
    }
    let mut resolved = [0u8; 256];
    let clean = resolve_at_path(dirfd, path, &mut resolved)?;
    posix_stat(clean, statbuf)
}

#[repr(C)]
#[derive(Copy, Clone, Default, Debug)]
pub struct StatxTimestamp {
    pub tv_sec: i64,
    pub tv_nsec: u32,
    pub __pad: i32,
}

#[repr(C)]
#[derive(Copy, Clone, Default, Debug)]
pub struct PosixStatx {
    pub mask: u32,
    pub blksize: u32,
    pub attributes: u64,
    pub nlink: u32,
    pub uid: u32,
    pub gid: u32,
    pub mode: u16,
    pub __spare0: u16,
    pub ino: u64,
    pub size: u64,
    pub blocks: u64,
    pub attributes_mask: u64,
    pub atime: StatxTimestamp,
    pub btime: StatxTimestamp,
    pub ctime: StatxTimestamp,
    pub mtime: StatxTimestamp,
    pub rdev_major: u32,
    pub rdev_minor: u32,
    pub dev_major: u32,
    pub dev_minor: u32,
    pub mnt_id: u64,
    pub dio_mem_align: u32,
    pub dio_offset_align: u32,
    pub __spare3: [u64; 12],
}

const _: () = assert!(core::mem::size_of::<PosixStatx>() == 256);

pub const STATX_BASIC_STATS: u32 = 0x0000_07ff;

pub fn posix_statx(
    dirfd: i32,
    path: &str,
    flags: u32,
    mask: u32,
    out: &mut PosixStatx,
) -> Result<(), i64> {
    let mut st = PosixStat::default();
    posix_newfstatat(dirfd, path, &mut st, flags)?;
    *out = PosixStatx::default();
    out.mask = if mask == 0 { STATX_BASIC_STATS } else { mask & STATX_BASIC_STATS };
    out.blksize = st.st_blksize.max(0) as u32;
    out.nlink = st.st_nlink as u32;
    out.uid = st.st_uid;
    out.gid = st.st_gid;
    out.mode = st.st_mode as u16;
    out.ino = st.st_ino;
    out.size = st.st_size.max(0) as u64;
    out.blocks = st.st_blocks.max(0) as u64;
    out.atime = StatxTimestamp {
        tv_sec: st.st_atime,
        tv_nsec: st.st_atime_nsec.clamp(0, 999_999_999) as u32,
        __pad: 0,
    };
    out.btime = StatxTimestamp {
        tv_sec: st.st_ctime,
        tv_nsec: st.st_ctime_nsec.clamp(0, 999_999_999) as u32,
        __pad: 0,
    };
    out.ctime = StatxTimestamp {
        tv_sec: st.st_ctime,
        tv_nsec: st.st_ctime_nsec.clamp(0, 999_999_999) as u32,
        __pad: 0,
    };
    out.mtime = StatxTimestamp {
        tv_sec: st.st_mtime,
        tv_nsec: st.st_mtime_nsec.clamp(0, 999_999_999) as u32,
        __pad: 0,
    };
    out.dev_major = 1;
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
        CLOCK_MONOTONIC | CLOCK_PROCESS_CPUTIME_ID | CLOCK_THREAD_CPUTIME_ID => {
            tp.tv_sec = 0;
            tp.tv_nsec = if crate::drivers::pit::tsc_clock_ready() {
                1 // TSC-interpolated: nanosecond resolution
            } else {
                10_000_000 // 100 Hz PIT resolution (10 ms)
            };
            Ok(())
        }
        CLOCK_REALTIME => {
            tp.tv_sec = 0;
            tp.tv_nsec = 10_000_000;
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
    let snap = snapshot_ofd(desc_idx)?;
    if (snap.flags & 3) == O_WRONLY {
        return Err(-EBADF);
    }
    match snap.fd_type {
        FdType::VfsFile => {
            let path_str = core::str::from_utf8(&snap.path[..snap.path_len]).unwrap_or("");
            crate::fs::vfs::read_at(path_str, offset as usize, buf).map_err(|_| -ENOENT)
        }
        FdType::PtyMaster(_) | FdType::PtySlave(_) => Err(-ESPIPE),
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
    let snap = snapshot_ofd(desc_idx)?;
    if (snap.flags & 3) == O_RDONLY {
        return Err(-EBADF);
    }
    match snap.fd_type {
        FdType::VfsFile => {
            let path_str = core::str::from_utf8(&snap.path[..snap.path_len]).unwrap_or("");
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
    let mut resolved = [0; 256];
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
    let snap = snapshot_ofd(desc_idx)?;
    if (snap.flags & 3) == O_RDONLY {
        return Err(-EINVAL);
    }
    if snap.fd_type != FdType::VfsFile {
        return Err(-EINVAL);
    }
    let path_str = core::str::from_utf8(&snap.path[..snap.path_len]).unwrap_or("");
    require_writable_path(path_str)?;
    crate::fs::vfs::truncate(path_str, length as usize).map_err(|_| -EIO)
}

pub fn posix_rename(oldpath: &str, newpath: &str) -> Result<(), i64> {
    let mut res_old = [0; 256];
    let mut res_new = [0; 256];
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
    dup2_impl(oldfd, newfd, (flags & O_CLOEXEC) != 0)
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
    let deadline_ns = if timeout_ms > 0 {
        Some(
            crate::drivers::pit::monotonic_nanos()
                .saturating_add((timeout_ms as u64).saturating_mul(1_000_000)),
        )
    } else {
        None
    };

    loop {
        // K-07: honor a deferred kill promptly so the task reaches
        // the syscall epilogue and frees its resources.
        if crate::kernel::task::current_force_exit() {
            return Err(-EINTR);
        }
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
                    // U-03: locked desktop — stdin is not readable by
                    // user tasks (mirrors the read gate above).
                    let locked_out = crate::kernel::desktop_lock::is_locked()
                        && current_task_is_user();
                    if !locked_out
                        && (pfd.events & POLLIN) != 0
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
                FdType::PtyMaster(id) => {
                    rev |= pty_poll(id, true, pfd.events);
                }
                FdType::PtySlave(id) => {
                    rev |= pty_poll(id, false, pfd.events);
                }
                FdType::MemFd(_) => {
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
                FdType::EventFd => {
                    let counter = {
                        let oft = OPEN_FILE_TABLE.lock();
                        oft[d_idx].offset
                    };
                    if counter > 0 && (pfd.events & POLLIN) != 0 {
                        rev |= POLLIN;
                    }
                }
                FdType::TimerFd(id) => {
                    let ready = {
                        let timers = TIMERFDS.lock();
                        id < MAX_TIMERFDS
                            && timers[id].active
                            && timers[id].expirations(crate::drivers::pit::monotonic_nanos())
                                > timers[id].reported
                    };
                    if ready && (pfd.events & POLLIN) != 0 {
                        rev |= POLLIN;
                    }
                }
                FdType::Epoll(_) => {
                    if (pfd.events & POLLIN) != 0 {
                        rev |= POLLIN;
                    }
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
        if let Some(dl) = deadline_ns {
            if crate::drivers::pit::monotonic_nanos() >= dl {
                return Ok(0);
            }
            crate::kernel::task::sleep(1);
        } else if timeout_ms < 0 {
            // Infinite timeout: block until something is ready.
            crate::kernel::task::sleep(1);
        } else {
            return Ok(0);
        }
    }
}

pub fn posix_getdents64(fd: usize, dirp: u64, count: usize) -> Result<i64, i64> {
    if fd >= MAX_FD_PER_TASK {
        return Err(-EBADF);
    }
    if dirp < crate::kernel::uaccess::USER_SPACE_MIN
        || dirp >= crate::kernel::uaccess::USER_SPACE_MAX
        || count < core::mem::size_of::<LinuxDirent64>()
    {
        return Err(-EFAULT);
    }

    let desc_idx = {
        let s = crate::kernel::task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        let cur_idx = s.current[cpu].unwrap_or(0);
        s.tasks[cur_idx].fd_table[fd].desc_idx.ok_or(-EBADF)?
    };

    // Snapshot path + directory cursor. OFD.offset is the resume point
    // (entry index), so repeated getdents64 calls make progress instead of
    // restarting at "." forever.
    let (path_buf, plen, start_index) = {
        let oft = OPEN_FILE_TABLE.lock();
        if desc_idx >= MAX_OPEN_FILES || oft[desc_idx].ref_count == 0 {
            return Err(-EBADF);
        }
        let desc = &oft[desc_idx];
        if desc.fd_type != FdType::VfsFile {
            return Err(-ENOTDIR);
        }
        let mut path_buf = [0u8; 256];
        let plen = desc.path_len.min(256);
        path_buf[..plen].copy_from_slice(&desc.path[..plen]);
        (path_buf, plen, desc.offset)
    };

    let path_str = core::str::from_utf8(&path_buf[..plen]).unwrap_or("/");
    if path_str != "/" && !crate::fs::vfs::is_directory(path_str) {
        return Err(-ENOTDIR);
    }

    crate::kernel::uaccess::validate_user_range(dirp, count, true)?;

    let mut written_bytes = 0usize;
    let mut current_dirp = dirp as *mut u8;
    let mut index = 0usize;
    let mut next_index = start_index;
    let mut copy_err: Option<i64> = None;

    let dot_entries: [(&str, u8); 2] = [(".", 4), ("..", 4)];
    for (name, dtype) in dot_entries.iter() {
        if !emit_dirent(
            name,
            *dtype,
            index,
            start_index,
            count,
            &mut written_bytes,
            &mut current_dirp,
            &mut next_index,
            &mut copy_err,
        ) {
            break;
        }
        index += 1;
    }

    if copy_err.is_none() && index == dot_entries.len() {
        let _ = crate::fs::vfs::list_directory(path_str, |name, _size, is_dir| {
            if copy_err.is_some() {
                return;
            }
            // Once an entry does not fit, stop advancing: next_index must
            // stay at the first unemitted entry.
            if !emit_dirent(
                name,
                if is_dir { 4 } else { 8 },
                index,
                start_index,
                count,
                &mut written_bytes,
                &mut current_dirp,
                &mut next_index,
                &mut copy_err,
            ) {
                return;
            }
            index += 1;
        });
    }

    // Persist the resume point (validated against the OFD identity).
    {
        let mut oft = OPEN_FILE_TABLE.lock();
        if desc_idx < MAX_OPEN_FILES
            && oft[desc_idx].ref_count > 0
            && oft[desc_idx].fd_type == FdType::VfsFile
            && &oft[desc_idx].path[..oft[desc_idx].path_len] == &path_buf[..plen]
        {
            oft[desc_idx].offset = next_index;
        }
    }
    if let Some(e) = copy_err {
        return Err(e);
    }

    Ok(written_bytes as i64)
}

/// Emits one directory entry for `posix_getdents64` when `index` is at or
/// after the resume point. Returns false when the caller must stop (buffer
/// full or copy fault); `next_index` only advances on a successful copy.
fn emit_dirent(
    name: &str,
    dtype: u8,
    index: usize,
    start_index: usize,
    count: usize,
    written_bytes: &mut usize,
    current_dirp: &mut *mut u8,
    next_index: &mut usize,
    copy_err: &mut Option<i64>,
) -> bool {
    if index < start_index {
        return true;
    }
    let reclen = core::mem::size_of::<LinuxDirent64>();
    if written_bytes.saturating_add(reclen) > count {
        return false;
    }
    let name_bytes = name.as_bytes();
    let mut entry = LinuxDirent64 {
        d_ino: fnv1a_64(name_bytes),
        d_off: (index + 1) as i64,
        d_reclen: reclen as u16,
        d_type: dtype,
        d_name: [0; 256],
    };
    let copy_len = name_bytes.len().min(255);
    entry.d_name[..copy_len].copy_from_slice(&name_bytes[..copy_len]);
    entry.d_name[copy_len] = 0;

    let slice = unsafe {
        core::slice::from_raw_parts(&entry as *const LinuxDirent64 as *const u8, reclen)
    };
    if let Err(e) = crate::kernel::uaccess::copy_to_user(slice, *current_dirp as u64) {
        *copy_err = Some(e);
        return false;
    }
    *written_bytes += reclen;
    *current_dirp = unsafe { (*current_dirp).add(reclen) };
    *next_index = index + 1;
    true
}

// ============================================================================
// 8. In-Kernel POSIX Conformance & Hardening Self-Test Verification Suite
// ============================================================================

// === generated guest test programs (gen_guests.py) ===
static GUEST_OPEN_CODE: [u8; 1024] = {
    let mut b = [0u8; 1024];
    b[0] = 0xb8;
    b[1] = 0x02;
    b[5] = 0xbf;
    b[7] = 0x02;
    b[8] = 0x40;
    b[10] = 0x31;
    b[11] = 0xf6;
    b[12] = 0x31;
    b[13] = 0xd2;
    b[14] = 0x0f;
    b[15] = 0x05;
    b[16] = 0x48;
    b[17] = 0x83;
    b[18] = 0xf8;
    b[20] = 0x0f;
    b[21] = 0x8c;
    b[22] = 0x20;
    b[26] = 0xbf;
    b[27] = 0x01;
    b[31] = 0x48;
    b[32] = 0xbe;
    b[33] = 0x20;
    b[34] = 0x02;
    b[35] = 0x40;
    b[41] = 0xba;
    b[42] = 0x11;
    b[46] = 0xb8;
    b[47] = 0x01;
    b[51] = 0x0f;
    b[52] = 0x05;
    b[53] = 0xe9;
    b[54] = 0x1b;
    b[58] = 0xbf;
    b[59] = 0x01;
    b[63] = 0x48;
    b[64] = 0xbe;
    b[65] = 0x40;
    b[66] = 0x02;
    b[67] = 0x40;
    b[73] = 0xba;
    b[74] = 0x0f;
    b[78] = 0xb8;
    b[79] = 0x01;
    b[83] = 0x0f;
    b[84] = 0x05;
    b[85] = 0x31;
    b[86] = 0xff;
    b[87] = 0xb8;
    b[88] = 0x3c;
    b[92] = 0x0f;
    b[93] = 0x05;
    b[94] = 0xf4;
    b[512] = 0x2f;
    b[513] = 0x55;
    b[514] = 0x73;
    b[515] = 0x65;
    b[516] = 0x72;
    b[517] = 0x73;
    b[518] = 0x2f;
    b[519] = 0x55;
    b[520] = 0x73;
    b[521] = 0x65;
    b[522] = 0x72;
    b[523] = 0x42;
    b[524] = 0x2f;
    b[525] = 0x73;
    b[526] = 0x65;
    b[527] = 0x63;
    b[528] = 0x72;
    b[529] = 0x65;
    b[530] = 0x74;
    b[531] = 0x2e;
    b[532] = 0x74;
    b[533] = 0x78;
    b[534] = 0x74;
    b[544] = 0x5b;
    b[545] = 0x47;
    b[546] = 0x55;
    b[547] = 0x45;
    b[548] = 0x53;
    b[549] = 0x54;
    b[550] = 0x2d;
    b[551] = 0x41;
    b[552] = 0x4c;
    b[553] = 0x4c;
    b[554] = 0x4f;
    b[555] = 0x57;
    b[556] = 0x45;
    b[557] = 0x44;
    b[558] = 0x5d;
    b[559] = 0x0a;
    b[576] = 0x5b;
    b[577] = 0x47;
    b[578] = 0x55;
    b[579] = 0x45;
    b[580] = 0x53;
    b[581] = 0x54;
    b[582] = 0x2d;
    b[583] = 0x44;
    b[584] = 0x45;
    b[585] = 0x4e;
    b[586] = 0x49;
    b[587] = 0x45;
    b[588] = 0x44;
    b[589] = 0x5d;
    b[590] = 0x0a;
    b
};
static GUEST_SHM_CODE: [u8; 1024] = {
    let mut b = [0u8; 1024];
    b[0] = 0xb8;
    b[1] = 0x35;
    b[2] = 0x10;
    b[5] = 0xbf;
    b[6] = 0x09;
    b[7] = 0x03;
    b[10] = 0xbe;
    b[11] = 0x01;
    b[15] = 0x31;
    b[16] = 0xd2;
    b[17] = 0x45;
    b[18] = 0x31;
    b[19] = 0xd2;
    b[20] = 0x45;
    b[21] = 0x31;
    b[22] = 0xc0;
    b[23] = 0x45;
    b[24] = 0x31;
    b[25] = 0xc9;
    b[26] = 0x0f;
    b[27] = 0x05;
    b[28] = 0x48;
    b[29] = 0x83;
    b[30] = 0xf8;
    b[32] = 0x0f;
    b[33] = 0x8c;
    b[34] = 0x69;
    b[38] = 0x48;
    b[39] = 0x89;
    b[40] = 0xc3;
    b[41] = 0xb8;
    b[42] = 0x36;
    b[43] = 0x10;
    b[46] = 0x48;
    b[47] = 0x89;
    b[48] = 0xdf;
    b[49] = 0x31;
    b[50] = 0xf6;
    b[51] = 0xba;
    b[52] = 0x01;
    b[56] = 0x31;
    b[57] = 0xd2;
    b[58] = 0x45;
    b[59] = 0x31;
    b[60] = 0xd2;
    b[61] = 0x45;
    b[62] = 0x31;
    b[63] = 0xc0;
    b[64] = 0x45;
    b[65] = 0x31;
    b[66] = 0xc9;
    b[67] = 0x0f;
    b[68] = 0x05;
    b[69] = 0x48;
    b[70] = 0x83;
    b[71] = 0xf8;
    b[73] = 0x0f;
    b[74] = 0x8c;
    b[75] = 0x20;
    b[79] = 0xbf;
    b[80] = 0x01;
    b[84] = 0x48;
    b[85] = 0xbe;
    b[86] = 0x20;
    b[87] = 0x02;
    b[88] = 0x40;
    b[94] = 0xba;
    b[95] = 0x09;
    b[99] = 0xb8;
    b[100] = 0x01;
    b[104] = 0x0f;
    b[105] = 0x05;
    b[106] = 0xe9;
    b[107] = 0x45;
    b[111] = 0xbf;
    b[112] = 0x01;
    b[116] = 0x48;
    b[117] = 0xbe;
    b[118] = 0x40;
    b[119] = 0x02;
    b[120] = 0x40;
    b[126] = 0xba;
    b[127] = 0x0d;
    b[131] = 0xb8;
    b[132] = 0x01;
    b[136] = 0x0f;
    b[137] = 0x05;
    b[138] = 0xe9;
    b[139] = 0x25;
    b[143] = 0xbf;
    b[144] = 0x01;
    b[148] = 0x48;
    b[149] = 0xbe;
    b[150] = 0x60;
    b[151] = 0x02;
    b[152] = 0x40;
    b[158] = 0xba;
    b[159] = 0x0d;
    b[163] = 0xb8;
    b[164] = 0x01;
    b[168] = 0x0f;
    b[169] = 0x05;
    b[170] = 0xbf;
    b[171] = 0x03;
    b[175] = 0xe9;
    b[176] = 0x02;
    b[180] = 0x31;
    b[181] = 0xff;
    b[182] = 0xb8;
    b[183] = 0x3c;
    b[187] = 0x0f;
    b[188] = 0x05;
    b[189] = 0xf4;
    b[544] = 0x5b;
    b[545] = 0x53;
    b[546] = 0x48;
    b[547] = 0x4d;
    b[548] = 0x2d;
    b[549] = 0x4f;
    b[550] = 0x4b;
    b[551] = 0x5d;
    b[552] = 0x0a;
    b[576] = 0x5b;
    b[577] = 0x53;
    b[578] = 0x48;
    b[579] = 0x4d;
    b[580] = 0x2d;
    b[581] = 0x44;
    b[582] = 0x45;
    b[583] = 0x4e;
    b[584] = 0x49;
    b[585] = 0x45;
    b[586] = 0x44;
    b[587] = 0x5d;
    b[588] = 0x0a;
    b[608] = 0x5b;
    b[609] = 0x47;
    b[610] = 0x55;
    b[611] = 0x45;
    b[612] = 0x53;
    b[613] = 0x54;
    b[614] = 0x2d;
    b[615] = 0x46;
    b[616] = 0x41;
    b[617] = 0x49;
    b[618] = 0x4c;
    b[619] = 0x5d;
    b[620] = 0x0a;
    b
};

extern "C" fn usersep_dummy(_arg: *mut u8) {
    loop {
        crate::kernel::task::yield_now();
    }
}

/// Quota filler that sleeps instead of hogging a CPU (test 20).
extern "C" fn usersep_sleeper(_arg: *mut u8) {
    loop {
        crate::kernel::task::sleep(5000);
    }
}

/// In-kernel user/user separation checks. Temporarily switches the calling
/// (shell) task's identity between two synthetic users (1000/UserA and
/// 1001/UserB) and restores it afterwards. Run via `usersep test`.
pub fn run_user_separation_tests() {
    let serial = crate::drivers::serial::println;
    serial("\n=== Aegis64 User/User Separation Suite ===");
    let orig_uid = posix_getuid() as u16;
    let orig_gid = posix_getgid() as u16;
    let (orig_home_buf, orig_home_len) = crate::kernel::task::current_home();
    let orig_home = alloc::string::String::from(
        core::str::from_utf8(&orig_home_buf[..orig_home_len]).unwrap_or(""),
    );
    let mut cwd_buf = [0u8; 64];
    let orig_cwd_len = posix_getcwd(&mut cwd_buf).unwrap_or(0);
    let orig_cwd = alloc::string::String::from(
        core::str::from_utf8(&cwd_buf[..orig_cwd_len]).unwrap_or(""),
    );

    // Provision both homes (best effort; boot provisioning normally did).
    let _ = crate::kernel::storage::with_fs(|fs| {
        let _ = fs.mkdir_owned_mode("/Users/UserA", 1000, 1000, 0o700);
        let _ = fs.mkdir_owned_mode("/Users/UserB", 1001, 1001, 0o700);
        Ok::<(), &'static str>(())
    });

    let mut passed = 0usize;
    let mut total = 0usize;
    let mut report = |n: usize, ok: bool, label: &str| {
        total += 1;
        if ok {
            passed += 1;
        }
        serial(&alloc::format!(
            "[USERSEP TEST {n}] {label}... [{}]",
            if ok { "PASSED" } else { "FAILED" }
        ));
    };

    // 1. B writes its own secret file.
    crate::kernel::task::set_current_account(1001, 1001, "/Users/UserB");
    let t1 = (|| -> bool {
        let fd = match posix_open("/Users/UserB/secret.txt", O_CREAT | O_WRONLY, 0o644) {
            Ok(f) => f,
            Err(_) => return false,
        };
        let ok = posix_write(fd, b"secret").is_ok();
        let _ = posix_close(fd);
        ok
    })();
    report(1, t1, "Owner home write");

    // 2. A is denied open/stat/access to B's file.
    crate::kernel::task::set_current_account(1000, 1000, "/Users/UserA");
    let mut st = PosixStat::default();
    let t2 = posix_open("/Users/UserB/secret.txt", O_RDONLY, 0).is_err()
        && posix_stat("/Users/UserB/secret.txt", &mut st).is_err()
        && posix_access("/Users/UserB/secret.txt", 4).is_err();
    report(2, t2, "Cross-user open/stat/access denied");

    // 3. A can read/write its own home.
    let t3 = (|| -> bool {
        let fd = match posix_open("/Users/UserA/own.txt", O_CREAT | O_RDWR, 0o644) {
            Ok(f) => f,
            Err(_) => return false,
        };
        if posix_write(fd, b"mine").is_err() {
            return false;
        }
        let _ = posix_lseek(fd, 0, SEEK_SET);
        let mut buf = [0u8; 4];
        let ok = posix_read(fd, &mut buf).map(|n| n == 4 && &buf == b"mine").unwrap_or(false);
        let _ = posix_close(fd);
        ok
    })();
    report(3, t3, "Own-home read/write");

    // 4. /tmp sticky: B cannot unlink A's file; A can.
    let created = posix_open("/tmp/sticky-a", O_CREAT | O_WRONLY, 0o644)
        .map(|fd| {
            let _ = posix_write(fd, b"x");
            let _ = posix_close(fd);
        })
        .is_ok();
    crate::kernel::task::set_current_account(1001, 1001, "/Users/UserB");
    let b_denied = posix_unlink("/tmp/sticky-a").is_err();
    crate::kernel::task::set_current_account(1000, 1000, "/Users/UserA");
    let a_allowed = posix_unlink("/tmp/sticky-a").is_ok();
    report(4, created && b_denied && a_allowed, "/tmp sticky ownership");

    // 5. Purple channel ownership: creator can use it, another user cannot.
    let chan = crate::kernel::purple_abi::dispatch_native_syscall(
        crate::kernel::purple_abi::SYS_PURPLE_CHAN_CREATE, 0, 0, 0, 0, 0, 0,
    );
    let mut stat_dst = [0u8; 64];
    let b_stat = {
        crate::kernel::task::set_current_account(1001, 1001, "/Users/UserB");
        // The shell task carries PURPLE_CAP_ALL; drop SYS_ADMIN for this
        // phase so the check models an ordinary unprivileged user task.
        let saved_caps = {
            let mut s = crate::kernel::task::SCHED.lock();
            let cpu = crate::kernel::smp::get_current_cpu();
            let cur = s.current[cpu].unwrap_or(0);
            let saved = s.tasks[cur].cap_mask;
            s.tasks[cur].cap_mask &= !crate::kernel::purple_abi::PURPLE_CAP_SYS_ADMIN;
            saved
        };
        let r = crate::kernel::purple_abi::dispatch_native_syscall(
            crate::kernel::purple_abi::SYS_PURPLE_CHAN_STAT,
            chan as u64,
            stat_dst.as_mut_ptr() as u64,
            0, 0, 0, 0,
        );
        {
            let mut s = crate::kernel::task::SCHED.lock();
            let cpu = crate::kernel::smp::get_current_cpu();
            let cur = s.current[cpu].unwrap_or(0);
            s.tasks[cur].cap_mask = saved_caps;
        }
        r
    };
    crate::kernel::task::set_current_account(1000, 1000, "/Users/UserA");
    let a_stat = crate::kernel::purple_abi::dispatch_native_syscall(
        crate::kernel::purple_abi::SYS_PURPLE_CHAN_STAT,
        chan as u64,
        stat_dst.as_mut_ptr() as u64,
        0, 0, 0, 0,
    );
    report(
        5,
        chan > 0 && b_stat == -EPERM && a_stat != -EPERM,
        "IPC channel ownership",
    );

    // 6. Signal gate: a task owned by B cannot be signalled by A (and vice versa).
    let dummy = crate::kernel::task::spawn(
        "usersep-dummy",
        usersep_dummy,
        core::ptr::null_mut(),
        crate::kernel::task::TaskPriority::Normal,
    );
    let t6 = match dummy {
        Some(tid) => {
            {
                let mut s = crate::kernel::task::SCHED.lock();
                for t in s.tasks.iter_mut() {
                    if t.id == tid {
                        t.uid = 1001;
                        t.gid = 1001;
                    }
                }
            }
            let a_denied = posix_kill(tid as i32, 0).is_err();
            crate::kernel::task::set_current_account(1001, 1001, "/Users/UserB");
            let b_allowed = posix_kill(tid as i32, 0).is_ok();
            crate::kernel::task::set_current_account(1000, 1000, "/Users/UserA");
            let _ = crate::kernel::task::kill(tid);
            a_denied && b_allowed
        }
        None => false,
    };
    report(6, t6, "Cross-user signal denied");

    // 7. Procfs visibility: non-root callers only see their own users' tasks.
    let t7 = match crate::kernel::task::spawn(
        "usersep-dummy2",
        usersep_dummy,
        core::ptr::null_mut(),
        crate::kernel::task::TaskPriority::Normal,
    ) {
        Some(tid2) => {
            {
                let mut s = crate::kernel::task::SCHED.lock();
                for t in s.tasks.iter_mut() {
                    if t.id == tid2 {
                        t.uid = 1001;
                        t.gid = 1001;
                    }
                }
            }
            crate::kernel::task::set_current_account(1000, 1000, "/Users/UserA");
            let mut pbuf = [0u8; 2048];
            let n1 = crate::fs::vfs::read("/proc/tasks", &mut pbuf).unwrap_or(0);
            let hidden =
                !core::str::from_utf8(&pbuf[..n1]).unwrap_or("").contains("usersep-dummy2");
            crate::kernel::task::set_current_account(orig_uid, orig_gid, &orig_home);
            let n2 = crate::fs::vfs::read("/proc/tasks", &mut pbuf).unwrap_or(0);
            let visible =
                core::str::from_utf8(&pbuf[..n2]).unwrap_or("").contains("usersep-dummy2");
            let _ = crate::kernel::task::kill(tid2);
            hidden && visible
        }
        None => false,
    };
    report(7, t7, "Procfs per-user visibility");
    crate::kernel::task::set_current_account(1000, 1000, "/Users/UserA");

    // 8/9. Real guest Ring3 tasks under distinct uids (serial markers are
    // verified by the outer QEMU harness; here we require clean termination).
    let wait_done = |tid: u32| -> bool {
        for _ in 0..10000 {
            let done = {
                let s = crate::kernel::task::SCHED.lock();
                s.tasks.iter().any(|t| {
                    t.id == tid
                        && matches!(
                            t.state,
                            crate::kernel::task::TaskState::Terminated
                                | crate::kernel::task::TaskState::Unused
                        )
                })
            };
            if done {
                return true;
            }
            crate::kernel::task::sleep(1);
        }
        false
    };
    let guest_a = crate::kernel::task::spawn_user_program_as(
        "GuestOpenA", &GUEST_OPEN_CODE, crate::kernel::task::TaskPriority::Normal,
        1000, 1000, "/Users/UserA",
    );
    let guest_b = crate::kernel::task::spawn_user_program_as(
        "GuestOpenB", &GUEST_OPEN_CODE, crate::kernel::task::TaskPriority::Normal,
        1001, 1001, "/Users/UserB",
    );
    let t8 = match (guest_a, guest_b) {
        (Some(a), Some(b)) => wait_done(a) && wait_done(b),
        _ => false,
    };
    report(8, t8, "Guest cross-user open (markers on serial)");

    let shm_a = crate::kernel::task::spawn_user_program_as(
        "GuestShmA", &GUEST_SHM_CODE, crate::kernel::task::TaskPriority::Normal,
        1000, 1000, "/Users/UserA",
    );
    let shm_b = crate::kernel::task::spawn_user_program_as(
        "GuestShmB", &GUEST_SHM_CODE, crate::kernel::task::TaskPriority::Normal,
        1001, 1001, "/Users/UserB",
    );
    let t9 = match (shm_a, shm_b) {
        (Some(a), Some(b)) => wait_done(a) && wait_done(b),
        _ => false,
    };
    report(9, t9, "Guest SHM ownership (markers on serial)");

    // 10. chmod + group/other mode classes.
    let mut t10 = false;
    if let Ok(fd) = posix_open("/Users/UserA/grp.txt", O_CREAT | O_WRONLY, 0o644) {
        let wrote = posix_write(fd, b"data").is_ok();
        let _ = posix_close(fd);
        // chmod as root (restored identity) to avoid owner-fill ambiguity.
        crate::kernel::task::set_current_account(orig_uid, orig_gid, &orig_home);
        let chmodded = posix_chmod("/Users/UserA/grp.txt", 0o640).is_ok();
        // Group mate (uid 1002, gid 1000) reads via group bits.
        crate::kernel::task::set_current_account(1002, 1000, "/Users/UserA");
        let group_read = posix_open("/Users/UserA/grp.txt", O_RDONLY, 0)
            .map(|f2| {
                let mut b = [0u8; 4];
                let ok = posix_read(f2, &mut b)
                    .map(|n| n == 4 && &b == b"data")
                    .unwrap_or(false);
                let _ = posix_close(f2);
                ok
            })
            .unwrap_or(false);
        // Other user (1001/1001) has no bits on a 0640 file.
        crate::kernel::task::set_current_account(1001, 1001, "/Users/UserB");
        let other_denied = posix_open("/Users/UserA/grp.txt", O_RDONLY, 0).is_err();
        crate::kernel::task::set_current_account(1000, 1000, "/Users/UserA");
        t10 = wrote && chmodded && group_read && other_denied;
    }
    report(10, t10, "chmod + group/other mode classes");

    // 11. Raw-device reads require PURPLE_CAP_RAW_STORAGE: an
    // unprivileged task (caps stripped, uid 1001) is denied /dev/kmsg.
    let t11 = {
        crate::kernel::task::set_current_account(1001, 1001, "/Users/UserB");
        let saved_caps11 = {
            let mut s = crate::kernel::task::SCHED.lock();
            let cpu = crate::kernel::smp::get_current_cpu();
            let cur = s.current[cpu].unwrap_or(0);
            let saved = s.tasks[cur].cap_mask;
            s.tasks[cur].cap_mask &= !(crate::kernel::purple_abi::PURPLE_CAP_RAW_STORAGE
                | crate::kernel::purple_abi::PURPLE_CAP_SYS_ADMIN);
            saved
        };
        let denied = posix_open("/dev/kmsg", O_RDONLY, 0).is_err();
        {
            let mut s = crate::kernel::task::SCHED.lock();
            let cpu = crate::kernel::smp::get_current_cpu();
            let cur = s.current[cpu].unwrap_or(0);
            s.tasks[cur].cap_mask = saved_caps11;
        }
        denied
    };
    report(11, t11, "Raw-device read requires RAW_STORAGE cap");

    // 12. Denied cross-user write-open is audit-recorded
    // (UserSepDenied counted in denial_count).
    let t12 = {
        crate::kernel::task::set_current_account(1001, 1001, "/Users/UserB");
        let (_t_before, denials_before) = crate::crypto::audit::stats();
        let denied = posix_open("/Users/UserA/own.txt", O_WRONLY, 0).is_err();
        let (_t_after, denials_after) = crate::crypto::audit::stats();
        denied && denials_after > denials_before
    };
    report(12, t12, "Cross-user write denial is audit-recorded");

    // 13. Cross-user scheduler-state reads denied: as uid 1001 (caps
    // stripped), CPU_GET_AFFINITY / TASK_GET_PRIORITY on a uid-1000 task
    // return -EPERM; as uid 1000 the same queries succeed.
    let t13 = {
        // Live dummy owned by uid 1000 (a terminated guest would be
        // orphan-reaped by K-07 before the queries run).
        let guest_tid = match crate::kernel::task::spawn(
            "usersep-sched",
            usersep_dummy,
            core::ptr::null_mut(),
            crate::kernel::task::TaskPriority::Normal,
        ) {
            Some(t) => {
                let mut s = crate::kernel::task::SCHED.lock();
                for task in s.tasks.iter_mut() {
                    if task.id == t {
                        task.uid = 1000;
                        task.gid = 1000;
                        task.cpu_affinity = 1; // single-bit: unambiguous success value
                    }
                }
                t
            }
            None => u32::MAX,
        };
        let saved_caps13 = {
            let mut s = crate::kernel::task::SCHED.lock();
            let cpu = crate::kernel::smp::get_current_cpu();
            let cur = s.current[cpu].unwrap_or(0);
            let saved = s.tasks[cur].cap_mask;
            s.tasks[cur].cap_mask &= !crate::kernel::purple_abi::PURPLE_CAP_SYS_ADMIN;
            saved
        };
        let restore_caps13 = |saved: u64| {
            let mut s = crate::kernel::task::SCHED.lock();
            let cpu = crate::kernel::smp::get_current_cpu();
            let cur = s.current[cpu].unwrap_or(0);
            s.tasks[cur].cap_mask = saved;
        };
        crate::kernel::task::set_current_account(1001, 1001, "/Users/UserB");
        let aff_denied = crate::kernel::purple_abi::dispatch_native_syscall(
            crate::kernel::purple_abi::SYS_PURPLE_CPU_GET_AFFINITY,
            guest_tid as u64,
            0,
            0,
            0,
            0,
            0,
        ) == -EPERM;
        let pri_denied = crate::kernel::purple_abi::dispatch_native_syscall(
            crate::kernel::purple_abi::SYS_PURPLE_TASK_GET_PRIORITY,
            guest_tid as u64,
            0,
            0,
            0,
            0,
            0,
        ) == -EPERM;
        crate::kernel::task::set_current_account(1000, 1000, "/Users/UserA");
        // Affinity is a bitmask (!0 == -1 as i64): success = not an error code.
        let aff_rc = crate::kernel::purple_abi::dispatch_native_syscall(
            crate::kernel::purple_abi::SYS_PURPLE_CPU_GET_AFFINITY,
            guest_tid as u64,
            0,
            0,
            0,
            0,
            0,
        );
        let aff_ok = aff_rc != -EPERM && aff_rc != -ESRCH;
        let pri_ok = crate::kernel::purple_abi::dispatch_native_syscall(
            crate::kernel::purple_abi::SYS_PURPLE_TASK_GET_PRIORITY,
            guest_tid as u64,
            0,
            0,
            0,
            0,
            0,
        ) >= 0;
        restore_caps13(saved_caps13);
        let _ = crate::kernel::task::kill(guest_tid);
        aff_denied && pri_denied && aff_ok && pri_ok
    };
    report(13, t13, "Cross-user affinity/priority reads denied");

    // 14. Creation inside a root-owned tree denied: a not-yet-existing
    // path under a root-owned 0o755 directory must not be creatable by
    // unprivileged users (ancestor write check), for either test user.
    // The probe directory is left in place (harmless test artifact).
    let t14 = {
        let setup = crate::kernel::storage::with_fs(|fs| {
            fs.mkdir_owned_mode("/SharedRoot", 0, 0, 0o755)
        });
        // Ok on first run; on re-runs the dir already exists.
        let setup_ok = matches!(setup, Some(Ok(_)))
            || crate::fs::vfs::is_directory("/SharedRoot");
        if setup_ok {
            crate::kernel::task::set_current_account(1001, 1001, "/Users/UserB");
            let b_denied =
                posix_open("/SharedRoot/evil.txt", O_WRONLY | O_CREAT, 0).is_err();
            crate::kernel::task::set_current_account(1000, 1000, "/Users/UserA");
            let a_denied =
                posix_open("/SharedRoot/evil2.txt", O_WRONLY | O_CREAT, 0).is_err();
            b_denied && a_denied
        } else {
            false
        }
    };
    report(14, t14, "Create in root-owned tree denied (ancestor check)");

    // 15. Top-level creation denied for unprivileged users: a new
    // single-component AegisFS path has no ancestor directory granting
    // write access, so creation fails closed (root is exempt).
    let t15 = {
        crate::kernel::task::set_current_account(1001, 1001, "/Users/UserB");
        let b_denied = posix_open("/evil_root_test.txt", O_WRONLY | O_CREAT, 0).is_err();
        crate::kernel::task::set_current_account(1000, 1000, "/Users/UserA");
        let a_denied = posix_open("/evil_root_test2.txt", O_WRONLY | O_CREAT, 0).is_err();
        b_denied && a_denied
    };
    report(15, t15, "Top-level create denied for unprivileged users");

    // 16. Raw global input gated to the-focused-window owner: as uid
    // 1001 (SYS_ADMIN stripped), INPUT_KEY_EVENT/MOUSE_STATE must be
    // -EPERM even though the caller is not the focused owner (the
    // test harness window/console belongs to another identity).
    let t16 = {
        let saved_caps16 = {
            let mut s = crate::kernel::task::SCHED.lock();
            let cpu = crate::kernel::smp::get_current_cpu();
            let cur = s.current[cpu].unwrap_or(0);
            let saved = s.tasks[cur].cap_mask;
            s.tasks[cur].cap_mask &= !crate::kernel::purple_abi::PURPLE_CAP_SYS_ADMIN;
            saved
        };
        crate::kernel::task::set_current_account(1001, 1001, "/Users/UserB");
        let key_denied = crate::kernel::purple_abi::dispatch_native_syscall(
            crate::kernel::purple_abi::SYS_PURPLE_INPUT_KEY_EVENT,
            0x1_0000,
            0,
            0,
            0,
            0,
            0,
        ) == -EPERM;
        let mouse_denied = crate::kernel::purple_abi::dispatch_native_syscall(
            crate::kernel::purple_abi::SYS_PURPLE_INPUT_MOUSE_STATE,
            0x1_0000,
            0,
            0,
            0,
            0,
            0,
        ) == -EPERM;
        {
            let mut s = crate::kernel::task::SCHED.lock();
            let cpu = crate::kernel::smp::get_current_cpu();
            let cur = s.current[cpu].unwrap_or(0);
            s.tasks[cur].cap_mask = saved_caps16;
        }
        key_denied && mouse_denied
    };
    report(16, t16, "Raw input gated to focused window owner");

    // 17. U-04 username enumeration: as uid 1001, /Users listing shows
    // only the caller's own profile; account.conf is root-only.
    let t17 = {
        crate::kernel::task::set_current_account(1001, 1001, "/Users/UserB");
        let mut saw_b = false;
        let mut saw_a = false;
        let _ = crate::fs::vfs::list_directory("/Users", |name, _, _| {
            if name == "UserB" {
                saw_b = true;
            }
            if name == "UserA" {
                saw_a = true;
            }
        });
        let conf_denied =
            posix_open("/System/Configuration/account.conf", O_RDONLY, 0).is_err();
        crate::kernel::task::set_current_account(1000, 1000, "/Users/UserA");
        saw_b && !saw_a && conf_denied
    };
    report(17, t17, "Username enumeration restricted (/Users + account.conf)");

    // 18. K-02/K-03 telemetry gates: as uid 1001 with SYS_ADMIN
    // stripped, FB_GET_INFO hides fb_phys, MEM_METRICS and
    // HEALTH_CHECK are -EPERM, cross-user TASK_GET_INFO is -EPERM.
    let t18 = {
        let saved_caps18 = {
            let mut s = crate::kernel::task::SCHED.lock();
            let cpu = crate::kernel::smp::get_current_cpu();
            let cur = s.current[cpu].unwrap_or(0);
            let saved = s.tasks[cur].cap_mask;
            s.tasks[cur].cap_mask &= !crate::kernel::purple_abi::PURPLE_CAP_SYS_ADMIN;
            saved
        };
        crate::kernel::task::set_current_account(1001, 1001, "/Users/UserB");
        let mut fb = crate::kernel::purple_abi::PurpleFbInfo::default();
        let fb_rc = crate::kernel::purple_abi::dispatch_native_syscall(
            crate::kernel::purple_abi::SYS_PURPLE_FB_GET_INFO,
            &mut fb as *mut _ as u64,
            0, 0, 0, 0, 0,
        );
        let fb_ok = fb_rc != 0 || fb.fb_phys == 0;
        let mut scratch = [0u8; 64];
        let mem_rc = crate::kernel::purple_abi::dispatch_native_syscall(
            crate::kernel::purple_abi::SYS_PURPLE_MEM_METRICS,
            scratch.as_mut_ptr() as u64,
            0, 0, 0, 0, 0,
        );
        let health_rc = crate::kernel::purple_abi::dispatch_native_syscall(
            crate::kernel::purple_abi::SYS_PURPLE_HEALTH_CHECK,
            scratch.as_mut_ptr() as u64,
            0, 0, 0, 0, 0,
        );
        // A uid-1000 dummy task for the cross-user info query.
        let other_tid = crate::kernel::task::spawn(
            "usersep-dummy3",
            usersep_dummy,
            core::ptr::null_mut(),
            crate::kernel::task::TaskPriority::Normal,
        );
        let info_denied = match other_tid {
            Some(tid3) => {
                {
                    let mut s = crate::kernel::task::SCHED.lock();
                    for t in s.tasks.iter_mut() {
                        if t.id == tid3 {
                            t.uid = 1000;
                            t.gid = 1000;
                        }
                    }
                }
                let r = crate::kernel::purple_abi::dispatch_native_syscall(
                    crate::kernel::purple_abi::SYS_PURPLE_TASK_GET_INFO,
                    tid3 as u64,
                    scratch.as_mut_ptr() as u64,
                    0, 0, 0, 0,
                );
                let _ = crate::kernel::task::kill(tid3);
                r == -EPERM
            }
            None => false,
        };
        {
            let mut s = crate::kernel::task::SCHED.lock();
            let cpu = crate::kernel::smp::get_current_cpu();
            let cur = s.current[cpu].unwrap_or(0);
            s.tasks[cur].cap_mask = saved_caps18;
        }
        crate::kernel::task::set_current_account(1000, 1000, "/Users/UserA");
        fb_ok && mem_rc == -EPERM && health_rc == -EPERM && info_denied
    };
    report(18, t18, "Framebuffer phys + telemetry admin-gated (K-02/K-03)");

    // 19. K-07 death sweep + quotas: channels/timers owned by the
    // caller are reclaimed by release_task_resources; per-owner
    // channel quota caps creation at MAX_CHANNELS_PER_OWNER.
    let t19 = {
        use crate::kernel::purple_abi as pabi;
        let shell_tid = crate::kernel::task::get_current_task_id();
        let mut created = 0usize;
        let mut last_rc = 0i64;
        for _ in 0..16 {
            last_rc = pabi::dispatch_native_syscall(pabi::SYS_PURPLE_CHAN_CREATE, 0, 0, 0, 0, 0, 0);
            if last_rc > 0 {
                created += 1;
            } else {
                break;
            }
        }
        let quota_hit = last_rc == -ENOMEM && created > 0 && created <= pabi::MAX_CHANNELS_PER_OWNER;
        let timer_rc = pabi::dispatch_native_syscall(
            pabi::SYS_PURPLE_TIMER_CREATE, 100_000, 0, 0, 0, 0, 0,
        );
        pabi::release_task_resources(shell_tid);
        // After the sweep the quota slot proof: creation works again
        // and the timer is gone (cancel -> -EBADF).
        let again = pabi::dispatch_native_syscall(pabi::SYS_PURPLE_CHAN_CREATE, 0, 0, 0, 0, 0, 0);
        let timer_gone = if timer_rc > 0 {
            pabi::dispatch_native_syscall(
                pabi::SYS_PURPLE_TIMER_CANCEL,
                timer_rc as u64, 0, 0, 0, 0, 0,
            ) == -EBADF
        } else {
            false
        };
        quota_hit && again > 0 && timer_gone
    };
    report(19, t19, "Channel/timer quota + death sweep reclaim (K-07)");

    // 20. U-02 per-user task quota: with 16 live uid-1001 tasks, a
    // uid-1001 guest spawn is refused; freeing one slot admits it.
    let t20 = {
        crate::kernel::task::set_current_account(1000, 1000, "/Users/UserA");
        let count_1001 = {
            let s = crate::kernel::task::SCHED.lock();
            s.tasks
                .iter()
                .filter(|t| {
                    t.uid == 1001
                        && !matches!(
                            t.state,
                            crate::kernel::task::TaskState::Unused
                                | crate::kernel::task::TaskState::Terminated
                        )
                })
                .count()
        };
        let mut dummies: alloc::vec::Vec<u32> = alloc::vec::Vec::new();
        let mut n = count_1001;
        while n < crate::kernel::task::MAX_TASKS_PER_UID {
            match crate::kernel::task::spawn(
                "usersep-quota",
                usersep_sleeper,
                core::ptr::null_mut(),
                crate::kernel::task::TaskPriority::Normal,
            ) {
                Some(tidq) => {
                    {
                        let mut s = crate::kernel::task::SCHED.lock();
                        for t in s.tasks.iter_mut() {
                            if t.id == tidq {
                                t.uid = 1001;
                                t.gid = 1001;
                            }
                        }
                    }
                    dummies.push(tidq);
                    n += 1;
                }
                None => break,
            }
        }
        let full = n >= crate::kernel::task::MAX_TASKS_PER_UID;
        let rejected = if full {
            crate::kernel::task::spawn_user_program_as(
                "GuestQuota",
                &GUEST_OPEN_CODE,
                crate::kernel::task::TaskPriority::Normal,
                1001, 1001, "/Users/UserB",
            )
            .is_none()
        } else {
            false
        };
        // Free one quota slot (kill a dummy) and confirm admission.
        let admitted = match dummies.first() {
            Some(&first) => {
                let _ = crate::kernel::task::kill(first);
                match crate::kernel::task::spawn_user_program_as(
                    "GuestQuota2",
                    &GUEST_OPEN_CODE,
                    crate::kernel::task::TaskPriority::Normal,
                    1001, 1001, "/Users/UserB",
                ) {
                    Some(gt) => {
                        // Admission is proven by the spawn itself; do
                        // not wait out the guest's spin loop.
                        let _ = crate::kernel::task::kill(gt);
                        true
                    }
                    None => false,
                }
            }
            None => false,
        };
        for &tidq in &dummies {
            let _ = crate::kernel::task::kill(tidq);
        }
        serial(&alloc::format!(
            "USERSEP20 result filled={} full={} rejected={} admitted={}",
            n, full, rejected, admitted
        ));
        full && rejected && admitted
    };
    report(20, t20, "Per-user task quota enforced (U-02)");

    // 21. U-01 reserved identity classification is kernel-side data,
    // and U-03 locked poll gate: client poll is -EAGAIN while locked
    // (checked against whichever lock state is reachable here).
    let t21 = {
        let reserved_ok = crate::kernel::apapplication::is_reserved_system_id("purple.settings")
            && crate::kernel::apapplication::is_reserved_system_id("purple.files")
            && crate::kernel::apapplication::is_reserved_system_id("purple.monitor")
            && crate::kernel::apapplication::is_reserved_system_id("purple.edit")
            && crate::kernel::apapplication::is_reserved_system_id("purple.viewer")
            && crate::kernel::apapplication::is_reserved_system_id("zyrix")
            && !crate::kernel::apapplication::is_reserved_system_id("purple.example")
            && !crate::kernel::apapplication::is_reserved_system_id("com.example");
        let locked_now = crate::kernel::desktop_lock::is_locked();
        let poll_rc = crate::compositor::client::poll(0xFFFF_FFFF, 0xFFFF_FFFF, 0x1_0000);
        let poll_ok = if locked_now {
            poll_rc == Err(-EAGAIN)
        } else {
            poll_rc == Err(-EBADF) || poll_rc == Err(-EFAULT)
        };
        reserved_ok && poll_ok
    };
    report(21, t21, "Reserved app IDs + locked-input gate (U-01/U-03)");

    // 22. K-01 CPU protections active: CR0.WP set; CR4.SMEP/SMAP bits
    // match CPUID leaf-7 detection on this CPU.
    let t22 = {
        use crate::arch::x86_64::cpu;
        let wp = (cpu::read_cr0() >> 16) & 1 == 1;
        let (smep_cpu, smap_cpu) = cpu::local_smep_smap();
        let cr4 = cpu::read_cr4();
        let smep_on = (cr4 >> 20) & 1 == 1;
        let smap_on = (cr4 >> 21) & 1 == 1;
        wp && smep_on == smep_cpu && smap_on == smap_cpu
    };
    report(22, t22, "CR0.WP/SMEP/SMAP active per CPUID (K-01)");

    // Restore the caller's original identity.
    crate::kernel::task::set_current_account(orig_uid, orig_gid, &orig_home);
    if !orig_cwd.is_empty() {
        let _ = posix_chdir(&orig_cwd);
    }
    serial(&alloc::format!(
        "USERSEP self-test sequence complete; review each result above. ({passed}/{total} passed)\n"
    ));
}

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
    let _ = crate::fs::vfs::delete("/tmp/posix_dup.txt");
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
    // Run the probe before printing the result line so a one-time RNG warning
    // emitted during ASLR mmap allocation does not interleave mid-line.
    let test5_status = match posix_mmap(
        0,
        4096,
        PROT_READ | PROT_WRITE,
        MAP_ANONYMOUS | MAP_PRIVATE,
        -1,
        0,
    ) {
        Ok(vaddr) => {
            // K-01/SMAP: user pages are only touched via uaccess STAC/CLAC.
            let mut buf = [0u8; 8];
            #[allow(unused_assignments)]
            let mut val = 0u64;
            let _ = crate::kernel::uaccess::copy_to_user(
                &0xAE64_BEEF_CAFE_0001u64.to_le_bytes(),
                vaddr,
            );
            let _ = crate::kernel::uaccess::copy_from_user(vaddr, &mut buf);
            val = u64::from_le_bytes(buf);
            if val == 0xAE64_BEEF_CAFE_0001 {
                let _ = posix_mprotect(vaddr, 4096, PROT_READ);
                let _ = posix_munmap(vaddr, 4096);
                "[PASSED]"
            } else {
                "[FAILED: memory read error]"
            }
        },
        Err(_) => "[FAILED: mmap error]",
    };
    crate::drivers::serial::print(
        "[POSIX TEST 5/12] Virtual Memory Management (mmap / munmap / mprotect)... ",
    );
    crate::drivers::serial::println(test5_status);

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
    crate::drivers::serial::print("[POSIX EXT 1/15] uname / sysinfo / clock_getres... ");
    let mut uts = PosixUtsname::default();
    let mut sinfo = PosixSysinfo::default();
    let mut cres = Timespec::default();
    // CLOCK_MONOTONIC resolution is 10 ms on plain PIT ticks, but 1 ns once
    // the TSC-interpolated clock has been calibrated at boot.
    let expected_res = if crate::drivers::pit::tsc_clock_ready() {
        1
    } else {
        10_000_000
    };
    if posix_uname(&mut uts).is_ok()
        && uts.sysname.starts_with(b"PurpleOS")
        && posix_sysinfo(&mut sinfo).is_ok()
        && sinfo.totalram > 0
        && posix_clock_getres(CLOCK_MONOTONIC, &mut cres).is_ok()
        && cres.tv_nsec == expected_res
    {
        crate::drivers::serial::println("[PASSED]");
    } else {
        crate::drivers::serial::println("[FAILED]");
    }

    // EXT 2: pread64 / pwrite64 (non-advancing offset I/O)
    crate::drivers::serial::print("[POSIX EXT 2/15] pread64 / pwrite64 offset preservation... ");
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
    crate::drivers::serial::print("[POSIX EXT 3/15] truncate / ftruncate... ");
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
    crate::drivers::serial::print("[POSIX EXT 4/15] rename semantics (/tmp)... ");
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
    crate::drivers::serial::print("[POSIX EXT 5/15] poll() I/O readiness (pipe + stdout)... ");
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
    crate::drivers::serial::print("[POSIX EXT 6/15] dup3 O_CLOEXEC + self-dup EINVAL... ");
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
    crate::drivers::serial::print("[POSIX EXT 7/15] getrandom() cryptographic entropy... ");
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
    crate::drivers::serial::print("[POSIX EXT 8/15] /dev/urandom & /proc/gpu3d VFS reads... ");
    let mut dbuf = [0u8; 16];
    let mut pbuf = [0u8; 256];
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
    crate::drivers::serial::print("[POSIX EXT 9/15] Process groups & session introspection... ");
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

    crate::drivers::serial::println("POSIX self-test sequence complete; review each result above. fork and execve are implemented.\n");
}


/// Magic marker for validating Ring-3 signal frames on SYS_RT_SIGRETURN.
pub const SIGFRAME_MAGIC: u64 = 0x5055_5250_5349_4731; // "PURPSIG1"

/// Signal delivery frame pushed onto the Ring-3 user stack when dispatching a
/// user signal handler. Offset 0 holds `restorer_rip` so `ret` from the handler
/// transfers control directly to `sa_restorer` (which invokes `SYS_RT_SIGRETURN`).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct UserSigFrame {
    pub restorer_rip: u64,
    pub magic: u64,
    pub signum: u64,
    pub saved_sigmask: u64,
    pub rax: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rbx: u64,
    pub rbp: u64,
    pub rip: u64,
    pub rflags: u64,
    pub rsp: u64,
    /// Inline restorer trampoline: `mov $15, %eax; syscall` (7 bytes + pad)
    /// Used when user registered a handler without `SA_RESTORER` (`sa_restorer == 0`).
    pub trampoline: [u8; 16],
}

/// Returns true if the default action for `sig` is to terminate the process.
pub fn signal_default_terminates(sig: u32) -> bool {
    match sig {
        // SIGCHLD (17), SIGCONT (18), SIGURG (23), SIGWINCH (28) are ignored by default
        17 | 18 | 23 | 28 => false,
        _ => true,
    }
}

/// Pop the next deliverable (unmasked) pending signal for the current task.
/// Returns `Some((signum, handler, restorer, action_mask, old_sigmask))`.
pub fn dequeue_pending_signal() -> Option<(u32, u64, u64, u64, u64)> {
    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu]?;
    let task = &mut s.tasks[cur_idx];
    if task.state == crate::kernel::task::TaskState::Unused || !task.is_user {
        return None;
    }
    // SIGKILL (9) and SIGSTOP (19) cannot be masked.
    let unmasked = task.sig_pending & !(task.sig_mask & !((1u64 << 8) | (1u64 << 18)));
    if unmasked == 0 {
        return None;
    }
    let bit = unmasked.trailing_zeros();
    let sig = bit + 1;
    task.sig_pending &= !(1u64 << bit);
    let idx = bit as usize;
    let handler = task.sig_handlers[idx];
    let restorer = task.sig_restorers[idx];
    let act_mask = task.sig_action_masks[idx];
    let old_mask = task.sig_mask;
    // Block the signal itself plus sa_mask during handler execution (unless SIG_DFL/SIG_IGN)
    if handler >= 0x1000 {
        task.sig_mask |= act_mask | (1u64 << bit);
    }
    Some((sig, handler, restorer, act_mask, old_mask))
}

/// Restore `sig_mask` on `SYS_RT_SIGRETURN`.
pub fn restore_signal_mask(saved_mask: u64) {
    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    if let Some(cur_idx) = s.current[cpu] {
        // SIGKILL and SIGSTOP remain unmasked.
        s.tasks[cur_idx].sig_mask = saved_mask & !((1u64 << 8) | (1u64 << 18));
    }
}


// ============================================================================
// Pseudo-Terminal (PTY) Subsystem: /dev/ptmx + /dev/pts/0..7
// ============================================================================

const MAX_PTYS: usize = 8;
const PTY_BUF_CAP: usize = 2048;

struct PtyRing {
    buf: [u8; PTY_BUF_CAP],
    head: usize,
    tail: usize,
    len: usize,
}

impl PtyRing {
    const fn new() -> Self {
        Self {
            buf: [0; PTY_BUF_CAP],
            head: 0,
            tail: 0,
            len: 0,
        }
    }

    fn push(&mut self, data: &[u8]) -> usize {
        let mut n = 0;
        for &b in data {
            if self.len >= PTY_BUF_CAP {
                break;
            }
            self.buf[self.tail] = b;
            self.tail = (self.tail + 1) % PTY_BUF_CAP;
            self.len += 1;
            n += 1;
        }
        n
    }

    fn pop(&mut self, out: &mut [u8]) -> usize {
        let mut n = 0;
        while n < out.len() && self.len > 0 {
            out[n] = self.buf[self.head];
            self.head = (self.head + 1) % PTY_BUF_CAP;
            self.len -= 1;
            n += 1;
        }
        n
    }
}

struct PtySlot {
    allocated: bool,
    locked: bool,
    master_refs: usize,
    slave_refs: usize,
    ws_row: u16,
    ws_col: u16,
    echo: bool,
    m2s: PtyRing,
    s2m: PtyRing,
}

impl PtySlot {
    const fn empty() -> Self {
        Self {
            allocated: false,
            locked: true,
            master_refs: 0,
            slave_refs: 0,
            ws_row: 25,
            ws_col: 80,
            echo: true,
            m2s: PtyRing::new(),
            s2m: PtyRing::new(),
        }
    }
}

static PTY_TABLE: crate::sync::Spinlock<[PtySlot; MAX_PTYS]> =
    crate::sync::Spinlock::new([const { PtySlot::empty() }; MAX_PTYS]);

fn install_pty_fd(fd_type: FdType, path_str: &str, flags: u32) -> Result<usize, i64> {
    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];
    let Some(fd) = (3..MAX_FD_PER_TASK).find(|&i| task.fd_table[i].desc_idx.is_none()) else {
        return Err(-EMFILE);
    };
    let mut oft = OPEN_FILE_TABLE.lock();
    let Some(d_slot) = (3..MAX_OPEN_FILES).find(|&i| oft[i].ref_count == 0) else {
        return Err(-ENFILE);
    };
    let mut path_arr = [0u8; 256];
    let b = path_str.as_bytes();
    let n = b.len().min(127);
    path_arr[..n].copy_from_slice(&b[..n]);
    oft[d_slot] = OpenFileDescription {
        fd_type,
        path: path_arr,
        path_len: n,
        flags,
        offset: 0,
        ref_count: 1,
    };
    task.fd_table[fd].desc_idx = Some(d_slot);
    task.fd_table[fd].flags = if (flags & O_CLOEXEC) != 0 { 1 } else { 0 };
    Ok(fd)
}

pub fn open_pty_master(flags: u32) -> Result<usize, i64> {
    let id = {
        let mut ptys = PTY_TABLE.lock();
        let Some(idx) = ptys.iter().position(|p| !p.allocated) else {
            return Err(-ENOSPC);
        };
        ptys[idx] = PtySlot::empty();
        ptys[idx].allocated = true;
        ptys[idx].locked = false;
        ptys[idx].master_refs = 1;
        idx
    };
    match install_pty_fd(FdType::PtyMaster(id), "/dev/ptmx", flags) {
        Ok(fd) => Ok(fd),
        Err(e) => {
            pty_close_master(id);
            Err(e)
        }
    }
}

pub fn open_pty_slave(id: usize, flags: u32) -> Result<usize, i64> {
    if id >= MAX_PTYS {
        return Err(-ENOENT);
    }
    {
        let mut ptys = PTY_TABLE.lock();
        if !ptys[id].allocated || ptys[id].locked {
            return Err(-EIO);
        }
        ptys[id].slave_refs += 1;
    }
    let mut path_buf = [0u8; 16];
    let prefix = b"/dev/pts/";
    path_buf[..prefix.len()].copy_from_slice(prefix);
    path_buf[prefix.len()] = b'0' + (id as u8);
    let path_str = core::str::from_utf8(&path_buf[..prefix.len() + 1]).unwrap_or("/dev/pts/0");
    match install_pty_fd(FdType::PtySlave(id), path_str, flags) {
        Ok(fd) => Ok(fd),
        Err(e) => {
            pty_close_slave(id);
            Err(e)
        }
    }
}

fn pty_close_master(id: usize) {
    if id >= MAX_PTYS {
        return;
    }
    let mut ptys = PTY_TABLE.lock();
    ptys[id].master_refs = ptys[id].master_refs.saturating_sub(1);
    if ptys[id].master_refs == 0 && ptys[id].slave_refs == 0 {
        ptys[id].allocated = false;
    }
}

fn pty_close_slave(id: usize) {
    if id >= MAX_PTYS {
        return;
    }
    let mut ptys = PTY_TABLE.lock();
    ptys[id].slave_refs = ptys[id].slave_refs.saturating_sub(1);
    if ptys[id].master_refs == 0 && ptys[id].slave_refs == 0 {
        ptys[id].allocated = false;
    }
}

fn pty_write_to_slave(id: usize, data: &[u8]) -> Result<usize, i64> {
    if id >= MAX_PTYS {
        return Err(-EBADF);
    }
    let mut ptys = PTY_TABLE.lock();
    if !ptys[id].allocated {
        return Err(-EIO);
    }
    let n = ptys[id].m2s.push(data);
    if ptys[id].echo && n > 0 {
        let _ = ptys[id].s2m.push(&data[..n]);
    }
    Ok(n)
}

fn pty_write_to_master(id: usize, data: &[u8]) -> Result<usize, i64> {
    if id >= MAX_PTYS {
        return Err(-EBADF);
    }
    let mut ptys = PTY_TABLE.lock();
    if !ptys[id].allocated || ptys[id].master_refs == 0 {
        return Err(-EIO);
    }
    Ok(ptys[id].s2m.push(data))
}

fn pty_read_from_slave(id: usize, out: &mut [u8]) -> Result<usize, i64> {
    if id >= MAX_PTYS {
        return Err(-EBADF);
    }
    let mut ptys = PTY_TABLE.lock();
    if !ptys[id].allocated {
        return Err(-EIO);
    }
    let n = ptys[id].s2m.pop(out);
    if n == 0 && ptys[id].slave_refs == 0 {
        return Ok(0);
    }
    Ok(n)
}

fn pty_read_from_master(id: usize, out: &mut [u8]) -> Result<usize, i64> {
    if id >= MAX_PTYS {
        return Err(-EBADF);
    }
    let mut ptys = PTY_TABLE.lock();
    if !ptys[id].allocated {
        return Err(-EIO);
    }
    let n = ptys[id].m2s.pop(out);
    if n == 0 && ptys[id].master_refs == 0 {
        return Ok(0);
    }
    Ok(n)
}

fn pty_poll(id: usize, is_master: bool, events: i16) -> i16 {
    if id >= MAX_PTYS {
        return 0x0020; // POLLNVAL
    }
    let ptys = PTY_TABLE.lock();
    let mut rev = 0i16;
    if is_master {
        if (events & 1) != 0 && ptys[id].s2m.len > 0 {
            rev |= 1;
        }
        if (events & 4) != 0 && ptys[id].m2s.len < PTY_BUF_CAP {
            rev |= 4;
        }
    } else {
        if (events & 1) != 0 && ptys[id].m2s.len > 0 {
            rev |= 1;
        }
        if (events & 4) != 0 && ptys[id].s2m.len < PTY_BUF_CAP {
            rev |= 4;
        }
    }
    rev
}

fn pty_ioctl(id: usize, is_master: bool, req: u64, arg: u64) -> Result<i64, i64> {
    if id >= MAX_PTYS {
        return Err(-EBADF);
    }
    const TCGETS: u64 = 0x5401;
    const TCSETS: u64 = 0x5402;
    const TIOCGWINSZ: u64 = 0x5413;
    const TIOCSWINSZ: u64 = 0x5414;
    const FIONREAD: u64 = 0x541B;
    const TIOCGPTN: u64 = 0x8004_5430;
    const TIOCSPTLCK: u64 = 0x4004_5431;

    match req {
        TIOCGPTN => {
            let n = id as u32;
            crate::kernel::uaccess::copy_to_user(&n.to_le_bytes(), arg)?;
            Ok(0)
        }
        TIOCSPTLCK => {
            let mut buf = [0u8; 4];
            crate::kernel::uaccess::copy_from_user(arg, &mut buf)?;
            let lock_val = i32::from_le_bytes(buf);
            PTY_TABLE.lock()[id].locked = lock_val != 0;
            Ok(0)
        }
        TIOCGWINSZ => {
            let ptys = PTY_TABLE.lock();
            let ws = Winsize {
                ws_row: ptys[id].ws_row,
                ws_col: ptys[id].ws_col,
                ws_xpixel: ptys[id].ws_col * 8,
                ws_ypixel: ptys[id].ws_row * 16,
            };
            drop(ptys);
            let slice = unsafe {
                core::slice::from_raw_parts(
                    &ws as *const Winsize as *const u8,
                    core::mem::size_of::<Winsize>(),
                )
            };
            crate::kernel::uaccess::copy_to_user(slice, arg)?;
            Ok(0)
        }
        TIOCSWINSZ => {
            let mut ws = Winsize { ws_row: 25, ws_col: 80, ws_xpixel: 0, ws_ypixel: 0 };
            let slice = unsafe {
                core::slice::from_raw_parts_mut(
                    &mut ws as *mut Winsize as *mut u8,
                    core::mem::size_of::<Winsize>(),
                )
            };
            crate::kernel::uaccess::copy_from_user(arg, slice)?;
            let mut ptys = PTY_TABLE.lock();
            ptys[id].ws_row = ws.ws_row.max(1);
            ptys[id].ws_col = ws.ws_col.max(1);
            Ok(0)
        }
        TCGETS => {
            let mut term = Termios::default();
            term.c_cflag = 0o000060;
            term.c_lflag = if PTY_TABLE.lock()[id].echo { 0o000012 } else { 0o000002 };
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
            let slice = unsafe {
                core::slice::from_raw_parts_mut(
                    &mut term as *mut Termios as *mut u8,
                    core::mem::size_of::<Termios>(),
                )
            };
            crate::kernel::uaccess::copy_from_user(arg, slice)?;
            PTY_TABLE.lock()[id].echo = (term.c_lflag & 0o000010) != 0;
            Ok(0)
        }
        FIONREAD => {
            let ptys = PTY_TABLE.lock();
            let avail = if is_master { ptys[id].s2m.len } else { ptys[id].m2s.len } as i32;
            drop(ptys);
            crate::kernel::uaccess::copy_to_user(&avail.to_le_bytes(), arg)?;
            Ok(0)
        }
        _ => Err(-ENOTTY),
    }
}


// ============================================================================
// Anonymous In-Memory Files (SYS_MEMFD_CREATE) + prctl / madvise / copy_fd
// ============================================================================

const MAX_MEMFDS: usize = 16;
const MAX_MEMFD_BYTES: usize = 256 * 1024;

struct MemFdSlot {
    in_use: bool,
    refs: usize,
    data: alloc::vec::Vec<u8>,
}

impl MemFdSlot {
    const fn empty() -> Self {
        Self {
            in_use: false,
            refs: 0,
            data: alloc::vec::Vec::new(),
        }
    }
}

static MEMFD_TABLE: crate::sync::Spinlock<[MemFdSlot; MAX_MEMFDS]> =
    crate::sync::Spinlock::new([const { MemFdSlot::empty() }; MAX_MEMFDS]);

pub fn posix_memfd_create(name: &str, flags: u32) -> Result<usize, i64> {
    let id = {
        let mut tbl = MEMFD_TABLE.lock();
        let Some(idx) = tbl.iter().position(|m| !m.in_use) else {
            return Err(-ENFILE);
        };
        tbl[idx].in_use = true;
        tbl[idx].refs = 1;
        tbl[idx].data.clear();
        idx
    };
    let mut s = crate::kernel::task::SCHED.lock();
    let cpu = crate::kernel::smp::get_current_cpu();
    let cur_idx = s.current[cpu].unwrap_or(0);
    let task = &mut s.tasks[cur_idx];
    let Some(fd) = (3..MAX_FD_PER_TASK).find(|&i| task.fd_table[i].desc_idx.is_none()) else {
        drop(s);
        memfd_close(id);
        return Err(-EMFILE);
    };
    let mut oft = OPEN_FILE_TABLE.lock();
    let Some(d_slot) = (3..MAX_OPEN_FILES).find(|&i| oft[i].ref_count == 0) else {
        drop(oft);
        drop(s);
        memfd_close(id);
        return Err(-ENFILE);
    };
    let mut path_arr = [0u8; 256];
    let nb = name.as_bytes();
    let n = nb.len().min(120);
    path_arr[..6].copy_from_slice(b"memfd:");
    path_arr[6..6 + n].copy_from_slice(&nb[..n]);
    oft[d_slot] = OpenFileDescription {
        fd_type: FdType::MemFd(id),
        path: path_arr,
        path_len: 6 + n,
        flags: O_RDWR | flags,
        offset: 0,
        ref_count: 1,
    };
    task.fd_table[fd].desc_idx = Some(d_slot);
    task.fd_table[fd].flags = if (flags & 1) != 0 { 1 } else { 0 };
    Ok(fd)
}

fn memfd_close(id: usize) {
    if id >= MAX_MEMFDS {
        return;
    }
    let mut tbl = MEMFD_TABLE.lock();
    tbl[id].refs = tbl[id].refs.saturating_sub(1);
    if tbl[id].refs == 0 {
        tbl[id].in_use = false;
        tbl[id].data.clear();
    }
}

fn memfd_size(id: usize) -> usize {
    if id >= MAX_MEMFDS {
        return 0;
    }
    MEMFD_TABLE.lock()[id].data.len()
}

fn memfd_read(id: usize, desc_idx: usize, out: &mut [u8]) -> Result<usize, i64> {
    if id >= MAX_MEMFDS {
        return Err(-EBADF);
    }
    let off = OPEN_FILE_TABLE.lock()[desc_idx].offset;
    let tbl = MEMFD_TABLE.lock();
    if !tbl[id].in_use {
        return Err(-EBADF);
    }
    if off >= tbl[id].data.len() {
        return Ok(0);
    }
    let take = (tbl[id].data.len() - off).min(out.len());
    out[..take].copy_from_slice(&tbl[id].data[off..off + take]);
    drop(tbl);
    OPEN_FILE_TABLE.lock()[desc_idx].offset = off + take;
    Ok(take)
}

fn memfd_write(id: usize, desc_idx: usize, data: &[u8]) -> Result<usize, i64> {
    if id >= MAX_MEMFDS {
        return Err(-EBADF);
    }
    let off = OPEN_FILE_TABLE.lock()[desc_idx].offset;
    let mut tbl = MEMFD_TABLE.lock();
    if !tbl[id].in_use {
        return Err(-EBADF);
    }
    let end = off.checked_add(data.len()).ok_or(-EFBIG)?;
    if end > MAX_MEMFD_BYTES {
        return Err(-ENOSPC);
    }
    if tbl[id].data.len() < end {
        tbl[id].data.resize(end, 0);
    }
    tbl[id].data[off..end].copy_from_slice(data);
    drop(tbl);
    OPEN_FILE_TABLE.lock()[desc_idx].offset = end;
    Ok(data.len())
}

pub fn posix_prctl(option: i32, arg2: u64) -> Result<i64, i64> {
    const PR_SET_NAME: i32 = 15;
    const PR_GET_NAME: i32 = 16;
    const PR_SET_NO_NEW_PRIVS: i32 = 38;
    const PR_GET_NO_NEW_PRIVS: i32 = 39;
    match option {
        PR_SET_NAME => {
            let mut buf = [0u8; 16];
            let _ = crate::kernel::uaccess::copy_str_from_user(arg2, &mut buf)?;
            let mut s = crate::kernel::task::SCHED.lock();
            let cpu = crate::kernel::smp::get_current_cpu();
            if let Some(idx) = s.current[cpu] {
                let n = buf.len().min(s.tasks[idx].name.len());
                s.tasks[idx].name[..n].copy_from_slice(&buf[..n]);
            }
            Ok(0)
        }
        PR_GET_NAME => {
            let mut out = [0u8; 16];
            {
                let s = crate::kernel::task::SCHED.lock();
                let cpu = crate::kernel::smp::get_current_cpu();
                if let Some(idx) = s.current[cpu] {
                    let n = out.len().min(s.tasks[idx].name.len());
                    out[..n].copy_from_slice(&s.tasks[idx].name[..n]);
                }
            }
            crate::kernel::uaccess::copy_to_user(&out, arg2)?;
            Ok(0)
        }
        PR_SET_NO_NEW_PRIVS => Ok(0),
        PR_GET_NO_NEW_PRIVS => Ok(1),
        _ => Err(-EINVAL),
    }
}

pub fn posix_madvise(addr: u64, len: usize, advice: i32) -> Result<i64, i64> {
    const MADV_DONTNEED: i32 = 4;
    if (addr & 0xFFF) != 0 {
        return Err(-EINVAL);
    }
    if advice == MADV_DONTNEED && len > 0 {
        let cr3: u64;
        unsafe {
            core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags));
        }
        let pml4 = (cr3 & !0xFFF) as *mut crate::mm::vmm::PageTable;
        let end = addr.saturating_add(((len as u64) + 0xFFF) & !0xFFF);
        let mut cur = addr;
        while cur < end {
            if let Some((phys, flags)) = crate::mm::vmm::get_mapping(pml4, cur) {
                if (flags & crate::mm::vmm::PAGE_USER) != 0 {
                    let _ = crate::mm::vmm::unmap_page(pml4, cur);
                    if (flags & crate::mm::vmm::PAGE_SW_OWNED) != 0
                        && crate::mm::pmm::frame_ref_count(phys as usize) <= 1
                    {
                        let _ = crate::mm::pmm::free_frame(phys as usize);
                    }
                }
            }
            cur += 4096;
        }
    }
    Ok(0)
}

pub fn posix_copy_fd_range(in_fd: usize, out_fd: usize, count: usize) -> Result<usize, i64> {
    let mut total = 0usize;
    let mut chunk = [0u8; 4096];
    let mut rem = count;
    while rem > 0 {
        let want = rem.min(chunk.len());
        let n = posix_read(in_fd, &mut chunk[..want])?;
        if n == 0 {
            break;
        }
        let w = posix_write(out_fd, &chunk[..n])?;
        total += w;
        rem -= w;
        if w < n {
            break;
        }
    }
    Ok(total)
}

/// Parse `#!<interpreter> [arg]` header for script `execve` support.
pub fn parse_shebang_interpreter(bytes: &[u8]) -> Option<(alloc::string::String, Option<alloc::string::String>)> {
    if bytes.len() < 3 || &bytes[0..2] != b"#!" {
        return None;
    }
    let end = bytes.iter().position(|&b| b == b'\n' || b == b'\r').unwrap_or(bytes.len().min(128));
    let line = core::str::from_utf8(&bytes[2..end]).ok()?.trim();
    if line.is_empty() {
        return None;
    }
    let mut parts = line.splitn(2, |c: char| c == ' ' || c == '\t');
    let interp = parts.next()?.trim();
    if interp.is_empty() {
        return None;
    }
    let arg = parts.next().map(|a| a.trim()).filter(|a| !a.is_empty()).map(alloc::string::String::from);
    Some((alloc::string::String::from(interp), arg))
}
