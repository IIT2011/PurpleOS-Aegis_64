//! Egress service (design §7.1): POSTROUTE sanitation callback.

#![cfg_attr(not(test), no_std)]
use voidgate_abi::PacketCtx;

pub const NAME: &str = "voidgate.egress";

/// Last-moment sanitation (not policy — policy ran at LOCAL_OUT):
/// correct src binding, no broadcast/multicast dst except DHCP-client
/// shape, sane length. Returns true = transmit allowed.
pub fn postroute_sane(ctx: &PacketCtx) -> bool {
    if ctx.pkt_len == 0 || ctx.pkt_len > 65535 {
        return false;
    }
    let dhcp_broadcast = ctx.dst_ip == [255, 255, 255, 255]
        && ctx.proto == 17
        && ctx.dst_port == 67
        && ctx.src_ip == [0, 0, 0, 0];
    if ctx.dst_ip[0] & 0xF0 == 0xE0 && !dhcp_broadcast {
        return false; // multicast dst at egress
    }
    if ctx.dst_ip == [255, 255, 255, 255] && !dhcp_broadcast {
        return false;
    }
    if ctx.src_ip[0] & 0xF0 == 0xE0 {
        return false; // multicast source never legitimate
    }
    if ctx.src_ip == [255, 255, 255, 255] {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use voidgate_abi::{HOOK_POSTROUTE, SVC_SYSTEM};
    #[test]
    fn sanity_rules() {
        let mut c = PacketCtx::new(HOOK_POSTROUTE);
        c.proto = 17; c.src_ip = [10, 0, 0, 2]; c.dst_ip = [1, 1, 1, 1]; c.dst_port = 53; c.pkt_len = 100;
        assert!(postroute_sane(&c));
        c.dst_ip = [255, 255, 255, 255];
        assert!(!postroute_sane(&c), "broadcast non-dhcp must fail");
        c.src_ip = [0, 0, 0, 0]; c.dst_port = 67;
        assert!(postroute_sane(&c), "dhcp-client shape passes");
        let _ = SVC_SYSTEM;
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
