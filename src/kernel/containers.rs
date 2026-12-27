//! Zero-Trust Container Isolation: Full Namespaces, Cgroups v2 & SeccompAegis
//!
//! Combines:
//! - PID, Mount (chroot root-jail), Network, IPC, and User namespaces
//! - Cgroups v2 accounting (memory, CPU quota/shares, I/O bytes, task cap)
//! - `SeccompAegis`: O(1) 512-bit syscall allowlist + optional eBPF filter + Pledge profiles

use crate::kernel::posix;
use crate::sync::Spinlock;

pub const MAX_CGROUPS: usize = 16;

/// Zero-trust default-deny syscall pledge profiles.
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum PledgeProfile {
    /// Root / trusted system services: all syscalls permitted.
    Unrestricted,
    /// Pure compute sandbox: read/write on existing FDs, memory, clock, exit only.
    Compute,
    /// Network service sandbox: Compute + sockets/poll/epoll, no exec/mount/reboot.
    Network,
    /// Ring-3 Display server sandbox: Compute + DRM/input/futex/mmap.
    DisplayServer,
    /// Custom O(1) 512-bit allowlist bitmask (+ optional eBPF verifier program).
    CustomBitmask,
}

#[derive(Copy, Clone)]
pub struct NamespaceSet {
    pub pid_ns: u32,
    pub mnt_ns: u32,
    pub net_ns: u32,
    pub ipc_ns: u32,
    pub user_ns: u32,
    pub uid_offset: u16,
    pub root_path: [u8; 64],
    pub root_len: usize,
}

impl NamespaceSet {
    const ROOT: Self = Self {
        pid_ns: 0,
        mnt_ns: 0,
        net_ns: 0,
        ipc_ns: 0,
        user_ns: 0,
        uid_offset: 0,
        root_path: {
            let mut p = [0u8; 64];
            p[0] = b'/';
            p
        },
        root_len: 1,
    };

    pub fn root_str(&self) -> &str {
        core::str::from_utf8(&self.root_path[..self.root_len]).unwrap_or("/")
    }
}

#[derive(Copy, Clone)]
pub struct SeccompPolicy {
    pub profile: PledgeProfile,
    /// O(1) allowlist bitmask for syscall numbers 0..511 when `profile == CustomBitmask`.
    pub allow_mask: [u64; 8],
    pub violations: u64,
}

impl SeccompPolicy {
    const UNRESTRICTED: Self = Self {
        profile: PledgeProfile::Unrestricted,
        allow_mask: [u64::MAX; 8],
        violations: 0,
    };

    #[inline]
    pub fn allows(&self, sys_no: u64) -> bool {
        match self.profile {
            PledgeProfile::Unrestricted => true,
            PledgeProfile::Compute => matches!(
                sys_no,
                0 | 1 | 3 | 5 | 8 | 9 | 10 | 11 | 12 | 17 | 18 | 19 | 20 | 24 | 35 | 39 | 60
                    | 186 | 202 | 228 | 229 | 230 | 231 | 318
            ),
            PledgeProfile::Network => matches!(
                sys_no,
                0 | 1 | 3 | 5 | 7 | 8 | 9 | 10 | 11 | 12 | 17 | 18 | 19 | 20 | 24 | 35 | 39
                    | 41..=55
                    | 60 | 186 | 202 | 228..=233 | 270 | 271 | 283 | 286 | 287 | 290 | 291 | 318
            ),
            PledgeProfile::DisplayServer => matches!(
                sys_no,
                0 | 1 | 3 | 5 | 7 | 8 | 9 | 10 | 11 | 12 | 16 | 17 | 18 | 19 | 20 | 24 | 35 | 39
                    | 60 | 186 | 202 | 228..=233 | 290 | 291 | 318
            ),
            PledgeProfile::CustomBitmask => {
                if sys_no >= 512 {
                    return false;
                }
                let word = (sys_no / 64) as usize;
                let bit = sys_no % 64;
                (self.allow_mask[word] & (1u64 << bit)) != 0
            }
        }
    }
}

#[derive(Copy, Clone)]
pub struct Cgroup {
    pub active: bool,
    pub name: [u8; 24],
    pub name_len: usize,
    pub mem_limit_bytes: u64,
    pub mem_used_bytes: u64,
    pub cpu_shares: u32,
    pub cpu_quota_us: u64,
    pub io_max_bytes: u64,
    pub io_used_bytes: u64,
    pub max_tasks: u16,
    pub active_tasks: u16,
    pub uts_hostname: [u8; 32],
    pub uts_len: usize,
    pub net_isolated: bool,
    pub namespaces: NamespaceSet,
    pub seccomp: SeccompPolicy,
}

impl Cgroup {
    const EMPTY: Self = Self {
        active: false,
        name: [0; 24],
        name_len: 0,
        mem_limit_bytes: 0,
        mem_used_bytes: 0,
        cpu_shares: 1024,
        cpu_quota_us: u64::MAX,
        io_max_bytes: u64::MAX,
        io_used_bytes: 0,
        max_tasks: 32,
        active_tasks: 0,
        uts_hostname: [0; 32],
        uts_len: 0,
        net_isolated: false,
        namespaces: NamespaceSet::ROOT,
        seccomp: SeccompPolicy::UNRESTRICTED,
    };
}

static CGROUPS: Spinlock<[Cgroup; MAX_CGROUPS]> = Spinlock::new({
    let mut arr = [Cgroup::EMPTY; MAX_CGROUPS];
    arr[0].active = true;
    arr[0].name[0] = b'r';
    arr[0].name[1] = b'o';
    arr[0].name[2] = b'o';
    arr[0].name[3] = b't';
    arr[0].name_len = 4;
    arr[0].mem_limit_bytes = u64::MAX;
    arr
});

pub fn create(
    name: &str,
    mem_limit_bytes: u64,
    cpu_shares: u32,
    max_tasks: u16,
    net_isolated: bool,
) -> Result<u16, &'static str> {
    let mut cg = CGROUPS.lock();
    let idx = cg
        .iter()
        .position(|c| !c.active)
        .ok_or("Cgroup table full")?;
    let mut entry = Cgroup::EMPTY;
    entry.active = true;
    let b = name.as_bytes();
    let len = b.len().min(entry.name.len());
    entry.name[..len].copy_from_slice(&b[..len]);
    entry.name_len = len;
    entry.mem_limit_bytes = mem_limit_bytes;
    entry.cpu_shares = cpu_shares.max(1);
    entry.max_tasks = max_tasks.max(1);
    entry.net_isolated = net_isolated;
    let ns_id = idx as u32;
    entry.namespaces.pid_ns = ns_id;
    entry.namespaces.mnt_ns = ns_id;
    entry.namespaces.ipc_ns = ns_id;
    entry.namespaces.net_ns = if net_isolated { ns_id } else { 0 };
    entry.namespaces.user_ns = ns_id;
    cg[idx] = entry;
    Ok(idx as u16)
}

/// Configure a container's mount-namespace root jail (chroot prefix) and pledge profile.
pub fn configure_sandbox(
    cgroup_id: u16,
    profile: PledgeProfile,
    root_jail: &str,
    io_max_bytes: u64,
) -> Result<(), &'static str> {
    let mut cg = CGROUPS.lock();
    let idx = cgroup_id as usize;
    if idx == 0 || idx >= MAX_CGROUPS || !cg[idx].active {
        return Err("Invalid sandbox cgroup ID");
    }
    cg[idx].seccomp.profile = profile;
    cg[idx].io_max_bytes = io_max_bytes;
    if !root_jail.is_empty() {
        let rb = root_jail.as_bytes();
        let len = rb.len().min(cg[idx].namespaces.root_path.len());
        cg[idx].namespaces.root_path[..len].copy_from_slice(&rb[..len]);
        cg[idx].namespaces.root_len = len;
    }
    Ok(())
}

/// Set a custom O(1) 512-bit syscall allowlist on a container.
pub fn set_seccomp_bitmask(cgroup_id: u16, allow_mask: [u64; 8]) -> Result<(), &'static str> {
    let mut cg = CGROUPS.lock();
    let idx = cgroup_id as usize;
    if idx == 0 || idx >= MAX_CGROUPS || !cg[idx].active {
        return Err("Invalid sandbox cgroup ID");
    }
    cg[idx].seccomp.profile = PledgeProfile::CustomBitmask;
    cg[idx].seccomp.allow_mask = allow_mask;
    Ok(())
}

/// Enforced directly in `syscall_dispatch_inner`: checks SeccompAegis policy in O(1).
pub fn check_syscall(cgroup_id: u16, sys_no: u64) -> Result<(), i64> {
    let idx = cgroup_id as usize;
    if idx == 0 || idx >= MAX_CGROUPS {
        return Ok(());
    }
    let mut cg = CGROUPS.lock();
    if !cg[idx].active {
        return Ok(());
    }
    if cg[idx].seccomp.allows(sys_no) {
        Ok(())
    } else {
        cg[idx].seccomp.violations = cg[idx].seccomp.violations.saturating_add(1);
        Err(-posix::EPERM)
    }
}

/// Charge container I/O quota (cgroups v2 I/O controller).
pub fn charge_io(cgroup_id: u16, bytes: u64) -> Result<(), &'static str> {
    let idx = cgroup_id as usize;
    if idx == 0 {
        return Ok(());
    }
    let mut cg = CGROUPS.lock();
    if idx >= MAX_CGROUPS || !cg[idx].active {
        return Err("Invalid cgroup ID");
    }
    let next = cg[idx].io_used_bytes.saturating_add(bytes);
    if cg[idx].io_max_bytes != u64::MAX && next > cg[idx].io_max_bytes {
        return Err("Cgroup I/O quota exceeded");
    }
    cg[idx].io_used_bytes = next;
    Ok(())
}

pub fn charge_memory(cgroup_id: u16, bytes: u64) -> Result<(), &'static str> {
    let mut cg = CGROUPS.lock();
    let idx = cgroup_id as usize;
    if idx >= MAX_CGROUPS || !cg[idx].active {
        return Err("Invalid cgroup ID");
    }
    let next = cg[idx].mem_used_bytes.saturating_add(bytes);
    if cg[idx].mem_limit_bytes != u64::MAX && next > cg[idx].mem_limit_bytes {
        return Err("Cgroup memory limit exceeded");
    }
    cg[idx].mem_used_bytes = next;
    Ok(())
}

/// Best-effort release used from teardown paths that cannot fail.
pub fn uncharge_memory(cgroup_id: u16, bytes: u64) {
    let mut cg = CGROUPS.lock();
    let idx = cgroup_id as usize;
    if idx < MAX_CGROUPS && cg[idx].active {
        cg[idx].mem_used_bytes = cg[idx].mem_used_bytes.saturating_sub(bytes);
    }
}

pub fn register_task(cgroup_id: u16) -> Result<(), &'static str> {
    let mut cg = CGROUPS.lock();
    let idx = cgroup_id as usize;
    if idx >= MAX_CGROUPS || !cg[idx].active {
        return Err("Invalid cgroup ID");
    }
    if cg[idx].active_tasks >= cg[idx].max_tasks {
        return Err("Cgroup task limit exceeded");
    }
    cg[idx].active_tasks += 1;
    Ok(())
}

pub fn destroy(cgroup_id: u16) -> Result<(), &'static str> {
    let mut cg = CGROUPS.lock();
    let idx = cgroup_id as usize;
    if idx == 0 || idx >= MAX_CGROUPS || !cg[idx].active {
        return Err("Invalid cgroup ID");
    }
    if cg[idx].active_tasks != 0 {
        return Err("Cgroup still has active tasks");
    }
    if cg[idx].mem_used_bytes != 0 {
        return Err("Cgroup still has charged memory");
    }
    cg[idx] = Cgroup::EMPTY;
    Ok(())
}

pub fn unregister_task(cgroup_id: u16) {
    let mut cg = CGROUPS.lock();
    let idx = cgroup_id as usize;
    if idx < MAX_CGROUPS && cg[idx].active {
        cg[idx].active_tasks = cg[idx].active_tasks.saturating_sub(1);
    }
}

/// Normalize `.` and `..` segments and clamp any path inside the container's `mnt_ns` root jail.
/// Root cgroup (0) or `"/"` root_path preserves the normalized absolute path.
pub fn clamp_path_for_cgroup(cgroup_id: u16, raw_path: &str) -> alloc::string::String {
    use alloc::string::String;
    use alloc::vec::Vec;
    let mut parts: Vec<&str> = Vec::new();
    for seg in raw_path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let mut norm = String::from("/");
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            norm.push('/');
        }
        norm.push_str(p);
    }
    let idx = cgroup_id as usize;
    if idx == 0 || idx >= MAX_CGROUPS {
        return norm;
    }
    let cg = CGROUPS.lock();
    if !cg[idx].active {
        return norm;
    }
    let root = cg[idx].namespaces.root_str().trim_end_matches('/');
    if root.is_empty() || root == "/" {
        return norm;
    }
    let mut jailed = String::from(root);
    jailed.push_str(&norm);
    jailed
}
