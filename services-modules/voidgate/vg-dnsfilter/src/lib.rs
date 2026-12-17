//! Phase 4 DNS suffix blocklist (design §33.4). Ships as PASS-through
//! until enabled with a suffix list; convenience filter, not a boundary
//! (bypassable via raw IPs / DoH — documented honestly in UI).

#![cfg_attr(not(test), no_std)]
extern crate alloc;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

pub const NAME: &str = "voidgate.dnsfilter";

pub struct DnsFilter {
    pub suffixes: Vec<String>,
    pub enabled: bool,
}

impl DnsFilter {
    pub fn new() -> Self {
        Self { suffixes: Vec::new(), enabled: false }
    }
    pub fn should_block(&self, host: &str) -> bool {
        if !self.enabled {
            return false;
        }
        let h = host.to_lowercase().trim_end_matches('.').to_string();
        self.suffixes.iter().any(|s| {
            let s = s.to_lowercase();
            h == s || h.ends_with(&format!(".{s}"))
        })
    }
}

impl Default for DnsFilter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suffix_matching() {
        let mut f = DnsFilter::new();
        f.suffixes.push("ads.example.com".into());
        assert!(!f.should_block("x.ads.example.com"), "disabled = pass-through");
        f.enabled = true;
        assert!(f.should_block("x.ads.example.com"));
        assert!(f.should_block("ads.example.com"));
        assert!(!f.should_block("notads.example.com"));
        assert!(!f.should_block("example.com"));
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
