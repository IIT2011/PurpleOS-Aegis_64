//! ARP hook callback (design §7.1/§17): rate-limit requests for our IP;
//! replies remain pending-gated by the kernel ARP cache (unchanged).

#![cfg_attr(not(test), no_std)]

pub const NAME: &str = "voidgate.arp";

/// Decision for an ARP request targeting us: answer only if the
/// rate limiter (caller-supplied bucket state) permits.
pub fn answer_request(rate_allows: bool) -> bool {
    rate_allows
}

/// Unsolicited replies are never accepted beyond the kernel's existing
/// pending-request cache discipline (arp.rs accept_reply gate).
pub fn accept_reply(is_pending: bool) -> bool {
    is_pending
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arp_decisions() {
        assert!(answer_request(true));
        assert!(!answer_request(false));
        assert!(accept_reply(true));
        assert!(!accept_reply(false));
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
