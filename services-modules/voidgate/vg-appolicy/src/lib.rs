//! Phase 4 per-app prompt cache (design §19.4): session allows with
//! expiry; default-deny unknowns. Pure decision logic (no prompt I/O).

#![cfg_attr(not(test), no_std)]
extern crate alloc;
use alloc::vec::Vec;

pub const NAME: &str = "voidgate.appolicy";
pub const CACHE_MAX: usize = 16;
pub const SESSION_TIMEOUT_TICKS: u64 = 5 * 60 * 100; // 5 min @100Hz

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny,
    Prompt,
}

#[derive(Clone, Copy)]
struct Entry {
    hash1: u64,
    hash2: u64,
    allow: bool,
    expiry: u64,
}

pub struct PromptCache {
    entries: Vec<Entry>,
}

impl PromptCache {
    pub fn new() -> Self {
        Self { entries: Vec::new() }
    }
    pub fn decide(&mut self, h1: u64, h2: u64, tick: u64) -> Decision {
        self.entries.retain(|e| (tick.wrapping_sub(e.expiry) as i64) < 0);
        if let Some(e) = self.entries.iter().find(|e| e.hash1 == h1 && e.hash2 == h2) {
            return if e.allow { Decision::Allow } else { Decision::Deny };
        }
        Decision::Prompt
    }
    pub fn remember(&mut self, h1: u64, h2: u64, allow: bool, tick: u64) {
        self.entries.retain(|e| !(e.hash1 == h1 && e.hash2 == h2));
        if self.entries.len() >= CACHE_MAX {
            self.entries.remove(0);
        }
        self.entries.push(Entry { hash1: h1, hash2: h2, allow, expiry: tick + SESSION_TIMEOUT_TICKS });
    }
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prompt_allow_expire_cycle() {
        let mut c = PromptCache::new();
        assert_eq!(c.decide(1, 2, 100), Decision::Prompt);
        c.remember(1, 2, true, 100);
        assert_eq!(c.decide(1, 2, 200), Decision::Allow);
        assert_eq!(c.decide(1, 2, 100 + SESSION_TIMEOUT_TICKS + 1), Decision::Prompt, "expired -> prompt again");
        c.remember(1, 2, false, 300);
        assert_eq!(c.decide(1, 2, 400), Decision::Deny);
        assert_eq!(c.decide(9, 9, 400), Decision::Prompt);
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
