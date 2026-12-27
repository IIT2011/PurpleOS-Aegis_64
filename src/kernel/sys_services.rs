//! Generic system-service loader + registry + Voidgate dispatch plumbing.
//!
//! Platform code ONLY (docs/VOIDGATE_FIREWALL_DESIGN.md §4.1, §6, §10):
//! this file contains the `.apsvc` loader (sibling of the APDRV loader),
//! the named service registry, hook dispatch into registered engine ops,
//! the fixed emergency fail-safe posture, and Category-12 control
//! delegation. It contains **no** voidgate rules, profiles, conntrack,
//! policy, persistence, logging, or evaluator logic — those live in
//! signed service modules under `/System/Services/Voidgate/`
//! (sources: `services-modules/voidgate/`).

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::sync::Spinlock;

pub const SVC_MAGIC: &[u8; 8] = b"APSVC100";
pub const SVC_TYPE: &[u8; 8] = b"AEGISVC1";
pub const SVC_VERSION: u32 = 1;
pub const SVC_ABI_MAJOR: u32 = 1;
pub const SVC_HEADER_SIZE: usize = 240;
pub const SVC_MAX_FILE: usize = 1024 * 1024;
pub const MANIFEST_MAX: usize = 16 * 1024;
/// Engine implementation phase: manifest entries whose `phase` is higher
/// are understood by a newer engine and are skipped, never loaded.
const ENGINE_PHASE: u32 = 5;
pub const MANIFEST_PATH: &str = "/System/Services/Voidgate/manifest.voidgate";
pub const MANIFEST_DOMAIN: &[u8] = b"PurpleOS/VOIDGATE/v1\0";
pub const SERVICE_DOMAIN: &[u8] = b"PurpleOS/VOIDGATE-SERVICE/v1\0";
const CHECKSUM_OFFSET: usize = 232;
const ENTRY_ABSENT: u32 = u32::MAX;
const FLAG_ENFORCE_WX: u32 = 0x0001;
const FLAG_AUTO_PROBE: u32 = 0x0002;
pub const SVC_CAP_HOOK_EVALUATE: u32 = 1 << 0;
pub const SVC_CAP_VFS: u32 = 1 << 1;
pub const SVC_CAP_AUDIT_EVENT: u32 = 1 << 2;
pub const SVC_CAP_EBPF: u32 = 1 << 3;
pub const SVC_CAP_TASK_IDENTITY: u32 = 1 << 4;
pub const SVC_CAPS_SUPPORTED: u32 = SVC_CAP_HOOK_EVALUATE
    | SVC_CAP_VFS
    | SVC_CAP_AUDIT_EVENT
    | SVC_CAP_EBPF
    | SVC_CAP_TASK_IDENTITY;

/// Capability a service must declare in its signed header before it may
/// import a symbol. Unlisted symbols are ABI-neutral helpers (heap, crypto,
/// logging). Registry access is tied to HOOK_EVALUATE because a service
/// that publishes hooks is the one that needs the registry; audit-record
/// stays neutral because the staged engine declares only HOOK_EVALUATE|VFS
/// and records load diagnostics before READY.
fn import_capability(name: &str) -> u32 {
    match name {
        "svc_register" | "svc_lookup" | "svc_unregister" | "svc_set_voidgate_ready" => {
            SVC_CAP_HOOK_EVALUATE
        }
        "vg_vfs_read" | "vg_vfs_write" | "vg_vfs_file_size" => SVC_CAP_VFS,
        "vg_ebpf_load" | "vg_ebpf_run" | "vg_ebpf_unload" => SVC_CAP_EBPF,
        "vg_current_identity" => SVC_CAP_TASK_IDENTITY,
        "vg_event_emit" => SVC_CAP_AUDIT_EVENT,
        _ => 0,
    }
}

// Relocation types (shared layout with APDRV v3).
const RELOC_NONE: u32 = 0;
const RELOC_64: u32 = 1;
const RELOC_PC32: u32 = 2;
const RELOC_PLT32: u32 = 4;
const RELOC_32: u32 = 10;
const SEC_TEXT: u32 = 0xFFF0;
const SEC_RODATA: u32 = 0xFFF1;
const SEC_DATA: u32 = 0xFFF2;
const SEC_BSS: u32 = 0xFFF3;
const SEC_MODULE: u32 = 0xFFF4;
// Header field offsets (240-byte packed layout, mirrors ApdrvHeader).
const H_VERSION: usize = 0x08;
const H_HDRSIZE: usize = 0x0C;
const H_NAME: usize = 0x18;
const H_TEXT_OFF: usize = 0x9C;
const H_TEXT_SIZE: usize = 0xA0;
const H_RODATA_OFF: usize = 0xA4;
const H_RODATA_SIZE: usize = 0xA8;
const H_DATA_OFF: usize = 0xAC;
const H_DATA_SIZE: usize = 0xB0;
const H_BSS_SIZE: usize = 0xB4;
const H_RELOC_OFF: usize = 0xB8;
const H_RELOC_COUNT: usize = 0xBC;
const H_IMPORT_OFF: usize = 0xC0;
const H_IMPORT_COUNT: usize = 0xC4;
const H_EXPORT_OFF: usize = 0xC8;
const H_EXPORT_COUNT: usize = 0xCC;
const H_ENTRY_INIT: usize = 0xD0;
const H_ENTRY_FINI: usize = 0xD4;
const H_ENTRY_PROBE: usize = 0xD8;
const H_ENTRY_IOCTL: usize = 0xDC;
const H_VENDOR: usize = 0xE0;
const H_FLAGS: usize = 0xE4;
const H_RESERVED: usize = 0xEC;
const SYM_SIZE: usize = 40;
const RELOC_SIZE: usize = 20;

fn word(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

fn region_valid(offset: u32, size: usize, payload_len: usize) -> bool {
    if size == 0 {
        return offset == 0 || (offset as usize) <= payload_len;
    }
    let start = offset as usize;
    start >= SVC_HEADER_SIZE
        && start.checked_add(size).map_or(false, |end| end <= payload_len)
}

fn svc_crc32(payload: &[u8]) -> u32 {
    let mut crc: u32 = u32::MAX;
    for (i, &byte) in payload.iter().enumerate() {
        let value = if (CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4).contains(&i) {
            0
        } else {
            byte
        };
        crc ^= value as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

// ── Frozen ABI (design §8, §10.3) ────────────────────────────────────

pub const HOOK_BOOTSTRAP: u32 = 0;
pub const HOOK_LOCAL_IN: u32 = 1;
pub const HOOK_LOCAL_OUT: u32 = 2;
pub const HOOK_POSTROUTE: u32 = 3;
pub const HOOK_ARP: u32 = 4;

pub const VERDICT_ALLOW: u32 = 0;
pub const VERDICT_DROP: u32 = 1;
pub const VERDICT_REJECT: u32 = 2;
pub const VERDICT_PROMPT: u32 = 3; // internal-only, never a wire action

pub const SVC_NONE: u32 = 0;
pub const SVC_DNS: u32 = 1;
pub const SVC_DHCP: u32 = 2;
pub const SVC_HTTP: u32 = 3;
pub const SVC_HTTPS: u32 = 4;
pub const SVC_ICMP_REPLY: u32 = 5;
pub const SVC_ARP: u32 = 6;
pub const SVC_SYSTEM: u32 = 7;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PacketCtx {
    pub hook: u32,
    pub proto: u8,
    pub _pad0: [u8; 3],
    pub src_ip: [u8; 4],
    pub dst_ip: [u8; 4],
    pub src_port: u16,
    pub dst_port: u16,
    pub tcp_flags: u8,
    pub icmp_type: u8,
    pub icmp_code: u8,
    pub _pad1: u8,
    pub pkt_len: u32,
    pub iface: u32,
    pub family: u32,
    pub owner_uid: u16,
    pub has_owner: u8,
    pub has_app: u8,
    pub owner_app_hash: u64,
    pub owner_app_hash2: u64,
    pub owner_pid: u32,
    pub service: u32,
    pub socket_id: i32,
    pub _pad2: u32,
    pub tick: u64,
}

impl PacketCtx {
    pub fn new(hook: u32) -> Self {
        Self {
            hook,
            proto: 0,
            _pad0: [0; 3],
            src_ip: [0; 4],
            dst_ip: [0; 4],
            src_port: 0,
            dst_port: 0,
            tcp_flags: 0,
            icmp_type: 0,
            icmp_code: 0,
            _pad1: 0,
            pkt_len: 0,
            iface: 0,
            family: 0,
            owner_uid: 0,
            has_owner: 0,
            has_app: 0,
            owner_app_hash: 0,
            owner_app_hash2: 0,
            owner_pid: 0,
            service: SVC_NONE,
            socket_id: -1,
            _pad2: 0,
            tick: crate::drivers::pit::get_ticks(),
        }
    }
}

pub type EvaluateFn = extern "C" fn(*const PacketCtx) -> u32;
pub type ControlFn = extern "C" fn(u32, *mut u8) -> i64;
pub type GetStatsFn = extern "C" fn(*mut u8) -> i64;

// The packet context is a frozen ABI shared with the engine
// (`voidgate-abi` asserts the same size/offsets). A layout drift is a
// compile error here, not a silent misread at runtime.
const _: () = assert!(core::mem::size_of::<PacketCtx>() == 80);
const _: () = assert!(core::mem::offset_of!(PacketCtx, src_ip) == 8);
const _: () = assert!(core::mem::offset_of!(PacketCtx, owner_app_hash) == 40);
const _: () = assert!(core::mem::offset_of!(PacketCtx, tick) == 72);
const _: () = assert!(core::mem::size_of::<VoidgateStats>() == 48);
const _: () = assert!(core::mem::size_of::<VoidgateOps>() == 32);

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VoidgateOps {
    pub abi_major: u32,
    pub abi_minor: u32,
    pub evaluate: Option<EvaluateFn>,
    pub control: Option<ControlFn>,
    pub get_stats: Option<GetStatsFn>,
}

/// Shared stats layout (engine fills; kernel reads the first fields for
/// health integration; see design §28.3).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VoidgateStats {
    pub version: u32,
    pub struct_len: u32,
    pub enabled: u32,
    pub rule_count: u32,
    pub dropped_in: u64,
    pub dropped_out: u64,
    pub flows: u32,
    pub generation: u64,
}

// Control op numbers (design §24): syscall 0x10C0+op.
pub const VG_OP_GET_POLICY: u32 = 0;
pub const VG_OP_SET_PROFILE: u32 = 1;
pub const VG_OP_ADD_RULE: u32 = 2;
pub const VG_OP_DEL_RULE: u32 = 3;
pub const VG_OP_LIST_RULES: u32 = 4;
pub const VG_OP_SET_DEFAULTS: u32 = 5;
pub const VG_OP_FLUSH: u32 = 6;
pub const VG_OP_GET_STATS: u32 = 7;
pub const VG_OP_CONNTRACK: u32 = 8;
pub const VG_OP_PERSIST: u32 = 9;
pub const VG_OP_TEST_PACKET: u32 = 10;
pub const VG_OP_SET_OP: u32 = 11;
pub const VG_OP_GET_LOG: u32 = 12;
pub const VG_OP_PROMPT_OP: u32 = 13;
/// Engine-private: consume `n` log entries after the kernel copy-out
/// succeeded (hardening D.7). Payload: u32 count at offset 8.
pub const VG_OP_LOG_CONSUME: u32 = 14;
/// Private engine op for shell text delegation (§26): buffer layout is
/// [version u32=1][len u32][text bytes]; engine rewrites buffer[8..] with
/// response text and returns byte count (>=0) or negative errno.
pub const VG_OP_SHELL_TEXT: u32 = 0x1000;

// ── Registry ─────────────────────────────────────────────────────────

const MAX_SERVICES: usize = 16;

#[derive(Clone, Copy)]
struct RegSlot {
    name: [u8; 32],
    name_len: u8,
    ops: usize,
    abi_major: u32,
    /// Registration sequence of the service image that created this
    /// slot; `svc_unregister` only accepts the owning image's handle.
    owner_seq: u64,
    in_use: bool,
}

impl RegSlot {
    const EMPTY: Self = Self {
        name: [0; 32],
        name_len: 0,
        ops: 0,
        abi_major: 0,
        owner_seq: 0,
        in_use: false,
    };
}

/// Identity of the service image whose `entry_init` is currently
/// executing. The registry imports (register/unregister/READY) are only
/// honoured inside this context and only for the image's own name, so a
/// module cannot impersonate `voidgate.core` or tear down another
/// service's registration by guessing its handle.
#[derive(Clone, Copy)]
struct RegContext {
    name: [u8; 32],
    name_len: u8,
    seq: u64,
}

static REGISTRY: Spinlock<[RegSlot; MAX_SERVICES]> = Spinlock::new([RegSlot::EMPTY; MAX_SERVICES]);
static REG_CONTEXT: Spinlock<Option<RegContext>> = Spinlock::new(None);
static REG_SEQ: AtomicU64 = AtomicU64::new(1);
static ENGINE_READY: AtomicBool = AtomicBool::new(false);
static ENGINE_ABSENT_DROP_IN: AtomicU64 = AtomicU64::new(0);
static ENGINE_ABSENT_DROP_OUT: AtomicU64 = AtomicU64::new(0);
static NON_IP_DROP: AtomicU64 = AtomicU64::new(0);
static ENGINE_REJECTS: AtomicU64 = AtomicU64::new(0);

/// Count a frame dropped at LOCAL_IN because its ethertype is neither
/// IPv4, IPv6 nor ARP (design D.4). Dispatch-only bookkeeping.
pub fn note_non_ip_drop() {
    NON_IP_DROP.fetch_add(1, Ordering::Relaxed);
}

fn slot_name_bytes(name: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let n = name.len().min(31);
    out[..n].copy_from_slice(&name[..n]);
    out
}

/// `svc_register` import for service modules: register an ops table under
/// a dotted name (e.g. "voidgate.core"). Returns handle (>0) or -1.
/// Only the service image currently running `entry_init` may register,
/// and only under the name declared in its signed header.
pub extern "C" fn svc_register(
    name_ptr: *const u8,
    name_len: u32,
    ops_ptr: *const VoidgateOps,
    abi_major: u32,
) -> i64 {
    if name_ptr.is_null() || ops_ptr.is_null() || name_len == 0 || name_len > 31 {
        return -1;
    }
    if abi_major != SVC_ABI_MAJOR {
        return -1; // unknown service ABI major (design §10.1)
    }
    let name = unsafe { core::slice::from_raw_parts(name_ptr, name_len as usize) };
    if core::str::from_utf8(name).is_err() {
        return -1;
    }
    let Some(ctx) = reg_context() else { return -1 };
    if &ctx.name[..ctx.name_len as usize] != name {
        return -1; // not this image's declared service name
    }
    let mut reg = REGISTRY.lock();
    for slot in reg.iter_mut() {
        if slot.in_use && &slot.name[..slot.name_len as usize] == name {
            return -1; // duplicate
        }
    }
    for (i, slot) in reg.iter_mut().enumerate() {
        if !slot.in_use {
            *slot = RegSlot {
                name: slot_name_bytes(name),
                name_len: name.len() as u8,
                ops: ops_ptr as usize,
                abi_major,
                owner_seq: ctx.seq,
                in_use: true,
            };
            return (i + 1) as i64;
        }
    }
    -1
}

fn reg_context() -> Option<RegContext> {
    *REG_CONTEXT.lock()
}

/// `svc_lookup` import: resolve a registered ops table by name (0 = absent).
pub extern "C" fn svc_lookup(name_ptr: *const u8, name_len: u32) -> usize {
    if name_ptr.is_null() || name_len == 0 || name_len > 31 {
        return 0;
    }
    let name = unsafe { core::slice::from_raw_parts(name_ptr, name_len as usize) };
    let reg = REGISTRY.lock();
    for slot in reg.iter() {
        if slot.in_use && &slot.name[..slot.name_len as usize] == name {
            return slot.ops;
        }
    }
    0
}

/// `svc_unregister` import: remove a registration by handle. Only the
/// image that created the registration (same `entry_init` context) may
/// remove it; a handle alone is not authority over another service.
pub extern "C" fn svc_unregister(handle: i64) -> i32 {
    if handle <= 0 || handle as usize > MAX_SERVICES {
        return -1;
    }
    let Some(ctx) = reg_context() else { return -1 };
    let removed_core = {
        let mut reg = REGISTRY.lock();
        let slot = &mut reg[(handle - 1) as usize];
        if !slot.in_use || slot.owner_seq != ctx.seq {
            return -1;
        }
        let was_core = &slot.name[..slot.name_len as usize] == b"voidgate.core";
        *slot = RegSlot::EMPTY;
        was_core
    };
    if removed_core {
        ENGINE_READY.store(false, Ordering::SeqCst);
    }
    0
}

/// Drop every registration made by load sequence `seq` (failed
/// `entry_init`): a service must never stay registered after its frames
/// are freed.
fn rollback_registrations(seq: u64) {
    let removed_core = {
        let mut reg = REGISTRY.lock();
        let mut removed_core = false;
        for slot in reg.iter_mut() {
            if slot.in_use && slot.owner_seq == seq {
                if &slot.name[..slot.name_len as usize] == b"voidgate.core" {
                    removed_core = true;
                }
                *slot = RegSlot::EMPTY;
            }
        }
        removed_core
    };
    if removed_core {
        ENGINE_READY.store(false, Ordering::SeqCst);
    }
}

fn handle_name_is(reg: &[RegSlot; MAX_SERVICES], name: &[u8]) -> bool {
    reg.iter().any(|s| s.in_use && &s.name[..s.name_len as usize] == name)
}

/// `svc_set_voidgate_ready` import: flip READY. Kernel gate (D.1 support):
/// only `voidgate.core`'s own init may do it, and only when that service
/// is registered. The core's self-test battery runs engine-side before
/// this call (§10.4).
pub extern "C" fn svc_set_voidgate_ready() -> i32 {
    let Some(ctx) = reg_context() else { return -1 };
    if &ctx.name[..ctx.name_len as usize] != b"voidgate.core" {
        return -1;
    }
    let reg = REGISTRY.lock();
    if handle_name_is(&reg, b"voidgate.core") {
        ENGINE_READY.store(true, Ordering::SeqCst);
        0
    } else {
        -1
    }
}

pub fn engine_ready() -> bool {
    ENGINE_READY.load(Ordering::SeqCst)
}

/// Copy the core ops table out while the registry lock is held. The
/// module's ops table lives in its mapped image, so a raw pointer read
/// after unlock would be a use-after-unregister; the copy is the
/// in-flight-safe primitive (the code pointers themselves stay valid:
/// service frames are never freed while registered).
fn core_ops() -> Option<VoidgateOps> {
    let reg = REGISTRY.lock();
    for slot in reg.iter() {
        if slot.in_use && &slot.name[..slot.name_len as usize] == b"voidgate.core" {
            return Some(unsafe { *(slot.ops as *const VoidgateOps) });
        }
    }
    None
}

/// Control delegation for Category-12 syscalls + shell (§24 stub contract).
/// Returns -ENOSYS (38) when the engine is absent/not READY.
pub fn control(op: u32, arg: *mut u8) -> i64 {
    if !engine_ready() {
        return -38;
    }
    let Some(ops) = core_ops() else { return -38 };
    if ops.abi_major != SVC_ABI_MAJOR {
        return -38;
    }
    match ops.control {
        Some(f) => f(op, arg),
        None => -38,
    }
}

/// Registry listing for `voidgate services` (name + abi major per slot).
pub fn registered_services() -> Vec<(String, u32)> {
    let reg = REGISTRY.lock();
    reg.iter()
        .filter(|s| s.in_use)
        .map(|s| {
            (
                String::from_utf8_lossy(&s.name[..s.name_len as usize]).into_owned(),
                s.abi_major,
            )
        })
        .collect()
}

/// Dual FNV-1a app-identity hashes (design §11.6 / D.3).
pub fn app_hashes(app_id: &str) -> (u64, u64) {
    fn fnv(seed: u64, bytes: &[u8]) -> u64 {
        let mut h = seed;
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x100_0000_01b3);
        }
        h
    }
    (
        fnv(0xcbf2_9ce4_8422_2325, app_id.as_bytes()),
        fnv(0x9e37_79b9_7f4a_7c15, app_id.as_bytes()),
    )
}

/// Snapshot current-task identity for packet contexts (kernel-side only;
/// modules receive hashes, never the AppId string).
pub fn current_identity() -> (u16, u64, u64, u32, bool) {
    let cpu = crate::kernel::task::get_current_cpu();
    let sched = crate::kernel::task::SCHED.lock();
    let Some(idx) = sched.current.get(cpu).copied().flatten() else {
        return (0, 0, 0, 0, false);
    };
    let task = &sched.tasks[idx];
    let (h1, h2, has_app) = match &task.native {
        Some(native) => {
            let (a, b) = app_hashes(native.app_id.as_str());
            (a, b, true)
        }
        None => (0, 0, false),
    };
    (task.uid, h1, h2, task.id, has_app)
}

// ── Dispatch (kernel call sites build ctx; engine decides) ──────────

fn evaluate(ctx: &PacketCtx) -> u32 {
    if engine_ready() {
        if let Some(ops) = core_ops() {
            if let Some(f) = ops.evaluate {
                let v = f(ctx as *const PacketCtx);
                return match v {
                    VERDICT_ALLOW | VERDICT_DROP | VERDICT_REJECT => v,
                    _ => VERDICT_DROP, // unknown verdicts fail closed
                };
            }
        }
    }
    emergency_verdict(ctx)
}

/// Fixed policy-free fail-safe (§6.3). Not a firewall: no rules exist here.
fn emergency_verdict(ctx: &PacketCtx) -> u32 {
    match ctx.hook {
        HOOK_LOCAL_IN => {
            ENGINE_ABSENT_DROP_IN.fetch_add(1, Ordering::Relaxed);
            VERDICT_DROP
        }
        HOOK_BOOTSTRAP => VERDICT_ALLOW, // dhcp.rs pending-txn validation still applies downstream
        // The one outbound exception: pre-bind DHCP client traffic.
        HOOK_LOCAL_OUT if ctx.service == SVC_DHCP && ctx.src_ip == [0, 0, 0, 0] => VERDICT_ALLOW,
        _ => {
            ENGINE_ABSENT_DROP_OUT.fetch_add(1, Ordering::Relaxed);
            VERDICT_DROP
        }
    }
}

/// BOOTSTRAP (DHCP lease) dispatch: kernel pending-transaction
/// validation (xid/MAC/ports in dhcp.rs) already passed; engine confirms.
pub fn dispatch_bootstrap(ctx: &PacketCtx) -> bool {
    evaluate(ctx) == VERDICT_ALLOW
}

/// ARP hook dispatch (requests *to* us; replies stay pending-gated in
/// arp.rs). Emergency posture drops (no answers before READY).
pub fn dispatch_arp(ctx: &PacketCtx) -> bool {
    match evaluate(ctx) {
        VERDICT_ALLOW => true,
        VERDICT_REJECT => {
            ENGINE_REJECTS.fetch_add(1, Ordering::Relaxed);
            false
        }
        _ => false,
    }
}

pub fn dispatch_local_in(ctx: &PacketCtx) -> bool {
    match evaluate(ctx) {
        VERDICT_ALLOW => true,
        VERDICT_REJECT => {
            ENGINE_REJECTS.fetch_add(1, Ordering::Relaxed);
            false // v1: REJECT ≡ DROP at the kernel boundary (noted §13)
        }
        _ => false,
    }
}

pub fn dispatch_local_out(ctx: &PacketCtx) -> bool {
    match evaluate(ctx) {
        VERDICT_ALLOW => true,
        VERDICT_REJECT => {
            ENGINE_REJECTS.fetch_add(1, Ordering::Relaxed);
            false
        }
        _ => false,
    }
}

/// POSTROUTE sanity is evaluated by the engine when READY; before READY
/// only DHCP-client broadcasts pass (emergency posture §6.3). Non-IP
/// frames (ARP replies to evaluated requests) pass when READY.
pub fn dispatch_postroute(frame: &[u8]) -> bool {
    if frame.len() < 14 {
        return false;
    }
    let ether_type = u16::from_be_bytes([frame[12], frame[13]]);
    if ether_type == crate::net::eth::ETHERTYPE_ARP {
        return engine_ready();
    }
    if ether_type == crate::net::eth::ETHERTYPE_IPV6 {
        // IPv6 POSTROUTE: same funnel as IPv4. PacketCtx is frozen with
        // 4-byte address fields, so family=6 packets carry the FIRST 4
        // bytes of each address (prefix matching); full 128-bit address
        // matching requires an ABI-major field extension.
        let Some((ip, _payload, next_header)) = crate::net::ipv6::Ipv6Header::parse(&frame[14..]) else {
            return false;
        };
        if engine_ready() {
            let mut ctx = PacketCtx::new(HOOK_POSTROUTE);
            ctx.family = 6;
            ctx.proto = next_header;
            ctx.src_ip = [ip.src_ip[0], ip.src_ip[1], ip.src_ip[2], ip.src_ip[3]];
            ctx.dst_ip = [ip.dst_ip[0], ip.dst_ip[1], ip.dst_ip[2], ip.dst_ip[3]];
            ctx.pkt_len = ip.payload_len as u32 + 40;
            return dispatch_local_out(&ctx);
        }
        // Emergency posture: no IPv6 egress before READY (DHCPv4-only
        // exception does not apply to IPv6).
        ENGINE_ABSENT_DROP_OUT.fetch_add(1, Ordering::Relaxed);
        return false;
    }
    if ether_type != crate::net::eth::ETHERTYPE_IPV4 {
        NON_IP_DROP.fetch_add(1, Ordering::Relaxed);
        return false;
    }
    if engine_ready() {
        let Some((ip, payload)) = crate::net::ipv4::Ipv4Header::parse(&frame[14..]) else {
            return false;
        };
        let mut ctx = PacketCtx::new(HOOK_POSTROUTE);
        ctx.proto = ip.protocol;
        ctx.src_ip = ip.src_ip;
        ctx.dst_ip = ip.dst_ip;
        ctx.pkt_len = ip.total_len as u32;
        let (sp, dp) = ports_of(ip.protocol, payload);
        ctx.src_port = sp;
        ctx.dst_port = dp;
        return dispatch_local_out(&ctx);
    }
    // Emergency: only well-formed DHCP-client broadcasts may leave.
    is_dhcp_client_broadcast(frame)
}

fn is_dhcp_client_broadcast(frame: &[u8]) -> bool {
    if frame.len() < 14 + 20 + 8 {
        return false;
    }
    if frame[0..6] != [0xff; 6] {
        return false;
    }
    let Some((ip, payload)) = crate::net::ipv4::Ipv4Header::parse(&frame[14..]) else {
        return false;
    };
    ip.protocol == crate::net::ipv4::IP_PROTO_UDP
        && ip.src_ip == [0; 4]
        && ip.dst_ip == [255; 4]
        && payload.len() >= 4
        && u16::from_be_bytes([payload[2], payload[3]]) == 67
}

pub(crate) fn ports_of(proto: u8, payload: &[u8]) -> (u16, u16) {
    if (proto == crate::net::ipv4::IP_PROTO_UDP || proto == crate::net::ipv4::IP_PROTO_TCP)
        && payload.len() >= 4
    {
        (
            u16::from_be_bytes([payload[0], payload[1]]),
            u16::from_be_bytes([payload[2], payload[3]]),
        )
    } else {
        (0, 0)
    }
}

pub fn tcp_flags_of(payload: &[u8]) -> u8 {
    if payload.len() > 13 {
        payload[13]
    } else {
        0
    }
}

/// (enabled, rule_count, dropped_in, dropped_out) for health integration.
/// Engine stats win when READY; emergency counters otherwise.
pub fn stats() -> (bool, usize, u64, u64) {
    if engine_ready() {
        if let Some(ops) = core_ops() {
            if let Some(f) = ops.get_stats {
                let mut buf = VoidgateStats {
                    version: 1,
                    struct_len: core::mem::size_of::<VoidgateStats>() as u32,
                    enabled: 0,
                    rule_count: 0,
                    dropped_in: 0,
                    dropped_out: 0,
                    flows: 0,
                    generation: 0,
                };
                let rc = f(&mut buf as *mut VoidgateStats as *mut u8);
                if rc >= 0 {
                    return (
                        buf.enabled != 0,
                        buf.rule_count as usize,
                        buf.dropped_in,
                        buf.dropped_out,
                    );
                }
            }
        }
    }
    (
        false,
        0,
        ENGINE_ABSENT_DROP_IN.load(Ordering::Relaxed),
        ENGINE_ABSENT_DROP_OUT.load(Ordering::Relaxed),
    )
}

// ── Module-facing imports (ksym surface for .apsvc services, §10.5) ──

pub extern "C" fn svc_lock_acquire(ptr: *mut u8) {
    if ptr.is_null() {
        return;
    }
    let lock = unsafe { &*(ptr as *const core::sync::atomic::AtomicBool) };
    while lock
        .compare_exchange_weak(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        core::hint::spin_loop();
    }
}

pub extern "C" fn svc_lock_release(ptr: *mut u8) {
    if ptr.is_null() {
        return;
    }
    let lock = unsafe { &*(ptr as *const core::sync::atomic::AtomicBool) };
    lock.store(false, Ordering::SeqCst);
}

fn path_from(ptr: *const u8, len: u32) -> Option<String> {
    if ptr.is_null() || len == 0 || len > 512 {
        return None;
    }
    let bytes = unsafe { core::slice::from_raw_parts(ptr, len as usize) };
    core::str::from_utf8(bytes).ok().map(|s| s.to_string())
}

pub extern "C" fn vg_vfs_read(
    path_ptr: *const u8,
    path_len: u32,
    out_ptr: *mut u8,
    out_cap: u32,
) -> i64 {
    let (Some(path), true) = (path_from(path_ptr, path_len), !out_ptr.is_null()) else {
        return -1;
    };
    // `out_cap` is module-controlled: never let a service turn it into a
    // multi-GiB kernel allocation (OOM abort). Services are ≤1 MiB, and
    // the engine's own readers cap files far below that.
    if out_cap == 0 || out_cap as usize > SVC_MAX_FILE {
        return -1;
    }
    // try_reserve keeps a heap-pressure failure an error return instead
    // of an allocator abort in the kernel.
    let mut buf: Vec<u8> = Vec::new();
    if buf.try_reserve_exact(out_cap as usize).is_err() {
        return -1;
    }
    buf.resize(out_cap as usize, 0);
    match crate::fs::vfs::read(&path, &mut buf) {
        Ok(n) => {
            unsafe { core::ptr::copy_nonoverlapping(buf.as_ptr(), out_ptr, n) };
            n as i64
        }
        Err(_) => -1,
    }
}

pub extern "C" fn vg_vfs_write(
    path_ptr: *const u8,
    path_len: u32,
    data_ptr: *const u8,
    data_len: u32,
) -> i64 {
    let (Some(path), false) = (path_from(path_ptr, path_len), data_ptr.is_null()) else {
        return -1;
    };
    let data = unsafe { core::slice::from_raw_parts(data_ptr, data_len as usize) };
    crate::fs::vfs::write(&path, data).map(|n| n as i64).unwrap_or(-1)
}

pub extern "C" fn vg_vfs_file_size(path_ptr: *const u8, path_len: u32) -> i64 {
    match path_from(path_ptr, path_len) {
        Some(p) => crate::fs::vfs::file_size(&p).map(|n| n as i64).unwrap_or(-1),
        None => -1,
    }
}

pub extern "C" fn vg_audit_record(kind: u8, pid: u32, code: u64, detail_ptr: *const u8, detail_len: u32) {
    let detail = match path_from(detail_ptr, detail_len) {
        Some(s) => s,
        None => String::new(),
    };
    let kind = match kind {
        7 => crate::crypto::audit::AuditKind::FwPolicy,
        8 => crate::crypto::audit::AuditKind::FwDrop,
        _ => crate::crypto::audit::AuditKind::PolicyCheck,
    };
    crate::crypto::audit::record(kind, pid, code, &detail);
}

pub extern "C" fn vg_event_emit(
    kind: u32,
    pid: u32,
    a0: u64,
    a1: u64,
    label_ptr: *const u8,
    label_len: u32,
) {
    let label = path_from(label_ptr, label_len).unwrap_or_default();
    crate::kernel::events::emit(kind, pid, a0, a1, &label);
}

pub extern "C" fn vg_current_identity(
    uid_out: *mut u16,
    hash1_out: *mut u64,
    hash2_out: *mut u64,
    pid_out: *mut u32,
) -> i32 {
    let (uid, h1, h2, pid, has_app) = current_identity();
    if !uid_out.is_null() {
        unsafe { *uid_out = uid };
    }
    if !hash1_out.is_null() {
        unsafe { *hash1_out = h1 };
    }
    if !hash2_out.is_null() {
        unsafe { *hash2_out = h2 };
    }
    if !pid_out.is_null() {
        unsafe { *pid_out = pid };
    }
    if has_app { 0 } else { -1 }
}

pub extern "C" fn vg_sha256(data_ptr: *const u8, data_len: u32, out_ptr: *mut u8) {
    if data_ptr.is_null() || out_ptr.is_null() {
        return;
    }
    let data = unsafe { core::slice::from_raw_parts(data_ptr, data_len as usize) };
    let digest = crate::crypto::sha256::hash(data);
    unsafe { core::ptr::copy_nonoverlapping(digest.as_ptr(), out_ptr, 32) };
}

pub extern "C" fn vg_crc32(data_ptr: *const u8, data_len: u32) -> u32 {
    if data_ptr.is_null() {
        return 0;
    }
    let data = unsafe { core::slice::from_raw_parts(data_ptr, data_len as usize) };
    let mut crc: u32 = u32::MAX;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Kernel-heap allocation for service modules' global allocator shim.
/// Layouts come from the module's own GlobalAlloc impl (size/align pair
/// round-trips through vg_dealloc). Null on invalid layout/OOM.
pub extern "C" fn vg_alloc(size: usize, align: usize) -> *mut u8 {
    match alloc::alloc::Layout::from_size_align(size, align) {
        Ok(layout) if size > 0 => unsafe { alloc::alloc::alloc(layout) },
        _ => core::ptr::null_mut(),
    }
}

pub extern "C" fn vg_alloc_zeroed(size: usize, align: usize) -> *mut u8 {
    match alloc::alloc::Layout::from_size_align(size, align) {
        Ok(layout) if size > 0 => unsafe { alloc::alloc::alloc_zeroed(layout) },
        _ => core::ptr::null_mut(),
    }
}

pub extern "C" fn vg_dealloc(ptr: *mut u8, size: usize, align: usize) {
    if ptr.is_null() {
        return;
    }
    if let Ok(layout) = alloc::alloc::Layout::from_size_align(size, align) {
        unsafe { alloc::alloc::dealloc(ptr, layout) };
    }
}

pub extern "C" fn vg_verify_control_file(
    path_ptr: *const u8,
    path_len: u32,
    purpose_ptr: *const u8,
    purpose_len: u32,
    data_ptr: *const u8,
    data_len: u32,
) -> i32 {
    let (Some(path), Some(purpose)) = (path_from(path_ptr, path_len), path_from(purpose_ptr, purpose_len)) else {
        return 0;
    };
    if data_ptr.is_null() {
        return 0;
    }
    let data = unsafe { core::slice::from_raw_parts(data_ptr, data_len as usize) };
    if crate::security::aegis_detect::verify_control_file(&path, purpose.as_bytes(), data) {
        1
    } else {
        0
    }
}

pub extern "C" fn vg_ebpf_load(hook: u32, insns_ptr: *const u8, insn_len: u32) -> i64 {
    if insns_ptr.is_null() || insn_len == 0 || insn_len % 12 != 0 {
        return -1;
    }
    let count = (insn_len / 12) as usize;
    let raw = unsafe { core::slice::from_raw_parts(insns_ptr, insn_len as usize) };
    let mut insns = Vec::with_capacity(count);
    for chunk in raw.chunks_exact(12) {
        insns.push(crate::kernel::ebpf::BpfInsn {
            op: chunk[0],
            dst: chunk[1],
            src: chunk[2],
            off: i16::from_le_bytes([chunk[4], chunk[5]]),
            imm: i32::from_le_bytes([chunk[6], chunk[7], chunk[8], chunk[9]]),
        });
        let _ = chunk;
    }
    let hook = match hook {
        1 => crate::kernel::ebpf::BpfAttachHook::NetFilter,
        _ => return -1,
    };
    crate::kernel::ebpf::load_program(hook, &insns).map(|id| id as i64).unwrap_or(-1)
}

pub extern "C" fn vg_ebpf_run(id: i64, ctx_ptr: *const u8) -> u64 {
    if id < 0 || ctx_ptr.is_null() {
        return 0;
    }
    // The module supplies a raw pointer to the frozen 16×u32 context.
    // Validate it before forming the reference: canonical, 4-byte
    // aligned, and fully mapped by supervisor pages in the kernel page
    // table (module memory is identity-mapped and may live at low
    // physical addresses, so an address-range test would be wrong).
    let addr = ctx_ptr as u64;
    let len = core::mem::size_of::<[u32; 16]>() as u64;
    if !crate::mm::vmm::is_canonical(addr) || addr % 4 != 0 {
        return 0;
    }
    let Some(end) = addr.checked_add(len) else { return 0 };
    let pml4 = crate::mm::vmm::get_kernel_pml4();
    if pml4.is_null() {
        return 0;
    }
    {
        let _vm = crate::mm::vmm::vm_lock();
        let Some((_, f0)) = crate::mm::vmm::get_mapping_assume_locked(pml4, addr) else {
            return 0;
        };
        let Some((_, f1)) = crate::mm::vmm::get_mapping_assume_locked(pml4, end - 1) else {
            return 0;
        };
        if f0 & crate::mm::vmm::PAGE_USER != 0 || f1 & crate::mm::vmm::PAGE_USER != 0 {
            return 0;
        }
    }
    let ctx = unsafe { &*(ctx_ptr as *const [u32; 16]) };
    crate::kernel::ebpf::run_program(id as usize, ctx).unwrap_or(0)
}

pub extern "C" fn vg_ebpf_unload(id: i64) -> i32 {
    if id < 0 {
        return -1;
    }
    match crate::kernel::ebpf::unload_program(id as usize) {
        Ok(()) => 0,
        Err(_) => -1,
    }
}

// ── Loader (design §21.5 order) ──────────────────────────────────────

struct ManifestEntry {
    path: String,
    sha256: [u8; 32],
    role: String,
    required: bool,
    load_order: u32,
    phase: u32,
}

fn parse_manifest(text: &str) -> Result<Vec<ManifestEntry>, &'static str> {
    let mut lines = text.lines();
    if lines.next() != Some("VOIDGATE-MANIFEST 1") {
        return Err("voidgate manifest header invalid");
    }
    let mut by_index: alloc::collections::BTreeMap<u32, ManifestEntry> = alloc::collections::BTreeMap::new();
    for line in lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err("voidgate manifest line invalid");
        };
        let Some(rest) = key.strip_prefix("file.") else { continue };
        let Some((idx_s, field)) = rest.split_once('.') else { continue };
        let Ok(idx) = idx_s.parse::<u32>() else { continue };
        let e = by_index.entry(idx).or_insert(ManifestEntry {
            path: String::new(),
            sha256: [0; 32],
            role: String::new(),
            required: false,
            load_order: 0,
            phase: 0,
        });
        match field {
            "path" => {
                if value.contains("..") || value.starts_with('/') {
                    return Err("voidgate manifest path unsafe");
                }
                e.path = value.to_string();
            }
            "sha256" => {
                if value.len() != 64 {
                    return Err("voidgate manifest hash invalid");
                }
                for i in 0..32 {
                    e.sha256[i] = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16)
                        .map_err(|_| "voidgate manifest hash invalid")?;
                }
            }
            "role" => e.role = value.to_string(),
            "required" => e.required = value == "1",
            "load_order" => e.load_order = value.parse().unwrap_or(0),
            "phase" => e.phase = value.parse().unwrap_or(0),
            _ => return Err("voidgate manifest unknown key"),
        }
    }
    let mut out: Vec<ManifestEntry> = by_index.into_values().filter(|e| !e.path.is_empty()).collect();
    out.sort_by_key(|e| e.load_order);
    let mut paths: alloc::collections::BTreeSet<&str> = alloc::collections::BTreeSet::new();
    let mut last_module_order: Option<u32> = None;
    for e in &out {
        if !paths.insert(e.path.as_str()) {
            return Err("voidgate manifest duplicate path");
        }
        if !matches!(e.role.as_str(), "module" | "profile" | "schema" | "data" | "manager") {
            return Err("voidgate manifest role invalid");
        }
        if e.role == "module" {
            if let Some(prev) = last_module_order {
                if e.load_order <= prev {
                    return Err("voidgate manifest load order invalid");
                }
            }
            last_module_order = Some(e.load_order);
        }
    }
    Ok(out)
}

fn read_once(path: &str, cap: usize) -> Result<Vec<u8>, &'static str> {
    let len = crate::fs::vfs::file_size(path).map_err(|_| "voidgate file missing")?;
    if len == 0 || len > cap {
        return Err("voidgate file size invalid");
    }
    let mut buf = alloc::vec![0u8; len];
    if crate::fs::vfs::read(path, &mut buf) != Ok(len) {
        return Err("voidgate file size changed during read");
    }
    Ok(buf)
}

fn restore_default_perms(pml4: *mut crate::mm::vmm::PageTable, base: u64, pages: usize) {
    let flags = crate::mm::vmm::PAGE_PRESENT
        | crate::mm::vmm::PAGE_WRITABLE
        | crate::mm::vmm::PAGE_NO_EXECUTE;
    for i in 0..pages {
        let _ = crate::mm::vmm::map_page(pml4, base + (i as u64) * 4096, base + (i as u64) * 4096, flags);
    }
}

/// Load one `.apsvc` image: bounds/overlap/CRC checks mirror the APDRV
/// loader, then W^X map + relocations + `entry_init`. The embedded
/// signature itself is verified by the caller gate (manifest order).
fn load_service(image: &[u8]) -> Result<(), &'static str> {
    use crate::mm::pmm::{alloc_frames, free_frames, PAGE_SIZE};
    if image.len() < SVC_HEADER_SIZE + 512 || image.len() > SVC_MAX_FILE {
        return Err("service image size invalid");
    }
    if &image[0..8] != SVC_MAGIC {
        return Err("service magic invalid");
    }
    if word(image, H_VERSION) != SVC_VERSION {
        return Err("service version unsupported");
    }
    if &image[0x10..0x18] != b"AEGISVC1" {
        return Err("service type invalid");
    }
    if word(image, H_HDRSIZE) as usize != SVC_HEADER_SIZE {
        return Err("service header size invalid");
    }
    let reserved = word(image, H_RESERVED);
    if reserved & 0xFFFF != SVC_ABI_MAJOR {
        return Err("service ABI major incompatible");
    }
    let caps = reserved >> 16;
    if caps & !SVC_CAPS_SUPPORTED != 0 {
        return Err("service capability bits unsupported");
    }
    if u16::from_le_bytes(image[H_VENDOR..H_VENDOR + 2].try_into().unwrap()) != 0xFFFF
        || u16::from_le_bytes(image[H_VENDOR + 2..H_VENDOR + 4].try_into().unwrap()) != 0xFFFF
    {
        return Err("service target must be wildcard");
    }
    let flags = word(image, H_FLAGS);
    let payload_len = image.len() - 512;
    if svc_crc32(&image[..payload_len]) != word(image, CHECKSUM_OFFSET) {
        return Err("service CRC32 mismatch");
    }
    let text_off = word(image, H_TEXT_OFF);
    let text_size = word(image, H_TEXT_SIZE) as usize;
    let rodata_off = word(image, H_RODATA_OFF);
    let rodata_size = word(image, H_RODATA_SIZE) as usize;
    let data_off = word(image, H_DATA_OFF);
    let data_size = word(image, H_DATA_SIZE) as usize;
    let bss_size = word(image, H_BSS_SIZE) as usize;
    let reloc_off = word(image, H_RELOC_OFF);
    let reloc_count = word(image, H_RELOC_COUNT) as usize;
    let import_off = word(image, H_IMPORT_OFF);
    let import_count = word(image, H_IMPORT_COUNT) as usize;
    let export_off = word(image, H_EXPORT_OFF);
    let export_count = word(image, H_EXPORT_COUNT) as usize;
    let entry_init = word(image, H_ENTRY_INIT);
    let entry_fini = word(image, H_ENTRY_FINI);
    let entry_probe = word(image, H_ENTRY_PROBE);
    let entry_ioctl = word(image, H_ENTRY_IOCTL);
    if text_size == 0 {
        return Err("service text empty");
    }
    for (off, size) in [(text_off, text_size), (rodata_off, rodata_size), (data_off, data_size)] {
        if !region_valid(off, size, payload_len) {
            return Err("service section outside payload");
        }
    }
    let reloc_size = reloc_count.checked_mul(RELOC_SIZE).ok_or("service table overflow")?;
    let import_size = import_count.checked_mul(SYM_SIZE).ok_or("service table overflow")?;
    let export_size = export_count.checked_mul(SYM_SIZE).ok_or("service table overflow")?;
    for (off, size) in [(reloc_off, reloc_size), (import_off, import_size), (export_off, export_size)] {
        if !region_valid(off, size, payload_len) {
            return Err("service table outside payload");
        }
    }
    let regions = [
        (text_off as usize, text_size),
        (rodata_off as usize, rodata_size),
        (data_off as usize, data_size),
        (reloc_off as usize, reloc_size),
        (import_off as usize, import_size),
        (export_off as usize, export_size),
    ];
    for i in 0..regions.len() {
        let (s, n) = regions[i];
        if n == 0 {
            continue;
        }
        for &(os, on) in &regions[i + 1..] {
            if on > 0 && s < os + on && os < s + n {
                return Err("service regions overlap");
            }
        }
    }
    for entry in [entry_init, entry_fini, entry_probe, entry_ioctl] {
        if entry != ENTRY_ABSENT && entry as usize >= text_size {
            return Err("service entry outside text");
        }
    }
    if entry_probe != ENTRY_ABSENT {
        return Err("service probe entry must be absent");
    }
    if flags & FLAG_ENFORCE_WX == 0 || flags & FLAG_AUTO_PROBE != 0 {
        return Err("service flags invalid (W^X required, auto-probe forbidden)");
    }
    let text_pages = text_size.div_ceil(PAGE_SIZE);
    let rodata_pages = rodata_size.div_ceil(PAGE_SIZE);
    let data_pages = data_size.div_ceil(PAGE_SIZE);
    let bss_pages = bss_size.div_ceil(PAGE_SIZE);
    let total_pages = text_pages + rodata_pages + data_pages + bss_pages;
    if total_pages == 0 {
        return Err("service sections empty");
    }
    let base_phys = alloc_frames(total_pages).ok_or("service frame allocation failed")?;
    // Frames come from the general pool and may hold stale kernel data.
    // Zero the whole allocation up front (not just .bss): unwritten page
    // tails are mapped (text executable) and must never expose leftovers.
    unsafe {
        core::ptr::write_bytes(base_phys as *mut u8, 0, total_pages * PAGE_SIZE);
    }
    let text_addr = base_phys;
    let rodata_addr = text_addr + text_pages * PAGE_SIZE;
    let data_addr = rodata_addr + rodata_pages * PAGE_SIZE;
    let bss_addr = data_addr + data_pages * PAGE_SIZE;
    let fail = |base: usize, pages: usize, msg: &'static str| {
        let _ = free_frames(base, pages);
        msg
    };
    unsafe {
        if text_size > 0 {
            core::ptr::copy_nonoverlapping(image.as_ptr().add(text_off as usize), text_addr as *mut u8, text_size);
        }
        if rodata_size > 0 {
            core::ptr::copy_nonoverlapping(image.as_ptr().add(rodata_off as usize), rodata_addr as *mut u8, rodata_size);
        }
        if data_size > 0 {
            core::ptr::copy_nonoverlapping(image.as_ptr().add(data_off as usize), data_addr as *mut u8, data_size);
        }
        if bss_pages > 0 {
            core::ptr::write_bytes(bss_addr as *mut u8, 0, bss_pages * PAGE_SIZE);
        }
        // Relocations (same engine as APDRV loader).
        for i in 0..reloc_count {
            let start = reloc_off as usize + i * RELOC_SIZE;
            let r_off = word(image, start) as usize;
            let r_type = word(image, start + 4);
            let r_sym = word(image, start + 8);
            let r_add = i64::from_le_bytes(image[start + 12..start + 20].try_into().unwrap());
            let width = match r_type {
                RELOC_NONE => continue,
                RELOC_64 => 8,
                RELOC_32 | RELOC_PC32 | RELOC_PLT32 => 4,
                _ => return Err(fail(base_phys, total_pages, "service relocation type unsupported")),
            };
            if r_off.checked_add(width).map_or(true, |e| e > total_pages * PAGE_SIZE) {
                return Err(fail(base_phys, total_pages, "service relocation out of bounds"));
            }
            let sym_val: u64 = match r_sym {
                SEC_TEXT if text_size > 0 => text_addr as u64,
                SEC_RODATA if rodata_size > 0 => rodata_addr as u64,
                SEC_DATA if data_size > 0 => data_addr as u64,
                SEC_BSS if bss_size > 0 => bss_addr as u64,
                SEC_MODULE => base_phys as u64,
                idx if (idx as usize) < import_count => {
                    let sstart = import_off as usize + idx as usize * SYM_SIZE;
                    let name_len = image[sstart..sstart + 32].iter().position(|&b| b == 0).unwrap_or(32);
                    if name_len == 0 {
                        return Err(fail(base_phys, total_pages, "service import name empty"));
                    }
                    let name = core::str::from_utf8(&image[sstart..sstart + name_len])
                        .map_err(|_| fail(base_phys, total_pages, "service import name utf8"))?;
                    let required = import_capability(name);
                    if required != 0 && caps & required != required {
                        return Err(fail(
                            base_phys,
                            total_pages,
                            "service import requires undeclared capability",
                        ));
                    }
                    match crate::kernel::ksym::lookup(name) {
                        Some(a) => a,
                        None => return Err(fail(base_phys, total_pages, "service import unresolved")),
                    }
                }
                _ => return Err(fail(base_phys, total_pages, "service relocation symbol invalid")),
            };
            let target = (base_phys + r_off) as *mut u8;
            let value = sym_val as i128 + r_add as i128;
            match r_type {
                RELOC_64 => match u64::try_from(value) {
                    Ok(v) => core::ptr::write_unaligned(target as *mut u64, v),
                    Err(_) => return Err(fail(base_phys, total_pages, "service reloc64 overflow")),
                },
                RELOC_32 => match u32::try_from(value) {
                    Ok(v) => core::ptr::write_unaligned(target as *mut u32, v),
                    Err(_) => return Err(fail(base_phys, total_pages, "service reloc32 overflow")),
                },
                RELOC_PC32 | RELOC_PLT32 => match i32::try_from(value - target as i128) {
                    Ok(v) => core::ptr::write_unaligned(target as *mut i32, v),
                    Err(_) => return Err(fail(base_phys, total_pages, "service reloc-pc32 overflow")),
                },
                _ => unreachable!(),
            }
        }
    }
    // W^X mapping.
    let pml4 = crate::mm::vmm::get_kernel_pml4();
    if pml4.is_null() {
        return Err(fail(base_phys, total_pages, "kernel page tables unavailable"));
    }
    let ranges: [(usize, usize, u64); 3] = [
        (text_addr, text_pages, crate::mm::vmm::PAGE_PRESENT),
        (rodata_addr, rodata_pages, crate::mm::vmm::PAGE_PRESENT | crate::mm::vmm::PAGE_NO_EXECUTE),
        (data_addr, data_pages + bss_pages, crate::mm::vmm::PAGE_PRESENT | crate::mm::vmm::PAGE_WRITABLE | crate::mm::vmm::PAGE_NO_EXECUTE),
    ];
    let mut mapped = 0usize;
    for (start_addr, pages, perm) in ranges {
        for page in 0..pages {
            let address = (start_addr + page * PAGE_SIZE) as u64;
            if crate::mm::vmm::map_page(pml4, address, address, perm).is_err() {
                restore_default_perms(pml4, base_phys as u64, total_pages);
                return Err(fail(base_phys, total_pages, "service W^X mapping failed"));
            }
            mapped += 1;
        }
    }
    let _ = mapped;
    if entry_init != ENTRY_ABSENT {
        // Scope registry authority to this image's own init: it may only
        // register/unregister/READY under the name in its signed header.
        let seq = REG_SEQ.fetch_add(1, Ordering::SeqCst);
        let mut ctx = RegContext { name: [0; 32], name_len: 0, seq };
        while (ctx.name_len as usize) < 31 {
            let b = image[H_NAME + ctx.name_len as usize];
            if b == 0 {
                break;
            }
            ctx.name[ctx.name_len as usize] = b;
            ctx.name_len += 1;
        }
        *REG_CONTEXT.lock() = Some(ctx);
        let init_fn: extern "C" fn() -> i32 = unsafe { core::mem::transmute(text_addr + entry_init as usize) };
        let rc = init_fn();
        *REG_CONTEXT.lock() = None;
        if rc != 0 {
            // init may have registered before failing: never leave the
            // registry pointing into frames we are about to free.
            rollback_registrations(seq);
            restore_default_perms(pml4, base_phys as u64, total_pages);
            return Err(fail(base_phys, total_pages, "service init failed"));
        }
    }
    Ok(())
}

/// Boot entry: called from main after ksym init, before network use (§23.4).
pub fn init() {
    let dir = "/System/Services/Voidgate";
    if crate::fs::vfs::file_size(MANIFEST_PATH).is_err() {
        if crate::fs::vfs::file_size(dir).is_ok() {
            crate::security::aegis_detect::halt_boot("voidgate directory present but manifest missing");
        }
        if cfg!(feature = "signed-components") {
            crate::security::aegis_detect::halt_boot("voidgate engine required by signed-components build");
        }
        register_builtin_voidgate_core();
        return;
    }
    let manifest_bytes = match read_once(MANIFEST_PATH, MANIFEST_MAX) {
        Ok(b) => b,
        Err(_) => crate::security::aegis_detect::halt_boot("voidgate manifest unreadable"),
    };
    if !crate::security::aegis_detect::verify_control_file(MANIFEST_PATH, MANIFEST_DOMAIN, &manifest_bytes) {
        crate::security::aegis_detect::halt_boot("voidgate manifest signature failed");
    }
    let manifest_text = match core::str::from_utf8(&manifest_bytes) {
        Ok(s) => s.to_string(),
        Err(_) => crate::security::aegis_detect::halt_boot("voidgate manifest invalid utf8"),
    };
    let entries = match parse_manifest(&manifest_text) {
        Ok(e) => e,
        Err(r) => crate::security::aegis_detect::halt_boot(r),
    };
    let mut loaded = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;
    let mut required_module_listed = false;
    // Every executable module on disk must be listed in the signed
    // manifest (§9.5): an unlisted `.apsvc` is a load failure, never
    // silently ignored.
    let modules_dir = alloc::format!("{dir}/modules");
    let listed: Vec<&str> = entries
        .iter()
        .filter(|e| e.role == "module")
        .map(|e| e.path.as_str())
        .collect();
    let mut unlisted: Option<String> = None;
    let _ = crate::fs::vfs::list_directory(&modules_dir, |name, _size, is_dir| {
        if !is_dir && name.ends_with(".apsvc") && unlisted.is_none() {
            let rel = alloc::format!("modules/{name}");
            if !listed.iter().any(|p| *p == rel) {
                unlisted = Some(rel);
            }
        }
    });
    if let Some(rel) = unlisted {
        crate::drivers::serial::print("Voidgate: unlisted module ");
        crate::drivers::serial::println(&rel);
        crate::security::aegis_detect::halt_boot("voidgate unlisted module on disk");
    }
    for entry in &entries {
        if entry.role == "module" && entry.phase > ENGINE_PHASE {
            skipped += 1;
            continue;
        }
        if entry.role == "module" && entry.required {
            required_module_listed = true;
        }
        let full_path = alloc::format!("{dir}/{}", entry.path);
        let result = (|| -> Result<(), &'static str> {
            let bytes = read_once(&full_path, SVC_MAX_FILE)?;
            if entry.role == "module" {
                let payload_len = bytes.len().checked_sub(512).ok_or("service file too small")?;
                if crate::crypto::sha256::hash(&bytes[..payload_len]) != entry.sha256 {
                    return Err("service hash mismatch");
                }
                if !crate::security::aegis_detect::verify_service_module(&entry.path, &bytes) {
                    return Err("service signature failed");
                }
                load_service(&bytes)
            } else {
                // Data files (profiles, schemas, VERSION, licence) are
                // hash-checked against the signed manifest. Their own
                // signatures are verified at use by vg-persist.
                if crate::crypto::sha256::hash(&bytes) != entry.sha256 {
                    return Err("file hash mismatch");
                }
                Ok(())
            }
        })();
        match result {
            Ok(()) => loaded += 1,
            Err(reason) => {
                failed += 1;
                crate::drivers::serial::print("Voidgate: service failed: ");
                crate::drivers::serial::print(&entry.path);
                crate::drivers::serial::print(" — ");
                crate::drivers::serial::println(reason);
                if entry.required {
                    crate::security::aegis_detect::halt_boot("voidgate required service failed to load");
                }
                skipped += 1;
            }
        }
    }
    crate::drivers::serial::print("Voidgate: ");
    crate::drivers::serial::print_u64(loaded as u64);
    crate::drivers::serial::print(" loaded / ");
    crate::drivers::serial::print_u64(skipped as u64);
    crate::drivers::serial::print(" skipped / ");
    crate::drivers::serial::print_u64(failed as u64);
    crate::drivers::serial::println(" failed");
    if required_module_listed && !engine_ready() {
        // Present-but-broken is never degraded silently (§6.3/§31).
        crate::security::aegis_detect::halt_boot("voidgate engine failed to become READY");
    }
    if !engine_ready() {
        crate::drivers::serial::println("Voidgate: engine not READY — emergency posture remains");
    }
}

/// Shell delegation entry (called only via cmddb target binding, §26).
/// Returns formatted output; engine logic itself lives in the services.
pub fn shell_command(rest: &str) -> String {
    let mut out = String::new();
    let args: Vec<&str> = rest.split_whitespace().collect();
    let sub = args.first().copied().unwrap_or("status");
    match sub {
        "status" => {
            out.push_str(if engine_ready() { "voidgate: READY (engine loaded)\n" } else { "voidgate: engine not loaded (/System/Services/Voidgate absent or failed — see serial/audit)\n" });
            let (enabled, rules, din, dout) = stats();
            out.push_str(&alloc::format!("enabled={enabled} rules={rules} dropped_in={din} dropped_out={dout}\n"));
        }
        "services" => {
            for (name, abi) in registered_services() {
                out.push_str(&alloc::format!("{name} abi={abi}\n"));
            }
        }
        _ => {
            // Delegate everything else to the engine control op with the
            // raw argument text in a fixed kernel buffer (engine parses).
            if !engine_ready() {
                out.push_str("voidgate: engine not loaded (/System/Services/Voidgate absent or failed — see serial/audit)\n");
                return out;
            }
            // Shell-text layout (engine side must mirror):
            // [0..4]=version=1 [4..8]=capacity(512) [8..12]=text_len
            // [12..]=command text in; response text out at offset 12,
            // return value = response byte count.
            let mut buf = alloc::vec![0u8; 512];
            let raw = rest.as_bytes();
            let n = raw.len().min(buf.len() - 12);
            buf[0..4].copy_from_slice(&1u32.to_le_bytes());
            let buf_len = buf.len() as u32;
            buf[4..8].copy_from_slice(&buf_len.to_le_bytes());
            buf[8..12].copy_from_slice(&(n as u32).to_le_bytes());
            buf[12..12 + n].copy_from_slice(&raw[..n]);
            let rc = control(VG_OP_SHELL_TEXT, buf.as_mut_ptr());
            if rc >= 0 {
                let n = (rc as usize).min(buf.len() - 12);
                out.push_str(core::str::from_utf8(&buf[12..12 + n]).unwrap_or(""));
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            } else {
                out.push_str(&alloc::format!("voidgate: engine error {rc}\n"));
            }
        }
    }
    out
}

/// Register the built-in kernel VoidGate stateful engine as `voidgate.core`
/// when no external signed `.apsvc` manifest is staged on disk.
fn register_builtin_voidgate_core() {
    let ops_ptr = crate::net::voidgate_builtin::ops() as *const VoidgateOps as *const core::ffi::c_void;
    {
        let mut reg = REGISTRY.lock();
        if let Some(slot) = reg.iter_mut().find(|s| !s.in_use) {
            let name = b"voidgate.core";
            slot.name[..name.len()].copy_from_slice(name);
            slot.name_len = name.len() as u8;
            slot.ops = ops_ptr as usize;
            slot.abi_major = SVC_ABI_MAJOR;
            slot.owner_seq = 0;
            slot.in_use = true;
        }
    }
    let loaded_cfg = crate::net::voidgate_builtin::load_from_vfs();
    ENGINE_READY.store(true, Ordering::Release);
    if loaded_cfg {
        crate::drivers::serial::println("Voidgate: built-in stateful engine READY (loaded /System/Configuration/voidgate.conf)");
    } else {
        crate::drivers::serial::println("Voidgate: built-in stateful engine READY (IPv4/IPv6 conntrack + frag + SNI/DoH + prompts)");
    }
    crate::crypto::audit::record(crate::crypto::audit::AuditKind::PolicyCheck, 0, 0, "voidgate:builtin-ready");
}
