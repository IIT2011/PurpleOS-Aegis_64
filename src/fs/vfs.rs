//! Aegis64 Virtual File System (VFS)
//!
//! Provides a unified hierarchical namespace over:
//!   - `/`       -> AegisFS v4 Persistent Storage
//!   - `/dev`    -> DevFS (character & pseudo devices: null, zero, console)
//!   - `/proc`   -> ProcFS (virtual system introspection: version, meminfo, uptime, cpuinfo, tasks)
//!   - `/tmp`    -> TmpFS (in-memory volatile RAM disk)
//!   - `/ssd`    -> Dedicated Solid State Drive block storage devices (/ssd/ssd1, /ssd/ssd2, ...)
//!   - `/hdd`    -> Dedicated Hard Disk Drive block storage devices (/hdd/hdd1, /hdd/hdd2, ...)
//!   - `/usb`    -> Dedicated USB 3.x Flash Drive block storage devices (/usb/usb1, /usb/usb2, ...)
//!   - `/sdxc`   -> Dedicated SDXC Card storage devices (/sdxc/card1, ...)
//!   - `/sdhc`   -> Dedicated SDHC Card storage devices (/sdhc/card1, ...)

use crate::drivers::block_dev::BlockDevice;
use crate::sync::Spinlock;

pub const MAX_TMPFS_FILES: usize = 32;
pub const MAX_TMPFS_SIZE: usize = 4096;

#[derive(Clone, Copy)]
struct TmpEntry {
    name: [u8; 32],
    data: [u8; MAX_TMPFS_SIZE],
    len: usize,
    in_use: bool,
    owner_uid: u16,
    owner_gid: u16,
    mode: u16,
}

impl TmpEntry {
    const EMPTY: Self = Self {
        name: [0; 32],
        data: [0; MAX_TMPFS_SIZE],
        len: 0,
        in_use: false,
        owner_uid: 0,
        owner_gid: 0,
        mode: 0,
    };
}

struct TmpFs {
    entries: [TmpEntry; MAX_TMPFS_FILES],
}

impl TmpFs {
    const fn new() -> Self {
        Self {
            entries: [TmpEntry::EMPTY; MAX_TMPFS_FILES],
        }
    }
}

static TMPFS: Spinlock<TmpFs> = Spinlock::new(TmpFs::new());

fn block_device_size(dev: &dyn BlockDevice) -> usize {
    dev.total_blocks()
        .saturating_mul(dev.block_size() as u64)
        .min(usize::MAX as u64) as usize
}

#[derive(Clone, Copy)]
pub struct VfsDir {
    pub in_use: bool,
    pub path: [u8; 64],
    pub len: usize,
}

pub static VFS_DIRS: Spinlock<[VfsDir; 32]> = Spinlock::new(
    [VfsDir {
        in_use: false,
        path: [0; 64],
        len: 0,
    }; 32],
);

pub fn is_directory(path: &str) -> bool {
    let p = path.trim_start_matches('/').trim_end_matches('/');
    if crate::kernel::posix::posix_geteuid() != 0
        && p.starts_with("Users/")
        && !user_path_belongs_to_current(p)
    {
        return false;
    }
    if p.is_empty() {
        return true;
    }
    if p == "Users" {
        return true;
    }
    let mut home_buf = [0; 28];
    if p == crate::kernel::accounts::local().home(&mut home_buf).trim_start_matches('/') {
        return true;
    }
    match p {
        "dev" | "proc" | "tmp" => return true,
        _ => {}
    }
    if let Some(rel) = crate::fs::tar_mount::strip_lo_prefix(path) {
        return crate::fs::tar_mount::is_directory(rel);
    }
    match p {
        "Boot" | "Boot/EFI" | "Boot/EFI/Boot" => return true,
        "System"
        | "System/Kernel"
        | "System/Applications"
        | "System/Drivers"
        | "System/Drivers/Unsigned"
        | "System/CLI"
        | "System/CLI/scripts"
        | "System/Frameworks"
        | "System/Services"
        | "System/Core"
        | "System/Core/GlassyEngine"
        | "System/Core/GlassyEngine/Configuration"
        | "System/Core/GlassyEngine/Subengines"
        | "System/Core/Isolation"
        | "System/Core/Aegis3D"
        | "System/Core/Drivers"
        | "System/Configuration"
        | "System/Resources"
        | "System/Resources/Fonts"
        | "System/Resources/Icons"
        | "System/Resources/Wallpapers"
        | "System/Libraries" => return true,
        "Recovery" => return true,
        _ => {}
    }
    {
        let dirs = VFS_DIRS.lock();
        for d in dirs.iter() {
            if d.in_use {
                if let Ok(s) = core::str::from_utf8(&d.path[..d.len]) {
                    if s == p {
                        return true;
                    }
                }
            }
        }
    }
    let mut is_dir = false;
    let _ = crate::kernel::storage::with_fs(|fs| {
        fs.list_files(|_ino, ftype, _fsize, name| {
            if name == p && ftype == 2 {
                is_dir = true;
            } else if name.starts_with(p) && name.as_bytes().get(p.len()) == Some(&b'/') {
                is_dir = true;
            }
        });
    });
    is_dir
}

pub fn mkdir(path: &str) -> Result<(), &'static str> {
    if let Some(rel) = crate::fs::tar_mount::strip_lo_prefix(path) {
        return crate::fs::tar_mount::mkdir(rel);
    }
    mkdir_owned(
        path,
        crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16,
        crate::kernel::posix::posix_getegid().clamp(0, u16::MAX as i64) as u16,
    )
}

pub fn touch(path: &str) -> Result<(), &'static str> {
    check_path_access(path, 2)?;
    let (mount, sub) = classify_path(path);
    if mount != VfsMountType::RootAegisFs { return Err("touch requires a persistent file path"); }
    if !crate::kernel::storage::is_read_write() { return Err("Filesystem is mounted read-only"); }
    let uid = crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16;
    let gid = crate::kernel::posix::posix_getegid().clamp(0, u16::MAX as i64) as u16;
    let mode = if sub.starts_with("Users/") { 0o600 } else { 0o644 };
    let res = crate::kernel::storage::with_fs(|fs| fs.touch_owned(sub, uid, gid, mode))
        .ok_or("No persistent filesystem mounted")?.map(|_| ());
    if res.is_ok() {
        crate::kernel::events::emit(crate::kernel::events::EVENT_FS_CREATE, 0, 0, 0, path);
    }
    res
}

pub(crate) fn mkdir_owned(path: &str, uid: u16, gid: u16) -> Result<(), &'static str> {
    if let Some(rel) = crate::fs::tar_mount::strip_lo_prefix(path) {
        return crate::fs::tar_mount::mkdir(rel);
    }
    let mode = if path.trim_start_matches('/').starts_with("Users/") { 0o700 } else { 0o755 };
    mkdir_owned_mode(path, uid, gid, mode)
}

pub(crate) fn mkdir_owned_mode(path: &str, uid: u16, gid: u16, mode: u16) -> Result<(), &'static str> {
    let p = path.trim_start_matches('/').trim_end_matches('/');
    check_path_access(p, 3)?;
    if p.is_empty() {
        return Err("Cannot create root directory");
    }
    if p.len() > 63 {
        return Err("Directory path exceeds VFS limit");
    }
    if is_directory(p) {
        return Err("Directory already exists");
    }

    // 1. If persistent storage filesystem is mounted, create persistent directory in AegisFS on disk!
    let disk_res = crate::kernel::storage::with_fs(|fs| fs.mkdir_owned_mode(p, uid, gid, mode));

    match disk_res {
        Some(Ok(_ino)) => {
            // Mirror to in-memory VFS_DIRS for fast lookup
            let mut dirs = VFS_DIRS.lock();
            for d in dirs.iter_mut() {
                if !d.in_use {
                    d.path.fill(0);
                    let b = p.as_bytes();
                    let len = b.len().min(63);
                    d.path[..len].copy_from_slice(&b[..len]);
                    d.len = len;
                    d.in_use = true;
                    break;
                }
            }
            Ok(())
        }
        Some(Err(err)) => {
            // If disk is read-only (e.g. before remount rw during tests), fall back to in-memory VFS_DIRS
            if err == "Filesystem is mounted read-only" {
                let mut dirs = VFS_DIRS.lock();
                for d in dirs.iter_mut() {
                    if !d.in_use {
                        d.path.fill(0);
                        let b = p.as_bytes();
                        let len = b.len().min(63);
                        d.path[..len].copy_from_slice(&b[..len]);
                        d.len = len;
                        d.in_use = true;
                        return Ok(());
                    }
                }
                Err("VFS directory table full (maximum 32 custom directories)")
            } else {
                Err(err)
            }
        }
        None => {
            // No persistent storage mounted, register in VFS_DIRS
            let mut dirs = VFS_DIRS.lock();
            for d in dirs.iter_mut() {
                if !d.in_use {
                    d.path.fill(0);
                    let b = p.as_bytes();
                    let len = b.len().min(63);
                    d.path[..len].copy_from_slice(&b[..len]);
                    d.len = len;
                    d.in_use = true;
                    return Ok(());
                }
            }
            Err("VFS directory table full (maximum 32 custom directories)")
        }
    }
}

pub fn rmdir(path: &str) -> Result<(), &'static str> {
    if let Some(rel) = crate::fs::tar_mount::strip_lo_prefix(path) {
        return crate::fs::tar_mount::rmdir(rel);
    }
    let p = path.trim_start_matches('/').trim_end_matches('/');
    check_path_access(p, 3)?;
    if p.is_empty() {
        return Err("Cannot remove root directory");
    }
    match p {
        "dev" | "proc" | "tmp" | "Boot" | "System" | "Users" | "Recovery" => {
            return Err("Cannot remove system mountpoint");
        }
        _ => {}
    }

    // Remove from persistent AegisFS on disk FIRST before updating VFS_DIRS cache.
    let disk_res = crate::kernel::storage::with_fs(|fs| fs.rmdir(p));

    match disk_res {
        Some(Ok(())) => {
            let mut dirs = VFS_DIRS.lock();
            for d in dirs.iter_mut() {
                if d.in_use {
                    if let Ok(s) = core::str::from_utf8(&d.path[..d.len]) {
                        if s == p {
                            d.in_use = false;
                        }
                    }
                }
            }
            Ok(())
        }
        Some(Err(err)) => {
            if err == "Directory not found" {
                let mut dirs = VFS_DIRS.lock();
                for d in dirs.iter_mut() {
                    if d.in_use {
                        if let Ok(s) = core::str::from_utf8(&d.path[..d.len]) {
                            if s == p {
                                d.in_use = false;
                                return Ok(());
                            }
                        }
                    }
                }
            }
            Err(err)
        }
        None => {
            let mut dirs = VFS_DIRS.lock();
            for d in dirs.iter_mut() {
                if d.in_use {
                    if let Ok(s) = core::str::from_utf8(&d.path[..d.len]) {
                        if s == p {
                            d.in_use = false;
                            return Ok(());
                        }
                    }
                }
            }
            Err("Directory not found")
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum VfsMountType {
    RootAegisFs,
    DevFs,
    ProcFs,
    TmpFs,
    SsdDev,  // /ssd/...
    HddDev,  // /hdd/...
    UsbDev,  // /usb/...
    SdxcDev, // /sdxc/...
    SdhcDev, // /sdhc/...
}

pub fn classify_path(path: &str) -> (VfsMountType, &str) {
    let p = path.trim_start_matches('/');
    if p.starts_with("dev/") || p == "dev" {
        (VfsMountType::DevFs, if p.len() > 4 { &p[4..] } else { "" })
    } else if p.starts_with("proc/") || p == "proc" {
        (VfsMountType::ProcFs, if p.len() > 5 { &p[5..] } else { "" })
    } else if p.starts_with("tmp/") || p == "tmp" {
        (VfsMountType::TmpFs, if p.len() > 4 { &p[4..] } else { "" })
    } else if p.starts_with("ssd/") || p == "ssd" {
        (VfsMountType::SsdDev, if p.len() > 4 { &p[4..] } else { "" })
    } else if p.starts_with("hdd/") || p == "hdd" {
        (VfsMountType::HddDev, if p.len() > 4 { &p[4..] } else { "" })
    } else if p.starts_with("usb/") || p == "usb" {
        (VfsMountType::UsbDev, if p.len() > 4 { &p[4..] } else { "" })
    } else if p.starts_with("sdxc/") || p == "sdxc" {
        (
            VfsMountType::SdxcDev,
            if p.len() > 5 { &p[5..] } else { "" },
        )
    } else if p.starts_with("sdhc/") || p == "sdhc" {
        (
            VfsMountType::SdhcDev,
            if p.len() > 5 { &p[5..] } else { "" },
        )
    } else {
        (VfsMountType::RootAegisFs, p)
    }
}

pub fn aegisfs_metadata(path: &str) -> Option<crate::fs::aegisfs_v4::AegisFsMetadata> {
    let (mount, sub) = classify_path(path);
    if mount != VfsMountType::RootAegisFs { return None; }
    crate::kernel::storage::with_fs(|fs| fs.metadata(sub)).flatten()
}

/// U-04: the calling task's own profile component under /Users, or
/// None for root (sees all) / unknown identity.
fn own_profile_name() -> Option<alloc::string::String> {
    let uid = crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16;
    if uid == 0 {
        return None;
    }
    let (home_buf, home_len) = crate::kernel::task::current_home();
    let home = core::str::from_utf8(&home_buf[..home_len]).ok()?.trim_start_matches('/');
    let rest = home.strip_prefix("Users/")?;
    let first = rest.split('/').next()?;
    if first.is_empty() {
        return None;
    }
    let mut s = alloc::string::String::new();
    s.push_str(first);
    Some(s)
}

fn user_path_belongs_to_current(clean: &str) -> bool {
    if !clean.starts_with("Users/") {
        return true;
    }
    // Identity comes from the calling task (its recorded home), NOT from
    // the globally active profile: a task spawned under profile A must not
    // gain access to profile B's home when the active profile switches.
    let (home_buf, home_len) = crate::kernel::task::current_home();
    let Ok(home) = core::str::from_utf8(&home_buf[..home_len]) else {
        return false;
    };
    let home = home.trim_start_matches('/');
    if home.is_empty() {
        return false;
    }
    clean == home
        || clean
            .strip_prefix(home)
            .is_some_and(|tail| tail.starts_with('/'))
}

fn check_path_access(path: &str, needed: u16) -> Result<(), &'static str> {
    let result = check_path_access_inner(path, needed);
    if result.is_err() {
        // Audit every non-root access denial (user/user separation trail).
        let uid = crate::kernel::posix::posix_geteuid();
        if uid != 0 {
            crate::crypto::audit::record(
                crate::crypto::audit::AuditKind::UserSepDenied,
                crate::kernel::posix::posix_getpid() as u32,
                needed as u64,
                path,
            );
        }
    }
    result
}

fn check_path_access_inner(path: &str, needed: u16) -> Result<(), &'static str> {
    let clean = path.trim_start_matches('/').trim_end_matches('/');
    if clean.split('/').any(|part| matches!(part, "." | "..")) {
        return Err("Path traversal is not permitted");
    }
    let uid = crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16;
    if uid == 0 { return Ok(()); }

    // U-04: the signed account registry (all usernames + uid/gid) is
    // root-only; it is read at boot by the uid-0 kernel task.
    if matches!(
        clean,
        "System/Configuration/account.conf"
            | "System/Configuration/account.conf.sig"
    ) {
        return Err("Filesystem permission denied");
    }

    if clean == "Users" {
        return if needed & 2 == 0 { Ok(()) } else { Err("Users directory is read-only") };
    }
    if clean.starts_with("Users/") && !user_path_belongs_to_current(clean) {
        return Err("Access to another profile is denied");
    }

    // A profile home is private as a namespace even when legacy inode modes
    // were world-readable. This also protects files before mode migration.
    // (Enforced by the user_path_belongs_to_current check above, which is
    // based on the calling task's own home.)

    if clean == "lo" || clean.starts_with("lo/") {
        if needed & 2 != 0
            && !(clean == "lo/user" || clean.starts_with("lo/user/") || clean == "lo/.lock")
        {
            return Err("Read-only /lo resource tree");
        }
        return Ok(());
    }

    if clean == "tmp" || clean.starts_with("tmp/") {
        if needed == 0 {
            return Ok(());
        }
        let sub = clean.strip_prefix("tmp/").unwrap_or("");
        if sub.is_empty() {
            return Ok(());
        }
        let found = {
            let tmp = TMPFS.lock();
            tmp.entries
                .iter()
                .filter(|e| e.in_use)
                .find(|e| {
                    let name_len =
                        e.name.iter().position(|&c| c == 0).unwrap_or(e.name.len());
                    core::str::from_utf8(&e.name[..name_len]).unwrap_or("") == sub
                })
                .map(|e| (e.mode, e.owner_uid))
        };
        return match found {
            Some((mode, owner)) => {
                let bits = if uid == owner { (mode >> 6) & 7 } else { mode & 7 };
                if bits & needed != needed {
                    Err("Filesystem permission denied")
                } else {
                    Ok(())
                }
            }
            // Nonexistent: let the caller produce ENOENT downstream.
            None => Ok(()),
        };
    }
    if matches!(clean, "dev/null" | "dev/zero" | "dev/console") {
        return if 0o666 & needed == needed { Ok(()) } else { Err("Filesystem permission denied") };
    }
    // Raw block devices and sensitive /dev nodes require the
    // RAW_STORAGE capability (same gate as the Purple ABI storage
    // syscalls); uid 0 was already exempted above. The previous
    // 0o660 group-for-everyone test let any caller read sector 0.
    let dev_sub = clean.strip_prefix("dev/").unwrap_or("");
    let raw_dev = ["ssd/", "hdd/", "usb/", "sdxc/", "sdhc/"]
        .iter()
        .any(|prefix| clean.starts_with(prefix))
        || matches!(clean, "dev/kmsg" | "dev/fb0" | "dev/compositor")
        || (clean.starts_with("dev/")
            && !matches!(
                dev_sub,
                "null" | "zero" | "console" | "full" | "urandom" | "random" | "rtc0"
            ));
    if raw_dev {
        return if crate::kernel::purple_abi::task_has_cap(
            crate::kernel::purple_abi::PURPLE_CAP_RAW_STORAGE,
        ) {
            Ok(())
        } else {
            Err("Filesystem permission denied")
        };
    }
    let metadata = aegisfs_metadata(clean);
    let target_exists = metadata.is_some();
    let mode = if let Some(metadata) = metadata {
        let mode = metadata.mode;
        let owner = metadata.uid == uid;
        let group = metadata.gid == crate::kernel::posix::posix_getegid().clamp(0, u16::MAX as i64) as u16;
        let bits = if owner { (mode >> 6) & 7 } else if group { (mode >> 3) & 7 } else { mode & 7 };
        if bits & needed != needed { return Err("Filesystem permission denied"); }
        if let Some(ino) = aegisfs_inode_id(clean) {
            let gid_u16 = crate::kernel::posix::posix_getegid().clamp(0, u16::MAX as i64) as u16;
            let sec_req = ((needed & 4) >> 2) | (needed & 2) | ((needed & 1) << 2);
            if crate::fs::aegisfs_security::getxattr(ino, "security.acl").is_some()
                && !crate::fs::aegisfs_security::check_access(ino, uid, gid_u16, sec_req as u8)
            {
                return Err("Filesystem ACL permission denied");
            }
        }
        return Ok(());
    } else if clean.starts_with("Users/") {
        0o700
    } else {
        0o755
    };
    // Creation semantics: a not-yet-existing target also needs write
    // permission on its nearest existing ancestor directory. Without
    // this, the synthetic default mode above grants create rights
    // inside any root-owned tree (e.g. System/... path squatting).
    // Users/ homes are already namespace-guarded above; /tmp has its
    // own branch. No ancestor metadata at all (incl. top-level paths)
    // fails closed for non-root callers.
    if !target_exists && needed & 2 != 0 {
        let mut ancestor = clean;
        let mut ancestor_found = false;
        while let Some(idx) = ancestor.rfind('/') {
            ancestor = &ancestor[..idx];
            if ancestor.is_empty() {
                break;
            }
            if let Some(md) = aegisfs_metadata(ancestor) {
                ancestor_found = true;
                let owner = md.uid == uid;
                let group = md.gid
                    == crate::kernel::posix::posix_getegid().clamp(0, u16::MAX as i64) as u16;
                let bits = if owner {
                    (md.mode >> 6) & 7
                } else if group {
                    (md.mode >> 3) & 7
                } else {
                    md.mode & 7
                };
                if bits & 2 != 2 {
                    return Err("Filesystem permission denied");
                }
                break;
            }
        }
        // Fail closed: creation with no existing ancestor directory
        // metadata (including top-level paths) is denied for non-root.
        // Root (uid 0) returned early above; provisioned trees always
        // have ancestor dirents.
        if !ancestor_found {
            return Err("Filesystem permission denied");
        }
    }
    if ((mode >> 6) & 7) & needed != needed { return Err("Filesystem permission denied"); }
    Ok(())
}

/// Sets file mode bits. Owner-only enforcement lives here (lowest
/// layer) so no caller can bypass it: non-root callers may chmod
/// only files they own (AegisFS inode uid / TmpEntry owner_uid).
pub fn set_mode(path: &str, mode: u16) -> Result<(), &'static str> {
    if crate::fs::tar_mount::strip_lo_prefix(path).is_some() {
        return Ok(());
    }
    let (mount, sub) = classify_path(path);
    let caller_uid =
        crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16;
    if caller_uid != 0 {
        let owned = match mount {
            VfsMountType::RootAegisFs => aegisfs_metadata(path)
                .map(|md| md.uid == caller_uid)
                .unwrap_or(false),
            VfsMountType::TmpFs => tmpfs_entry_meta(sub)
                .map(|(_, owner, _)| owner == caller_uid)
                .unwrap_or(false),
            _ => false,
        };
        if !owned {
            crate::crypto::audit::record(
                crate::crypto::audit::AuditKind::UserSepDenied,
                crate::kernel::posix::posix_getpid() as u32,
                2,
                path,
            );
            return Err("Filesystem permission denied");
        }
    }
    match mount {
        VfsMountType::RootAegisFs => crate::kernel::storage::with_fs(|fs| {
            fs.set_mode(sub, mode & 0o7777)
        })
        .ok_or("No persistent filesystem mounted")?,
        VfsMountType::TmpFs => {
            let mut tmp = TMPFS.lock();
            for entry in tmp.entries.iter_mut() {
                if entry.in_use {
                    let name_len =
                        entry.name.iter().position(|&c| c == 0).unwrap_or(entry.name.len());
                    if core::str::from_utf8(&entry.name[..name_len]).unwrap_or("") == sub {
                        entry.mode = mode & 0o7777;
                        return Ok(());
                    }
                }
            }
            Err("File not found in /tmp")
        }
        _ => Err("Cannot set mode on this virtual filesystem"),
    }
}

/// Public access check for POSIX-layer callers (stat/access/open).
/// `needed` is an rwx bitmask (4 = read, 2 = write, 1 = search); 0 enforces
/// namespace isolation only (cross-user homes and traversal).
pub fn check_access(path: &str, needed: u16) -> Result<(), &'static str> {
    check_path_access(path, needed)
}

pub fn file_size(path: &str) -> Result<usize, &'static str> {
    check_path_access(path, 4)?;
    if let Some(rel) = crate::fs::tar_mount::strip_lo_prefix(path) {
        return crate::fs::tar_mount::file_size(rel);
    }
    let (mount, sub) = classify_path(path);
    match mount {
        VfsMountType::DevFs => {
            if sub == "null" || sub == "zero" || sub == "console" || sub == "full" || sub == "urandom" || sub == "random" {
                Ok(0)
            } else if sub == "kmsg" {
                Ok(crate::drivers::serial::kmsg_len())
            } else if sub == "rtc0" {
                Ok(24)
            } else if sub == "compositor" {
                Ok(256)
            } else if sub == "storage" {
                Ok(256)
            } else if sub == "fb0" {
                let v = crate::drivers::video::VIDEO.lock();
                Ok(v.pitch.saturating_mul(v.height).saturating_mul(v.bpp / 8))
            } else {
                let mut sz = 0;
                let mut found = false;
                crate::drivers::block_dev::for_each_dev(|_idx, canon, dev| {
                    let dname = canon.trim_start_matches('/');
                    let base = dname.rsplit('/').next().unwrap_or(dname);
                    if base == sub {
                        sz = block_device_size(dev);
                        found = true;
                    }
                });
                if found {
                    Ok(sz)
                } else {
                    Err("Device not found in /dev")
                }
            }
        }
        VfsMountType::ProcFs => {
            let mut buf = [0u8; 2048];
            read_procfs(sub, &mut buf)
        }
        VfsMountType::TmpFs => {
            let tmp = TMPFS.lock();
            for entry in tmp.entries.iter() {
                if entry.in_use {
                    let name_len = entry
                        .name
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.name.len());
                    if let Ok(n) = core::str::from_utf8(&entry.name[..name_len]) {
                        if n == sub {
                            return Ok(entry.len);
                        }
                    }
                }
            }
            Err("File not found in /tmp")
        }
        VfsMountType::SsdDev
        | VfsMountType::HddDev
        | VfsMountType::UsbDev
        | VfsMountType::SdxcDev
        | VfsMountType::SdhcDev => {
            if let Some(idx) = crate::drivers::block_dev::find_by_canonical_path(path) {
                let mut sz = 0;
                let _ = crate::drivers::block_dev::with_dev(idx, |dev| {
                    sz = block_device_size(dev);
                });
                Ok(sz)
            } else {
                Err("Block device not found")
            }
        }
        VfsMountType::RootAegisFs => {
            let res = crate::kernel::storage::with_fs(|fs| {
                fs.lookup(sub).and_then(|ino| fs.get_file_size(ino))
            });
            match res {
                Some(Some(len)) => Ok(len),
                _ => Err("File not found on filesystem"),
            }
        }
    }
}

pub fn read(path: &str, buf: &mut [u8]) -> Result<usize, &'static str> {
    read_at(path, 0, buf)
}

pub fn read_at(path: &str, offset: usize, buf: &mut [u8]) -> Result<usize, &'static str> {
    check_path_access(path, 4)?;
    if buf.is_empty() {
        return Ok(0);
    }
    if let Some(rel) = crate::fs::tar_mount::strip_lo_prefix(path) {
        return crate::fs::tar_mount::read_at(rel, offset, buf);
    }
    let (mount, sub) = classify_path(path);
    match mount {
        VfsMountType::DevFs => {
            if sub == "kmsg" {
                Ok(crate::drivers::serial::read_kmsg(offset, buf))
            } else {
                read_devfs(sub, buf)
            }
        }
        VfsMountType::ProcFs => {
            let mut scratch = [0u8; 2048];
            let total = read_procfs(sub, &mut scratch)?;
            if offset >= total {
                return Ok(0);
            }
            let avail = total - offset;
            let to_copy = avail.min(buf.len());
            buf[..to_copy].copy_from_slice(&scratch[offset..offset + to_copy]);
            Ok(to_copy)
        }
        VfsMountType::TmpFs => {
            let tmp = TMPFS.lock();
            for entry in tmp.entries.iter() {
                if entry.in_use {
                    let name_len = entry
                        .name
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.name.len());
                    if let Ok(n) = core::str::from_utf8(&entry.name[..name_len]) {
                        if n == sub {
                            if offset >= entry.len {
                                return Ok(0);
                            }
                            let avail = entry.len - offset;
                            let to_copy = avail.min(buf.len());
                            buf[..to_copy].copy_from_slice(&entry.data[offset..offset + to_copy]);
                            return Ok(to_copy);
                        }
                    }
                }
            }
            Err("File not found in /tmp")
        }
        VfsMountType::SsdDev
        | VfsMountType::HddDev
        | VfsMountType::UsbDev
        | VfsMountType::SdxcDev
        | VfsMountType::SdhcDev => read_storage_node(path, buf),
        VfsMountType::RootAegisFs => {
            let res = crate::kernel::storage::with_fs(|fs| {
                fs.lookup(sub).map(|inode| fs.read_file_at(inode, offset, buf))
            });
            match res {
                Some(Some(len)) if len > 0 => Ok(len),
                Some(Some(_)) => Ok(0),
                Some(None) => Err("File not found on filesystem"),
                None => Err("No persistent filesystem mounted"),
            }
        }
    }
}

pub fn write(path: &str, content: &[u8]) -> Result<usize, &'static str> {
    write_at(path, 0, content)
}

pub fn write_at(path: &str, offset: usize, content: &[u8]) -> Result<usize, &'static str> {
    check_path_access(path, 2)?;
    if let Some(rel) = crate::fs::tar_mount::strip_lo_prefix(path) {
        return crate::fs::tar_mount::write_at(rel, offset, content);
    }
    let (mount, sub) = classify_path(path);
    if content.is_empty() && mount == VfsMountType::RootAegisFs {
        touch(path)?;
        return Ok(0);
    }
    let res = match mount {
        VfsMountType::DevFs => write_devfs(sub, content),
        VfsMountType::ProcFs => Err("ProcFS is a read-only virtual filesystem"),
        VfsMountType::TmpFs => write_tmpfs_at(sub, offset, content),
        VfsMountType::SsdDev
        | VfsMountType::HddDev
        | VfsMountType::UsbDev
        | VfsMountType::SdxcDev
        | VfsMountType::SdhcDev => write_storage_node(path, content),
        VfsMountType::RootAegisFs => {
            let uid = crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16;
            let gid = crate::kernel::posix::posix_getegid().clamp(0, u16::MAX as i64) as u16;
            let res = crate::kernel::storage::with_fs(|fs| fs.write_file_at_owned(sub, offset, content, uid, gid));
            match res {
                Some(Ok(len)) => Ok(len),
                Some(Err(e)) => Err(e),
                None => Err("No persistent filesystem mounted"),
            }
        }
    };
    if let Ok(len) = res {
        if matches!(mount, VfsMountType::TmpFs | VfsMountType::RootAegisFs) {
            crate::kernel::events::emit(crate::kernel::events::EVENT_FS_WRITE, 0, offset as u64, len as u64, path);
        }
    }
    res
}

pub fn delete(path: &str) -> Result<(), &'static str> {
    check_path_access(path, 2)?;
    if let Some(rel) = crate::fs::tar_mount::strip_lo_prefix(path) {
        return crate::fs::tar_mount::delete(rel);
    }
    let caller_uid =
        crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16;
    let (mount, sub) = classify_path(path);
    match mount {
        VfsMountType::TmpFs => {
            let mut tmp = TMPFS.lock();
            for entry in tmp.entries.iter_mut() {
                if entry.in_use {
                    let name_len = entry
                        .name
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.name.len());
                    if let Ok(n) = core::str::from_utf8(&entry.name[..name_len]) {
                        if n == sub {
                            // /tmp sticky semantics: only the owner (or root)
                            // may delete another user's file.
                            if caller_uid != 0 && entry.owner_uid != caller_uid {
                                return Err("Permission denied");
                            }
                            entry.in_use = false;
                            entry.name.fill(0);
                            entry.data.fill(0);
                            entry.len = 0;
                            crate::kernel::events::emit(crate::kernel::events::EVENT_FS_DELETE, 0, 0, 0, path);
                            return Ok(());
                        }
                    }
                }
            }
            Err("File not found in /tmp")
        }
        VfsMountType::RootAegisFs => {
            let res = crate::kernel::storage::with_fs(|fs| fs.delete_file(sub));
            match res {
                Some(Ok(())) => {
                    crate::kernel::events::emit(crate::kernel::events::EVENT_FS_DELETE, 0, 0, 0, path);
                    Ok(())
                }
                Some(Err(e)) => Err(e),
                None => Err("No persistent filesystem mounted"),
            }
        }
        _ => Err("Cannot delete node on this virtual filesystem"),
    }
}

/// Truncate or zero-extend a regular file on TmpFS or AegisFS.
pub fn truncate(path: &str, new_len: usize) -> Result<(), &'static str> {
    check_path_access(path, 2)?;
    if let Some(rel) = crate::fs::tar_mount::strip_lo_prefix(path) {
        return crate::fs::tar_mount::truncate(rel, new_len);
    }
    let (mount, sub) = classify_path(path);
    match mount {
        VfsMountType::TmpFs => {
            if new_len > MAX_TMPFS_SIZE {
                return Err("File too large for /tmp (max 4KB)");
            }
            let mut tmp = TMPFS.lock();
            for entry in tmp.entries.iter_mut() {
                if entry.in_use {
                    let name_len = entry
                        .name
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.name.len());
                    if let Ok(n) = core::str::from_utf8(&entry.name[..name_len]) {
                        if n == sub {
                            if new_len > entry.len {
                                entry.data[entry.len..new_len].fill(0);
                            } else if new_len < entry.len {
                                entry.data[new_len..entry.len].fill(0);
                            }
                            entry.len = new_len;
                            return Ok(());
                        }
                    }
                }
            }
            Err("File not found in /tmp")
        }
        VfsMountType::RootAegisFs => {
            if !crate::kernel::storage::is_read_write() {
                return Err("Filesystem is mounted read-only");
            }
            let cur_size = file_size(path)?;
            if new_len <= cur_size {
                if new_len == cur_size {
                    return Ok(());
                }
                let clean = path.trim_start_matches('/');
                return crate::kernel::storage::with_fs_writable(|fs| {
                    fs.truncate_file(clean, new_len)
                })
                .ok_or("Filesystem storage unavailable")?;
            } else {
                let mut zeros = [0u8; 512];
                let mut pos = cur_size;
                while pos < new_len {
                    let chunk = (new_len - pos).min(zeros.len());
                    zeros[..chunk].fill(0);
                    write_at(path, pos, &zeros[..chunk])?;
                    pos += chunk;
                }
                Ok(())
            }
        }
        _ => Err("Truncate not supported on virtual filesystem"),
    }
}

/// Rename a file within TmpFS or AegisFS.
pub fn rename_node(src: &str, dst: &str) -> Result<(), &'static str> {
    check_path_access(src, 6)?;
    check_path_access(dst, 2)?;
    if let (Some(src_rel), Some(dst_rel)) = (
        crate::fs::tar_mount::strip_lo_prefix(src),
        crate::fs::tar_mount::strip_lo_prefix(dst),
    ) {
        return crate::fs::tar_mount::rename_node(src_rel, dst_rel);
    }
    let caller_uid =
        crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16;
    let (src_mount, src_name) = classify_path(src);
    let (dst_mount, dst_name) = classify_path(dst);
    match (src_mount, dst_mount) {
        (VfsMountType::TmpFs, VfsMountType::TmpFs) => {
            if dst_name.is_empty()
                || dst_name.len() >= 32
                || dst_name.contains('/')
                || dst_name.as_bytes().contains(&0)
            {
                return Err("Invalid filename for /tmp");
            }
            let mut tmp = TMPFS.lock();
            let mut src_idx = None;
            let mut dst_idx = None;
            for (idx, entry) in tmp.entries.iter().enumerate() {
                if entry.in_use {
                    let name_len = entry
                        .name
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.name.len());
                    if let Ok(n) = core::str::from_utf8(&entry.name[..name_len]) {
                        if n == src_name {
                            src_idx = Some(idx);
                        } else if n == dst_name {
                            dst_idx = Some(idx);
                        }
                    }
                }
            }
            let s_idx = src_idx.ok_or("Source not found in /tmp")?;
            // /tmp sticky semantics: renaming away or over another user's
            // file requires ownership (or root).
            if caller_uid != 0 && tmp.entries[s_idx].owner_uid != caller_uid {
                return Err("Permission denied");
            }
            if let Some(d_idx) = dst_idx {
                if caller_uid != 0 && tmp.entries[d_idx].owner_uid != caller_uid {
                    return Err("Permission denied");
                }
                tmp.entries[d_idx].in_use = false;
                tmp.entries[d_idx].name.fill(0);
                tmp.entries[d_idx].data.fill(0);
                tmp.entries[d_idx].len = 0;
            }
            tmp.entries[s_idx].name.fill(0);
            tmp.entries[s_idx].name[..dst_name.len()].copy_from_slice(dst_name.as_bytes());
            Ok(())
        }
        (VfsMountType::RootAegisFs, VfsMountType::RootAegisFs) => move_file(src, dst),
        _ => Err("Cross-filesystem rename not supported"),
    }
}

/// Copy a regular AegisFS file after applying the same identity checks as
/// ordinary VFS reads/writes. The copied inode belongs to the active user.
pub fn copy_file(src: &str, dst: &str) -> Result<usize, &'static str> {
    check_path_access(src, 4)?;
    check_path_access(dst, 2)?;
    let (src_mount, src_name) = classify_path(src);
    let (dst_mount, dst_name) = classify_path(dst);
    if src_mount != VfsMountType::RootAegisFs || dst_mount != VfsMountType::RootAegisFs {
        return Err("Persistent file copy requires AegisFS paths");
    }
    if !crate::kernel::storage::is_read_write() { return Err("Filesystem is mounted read-only"); }
    let uid = crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16;
    let gid = crate::kernel::posix::posix_getegid().clamp(0, u16::MAX as i64) as u16;
    crate::kernel::storage::with_fs(|fs| fs.copy_file_owned(src_name, dst_name, uid, gid))
        .ok_or("No persistent filesystem mounted")?
}

/// Rename a regular AegisFS file after checking both source and destination.
pub fn move_file(src: &str, dst: &str) -> Result<(), &'static str> {
    check_path_access(src, 6)?;
    check_path_access(dst, 2)?;
    let (src_mount, src_name) = classify_path(src);
    let (dst_mount, dst_name) = classify_path(dst);
    if src_mount != VfsMountType::RootAegisFs || dst_mount != VfsMountType::RootAegisFs {
        return Err("Persistent file move requires AegisFS paths");
    }
    if !crate::kernel::storage::is_read_write() { return Err("Filesystem is mounted read-only"); }
    crate::kernel::storage::with_fs(|fs| match fs.move_file(src_name, dst_name) {
        Ok(()) => Ok(()),
        Err("New name does not fit the existing directory entry") => {
            fs.copy_file_owned(src_name, dst_name,
                crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16,
                crate::kernel::posix::posix_getegid().clamp(0, u16::MAX as i64) as u16)?;
            fs.delete_file(src_name)
        }
        Err(error) => Err(error),
    }).ok_or("No persistent filesystem mounted")?
}

fn read_storage_node(path: &str, buf: &mut [u8]) -> Result<usize, &'static str> {
    let idx = crate::drivers::block_dev::find_by_canonical_path(path)
        .ok_or("Storage device not found")?;
    let mut block = [0u8; crate::mm::pmm::PAGE_SIZE];
    crate::drivers::block_dev::with_dev(idx, |dev| {
        let sector_size = dev.block_size() as usize;
        if !(1..=block.len()).contains(&sector_size) {
            return Err("Unsupported storage logical block size");
        }
        if dev.read_blocks(0, 1, &mut block[..sector_size])
            != crate::drivers::block_dev::BLOCK_DEV_OK
        {
            return Err("I/O error reading storage device sector 0");
        }
        let len = buf.len().min(sector_size);
        buf[..len].copy_from_slice(&block[..len]);
        Ok(len)
    })
    .ok_or("Storage device not found")?
}

pub(crate) fn is_storage_path(path: &str) -> bool {
    matches!(
        classify_path(path).0,
        VfsMountType::SsdDev
            | VfsMountType::HddDev
            | VfsMountType::UsbDev
            | VfsMountType::SdxcDev
            | VfsMountType::SdhcDev
    )
}

fn write_storage_node(_path: &str, _content: &[u8]) -> Result<usize, &'static str> {
    Err("Raw block device nodes are read-only; use authorized block I/O")
}

fn read_devfs(name: &str, buf: &mut [u8]) -> Result<usize, &'static str> {
    match name {
        "null" | "full" => Ok(0),
        "zero" => {
            buf.fill(0);
            Ok(buf.len())
        }
        "urandom" | "random" => {
            crate::crypto::fill_random(buf);
            Ok(buf.len())
        }
        "kmsg" => Ok(crate::drivers::serial::read_kmsg(0, buf)),
        "rtc0" => {
            #[cfg(target_arch = "x86_64")]
            {
                let t = crate::drivers::rtc::get_time();
                let mut tmp = [0u8; 32];
                let mut pos = 0usize;
                let mut push = |s: &[u8]| {
                    let n = s.len().min(tmp.len() - pos);
                    tmp[pos..pos + n].copy_from_slice(&s[..n]);
                    pos += n;
                };
                let mut num = [0u8; 8];
                let n = format_u64(t.year as u64, &mut num);
                push(&num[..n]);
                push(b"-");
                push(&[b'0' + (t.month / 10) % 10, b'0' + t.month % 10, b'-']);
                push(&[b'0' + (t.day / 10) % 10, b'0' + t.day % 10, b' ']);
                push(&[b'0' + (t.hour / 10) % 10, b'0' + t.hour % 10, b':']);
                push(&[b'0' + (t.minute / 10) % 10, b'0' + t.minute % 10, b':']);
                push(&[b'0' + (t.second / 10) % 10, b'0' + t.second % 10, b'\n']);
                let len = pos.min(buf.len());
                buf[..len].copy_from_slice(&tmp[..len]);
                Ok(len)
            }
        }
        "console" => Ok(0),
        "compositor" => {
            let len = crate::compositor::format_status(buf);
            Ok(len)
        }
        "fb0" => {
            let (w, h, bpp, pitch) = {
                let v = crate::drivers::video::VIDEO.lock();
                (v.width, v.height, v.bpp, v.pitch)
            };
            let mut info_buf = [0u8; 128];
            let mut pos = 0;
            let append_str = |dest: &mut [u8], pos: &mut usize, s: &str| {
                for b in s.bytes() {
                    if *pos < dest.len() {
                        dest[*pos] = b;
                        *pos += 1;
                    }
                }
            };
            let append_u64 = |dest: &mut [u8], pos: &mut usize, mut val: u64| {
                if val == 0 {
                    if *pos < dest.len() {
                        dest[*pos] = b'0';
                        *pos += 1;
                    }
                    return;
                }
                let mut tmp = [0u8; 20];
                let mut i = 0;
                while val > 0 && i < 20 {
                    tmp[i] = b'0' + (val % 10) as u8;
                    val /= 10;
                    i += 1;
                }
                for j in 0..i {
                    if *pos < dest.len() {
                        dest[*pos] = tmp[i - 1 - j];
                        *pos += 1;
                    }
                }
            };
            append_str(&mut info_buf, &mut pos, "fb0: ");
            append_u64(&mut info_buf, &mut pos, w as u64);
            append_str(&mut info_buf, &mut pos, "x");
            append_u64(&mut info_buf, &mut pos, h as u64);
            append_str(&mut info_buf, &mut pos, "x");
            append_u64(&mut info_buf, &mut pos, bpp as u64);
            append_str(&mut info_buf, &mut pos, ", pitch=");
            append_u64(&mut info_buf, &mut pos, pitch as u64);
            append_str(&mut info_buf, &mut pos, ", format=");
            append_u64(&mut info_buf, &mut pos, bpp as u64);
            append_str(&mut info_buf, &mut pos, "bpp\n");
            let len = pos.min(buf.len());
            buf[..len].copy_from_slice(&info_buf[..len]);
            Ok(len)
        }
        "storage" => {
            let msg = b"Aegis64 Unified Device VFS: /dev/null, /dev/zero, /dev/console, dynamic block devices online\n";
            let len = msg.len().min(buf.len());
            buf[..len].copy_from_slice(&msg[..len]);
            Ok(len)
        }
        _ => {
            let mut found_idx = None;
            crate::drivers::block_dev::for_each_dev(|idx, canon, _dev| {
                let dname = canon.trim_start_matches('/');
                let base = dname.rsplit('/').next().unwrap_or(dname);
                if base == name {
                    found_idx = Some(idx);
                }
            });
            if let Some(idx) = found_idx {
                let mut blk = [0u8; 512];
                let res =
                    crate::drivers::block_dev::with_dev(idx, |dev| dev.read_blocks(0, 1, &mut blk));
                if res == Some(crate::drivers::block_dev::BLOCK_DEV_OK) {
                    let len = buf.len().min(512);
                    buf[..len].copy_from_slice(&blk[..len]);
                    Ok(len)
                } else {
                    Err("I/O error reading block device")
                }
            } else {
                Err("Device not found in /dev")
            }
        }
    }
}

fn write_devfs(name: &str, content: &[u8]) -> Result<usize, &'static str> {
    match name {
        "null" | "zero" => Ok(content.len()),
        "full" => Err("No space left on device"),
        "console" | "kmsg" => {
            if let Ok(s) = core::str::from_utf8(content) {
                crate::drivers::serial::print(s);
            }
            Ok(content.len())
        }
        "compositor" => {
            if let Ok(cmd_str) = core::str::from_utf8(content) {
                let trimmed = cmd_str.trim();
                let mut parts = trimmed.split_whitespace();
                match parts.next().unwrap_or("") {
                    "start" | "run" => crate::compositor::start(),
                    "stop" => crate::compositor::stop(),
                    "demo" => {
                        crate::compositor::start();
                        crate::compositor::setup_demo_windows();
                        crate::compositor::render_frame();
                    }
                    "render" | "frame" => crate::compositor::render_frame(),
                    _ => {}
                }
            }
            Ok(content.len())
        }
        _ => Err("Device is read-only or unsupported in /dev"),
    }
}

fn read_procfs(name: &str, buf: &mut [u8]) -> Result<usize, &'static str> {
    let mut written = 0usize;
    let mut write_str = |s: &str| {
        let b = s.as_bytes();
        let avail = buf.len().saturating_sub(written);
        let len = b.len().min(avail);
        buf[written..written + len].copy_from_slice(&b[..len]);
        written += len;
    };

    match name {
        "version" => {
            write_str("Purple OS / Aegis64 Kernel v0.5.0 (Rust Edition 2021, no_std, x86_64)\n");
            Ok(written)
        }
        "meminfo" => {
            let total = crate::mm::pmm::total_frames_count();
            let total_kb = (total * 4) as u64;
            let free = crate::mm::pmm::free_frames_count();
            let free_kb = (free * 4) as u64;
            write_str("MemTotal:        ");
            let mut num_buf = [0u8; 16];
            let num_len = format_u64(total_kb, &mut num_buf);
            if let Ok(s) = core::str::from_utf8(&num_buf[..num_len]) {
                write_str(s);
            }
            write_str(" kB\nMemFree:         ");
            let num_len = format_u64(free_kb, &mut num_buf);
            if let Ok(s) = core::str::from_utf8(&num_buf[..num_len]) {
                write_str(s);
            }
            write_str(" kB\n");
            Ok(written)
        }
        "uptime" => {
            let ticks = crate::drivers::pit::get_ticks();
            let mut num_buf = [0u8; 16];
            let num_len = format_u64(ticks / 100, &mut num_buf);
            if let Ok(s) = core::str::from_utf8(&num_buf[..num_len]) {
                write_str(s);
            }
            write_str(" seconds\n");
            Ok(written)
        }
        "cpuinfo" => {
            let info = crate::arch::x86_64::cpu::get_bsp_info();
            write_str("Vendor: ");
            let vendor = core::str::from_utf8(&info.vendor).unwrap_or("Unknown");
            write_str(vendor);
            write_str("\nCores:  ");
            let mut num_buf = [0u8; 16];
            let num_len = format_u64(crate::kernel::smp::get_online_count() as u64, &mut num_buf);
            if let Ok(s) = core::str::from_utf8(&num_buf[..num_len]) {
                write_str(s);
            }
            write_str("\n");
            Ok(written)
        }
        "mounts" => {
            write_str("aegisfs / aegisfs rw 0 0\n");
            write_str("devfs /dev devfs rw 0 0\n");
            write_str("procfs /proc procfs ro 0 0\n");
            write_str("tmpfs /tmp tmpfs rw 0 0\n");
            crate::drivers::block_dev::for_each_dev(|_idx, canon, _dev| {
                write_str("blkdev ");
                write_str(canon);
                write_str(" raw ro 0 0\n");
            });
            Ok(written)
        }
        "filesystems" => {
            write_str("aegisfs_v4\nfat32\next2\niso9660\ntmpfs\nprocfs\ndevfs\n");
            Ok(written)
        }
        "partitions" => {
            write_str("major minor  #blocks  name\n");
            crate::drivers::block_dev::for_each_dev(|idx, canon, dev| {
                let mut nb = [0u8; 20];
                let il = format_u64(idx as u64, &mut nb);
                if let Ok(s) = core::str::from_utf8(&nb[..il]) {
                    write_str("  8     ");
                    write_str(s);
                    write_str("    ");
                }
                let kb = dev.total_blocks().saturating_mul(dev.block_size() as u64) / 1024;
                let kl = format_u64(kb, &mut nb);
                if let Ok(s) = core::str::from_utf8(&nb[..kl]) {
                    write_str(s);
                    write_str("  ");
                }
                write_str(canon);
                write_str("\n");
            });
            Ok(written)
        }
        "heap" => {
            let (alloc_b, total_b) = crate::mm::heap::get_status();
            let blocks = crate::mm::heap::free_block_count();
            let mut nb = [0u8; 20];
            write_str("HeapTotal: ");
            let l = format_u64(total_b as u64, &mut nb);
            if let Ok(s) = core::str::from_utf8(&nb[..l]) { write_str(s); }
            write_str("\nHeapUsed:  ");
            let l = format_u64(alloc_b as u64, &mut nb);
            if let Ok(s) = core::str::from_utf8(&nb[..l]) { write_str(s); }
            write_str("\nFreeNodes: ");
            let l = format_u64(blocks as u64, &mut nb);
            if let Ok(s) = core::str::from_utf8(&nb[..l]) { write_str(s); }
            write_str("\n");
            Ok(written)
        }
        "gpu3d" => {
            let st = crate::drivers::gpu3d::get_stats();
            let mut nb = [0u8; 20];
            write_str("Engine: Aegis3D Q16.16 Pipeline\nFrames: ");
            let l = format_u64(st.frames_rendered, &mut nb);
            if let Ok(s) = core::str::from_utf8(&nb[..l]) { write_str(s); }
            write_str("\nDraws:  ");
            let l = format_u64(st.draw_calls, &mut nb);
            if let Ok(s) = core::str::from_utf8(&nb[..l]) { write_str(s); }
            write_str("\nTris:   ");
            let l = format_u64(st.tris_rasterized, &mut nb);
            if let Ok(s) = core::str::from_utf8(&nb[..l]) { write_str(s); }
            write_str("\nPixels: ");
            let l = format_u64(st.pixels_shaded, &mut nb);
            if let Ok(s) = core::str::from_utf8(&nb[..l]) { write_str(s); }
            write_str("\n");
            Ok(written)
        }
        "battery" => {
            let st = crate::drivers::battery::status();
            write_str(if crate::drivers::battery::ec_present() { "EC: present\n" } else { "EC: absent\n" });
            write_str(if st.ac_online { "AC: online\n" } else { "AC: offline\n" });
            write_str(if st.present { "Battery: present\n" } else { "Battery: absent\n" });
            Ok(written)
        }
        "stat" => {
            let ticks = crate::drivers::pit::get_ticks();
            let cpus = crate::kernel::smp::get_online_count();
            let mut nb = [0u8; 20];
            write_str("cpus ");
            let l = format_u64(cpus as u64, &mut nb);
            if let Ok(s) = core::str::from_utf8(&nb[..l]) { write_str(s); }
            write_str("\nticks ");
            let l = format_u64(ticks, &mut nb);
            if let Ok(s) = core::str::from_utf8(&nb[..l]) { write_str(s); }
            write_str("\n");
            Ok(written)
        }
        "net" => {
            let cfg = *crate::net::NET_CONFIG.lock();
            let mut nb = [0u8; 16];
            let mut write_ip = |label: &str, ip: [u8; 4]| {
                write_str(label);
                for (i, &b) in ip.iter().enumerate() {
                    if i > 0 { write_str("."); }
                    let l = format_u64(b as u64, &mut nb);
                    if let Ok(s) = core::str::from_utf8(&nb[..l]) { write_str(s); }
                }
                write_str("\n");
            };
            write_ip("IP:      ", cfg.ip);
            write_ip("Subnet:  ", cfg.subnet);
            write_ip("Gateway: ", cfg.gateway);
            if let Some(dns) = cfg.dns { write_ip("DNS:     ", dns); }
            Ok(written)
        }
        "pci" => {
            let mut hb = [0u8; 16];
            crate::drivers::pci::for_each_device(|dev| {
                let lv = format_hex(dev.vendor_id as u64, &mut hb);
                for _ in lv..4 { write_str("0"); }
                if let Ok(s) = core::str::from_utf8(&hb[..lv]) { write_str(s); }
                write_str(":");
                let ld = format_hex(dev.device_id as u64, &mut hb);
                for _ in ld..4 { write_str("0"); }
                if let Ok(s) = core::str::from_utf8(&hb[..ld]) { write_str(s); }
                write_str(" ");
                write_str(dev.vendor_name());
                write_str(" ");
                write_str(dev.model_name());
                write_str("\n");
            });
            Ok(written)
        }
        "tasks" => {
            // K-03: no CR3 column — physical PML4 addresses are not
            // disclosed, even to same-uid readers.
            write_str("PID   NAME             STATUS      CPU\n");
            write_str("----------------------------------------------------\n");
            let caller_uid =
                crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16;
            let s = crate::kernel::task::SCHED.lock();
            for i in 0..crate::kernel::task::MAX_TASKS {
                let t = &s.tasks[i];
                // Per-user visibility: non-root callers only see their own
                // users' tasks in /proc/tasks.
                if caller_uid != 0 && t.uid != caller_uid {
                    continue;
                }
                if t.state != crate::kernel::task::TaskState::Unused {
                    let mut num_buf = [0u8; 16];
                    let nlen = format_u64(t.id as u64, &mut num_buf);
                    if let Ok(ns) = core::str::from_utf8(&num_buf[..nlen]) {
                        write_str(ns);
                        for _ in ns.len()..6 {
                            write_str(" ");
                        }
                    }
                    let name_len = t.name.iter().position(|&c| c == 0).unwrap_or(t.name.len());
                    if let Ok(name_str) = core::str::from_utf8(&t.name[..name_len]) {
                        write_str(name_str);
                        for _ in name_str.len()..17 {
                            write_str(" ");
                        }
                    } else {
                        write_str("unknown          ");
                    }
                    if t.is_zombie {
                        write_str("ZOMBIE      ");
                    } else {
                        match t.state {
                            crate::kernel::task::TaskState::Running => write_str("RUNNING     "),
                            crate::kernel::task::TaskState::Ready => write_str("READY       "),
                            crate::kernel::task::TaskState::Blocked => write_str("BLOCKED     "),
                            crate::kernel::task::TaskState::Sleeping => write_str("SLEEPING    "),
                            crate::kernel::task::TaskState::Terminated => write_str("TERMINATED  "),
                            _ => write_str("UNKNOWN     "),
                        }
                    }
                    let clen = format_u64(t.last_cpu as u64, &mut num_buf);
                    if let Ok(cs) = core::str::from_utf8(&num_buf[..clen]) {
                        write_str(cs);
                        for _ in cs.len()..5 {
                            write_str(" ");
                        }
                    }
                    write_str("\n");
                }
            }
            Ok(written)
        }
        _ => Err("File not found in /proc"),
    }
}

fn write_tmpfs_at(name: &str, offset: usize, content: &[u8]) -> Result<usize, &'static str> {
    write_tmpfs(name, Some(offset), false, content)
}

/// (mode, owner_uid, owner_gid) of an existing /tmp entry, for stat.
pub fn tmpfs_entry_meta(name: &str) -> Option<(u16, u16, u16)> {
    let tmp = TMPFS.lock();
    tmp.entries.iter().filter(|e| e.in_use).find(|e| {
        let name_len = e.name.iter().position(|&c| c == 0).unwrap_or(e.name.len());
        core::str::from_utf8(&e.name[..name_len]).unwrap_or("") == name
    }).map(|e| (e.mode, e.owner_uid, e.owner_gid))
}

/// Destination gate for /tmp copy/redirect helpers: mode check via
/// check_path_access plus sticky ownership (existing entries may
/// only be overwritten by their owner or root).
fn check_tmpfs_destination(name: &str, display_path: &str) -> Result<(), &'static str> {
    let full = alloc::format!("/tmp/{name}");
    check_path_access(&full, 2)?;
    let uid = crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16;
    if uid != 0 {
        if let Some((_, owner, _)) = tmpfs_entry_meta(name) {
            if owner != uid {
                crate::crypto::audit::record(
                    crate::crypto::audit::AuditKind::UserSepDenied,
                    crate::kernel::posix::posix_getpid() as u32,
                    2,
                    display_path,
                );
                return Err("Filesystem permission denied");
            }
        }
    }
    Ok(())
}

pub(crate) fn copy_to_tmpfs(source: &str, destination: &str) -> Result<usize, &'static str> {
    let (_, name) = classify_path(destination);
    let mut content = [0; MAX_TMPFS_SIZE + 1];
    // Keep the existing bounded read for the infinite zero device.
    let limit = if classify_path(source) == (VfsMountType::DevFs, "zero") {
        MAX_TMPFS_SIZE
    } else {
        content.len()
    };
    let count = read(source, &mut content[..limit])?;
    if count > MAX_TMPFS_SIZE {
        return Err("Source exceeds the 4096-byte TmpFS file limit");
    }
    check_tmpfs_destination(name, destination)?;
    write_tmpfs(name, Some(0), true, &content[..count])
}

/// GUI redirection writes only volatile regular files, with atomic append or replacement.
pub(crate) fn redirect_tmpfs(
    path: &str,
    append: bool,
    content: &[u8],
) -> Result<usize, &'static str> {
    let name = path
        .strip_prefix("/tmp/")
        .ok_or("GUI redirection writes only /tmp files.")?;
    check_tmpfs_destination(name, path)?;
    write_tmpfs(name, if append { None } else { Some(0) }, true, content)
}

fn write_tmpfs(
    name: &str,
    offset: Option<usize>,
    redirect: bool,
    content: &[u8],
) -> Result<usize, &'static str> {
    if name.is_empty() || name.len() > 31 || name.contains('/') || name.as_bytes().contains(&0) {
        return Err("Invalid TmpFS file name");
    }
    if !redirect && offset.is_some_and(|offset| offset >= MAX_TMPFS_SIZE) {
        return Err("Write offset exceeds maximum TmpFS file size");
    }
    // Capture caller identity before taking the TMPFS lock (lock order).
    let owner_uid =
        crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16;
    let owner_gid =
        crate::kernel::posix::posix_getegid().clamp(0, u16::MAX as i64) as u16;
    let mut tmp = TMPFS.lock();
    let mut slot = None;

    for (i, entry) in tmp.entries.iter_mut().enumerate() {
        if entry.in_use {
            let name_len = entry
                .name
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.name.len());
            if let Ok(n) = core::str::from_utf8(&entry.name[..name_len]) {
                if n == name {
                    slot = Some(i);
                    break;
                }
            }
        }
    }

    if slot.is_none() {
        for (i, entry) in tmp.entries.iter_mut().enumerate() {
            if !entry.in_use {
                slot = Some(i);
                break;
            }
        }
    }

    let idx = slot.ok_or("TmpFS full (maximum 32 files)")?;
    let entry = &mut tmp.entries[idx];
    let start = offset.unwrap_or(entry.len);
    if redirect && content.len() > MAX_TMPFS_SIZE - start {
        return Err("Redirection exceeds maximum TmpFS file size.");
    }
    if !entry.in_use {
        entry.name.fill(0);
        let b = name.as_bytes();
        let len = b.len().min(31);
        entry.name[..len].copy_from_slice(&b[..len]);
        entry.data.fill(0);
        entry.len = 0;
        entry.in_use = true;
        entry.owner_uid = owner_uid;
        entry.owner_gid = owner_gid;
        entry.mode = 0o644;
    }

    let write_len = content.len().min(MAX_TMPFS_SIZE - start);
    entry.data[start..start + write_len].copy_from_slice(&content[..write_len]);
    entry.len = if redirect {
        start + write_len
    } else {
        entry.len.max(start + write_len)
    };

    Ok(write_len)
}

/// Enumerate directory entries across unified VFS namespaces
pub fn list_directory<F: FnMut(&str, usize, bool)>(
    path: &str,
    mut cb: F,
) -> Result<(), &'static str> {
    check_path_access(path, 5)?;
    if let Some(rel) = crate::fs::tar_mount::strip_lo_prefix(path) {
        crate::fs::tar_mount::list_directory(rel, &mut cb);
        return Ok(());
    }
    let (mount, sub) = classify_path(path);
    match mount {
        VfsMountType::DevFs => {
            cb("null", 0, false);
            cb("zero", 0, false);
            cb("full", 0, false);
            cb("urandom", 0, false);
            cb("random", 0, false);
            cb("console", 0, false);
            cb("kmsg", crate::drivers::serial::kmsg_len(), false);
            #[cfg(target_arch = "x86_64")]
            {
                cb("rtc0", 24, false);
                cb("compositor", 256, false);
                if let Some((_width, height, pitch, bits_per_pixel, _address)) =
                    crate::drivers::video::get_fb_info()
                {
                    let bytes = pitch
                        .saturating_mul(height)
                        .saturating_mul(bits_per_pixel / 8);
                    cb("fb0", bytes, false);
                }
            }
            crate::drivers::block_dev::for_each_dev(|_idx, canon, dev| {
                let name = canon.trim_start_matches('/');
                let dev_name = name.rsplit('/').next().unwrap_or(name);
                let bytes = dev.total_blocks().saturating_mul(dev.block_size() as u64);
                cb(dev_name, bytes.min(usize::MAX as u64) as usize, false);
            });
            Ok(())
        }
        VfsMountType::ProcFs => {
            cb("version", 70, false);
            cb("meminfo", 128, false);
            cb("uptime", 32, false);
            cb("cpuinfo", 64, false);
            cb("tasks", 256, false);
            cb("mounts", 160, false);
            cb("filesystems", 80, false);
            cb("partitions", 128, false);
            cb("heap", 96, false);
            cb("gpu3d", 128, false);
            cb("battery", 64, false);
            cb("stat", 64, false);
            cb("net", 128, false);
            cb("pci", 512, false);
            Ok(())
        }
        VfsMountType::TmpFs => {
            let tmp = TMPFS.lock();
            for entry in tmp.entries.iter() {
                if entry.in_use {
                    let name_len = entry
                        .name
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.name.len());
                    if let Ok(n) = core::str::from_utf8(&entry.name[..name_len]) {
                        cb(n, entry.len, false);
                    }
                }
            }
            Ok(())
        }
        VfsMountType::SsdDev
        | VfsMountType::HddDev
        | VfsMountType::UsbDev
        | VfsMountType::SdxcDev
        | VfsMountType::SdhcDev => Ok(()),
        VfsMountType::RootAegisFs => {
            let clean_sub = sub.trim_start_matches('/').trim_end_matches('/');
            if clean_sub.is_empty() {
                // 1. Root virtual mounts (DevFS, ProcFS, TmpFS)
                cb("dev", 0, true);
                cb("proc", 0, true);
                cb("tmp", 0, true);

                // 2. Canonical PurpleOS root architecture directories
                cb("Boot", 0, true);
                cb("System", 0, true);
                cb("Users", 0, true);
                cb("Recovery", 0, true);

                // 3. User-created directories in VFS_DIRS (if not already on disk)
                {
                    let dirs = VFS_DIRS.lock();
                    for d in dirs.iter() {
                        if d.in_use {
                            if let Ok(s) = core::str::from_utf8(&d.path[..d.len]) {
                                if !s.contains('/') {
                                    if s != "dev"
                                        && s != "proc"
                                        && s != "tmp"
                                        && s != "Boot"
                                        && s != "System"
                                        && s != "Users"
                                        && s != "Recovery"
                                    {
                                        let on_disk = crate::kernel::storage::with_fs(|fs| {
                                            fs.lookup(s).is_some()
                                        })
                                        .unwrap_or(false);
                                        if !on_disk {
                                            cb(s, 0, true);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // 4. Root persistent files from storage (do NOT list items containing '/')
                crate::kernel::storage::with_fs(|fs| {
                    fs.list_files(|_ino, ftype, fsize, name| {
                        if !name.contains('/') {
                            if name != "dev"
                                && name != "proc"
                                && name != "tmp"
                                && name != "Boot"
                                && name != "System"
                                && name != "Users"
                                && name != "Recovery"
                            {
                                cb(name, fsize as usize, ftype == 2);
                            }
                        }
                    });
                });
                Ok(())
            } else if is_directory(path) {
                // Canonical subdirectories
                match clean_sub {
                    "System" => {
                        cb("Applications", 0, true);
                        cb("CLI", 0, true);
                        cb("Configuration", 0, true);
                        cb("Drivers", 0, true);
                        cb("Frameworks", 0, true);
                        cb("Kernel", 0, true);
                        cb("Libraries", 0, true);
                        cb("Resources", 0, true);
                        cb("Services", 0, true);
                    }
                    "System/Resources" => {
                        cb("Fonts", 0, true);
                        cb("Icons", 0, true);
                        cb("Wallpapers", 0, true);
                    }
                    "Users" => {
                        // U-04: non-root callers learn only their own
                        // profile name, never the full account roster.
                        let uid = crate::kernel::posix::posix_geteuid()
                            .clamp(0, u16::MAX as i64)
                            as u16;
                        let own = own_profile_name();
                        for index in 0..crate::kernel::accounts::profile_count() {
                            if let Some(profile) = crate::kernel::accounts::profile(index) {
                                if uid != 0
                                    && own.as_deref() != Some(profile.name())
                                {
                                    continue;
                                }
                                cb(profile.name(), 0, true);
                            }
                        }
                    }
                    "Boot" => {
                        cb("EFI", 0, true);
                    }
                    "Boot/EFI" => {
                        cb("Boot", 0, true);
                    }
                    _ => {}
                }

                // Custom subdirectories in VFS_DIRS (if not already on disk)
                {
                    let dirs = VFS_DIRS.lock();
                    for d in dirs.iter() {
                        if d.in_use {
                            if let Ok(s) = core::str::from_utf8(&d.path[..d.len]) {
                                if s.starts_with(clean_sub)
                                    && s.as_bytes().get(clean_sub.len()) == Some(&b'/')
                                {
                                    let rel = &s[clean_sub.len() + 1..];
                                    // U-04: hide other profiles' dirs.
                                    let users_own_ok = clean_sub != "Users"
                                        || crate::kernel::posix::posix_geteuid() == 0
                                        || own_profile_name().as_deref() == Some(rel);
                                    if !rel.is_empty() && !rel.contains('/') && users_own_ok {
                                        let on_disk = crate::kernel::storage::with_fs(|fs| {
                                            fs.lookup(s).is_some()
                                        })
                                        .unwrap_or(false);
                                        if !on_disk {
                                            cb(rel, 0, true);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Storage files matching this directory prefix
                let mut seen_dirs = [[0u8; 64]; 32];
                let mut seen_lens = [0usize; 32];
                let mut seen_count = 0usize;
                crate::kernel::storage::with_fs(|fs| {
                    fs.list_files(|_ino, ftype, fsize, name| {
                        if name.starts_with(clean_sub)
                            && name.as_bytes().get(clean_sub.len()) == Some(&b'/')
                        {
                            let rel = &name[clean_sub.len() + 1..];
                            if let Some(slash_idx) = rel.find('/') {
                                let sub_dir = &rel[..slash_idx];
                                // U-04: non-root /Users listing shows
                                // only the caller's own profile dir.
                                if clean_sub == "Users"
                                    && crate::kernel::posix::posix_geteuid() != 0
                                    && own_profile_name().as_deref() != Some(sub_dir)
                                {
                                    return;
                                }
                                if clean_sub == "System"
                                    && matches!(
                                        sub_dir,
                                        "Applications"
                                            | "CLI"
                                            | "Configuration"
                                            | "Drivers"
                                            | "Frameworks"
                                            | "Kernel"
                                            | "Libraries"
                                            | "Resources"
                                            | "Services"
                                    )
                                {
                                    return;
                                }
                                if clean_sub == "System/Resources"
                                    && matches!(sub_dir, "Fonts" | "Icons" | "Wallpapers")
                                {
                                    return;
                                }
                                let sb = sub_dir.as_bytes();
                                if sb.len() <= 64 {
                                    let dup = (0..seen_count).any(|i| &seen_dirs[i][..seen_lens[i]] == sb);
                                    if dup {
                                        return;
                                    }
                                    if seen_count < 32 {
                                        seen_dirs[seen_count][..sb.len()].copy_from_slice(sb);
                                        seen_lens[seen_count] = sb.len();
                                        seen_count += 1;
                                    }
                                }
                                cb(sub_dir, 0, true);
                            } else {
                                // U-04: direct-child entries under
                                // /Users are profile dirs too — same filter.
                                if clean_sub == "Users"
                                    && crate::kernel::posix::posix_geteuid() != 0
                                    && own_profile_name().as_deref() != Some(rel)
                                {
                                    return;
                                }
                                cb(rel, fsize as usize, ftype == 2);
                            }
                        }
                    });
                });
                Ok(())
            } else {
                Err("No such file or directory")
            }
        }
    }
}

pub fn format_hex(val: u64, buf: &mut [u8]) -> usize {
    const HEX: &[u8] = b"0123456789abcdef";
    if val == 0 {
        if !buf.is_empty() {
            buf[0] = b'0';
            return 1;
        }
        return 0;
    }
    let mut temp = [0u8; 16];
    let mut i = 0;
    let mut v = val;
    while v > 0 && i < 16 {
        temp[i] = HEX[(v & 0xF) as usize];
        v >>= 4;
        i += 1;
    }
    let len = i.min(buf.len());
    for j in 0..len {
        buf[j] = temp[i - 1 - j];
    }
    len
}

pub fn format_u64(mut n: u64, buf: &mut [u8]) -> usize {
    if n == 0 {
        if !buf.is_empty() {
            buf[0] = b'0';
            return 1;
        }
        return 0;
    }
    let mut temp = [0u8; 20];
    let mut i = 0;
    while n > 0 && i < 20 {
        temp[i] = b'0' + (n % 10) as u8;
        n /= 10;
        i += 1;
    }
    let len = i.min(buf.len());
    for j in 0..len {
        buf[j] = temp[i - 1 - j];
    }
    len
}

// ============================================================================
// AegisFS v4 Security Extensions (Xattrs, POSIX ACLs, Symlinks, AEAD Blocks)
// ============================================================================

fn aegisfs_inode_id(path: &str) -> Option<u64> {
    let clean = path.trim_start_matches('/');
    crate::kernel::storage::with_fs(|fs| fs.lookup(clean))
        .flatten()
        .map(|ino| ino as u64)
}

/// Set an extended attribute (`xattr`) on an AegisFS file/directory by path.
pub fn setxattr(path: &str, name: &str, value: &[u8]) -> Result<(), &'static str> {
    let ino = aegisfs_inode_id(path).ok_or("File not found")?;
    crate::fs::aegisfs_security::setxattr(ino, name, value)
}

/// Read an extended attribute (`xattr`) from an AegisFS file/directory by path.
pub fn getxattr(path: &str, name: &str) -> Option<alloc::vec::Vec<u8>> {
    let ino = aegisfs_inode_id(path)?;
    crate::fs::aegisfs_security::getxattr(ino, name)
}

/// Attach a POSIX deny-precedence ACL rule to an AegisFS path.
pub fn set_acl(
    path: &str,
    subject: crate::fs::aegisfs_security::AclSubject,
    allow_mask: u8,
    deny_mask: u8,
) -> Result<(), &'static str> {
    let ino = aegisfs_inode_id(path).ok_or("File not found")?;
    let md = aegisfs_metadata(path).ok_or("File not found")?;
    crate::fs::aegisfs_security::set_posix_mode(ino, md.uid, md.gid, md.mode)?;
    crate::fs::aegisfs_security::set_acl(ino, subject, allow_mask, deny_mask)?;
    crate::fs::aegisfs_security::setxattr(ino, "security.acl", b"1")
}

/// Create a symbolic link metadata record on an existing AegisFS node.
pub fn symlink(link_path: &str, target_path: &str) -> Result<(), &'static str> {
    let _ = touch(link_path);
    let ino = aegisfs_inode_id(link_path).ok_or("Failed to create symlink node")?;
    crate::fs::aegisfs_security::set_symlink(ino, target_path)
}

/// Read a symbolic link target for `path` if it is a symlink.
pub fn readlink(path: &str) -> Option<alloc::string::String> {
    let ino = aegisfs_inode_id(path)?;
    crate::fs::aegisfs_security::readlink(ino)
}

/// Resolve a symlink chain with `MAX_SYMLINK_DEPTH` ELOOP protection and root-jail clamping.
pub fn resolve_path(path: &str, root_jail: &str) -> Result<alloc::string::String, &'static str> {
    crate::fs::aegisfs_security::resolve_symlink_chain(path, root_jail, |p| readlink(p))
}

/// Write a file encrypted with ChaCha20-Poly1305 AEAD bound to its inode & block slot.
#[cfg(target_arch = "x86_64")]
pub fn write_encrypted(path: &str, key: &[u8; 32], plaintext: &[u8]) -> Result<usize, &'static str> {
    let _ = touch(path);
    let ino = aegisfs_inode_id(path).ok_or("Failed to resolve inode for encrypted write")?;
    let sealed = crate::fs::aegisfs_security::encrypt_block_aead(key, ino, 0, 1, plaintext);
    write(path, &sealed)
}

/// Read and authenticate a ChaCha20-Poly1305 AEAD-encrypted file.
#[cfg(target_arch = "x86_64")]
pub fn read_encrypted(path: &str, key: &[u8; 32]) -> Result<alloc::vec::Vec<u8>, &'static str> {
    let ino = aegisfs_inode_id(path).ok_or("File not found")?;
    let md = aegisfs_metadata(path).ok_or("File not found")?;
    let mut raw = alloc::vec![0u8; (md.size as usize).max(64)];
    let n = read(path, &mut raw)?;
    crate::fs::aegisfs_security::decrypt_block_aead(key, ino, 0, 1, &raw[..n])
        .ok_or("AEAD authentication failed: file corrupted or tampered")
}

/// Persist all in-memory ACLs, xattrs, symlinks, and POSIX security metadata to disk (`AF4SECM1`).
pub fn sync_security_metadata() -> Result<u64, &'static str> {
    crate::kernel::storage::with_fs(|fs| fs.flush_security_metadata_v4())
        .ok_or("No persistent filesystem mounted")?
}

/// Persist all tracked per-block data checksums to disk (`AF4CSUM1`).
pub fn sync_data_checksums() -> Result<u64, &'static str> {
    crate::kernel::storage::with_fs(|fs| fs.flush_data_checksums_v4())
        .ok_or("No persistent filesystem mounted")?
}

/// Unlock the kernel Key Vault using a passphrase stretched with PBKDF2-HMAC-SHA256.
pub fn unlock_vault_passphrase(
    passphrase: &[u8],
    salt: &[u8; 32],
    iterations: u32,
) -> Result<(), &'static str> {
    crate::fs::aegisfs_security::vault_unlock_passphrase(passphrase, salt, iterations)
}

/// Unlock the kernel Key Vault with a fresh ephemeral 256-bit random master key.
pub fn unlock_vault_random() -> Result<bool, &'static str> {
    crate::fs::aegisfs_security::vault_unlock_random()
}

/// Lock the kernel Key Vault and zeroize all master key material from RAM.
pub fn lock_vault() {
    crate::fs::aegisfs_security::vault_lock();
}

/// Returns `true` if the kernel Key Vault is currently unlocked.
pub fn vault_is_unlocked() -> bool {
    crate::fs::aegisfs_security::vault_is_unlocked()
}

/// Write a file encrypted via the kernel Key Vault (HKDF per-inode subkey + ChaCha20-Poly1305 AEAD).
#[cfg(target_arch = "x86_64")]
pub fn write_encrypted_vault(path: &str, plaintext: &[u8]) -> Result<usize, &'static str> {
    let _ = touch(path);
    let ino = aegisfs_inode_id(path).ok_or("Failed to resolve inode for vault encrypted write")?;
    let sealed = crate::fs::aegisfs_security::vault_encrypt_inode(ino, 0, plaintext)?;
    write(path, &sealed)
}

/// Read and authenticate a file encrypted via the kernel Key Vault.
#[cfg(target_arch = "x86_64")]
pub fn read_encrypted_vault(path: &str) -> Result<alloc::vec::Vec<u8>, &'static str> {
    let ino = aegisfs_inode_id(path).ok_or("File not found")?;
    let md = aegisfs_metadata(path).ok_or("File not found")?;
    let mut raw = alloc::vec![0u8; (md.size as usize).max(64)];
    let n = read(path, &mut raw)?;
    crate::fs::aegisfs_security::vault_decrypt_inode(ino, 0, &raw[..n])
}

/// Encrypt a filename using the unlocked Key Vault master key (deterministic AEAD `enc_<hex>`).
pub fn encrypt_filename_vault(parent_ino: u64, name: &str) -> Result<alloc::string::String, &'static str> {
    crate::fs::aegisfs_security::vault_encrypt_filename(parent_ino, name)
}

/// Decrypt an `enc_<hex>` filename using the unlocked Key Vault master key.
pub fn decrypt_filename_vault(parent_ino: u64, encoded: &str) -> Result<alloc::string::String, &'static str> {
    crate::fs::aegisfs_security::vault_decrypt_filename(parent_ino, encoded)
}


// ============================================================================
// Dynamic VFS Mount Table (FAT32 / ext2 removable & secondary volumes)
// ============================================================================

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DynamicMountKind {
    Fat32,
    Ext2,
}

#[derive(Copy, Clone)]
pub struct DynamicMount {
    pub in_use: bool,
    pub kind: DynamicMountKind,
    pub mountpoint: [u8; 64],
    pub mp_len: usize,
    pub dev_name: [u8; 32],
    pub dev_len: usize,
    pub start_lba: u64,
}

impl DynamicMount {
    const fn empty() -> Self {
        Self {
            in_use: false,
            kind: DynamicMountKind::Fat32,
            mountpoint: [0; 64],
            mp_len: 0,
            dev_name: [0; 32],
            dev_len: 0,
            start_lba: 0,
        }
    }
}

const MAX_DYNAMIC_MOUNTS: usize = 8;
static DYNAMIC_MOUNTS: crate::sync::Spinlock<[DynamicMount; MAX_DYNAMIC_MOUNTS]> =
    crate::sync::Spinlock::new([const { DynamicMount::empty() }; MAX_DYNAMIC_MOUNTS]);

pub fn mount_dynamic(
    mountpoint: &str,
    kind: DynamicMountKind,
    dev_name: &str,
    start_lba: u64,
) -> Result<(), &'static str> {
    if !mountpoint.starts_with('/') || mountpoint.len() > 63 || dev_name.len() > 31 {
        return Err("invalid mountpoint or device name");
    }
    let mut tbl = DYNAMIC_MOUNTS.lock();
    let mp_b = mountpoint.as_bytes();
    if tbl.iter().any(|m| m.in_use && m.mp_len == mp_b.len() && &m.mountpoint[..m.mp_len] == mp_b) {
        return Err("mountpoint already mounted");
    }
    let Some(slot) = tbl.iter_mut().find(|m| !m.in_use) else {
        return Err("mount table full");
    };
    *slot = DynamicMount::empty();
    slot.in_use = true;
    slot.kind = kind;
    slot.mountpoint[..mp_b.len()].copy_from_slice(mp_b);
    slot.mp_len = mp_b.len();
    let dev_b = dev_name.as_bytes();
    slot.dev_name[..dev_b.len()].copy_from_slice(dev_b);
    slot.dev_len = dev_b.len();
    slot.start_lba = start_lba;
    Ok(())
}

pub fn umount_dynamic(mountpoint: &str) -> Result<(), &'static str> {
    let mp_b = mountpoint.as_bytes();
    let mut tbl = DYNAMIC_MOUNTS.lock();
    for m in tbl.iter_mut() {
        if m.in_use && m.mp_len == mp_b.len() && &m.mountpoint[..m.mp_len] == mp_b {
            m.in_use = false;
            return Ok(());
        }
    }
    Err("mountpoint not found")
}

pub fn dynamic_mount_count() -> usize {
    DYNAMIC_MOUNTS.lock().iter().filter(|m| m.in_use).count()
}


/// Resolve a VFS path against `DYNAMIC_MOUNTS`.
/// If `path` falls under a mounted FAT32/ext2 mountpoint (e.g. `/mnt/usb0/hello.txt`),
/// returns `Some((kind, dev_name, start_lba, relative_path))`.
pub fn resolve_dynamic_mount(
    path: &str,
) -> Option<(DynamicMountKind, alloc::string::String, u64, alloc::string::String)> {
    let tbl = DYNAMIC_MOUNTS.lock();
    for m in tbl.iter() {
        if !m.in_use {
            continue;
        }
        let Ok(mp) = core::str::from_utf8(&m.mountpoint[..m.mp_len]) else {
            continue;
        };
        if path == mp || (path.starts_with(mp) && path.as_bytes().get(mp.len()) == Some(&b'/')) {
            let rel = path[mp.len()..].trim_start_matches('/');
            let dev = core::str::from_utf8(&m.dev_name[..m.dev_len]).unwrap_or("");
            return Some((
                m.kind,
                alloc::string::String::from(dev),
                m.start_lba,
                alloc::string::String::from(rel),
            ));
        }
    }
    None
}

/// Provision standard writable home directories under `/Users/<user>`.
pub fn ensure_user_home_dirs(user: &str) {
    let base = alloc::format!("/Users/{}", user);
    let _ = mkdir(&base);
    for sub in ["Documents", "Downloads", "Desktop", "Pictures", ".config"] {
        let _ = mkdir(&alloc::format!("{}/{}", base, sub));
    }
}

/// POSIX DAC permission check (uid=0 root bypasses; checks owner/group/other rwx bits).
pub fn check_vfs_permission(
    uid: u32,
    gid: u32,
    mode: u32,
    owner_uid: u32,
    owner_gid: u32,
    req_rwx: u32,
) -> bool {
    if uid == 0 {
        return true;
    }
    let shift = if uid == owner_uid {
        6
    } else if gid == owner_gid {
        3
    } else {
        0
    };
    let granted = (mode >> shift) & 0x7;
    (granted & (req_rwx & 0x7)) == (req_rwx & 0x7)
}
