//! Bootstrap service (design §9.3/§11.10): owns the BOOTSTRAP hook
//! callback semantics + embedded seed snapshot (generated from the
//! desktop profile at build time — single source is profiles/desktop.rules).

#![cfg_attr(not(test), no_std)]
extern crate alloc;
use alloc::vec::Vec;
use vg_policy::{Action, AddrMatch, IfaceMatch, OwnerMatch, PortMatch, Rule, Snapshot, STATE_ANY, PROTO_ICMP};

pub const NAME: &str = "voidgate.bootstrap";

/// Desktop-equivalent seed rules (mirrors profiles/desktop.rules).
pub fn seed_snapshot() -> Snapshot {
    Snapshot::desktop()
}

/// BOOTSTRAP hook decision: kernel pending-DHCP-transaction validation
/// (xid/MAC/ports) already ran in dhcp.rs; engine confirms allow.
pub fn bootstrap_allow(pending_txn_valid: bool) -> bool {
    pending_txn_valid
}

pub fn seed_rule() -> Rule {
    Rule {
        id: 1, enabled: true, output: false, label: alloc::string::String::from("ping-in"),
        proto: PROTO_ICMP, src: AddrMatch::Any, dst: AddrMatch::Any,
        sport: PortMatch::Any, dport: PortMatch::Any, tcp_require: 0, tcp_mask: 0,
        icmp_type: 8, icmp_code: 255, state_mask: STATE_ANY, owner: OwnerMatch::Any,
        iface: IfaceMatch::Any, len_min: 0, len_max: 0, action: Action::Allow, log: false, hits: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seed_matches_desktop_profile() {
        let s = seed_snapshot();
        assert!(s.default_in_drop);
        assert_eq!(s.rules.len(), 1);
        assert_eq!(s.rules[0].label, "ping-in");
        assert!(bootstrap_allow(true));
        assert!(!bootstrap_allow(false));
// (Vec import exercised via seed snapshot above)
    }
}

#[cfg(target_os = "none")]
mod entrypoints {
    use super::NAME;
    extern "C" {
        fn svc_register(name: *const u8, name_len: u32, ops: *const core::ffi::c_void, abi_major: u32) -> i64;
    }
    #[repr(C)]
    pub struct ServiceOps {
        pub abi_major: u32,
        pub abi_minor: u32,
        pub evaluate: Option<extern "C" fn(*const voidgate_abi::PacketCtx) -> u32>,
        pub control: Option<extern "C" fn(u32, *mut u8) -> i64>,
        pub get_stats: Option<extern "C" fn(*mut u8) -> i64>,
    }
    pub static OPS: ServiceOps = ServiceOps {
        abi_major: voidgate_abi::SVC_ABI_MAJOR,
        abi_minor: 0,
        evaluate: None,
        control: None,
        get_stats: None,
    };
    #[no_mangle]
    pub extern "C" fn apsvc_init() -> i32 {
        let name = NAME.as_bytes();
        let rc = unsafe { svc_register(name.as_ptr(), name.len() as u32, &OPS as *const _ as *const core::ffi::c_void, voidgate_abi::SVC_ABI_MAJOR) };
        if rc > 0 { 0 } else { -1 }
    }
    #[no_mangle]
    pub extern "C" fn apsvc_fini() -> i32 { 0 }
}
