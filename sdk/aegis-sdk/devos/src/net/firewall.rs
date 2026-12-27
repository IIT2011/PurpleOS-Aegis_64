//! VoidgateNetFilter: Stateful In-Kernel L3/L4 Packet Filter & DoS Mitigation
//!
//! Provides Linux `nftables`/`conntrack`-class protection in pure Rust:
//! - Automatic drop of malformed/hostile packets (Land attack, Xmas/Null/SYN+FIN/SYN+RST scans)
//! - Per-source-IP SYN-flood token-bucket rate limiting
//! - 256-entry stateful connection tracking table
//! - Ordered ingress/egress ACL rules by protocol, IPv4 CIDR, and destination port range

use crate::sync::Spinlock;
use core::sync::atomic::{AtomicU64, Ordering};

pub const MAX_FW_RULES: usize = 64;
pub const MAX_CONNTRACK: usize = 256;
pub const MAX_SYN_BUCKETS: usize = 64;

pub const PROTO_ANY: u8 = 0;
pub const PROTO_ICMP: u8 = 1;
pub const PROTO_TCP: u8 = 6;
pub const PROTO_UDP: u8 = 17;

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Drop,
    RateLimit,
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Direction {
    Ingress,
    Egress,
}

#[derive(Copy, Clone)]
pub struct FwRule {
    pub active: bool,
    pub direction: Direction,
    pub proto: u8,
    pub ip_net: u32,
    pub ip_mask: u32,
    pub port_min: u16,
    pub port_max: u16,
    pub verdict: Verdict,
}

impl FwRule {
    const EMPTY: Self = Self {
        active: false,
        direction: Direction::Ingress,
        proto: PROTO_ANY,
        ip_net: 0,
        ip_mask: 0,
        port_min: 0,
        port_max: u16::MAX,
        verdict: Verdict::Allow,
    };
}

#[derive(Copy, Clone)]
struct ConntrackEntry {
    active: bool,
    proto: u8,
    src_ip: u32,
    dst_ip: u32,
    src_port: u16,
    dst_port: u16,
    last_tick: u64,
}

impl ConntrackEntry {
    const EMPTY: Self = Self {
        active: false,
        proto: 0,
        src_ip: 0,
        dst_ip: 0,
        src_port: 0,
        dst_port: 0,
        last_tick: 0,
    };
}

#[derive(Copy, Clone)]
struct SynBucket {
    src_ip: u32,
    window_tick: u64,
    syn_count: u16,
}

impl SynBucket {
    const EMPTY: Self = Self {
        src_ip: 0,
        window_tick: 0,
        syn_count: 0,
    };
}

struct FirewallState {
    enabled: bool,
    default_ingress: Verdict,
    syn_limit_per_sec: u16,
    rules: [FwRule; MAX_FW_RULES],
    conntrack: [ConntrackEntry; MAX_CONNTRACK],
    syn_buckets: [SynBucket; MAX_SYN_BUCKETS],
    ct_cursor: usize,
}

impl FirewallState {
    const fn new() -> Self {
        Self {
            enabled: true,
            default_ingress: Verdict::Allow,
            syn_limit_per_sec: 48,
            rules: [FwRule::EMPTY; MAX_FW_RULES],
            conntrack: [ConntrackEntry::EMPTY; MAX_CONNTRACK],
            syn_buckets: [SynBucket::EMPTY; MAX_SYN_BUCKETS],
            ct_cursor: 0,
        }
    }
}

static FW: Spinlock<FirewallState> = Spinlock::new(FirewallState::new());
static DROPPED_ANOMALY: AtomicU64 = AtomicU64::new(0);
static DROPPED_SYNFLOOD: AtomicU64 = AtomicU64::new(0);
static DROPPED_POLICY: AtomicU64 = AtomicU64::new(0);
static ALLOWED_PACKETS: AtomicU64 = AtomicU64::new(0);

#[derive(Copy, Clone, Default)]
pub struct FirewallStats {
    pub enabled: bool,
    pub allowed: u64,
    pub dropped_anomaly: u64,
    pub dropped_synflood: u64,
    pub dropped_policy: u64,
}

pub fn stats() -> FirewallStats {
    FirewallStats {
        enabled: FW.lock().enabled,
        allowed: ALLOWED_PACKETS.load(Ordering::Relaxed),
        dropped_anomaly: DROPPED_ANOMALY.load(Ordering::Relaxed),
        dropped_synflood: DROPPED_SYNFLOOD.load(Ordering::Relaxed),
        dropped_policy: DROPPED_POLICY.load(Ordering::Relaxed),
    }
}

pub fn set_enabled(enabled: bool) {
    FW.lock().enabled = enabled;
}

pub fn add_rule(rule: FwRule) -> Result<usize, &'static str> {
    let mut fw = FW.lock();
    let idx = fw
        .rules
        .iter()
        .position(|r| !r.active)
        .ok_or("Firewall rule table full")?;
    let mut r = rule;
    r.active = true;
    fw.rules[idx] = r;
    Ok(idx)
}

/// Inspect an IPv4 packet before handing it to upper layers.
/// `tcp_flags` is the TCP flags byte when `proto == PROTO_TCP` (0 otherwise).
pub fn filter_ipv4(
    dir: Direction,
    proto: u8,
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    src_port: u16,
    dst_port: u16,
    tcp_flags: u8,
    now_ticks: u64,
) -> Verdict {
    let src_u32 = u32::from_be_bytes(src_ip);
    let dst_u32 = u32::from_be_bytes(dst_ip);

    let mut fw = FW.lock();
    if !fw.enabled {
        ALLOWED_PACKETS.fetch_add(1, Ordering::Relaxed);
        return Verdict::Allow;
    }

    // 1. Stateless L3/L4 hostility & scan defense
    if dir == Direction::Ingress {
        // Land attack: identical non-loopback source and destination IP + port
        if src_u32 == dst_u32 && src_ip[0] != 127 && src_port == dst_port && src_port != 0 {
            DROPPED_ANOMALY.fetch_add(1, Ordering::Relaxed);
            return Verdict::Drop;
        }
        if proto == PROTO_TCP {
            let syn = (tcp_flags & 0x02) != 0;
            let fin = (tcp_flags & 0x01) != 0;
            let rst = (tcp_flags & 0x04) != 0;
            let psh = (tcp_flags & 0x08) != 0;
            let urg = (tcp_flags & 0x20) != 0;
            // Reject Null scan, SYN+FIN, SYN+RST, and Xmas scan
            if tcp_flags == 0 || (syn && fin) || (syn && rst) || (fin && psh && urg) {
                DROPPED_ANOMALY.fetch_add(1, Ordering::Relaxed);
                return Verdict::Drop;
            }
            // SYN-flood per-source rate limiter (100 ticks ~= 1s at 100 Hz PIT)
            let ack = (tcp_flags & 0x10) != 0;
            if syn && !ack {
                let slot = (src_u32 as usize) % MAX_SYN_BUCKETS;
                let limit = fw.syn_limit_per_sec;
                let b = &mut fw.syn_buckets[slot];
                if b.src_ip != src_u32 || now_ticks.saturating_sub(b.window_tick) >= 100 {
                    b.src_ip = src_u32;
                    b.window_tick = now_ticks;
                    b.syn_count = 1;
                } else {
                    b.syn_count = b.syn_count.saturating_add(1);
                    if b.syn_count > limit {
                        DROPPED_SYNFLOOD.fetch_add(1, Ordering::Relaxed);
                        return Verdict::Drop;
                    }
                }
            }
        }
    }

    // 2. Stateful conntrack fast-path: record egress flows, allow matching ingress replies
    if dir == Direction::Egress {
        let cur = fw.ct_cursor;
        fw.conntrack[cur] = ConntrackEntry {
            active: true,
            proto,
            src_ip: src_u32,
            dst_ip: dst_u32,
            src_port,
            dst_port,
            last_tick: now_ticks,
        };
        fw.ct_cursor = (cur + 1) % MAX_CONNTRACK;
    } else {
        for ct in fw.conntrack.iter_mut() {
            if ct.active
                && ct.proto == proto
                && ct.dst_ip == src_u32
                && ct.src_ip == dst_u32
                && ct.dst_port == src_port
                && ct.src_port == dst_port
            {
                ct.last_tick = now_ticks;
                ALLOWED_PACKETS.fetch_add(1, Ordering::Relaxed);
                return Verdict::Allow;
            }
        }
    }

    // 3. Explicit ACL rules
    let match_ip = if dir == Direction::Ingress { src_u32 } else { dst_u32 };
    for r in fw.rules.iter() {
        if !r.active || r.direction != dir {
            continue;
        }
        if r.proto != PROTO_ANY && r.proto != proto {
            continue;
        }
        if (match_ip & r.ip_mask) != (r.ip_net & r.ip_mask) {
            continue;
        }
        if dst_port < r.port_min || dst_port > r.port_max {
            continue;
        }
        match r.verdict {
            Verdict::Allow => {
                ALLOWED_PACKETS.fetch_add(1, Ordering::Relaxed);
                return Verdict::Allow;
            }
            Verdict::Drop | Verdict::RateLimit => {
                DROPPED_POLICY.fetch_add(1, Ordering::Relaxed);
                return Verdict::Drop;
            }
        }
    }

    let verdict = if dir == Direction::Ingress {
        fw.default_ingress
    } else {
        Verdict::Allow
    };
    if verdict == Verdict::Allow {
        ALLOWED_PACKETS.fetch_add(1, Ordering::Relaxed);
    } else {
        DROPPED_POLICY.fetch_add(1, Ordering::Relaxed);
    }
    verdict
}
