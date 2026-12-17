//! Voidgate frozen kernel<->engine ABI (design §8, §10.3).
//!
//! These layouts are the contract between kernel dispatch (`sys_services`)
//! and engine `.apsvc` modules. Sizes/offsets are asserted in tests and
//! must match the kernel mirrors exactly; changing them is an ABI-major
//! event, never a silent edit.

#![cfg_attr(not(test), no_std)]

pub const HOOK_BOOTSTRAP: u32 = 0;
pub const HOOK_LOCAL_IN: u32 = 1;
pub const HOOK_LOCAL_OUT: u32 = 2;
pub const HOOK_POSTROUTE: u32 = 3;
pub const HOOK_ARP: u32 = 4;

pub const VERDICT_ALLOW: u32 = 0;
pub const VERDICT_DROP: u32 = 1;
pub const VERDICT_REJECT: u32 = 2;
pub const VERDICT_PROMPT: u32 = 3;

pub const SVC_NONE: u32 = 0;
pub const SVC_DNS: u32 = 1;
pub const SVC_DHCP: u32 = 2;
pub const SVC_HTTP: u32 = 3;
pub const SVC_HTTPS: u32 = 4;
pub const SVC_ICMP_REPLY: u32 = 5;
pub const SVC_ARP: u32 = 6;
pub const SVC_SYSTEM: u32 = 7;

pub const OP_GET_POLICY: u32 = 0;
pub const OP_SET_PROFILE: u32 = 1;
pub const OP_ADD_RULE: u32 = 2;
pub const OP_DEL_RULE: u32 = 3;
pub const OP_LIST_RULES: u32 = 4;
pub const OP_SET_DEFAULTS: u32 = 5;
pub const OP_FLUSH: u32 = 6;
pub const OP_GET_STATS: u32 = 7;
pub const OP_CONNTRACK: u32 = 8;
pub const OP_PERSIST: u32 = 9;
pub const OP_TEST_PACKET: u32 = 10;
pub const OP_SET_OP: u32 = 11;
pub const OP_GET_LOG: u32 = 12;
pub const OP_PROMPT_OP: u32 = 13;
/// Engine-private: consume `n` log entries (u32 at payload offset 0)
/// after the kernel copy-out succeeded (hardening D.7).
pub const OP_LOG_CONSUME: u32 = 14;
pub const OP_SHELL_TEXT: u32 = 0x1000;

pub const SVC_ABI_MAJOR: u32 = 1;

/// Dual FNV-1a app-identity hashes (design §11.6 / hardening D.3).
/// Kernel computes both; an `app:` owner rule matches only if BOTH equal.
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

/// Frozen packet context (mirrors kernel `sys_services::PacketCtx`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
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
            tick: 0,
        }
    }
}

/// POSTROUTE sanitation shared by `vg-egress` and the composed engine
/// (design §7.1): not policy, only last-moment shape checking. Returns
/// true when the frame may be transmitted.
pub fn postroute_sane(ctx: &PacketCtx) -> bool {
    if ctx.pkt_len == 0 || ctx.pkt_len > 65535 {
        return false;
    }
    if ctx.family == 6 {
        // IPv6: addresses in ctx are the first 4 bytes (frozen ABI).
        // Multicast destinations are legitimate (ND); there is no
        // broadcast concept, and a multicast source is never valid.
        return ctx.src_ip[0] != 0xFF;
    }
    let dhcp_broadcast = ctx.dst_ip == [255, 255, 255, 255]
        && ctx.proto == 17 // UDP
        && ctx.dst_port == 67
        && ctx.src_ip == [0, 0, 0, 0];
    if ctx.dst_ip[0] & 0xF0 == 0xE0 && !dhcp_broadcast {
        return false;
    }
    if ctx.dst_ip == [255, 255, 255, 255] && !dhcp_broadcast {
        return false;
    }
    if ctx.src_ip[0] & 0xF0 == 0xE0 || ctx.src_ip == [255, 255, 255, 255] {
        return false;
    }
    true
}

/// Frozen service operations table (mirrors kernel
/// `sys_services::VoidgateOps`). The kernel asserts the same size/layout;
/// every `.apsvc` registers a pointer to this shape.
#[repr(C)]
pub struct VoidgateOps {
    pub abi_major: u32,
    pub abi_minor: u32,
    pub evaluate: Option<extern "C" fn(*const PacketCtx) -> u32>,
    pub control: Option<extern "C" fn(u32, *mut u8) -> i64>,
    pub get_stats: Option<extern "C" fn(*mut u8) -> i64>,
}

/// Stats struct shared with the kernel health path (design §28.3).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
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

/// Registration macro for service entrypoints (target builds only).
/// Each service crate defines `OPS` + `NAME` and invokes this once.
#[macro_export]
macro_rules! register_service {
    ($name:literal, $ops:expr) => {
        #[cfg(target_os = "none")]
        #[no_mangle]
        pub extern "C" fn apsvc_init() -> i32 {
            extern "C" {
                fn svc_register(name: *const u8, name_len: u32, ops: *const core::ffi::c_void, abi_major: u32) -> i64;
            }
            let name = $name.as_bytes();
            let rc = unsafe {
                svc_register(
                    name.as_ptr(),
                    name.len() as u32,
                    &$ops as *const _ as *const core::ffi::c_void,
                    $crate::SVC_ABI_MAJOR,
                )
            };
            if rc > 0 { 0 } else { -1 }
        }
        #[cfg(target_os = "none")]
        #[no_mangle]
        pub extern "C" fn apsvc_fini() -> i32 {
            0
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctx_layout_is_frozen() {
        assert_eq!(core::mem::size_of::<PacketCtx>(), 80);
        assert_eq!(core::mem::offset_of!(PacketCtx, src_ip), 8);
        assert_eq!(core::mem::offset_of!(PacketCtx, owner_app_hash), 40);
        assert_eq!(core::mem::offset_of!(PacketCtx, tick), 72);
        assert_eq!(core::mem::size_of::<VoidgateStats>(), 48);
        assert_eq!(core::mem::size_of::<VoidgateOps>(), 32);
    }

    #[test]
    fn dual_hashes_deterministic_and_distinct() {
        let (a1, a2) = app_hashes("purple.files");
        let (b1, b2) = app_hashes("purple.files");
        assert_eq!((a1, a2), (b1, b2));
        assert_ne!(a1, a2);
        let (c1, _) = app_hashes("purple.settings");
        assert_ne!(a1, c1);
    }
}
