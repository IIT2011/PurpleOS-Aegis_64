//! Phase 5 eBPF NetFilter adapter (design §22): context-word packing
//! + return mapping. Pure helpers; kernel VM unchanged.

#![cfg_attr(not(test), no_std)]
use voidgate_abi::PacketCtx;

pub const NAME: &str = "voidgate.ebpf";
pub const EBPF_PASS: u64 = 0;
pub const EBPF_DROP: u64 = 1;

/// Pack PacketCtx into the 16-word eBPF context (design §22).
pub fn ctx_words(ctx: &PacketCtx, state: u32) -> [u32; 16] {
    let mut w = [0u32; 16];
    w[0] = ctx.hook;
    w[1] = ctx.proto as u32;
    w[2] = u32::from_be_bytes(ctx.src_ip);
    w[3] = u32::from_be_bytes(ctx.dst_ip);
    w[4] = ctx.src_port as u32;
    w[5] = ctx.dst_port as u32;
    w[6] = ctx.tcp_flags as u32;
    w[7] = ((ctx.icmp_type as u32) << 8) | ctx.icmp_code as u32;
    w[8] = ctx.pkt_len;
    w[9] = state;
    w[10] = ctx.owner_uid as u32;
    w[11] = ctx.owner_app_hash as u32;
    w[12] = (ctx.owner_app_hash >> 32) as u32;
    w[13] = ctx.service;
    w[14] = ctx.iface;
    w
}

/// Map an eBPF return value: 1 = DROP, anything else PASS (design: bad
/// returns count as ebpf_bad_return upstream and never ALLOW-skip).
pub fn map_return(ret: u64) -> bool {
    ret == EBPF_DROP
}

#[cfg(test)]
mod tests {
    use super::*;
    use voidgate_abi::{HOOK_LOCAL_IN, SVC_DNS};
    #[test]
    fn ctx_words_layout() {
        let mut c = PacketCtx::new(HOOK_LOCAL_IN);
        c.proto = 6; c.src_ip = [10, 0, 0, 2]; c.dst_ip = [1, 2, 3, 4];
        c.src_port = 50000; c.dst_port = 443; c.tcp_flags = 0x12; c.service = SVC_DNS;
        let w = ctx_words(&c, 2);
        assert_eq!(w[0], HOOK_LOCAL_IN);
        assert_eq!(w[4], 50000);
        assert_eq!(w[5], 443);
        assert_eq!(w[6], 0x12);
        assert_eq!(w[13], SVC_DNS);
        assert!(map_return(1));
        assert!(!map_return(0));
        assert!(!map_return(99), "bad returns are PASS, never DROP-skip");
    }
}

#[cfg(target_os = "none")]
mod entrypoints {
    use super::NAME;
    extern "C" { fn svc_register(name: *const u8, name_len: u32, ops: *const core::ffi::c_void, abi_major: u32) -> i64; }
    #[repr(C)]
    pub struct ServiceOps { pub abi_major: u32, pub abi_minor: u32, pub evaluate: Option<extern "C" fn(*const voidgate_abi::PacketCtx) -> u32>, pub control: Option<extern "C" fn(u32, *mut u8) -> i64>, pub get_stats: Option<extern "C" fn(*mut u8) -> i64> }
    pub static OPS: ServiceOps = ServiceOps { abi_major: voidgate_abi::SVC_ABI_MAJOR, abi_minor: 0, evaluate: None, control: None, get_stats: None };
    #[no_mangle] pub extern "C" fn apsvc_init() -> i32 {
        let name = NAME.as_bytes();
        let rc = unsafe { svc_register(name.as_ptr(), name.len() as u32, &OPS as *const _ as *const core::ffi::c_void, voidgate_abi::SVC_ABI_MAJOR) };
        if rc > 0 { 0 } else { -1 }
    }
    #[no_mangle] pub extern "C" fn apsvc_fini() -> i32 { 0 }
}
