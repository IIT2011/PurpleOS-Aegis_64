//! Inspector service (design §28.3/§32): stats aggregation helpers,
//! TEST_PACKET dry-run, and the bypass-checklist inventory.

#![cfg_attr(not(test), no_std)]

use voidgate_abi::{PacketCtx, VoidgateStats};

pub const NAME: &str = "voidgate.inspector";

/// §32 bypass-closure rows: (path, dispatch point, phase).
pub const BYPASS_TABLE: &[(&str, &str, u32)] = &[
    ("socket::send", "LOCAL_OUT", 1),
    ("socket::send_to", "LOCAL_OUT", 1),
    ("tcp_exchange/stream_*", "LOCAL_OUT@send_tcp_segment", 1),
    ("udp via socket", "LOCAL_OUT@send_to", 1),
    ("dns tx/rx", "LOCAL_OUT service=Dns + I5", 1),
    ("dhcp tx/rx", "BOOTSTRAP", 1),
    ("ping tx/rx", "LOCAL_OUT service=System + ICMP flow", 1),
    ("icmp auto-reply tx", "LOCAL_OUT service=IcmpReply", 1),
    ("arp tx/rx", "ARP hook", 1),
    ("SYS_PURPLE_NET_SEND_RAW", "parse+LOCAL_OUT+POSTROUTE", 1),
    ("SYS_PURPLE_NET_RECV_RAW", "evaluate-before-delivery", 1),
    ("http/https clients", "via tcp (service tags P2)", 1),
    ("apdrv nic tx", "POSTROUTE@send_raw", 1),
    ("wlan (iwlwifi/rtlwifi) tx", "POSTROUTE@wlan::tx_frame_checked", 1),
    ("loopback peer sockets", "exempt (IPC, not packets)", 0),
    ("engine-absent window", "emergency posture", 1),
];

/// Dry-run test packet: evaluate without mutating caller state
/// (conntrack is cloned; counters untouched). Returns (verdict, rule_id).
pub fn test_packet(
    ctx: &PacketCtx,
    snap: &vg_policy::Snapshot,
    conntrack: &vg_conntrack::Conntrack,
    ratelimit: &mut vg_ratelimit::RateLimiters,
    logging: &mut vg_logging::LogRing,
) -> (u32, u64) {
    let mut cloned = conntrack.clone();
    let pkt_class = match conntrack.classify(ctx) {
        vg_conntrack::Class::New => vg_policy::PktClass::New,
        vg_conntrack::Class::Established => vg_policy::PktClass::Established,
        vg_conntrack::Class::Related => vg_policy::PktClass::Related,
        vg_conntrack::Class::Invalid => vg_policy::PktClass::Invalid,
    };
    // Rule id against the pre-evaluation state (a real packet's chain
    // result); the dry-run evaluate below never feeds back into it.
    let (_, rule_id) = snap.evaluate_chain(ctx, pkt_class);
    let mut state = vg_core::EngineState {
        conntrack: core::mem::take(&mut cloned),
        ratelimit: *ratelimit,
        logging: logging.clone(),
        dropped_in: 0,
        dropped_out: 0,
        implicit_allow: 0,
        bootstrap_allow: 0,
        icmp_ratelimited: 0,
        icmp_err_ratelimited: 0,
    };
    // Snapshot counters via a probe evaluate on a copy is not exposed;
    // verdict + matched rule are derived from the chain directly after
    // implicit checks in vg-core evaluate (state clone discarded).
    let verdict = vg_core::evaluate(ctx, snap, &mut state);
    (verdict, rule_id)
}

pub fn fill_stats(out: &mut VoidgateStats, enabled: bool, rule_count: u32, dropped_in: u64, dropped_out: u64, flows: u32, generation: u64) {
    out.version = 1;
    out.struct_len = core::mem::size_of::<VoidgateStats>() as u32;
    out.enabled = enabled as u32;
    out.rule_count = rule_count;
    out.dropped_in = dropped_in;
    out.dropped_out = dropped_out;
    out.flows = flows;
    out.generation = generation;
}

#[cfg(test)]
mod tests {
    use super::*;
    use voidgate_abi::{HOOK_LOCAL_IN, HOOK_LOCAL_OUT};

    #[test]
    fn bypass_table_covers_all_paths() {
        assert_eq!(BYPASS_TABLE.len(), 16);
        assert!(BYPASS_TABLE.iter().any(|(p, _, _)| p.contains("SEND_RAW")));
        assert!(BYPASS_TABLE.iter().any(|(p, _, _)| p.contains("tcp_exchange")));
    }

    #[test]
    fn test_packet_is_pure() {
        let snap = vg_policy::Snapshot::desktop();
        let ct = vg_conntrack::Conntrack::new();
        let mut rl = vg_ratelimit::RateLimiters::new();
        let mut log = vg_logging::LogRing::new();
        let mut c = PacketCtx::new(HOOK_LOCAL_IN);
        c.proto = 6; c.src_ip = [203, 0, 113, 9]; c.dst_ip = [10, 0, 0, 2]; c.dst_port = 22; c.tick = 100;
        let (v, _) = test_packet(&c, &snap, &ct, &mut rl, &mut log);
        assert_eq!(v, voidgate_abi::VERDICT_DROP);
        assert_eq!(ct.len(), 0, "test packet must not create flows");
        assert_eq!(log.len(), 0, "test packet must not log");
        let _ = HOOK_LOCAL_OUT;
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
