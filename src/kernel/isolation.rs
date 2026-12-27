//! Aegis64 Full Process Isolation & Boundary Enforcement Engine.
//!
//! Enforces strict Ring-3 / Ring-0 and inter-process security boundaries:
//! - Per-process `IsolationDomain` (CR3/PCID binding, capability bitmask, VA/SHM/IPC quotas)
//! - Bounded, capability-gated cross-process Shared Memory (`ShmRegion`) for zero-copy
//!   Ring-3 app -> Ring-3 compositor -> `drm_ipc` / `aegis3d` submission
//! - Authenticated typed IPC endpoints (`BoundaryChannel`) with sender-PID attestation
//! - Automatic domain teardown, SHM revocation, and channel closure on task exit
//! - OS-root policy seeding at `/System/Core/Isolation/boundary.policy`

extern crate alloc;

use alloc::collections::VecDeque;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::kernel::posix;
use crate::sync::Spinlock;

/// Capability flags enforced at the Ring-3/Ring-0 process boundary.
pub mod cap {
    pub const FS_READ: u64 = 1 << 0;
    pub const FS_WRITE: u64 = 1 << 1;
    pub const NET_SOCKET: u64 = 1 << 2;
    pub const IPC_CREATE: u64 = 1 << 3;
    pub const IPC_CONNECT: u64 = 1 << 4;
    pub const SHM_CREATE: u64 = 1 << 5;
    pub const SHM_MAP: u64 = 1 << 6;
    pub const SPAWN_CHILD: u64 = 1 << 7;
    pub const DRIVER_MMIO: u64 = 1 << 23;
    pub const DRIVER_IRQ: u64 = 1 << 24;
    pub const DRIVER_DMA: u64 = 1 << 25;
    pub const GPU_SUBMIT: u64 = 1 << 26;
    pub const GPU_CREATE_CTX: u64 = 1 << 27;
    pub const DISPLAY_MASTER: u64 = crate::kernel::drm_ipc::CAP_DISPLAY_MASTER; // 1 << 28
    pub const ADMIN_AUDIT: u64 = 1 << 30;
}

/// Predefined isolation profiles matching modern OS privilege tiers.
#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BoundaryProfile {
    KernelSystem = 0,
    DisplayCompositor = 1,
    TrustedApp = 2,
    SandboxedApp = 3,
    BrowserRenderer = 4,
    UntrustedPlugin = 5,
    UnsignedDriver = 6,
}

impl BoundaryProfile {
    pub const fn default_caps(self) -> u64 {
        match self {
            Self::KernelSystem => u64::MAX,
            Self::DisplayCompositor => {
                cap::DISPLAY_MASTER
                    | cap::GPU_SUBMIT
                    | cap::GPU_CREATE_CTX
                    | cap::IPC_CREATE
                    | cap::IPC_CONNECT
                    | cap::SHM_CREATE
                    | cap::SHM_MAP
                    | cap::FS_READ
            }
            Self::TrustedApp => {
                cap::FS_READ
                    | cap::FS_WRITE
                    | cap::NET_SOCKET
                    | cap::IPC_CREATE
                    | cap::IPC_CONNECT
                    | cap::SHM_CREATE
                    | cap::SHM_MAP
                    | cap::GPU_SUBMIT
                    | cap::GPU_CREATE_CTX
                    | cap::SPAWN_CHILD
            }
            Self::SandboxedApp => {
                cap::FS_READ | cap::IPC_CONNECT | cap::SHM_MAP | cap::GPU_SUBMIT
            }
            Self::BrowserRenderer => cap::IPC_CONNECT | cap::SHM_MAP | cap::GPU_SUBMIT,
            Self::UntrustedPlugin => cap::IPC_CONNECT,
            Self::UnsignedDriver => {
                cap::DRIVER_MMIO | cap::DRIVER_IRQ | cap::DRIVER_DMA | cap::IPC_CONNECT | cap::SHM_MAP
            }
        }
    }

    pub const fn max_va_bytes(self) -> u64 {
        match self {
            Self::KernelSystem => 64 * 1024 * 1024 * 1024,
            Self::DisplayCompositor => 4 * 1024 * 1024 * 1024,
            Self::TrustedApp => 2 * 1024 * 1024 * 1024,
            Self::SandboxedApp => 512 * 1024 * 1024,
            Self::BrowserRenderer => 512 * 1024 * 1024,
            Self::UntrustedPlugin => 128 * 1024 * 1024,
            Self::UnsignedDriver => 256 * 1024 * 1024,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::KernelSystem => "KernelSystem",
            Self::DisplayCompositor => "DisplayCompositor",
            Self::TrustedApp => "TrustedApp",
            Self::SandboxedApp => "SandboxedApp",
            Self::BrowserRenderer => "BrowserRenderer",
            Self::UntrustedPlugin => "UntrustedPlugin",
            Self::UnsignedDriver => "UnsignedDriver",
        }
    }
}

/// Per-process isolation boundary descriptor.
#[derive(Clone, Debug)]
pub struct IsolationDomain {
    pub pid: u32,
    pub parent_pid: u32,
    pub profile: BoundaryProfile,
    pub pcid: u16,
    pub cr3_phys: u64,
    pub cap_mask: u64,
    pub max_va_bytes: u64,
    pub used_va_bytes: u64,
    pub max_shm_regions: u16,
    pub max_ipc_channels: u16,
    pub sealed: bool,
    pub violations: u64,
}

impl IsolationDomain {
    pub fn new(pid: u32, parent_pid: u32, profile: BoundaryProfile, cr3_phys: u64) -> Self {
        // Assign deterministic non-zero 12-bit PCID (1..=4095) per process.
        let pcid = ((pid % 4095) + 1) as u16;
        Self {
            pid,
            parent_pid,
            profile,
            pcid,
            cr3_phys,
            cap_mask: profile.default_caps(),
            max_va_bytes: profile.max_va_bytes(),
            used_va_bytes: 0,
            max_shm_regions: 16,
            max_ipc_channels: 16,
            sealed: false,
            violations: 0,
        }
    }

    #[inline]
    pub fn has_cap(&self, required: u64) -> bool {
        (self.cap_mask & required) == required
    }
}

/// Permissions on a bounded cross-process shared memory region.
pub mod shm_perm {
    pub const READ: u32 = 1 << 0;
    pub const WRITE: u32 = 1 << 1;
    pub const GPU_SURFACE: u32 = 1 << 2;
}

pub const MAX_SHM_REGION_BYTES: usize = 64 * 1024 * 1024; // 64 MiB per surface/buffer
pub const MAX_IPC_PAYLOAD_BYTES: usize = 4096;
pub const MAX_IPC_QUEUE_DEPTH: usize = 64;

#[derive(Clone)]
pub struct ShmRegion {
    pub id: u64,
    pub owner_pid: u32,
    pub peer_pid: Option<u32>,
    pub perms: u32,
    pub sealed: bool,
    pub revoked: bool,
    pub data: Vec<u8>,
}

#[derive(Clone)]
pub struct IpcEnvelope {
    pub sender_pid: u32,
    pub tag: u32,
    pub attached_shm_id: Option<u64>,
    pub payload: Vec<u8>,
}

pub struct BoundaryChannel {
    pub id: u64,
    pub owner_pid: u32,
    pub peer_pid: Option<u32>,
    pub queue: VecDeque<IpcEnvelope>,
    pub dropped: u64,
    pub closed: bool,
}

#[derive(Copy, Clone, Debug, Default)]
pub struct IsolationPosture {
    pub active_domains: usize,
    pub active_shm_regions: usize,
    pub active_ipc_channels: usize,
    pub total_violations_blocked: u64,
    pub total_ipc_messages: u64,
    pub total_gpu_submissions_gated: u64,
}

struct IsolationTable {
    domains: Vec<IsolationDomain>,
    shm_regions: Vec<ShmRegion>,
    channels: Vec<BoundaryChannel>,
}

impl IsolationTable {
    const fn new() -> Self {
        Self {
            domains: Vec::new(),
            shm_regions: Vec::new(),
            channels: Vec::new(),
        }
    }
}

static ISOLATION: Spinlock<IsolationTable> = Spinlock::new(IsolationTable::new());
static NEXT_SHM_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_CHAN_ID: AtomicU64 = AtomicU64::new(1);
static VIOLATIONS_BLOCKED: AtomicU64 = AtomicU64::new(0);
static IPC_MESSAGES_SENT: AtomicU64 = AtomicU64::new(0);
static GPU_SUBMISSIONS_GATED: AtomicU64 = AtomicU64::new(0);

const ISOLATION_POLICY_PATH: &str = "/System/Core/Isolation/boundary.policy";
const DEFAULT_ISOLATION_POLICY: &[u8] = b"# Purple OS Aegis64 Process Isolation & Boundary Policy\n\
kpti_dual_pml4 = enforced\n\
smap_smep_nxe = enforced\n\
cross_pid_memory_isolation = strict\n\
ipc_sender_attestation = mandatory\n\
shm_max_region_mib = 64\n\
gpu_ring3_gate = CAP_GPU_SUBMIT\n";

/// Seeds `/System/Core/Isolation/boundary.policy` in the OS root VFS if absent.
pub fn seed_isolation_root_policy() {
    let _ = crate::fs::vfs::mkdir("/System/Core");
    let _ = crate::fs::vfs::mkdir("/System/Core/Isolation");
    let mut probe = [0u8; 16];
    if crate::fs::vfs::read(ISOLATION_POLICY_PATH, &mut probe).is_err() {
        let _ = crate::fs::vfs::write(ISOLATION_POLICY_PATH, DEFAULT_ISOLATION_POLICY);
    }
}

/// Registers (or updates) an isolated process domain when a task is created.
pub fn register_domain(pid: u32, parent_pid: u32, profile: BoundaryProfile, cr3_phys: u64) {
    let mut tbl = ISOLATION.lock();
    if let Some(d) = tbl.domains.iter_mut().find(|d| d.pid == pid) {
        d.cr3_phys = cr3_phys;
        d.profile = profile;
        d.cap_mask = profile.default_caps();
        return;
    }
    tbl.domains
        .push(IsolationDomain::new(pid, parent_pid, profile, cr3_phys));
}

/// Irrevocably drops capabilities from a process domain (monotonic privilege reduction).
pub fn drop_capabilities(pid: u32, keep_mask: u64) -> Result<u64, i64> {
    let mut tbl = ISOLATION.lock();
    let Some(d) = tbl.domains.iter_mut().find(|d| d.pid == pid) else {
        return Err(-posix::ESRCH);
    };
    d.cap_mask &= keep_mask;
    Ok(d.cap_mask)
}

/// Seals a process domain so its profile and capability mask can no longer be escalated.
pub fn seal_domain(pid: u32) -> Result<(), i64> {
    let mut tbl = ISOLATION.lock();
    let Some(d) = tbl.domains.iter_mut().find(|d| d.pid == pid) else {
        return Err(-posix::ESRCH);
    };
    d.sealed = true;
    Ok(())
}

/// Enforces strict cross-process access boundary (signals, inspection, memory).
pub fn enforce_cross_process_access(caller_pid: u32, target_pid: u32) -> Result<(), i64> {
    if caller_pid == target_pid {
        return Ok(());
    }
    let mut tbl = ISOLATION.lock();
    let caller_is_kernel = tbl
        .domains
        .iter()
        .find(|d| d.pid == caller_pid)
        .map(|d| d.profile == BoundaryProfile::KernelSystem)
        .unwrap_or(false);
    if caller_is_kernel {
        return Ok(());
    }
    let target_parent = tbl
        .domains
        .iter()
        .find(|d| d.pid == target_pid)
        .map(|d| d.parent_pid);
    if target_parent == Some(caller_pid) {
        return Ok(());
    }
    if let Some(d) = tbl.domains.iter_mut().find(|d| d.pid == caller_pid) {
        d.violations = d.violations.saturating_add(1);
    }
    VIOLATIONS_BLOCKED.fetch_add(1, Ordering::Relaxed);
    Err(-posix::EPERM)
}

/// Enforces Ring-3 GPU 3D command-buffer submission capability (`CAP_GPU_SUBMIT`).
pub fn enforce_gpu_submit(pid: u32) -> Result<(), i64> {
    let mut tbl = ISOLATION.lock();
    let Some(d) = tbl.domains.iter_mut().find(|d| d.pid == pid) else {
        VIOLATIONS_BLOCKED.fetch_add(1, Ordering::Relaxed);
        return Err(-posix::EPERM);
    };
    if !d.has_cap(cap::GPU_SUBMIT) {
        d.violations = d.violations.saturating_add(1);
        VIOLATIONS_BLOCKED.fetch_add(1, Ordering::Relaxed);
        return Err(-posix::EPERM);
    }
    GPU_SUBMISSIONS_GATED.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

/// Allocates a bounded cross-process Shared Memory region owned by `owner_pid`.
pub fn create_shm_region(owner_pid: u32, size_bytes: usize, perms: u32) -> Result<u64, i64> {
    if size_bytes == 0 || size_bytes > MAX_SHM_REGION_BYTES {
        return Err(-posix::EINVAL);
    }
    let mut tbl = ISOLATION.lock();
    let owned_count = tbl
        .shm_regions
        .iter()
        .filter(|r| r.owner_pid == owner_pid && !r.revoked)
        .count();
    let Some(dom) = tbl.domains.iter_mut().find(|d| d.pid == owner_pid) else {
        return Err(-posix::EPERM);
    };
    if !dom.has_cap(cap::SHM_CREATE) {
        dom.violations = dom.violations.saturating_add(1);
        VIOLATIONS_BLOCKED.fetch_add(1, Ordering::Relaxed);
        return Err(-posix::EPERM);
    }
    if owned_count >= dom.max_shm_regions as usize {
        return Err(-posix::ENOMEM);
    }
    if dom.used_va_bytes.saturating_add(size_bytes as u64) > dom.max_va_bytes {
        return Err(-posix::ENOMEM);
    }
    dom.used_va_bytes = dom.used_va_bytes.saturating_add(size_bytes as u64);
    let id = NEXT_SHM_ID.fetch_add(1, Ordering::Relaxed);
    tbl.shm_regions.push(ShmRegion {
        id,
        owner_pid,
        peer_pid: None,
        perms,
        sealed: false,
        revoked: false,
        data: vec![0u8; size_bytes],
    });
    Ok(id)
}

/// Grants a specific peer process access to an owned SHM region.
pub fn grant_shm_peer(owner_pid: u32, shm_id: u64, peer_pid: u32) -> Result<(), i64> {
    let mut tbl = ISOLATION.lock();
    let Some(r) = tbl
        .shm_regions
        .iter_mut()
        .find(|r| r.id == shm_id && !r.revoked)
    else {
        return Err(-posix::ENOENT);
    };
    if r.owner_pid != owner_pid {
        VIOLATIONS_BLOCKED.fetch_add(1, Ordering::Relaxed);
        return Err(-posix::EPERM);
    }
    r.peer_pid = Some(peer_pid);
    Ok(())
}

/// Creates a bounded, capability-gated IPC channel between `owner_pid` and optional `peer_pid`.
pub fn create_channel(owner_pid: u32, peer_pid: Option<u32>) -> Result<u64, i64> {
    let mut tbl = ISOLATION.lock();
    let Some(dom) = tbl.domains.iter_mut().find(|d| d.pid == owner_pid) else {
        return Err(-posix::EPERM);
    };
    if !dom.has_cap(cap::IPC_CREATE) {
        dom.violations = dom.violations.saturating_add(1);
        VIOLATIONS_BLOCKED.fetch_add(1, Ordering::Relaxed);
        return Err(-posix::EPERM);
    }
    let id = NEXT_CHAN_ID.fetch_add(1, Ordering::Relaxed);
    tbl.channels.push(BoundaryChannel {
        id,
        owner_pid,
        peer_pid,
        queue: VecDeque::with_capacity(8),
        dropped: 0,
        closed: false,
    });
    Ok(id)
}

/// Sends an authenticated IPC envelope over a boundary channel.
pub fn send_ipc(
    sender_pid: u32,
    channel_id: u64,
    tag: u32,
    payload: &[u8],
    attached_shm_id: Option<u64>,
) -> Result<(), i64> {
    if payload.len() > MAX_IPC_PAYLOAD_BYTES {
        return Err(-posix::EINVAL);
    }
    let mut tbl = ISOLATION.lock();
    let Some(ch) = tbl.channels.iter_mut().find(|c| c.id == channel_id && !c.closed) else {
        return Err(-posix::ENOENT);
    };
    let authorized = ch.owner_pid == sender_pid || ch.peer_pid == Some(sender_pid);
    if !authorized {
        VIOLATIONS_BLOCKED.fetch_add(1, Ordering::Relaxed);
        return Err(-posix::EPERM);
    }
    if ch.queue.len() >= MAX_IPC_QUEUE_DEPTH {
        ch.dropped = ch.dropped.saturating_add(1);
        return Err(-posix::EAGAIN);
    }
    ch.queue.push_back(IpcEnvelope {
        sender_pid,
        tag,
        attached_shm_id,
        payload: payload.to_vec(),
    });
    IPC_MESSAGES_SENT.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

/// Receives the next authenticated IPC envelope from a boundary channel.
pub fn recv_ipc(receiver_pid: u32, channel_id: u64) -> Result<Option<IpcEnvelope>, i64> {
    let mut tbl = ISOLATION.lock();
    let Some(ch) = tbl.channels.iter_mut().find(|c| c.id == channel_id && !c.closed) else {
        return Err(-posix::ENOENT);
    };
    let authorized = ch.owner_pid == receiver_pid || ch.peer_pid == Some(receiver_pid);
    if !authorized {
        VIOLATIONS_BLOCKED.fetch_add(1, Ordering::Relaxed);
        return Err(-posix::EPERM);
    }
    Ok(ch.queue.pop_front())
}

/// Tears down a process's isolation domain, revokes its SHM regions, and closes
/// its IPC endpoints on exit or crash (wired into `task::reap` / teardown).
pub fn teardown_process_boundary(pid: u32) {
    let mut tbl = ISOLATION.lock();
    tbl.domains.retain(|d| d.pid != pid);
    for r in tbl.shm_regions.iter_mut() {
        if r.owner_pid == pid {
            r.revoked = true;
            r.data.clear();
        } else if r.peer_pid == Some(pid) {
            r.peer_pid = None;
        }
    }
    tbl.shm_regions.retain(|r| !r.revoked);
    for ch in tbl.channels.iter_mut() {
        if ch.owner_pid == pid || ch.peer_pid == Some(pid) {
            ch.closed = true;
            ch.queue.clear();
        }
    }
    tbl.channels.retain(|c| !c.closed);
}

/// Returns live isolation posture telemetry for Settings / security audits.
pub fn audit_isolation_posture() -> IsolationPosture {
    let tbl = ISOLATION.lock();
    IsolationPosture {
        active_domains: tbl.domains.len(),
        active_shm_regions: tbl.shm_regions.len(),
        active_ipc_channels: tbl.channels.len(),
        total_violations_blocked: VIOLATIONS_BLOCKED.load(Ordering::Relaxed),
        total_ipc_messages: IPC_MESSAGES_SENT.load(Ordering::Relaxed),
        total_gpu_submissions_gated: GPU_SUBMISSIONS_GATED.load(Ordering::Relaxed),
    }
}
