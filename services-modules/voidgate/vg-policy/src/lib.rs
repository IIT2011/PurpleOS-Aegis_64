//! Voidgate policy service: rule/set store, matcher, snapshots (design
//! §11–§14). Pure logic, host-testable; target entrypoint registers the
//! `voidgate.policy` ops table.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use voidgate_abi::{PacketCtx, VERDICT_ALLOW, VERDICT_DROP, VERDICT_REJECT};

pub const MAX_RULES: usize = 256;
pub const MAX_SETS: usize = 8;
pub const MAX_SET_CIDRS: usize = 32;
pub const MAX_LABEL: usize = 24;

pub const PROTO_ANY: u8 = 0;
pub const PROTO_ICMP: u8 = 1;
pub const PROTO_TCP: u8 = 6;
pub const PROTO_UDP: u8 = 17;

pub const STATE_NEW: u16 = 1 << 0;
pub const STATE_ESTABLISHED: u16 = 1 << 1;
pub const STATE_RELATED: u16 = 1 << 2;
pub const STATE_INVALID: u16 = 1 << 3;
pub const STATE_ANY: u16 = 0xFFFF;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Allow,
    Drop,
    Reject,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddrMatch {
    Any,
    Cidr { addr: [u8; 4], prefix: u8 },
    Set(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortMatch {
    Any,
    Single(u16),
    Range(u16, u16),
}

impl PortMatch {
    fn matches(&self, port: u16) -> bool {
        match self {
            PortMatch::Any => true,
            PortMatch::Single(p) => *p == port,
            PortMatch::Range(lo, hi) => port >= *lo && port <= *hi,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerMatch {
    Any,
    Uid(u16),
    App(u64, u64),
    System(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IfaceMatch {
    Any,
    Wire,
    Lo,
}

#[derive(Clone, Debug)]
pub struct Rule {
    pub id: u64,
    pub enabled: bool,
    pub output: bool, // false = Input chain, true = Output
    pub label: String,
    pub proto: u8, // PROTO_*
    pub src: AddrMatch,
    pub dst: AddrMatch,
    pub sport: PortMatch,
    pub dport: PortMatch,
    pub tcp_require: u8,
    pub tcp_mask: u8,
    pub icmp_type: u8, // 255 = any
    pub icmp_code: u8, // 255 = any
    pub state_mask: u16,
    pub owner: OwnerMatch,
    pub iface: IfaceMatch,
    pub len_min: u32,
    pub len_max: u32, // 0 = unbounded
    pub action: Action,
    pub log: bool,
    pub hits: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PktClass {
    New,
    Established,
    Related,
    Invalid,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub rules: Vec<Rule>,
    pub sets: [Vec<([u8; 4], u8)>; MAX_SETS],
    pub default_in_drop: bool,
    pub default_out_drop: bool,
    pub enabled: bool,
    pub generation: u64,
    pub profile: String,
    pub dirty: bool,
}

impl Snapshot {
    pub fn empty() -> Self {
        Self {
            rules: Vec::new(),
            sets: Default::default(),
            default_in_drop: true,
            default_out_drop: false,
            enabled: true,
            generation: 0,
            profile: "custom".to_string(),
            dirty: false,
        }
    }

    pub fn desktop() -> Self {
        let mut s = Self::empty();
        s.profile = "desktop".to_string();
        s.rules.push(Rule {
            id: 1,
            enabled: true,
            output: false,
            label: "ping-in".to_string(),
            proto: PROTO_ICMP,
            src: AddrMatch::Any,
            dst: AddrMatch::Any,
            sport: PortMatch::Any,
            dport: PortMatch::Any,
            tcp_require: 0,
            tcp_mask: 0,
            icmp_type: 8,
            icmp_code: 255,
            state_mask: STATE_ANY,
            owner: OwnerMatch::Any,
            iface: IfaceMatch::Any,
            len_min: 0,
            len_max: 0,
            action: Action::Allow,
            log: false,
            hits: 0,
        });
        s
    }

    fn addr_matches(&self, m: &AddrMatch, ip: [u8; 4]) -> bool {
        match m {
            AddrMatch::Any => true,
            AddrMatch::Cidr { addr, prefix } => cidr_contains(*addr, *prefix, ip),
            AddrMatch::Set(id) => {
                if *id == 0 || *id as usize > MAX_SETS {
                    return false;
                }
                self.sets[(*id - 1) as usize].iter().any(|(a, p)| cidr_contains(*a, *p, ip))
            }
        }
    }

    /// First-match evaluation of one user chain (design §12.1 conjunction).
    /// Returns (verdict, rule_id) — rule_id 0 = default policy applied.
    ///
    /// Master-off (`enabled == false`, design §13): rules are bypassed
    /// but the per-chain defaults still apply. Turning the engine fully
    /// off is a privileged control-plane transition (NET_ADMIN-gated
    /// syscall or the Creator-signed `off` profile), never an implicit
    /// "allow everything" reached by merely editing a mutable policy file.
    pub fn evaluate_chain(&self, ctx: &PacketCtx, class: PktClass) -> (u32, u64) {
        let want_output = ctx.hook == voidgate_abi::HOOK_LOCAL_OUT;
        if !self.enabled {
            let drop = if want_output { self.default_out_drop } else { self.default_in_drop };
            return (if drop { VERDICT_DROP } else { VERDICT_ALLOW }, 0);
        }
        let state_bit = match class {
            PktClass::New => STATE_NEW,
            PktClass::Established => STATE_ESTABLISHED,
            PktClass::Related => STATE_RELATED,
            PktClass::Invalid => STATE_INVALID,
        };
        for rule in &self.rules {
            if !rule.enabled || rule.output != want_output {
                continue;
            }
            if rule_matches(rule, self, ctx, state_bit) {
                return (
                    match rule.action {
                        Action::Allow => VERDICT_ALLOW,
                        Action::Drop => VERDICT_DROP,
                        Action::Reject => VERDICT_REJECT,
                    },
                    rule.id,
                );
            }
        }
        let drop = if want_output { self.default_out_drop } else { self.default_in_drop };
        (if drop { VERDICT_DROP } else { VERDICT_ALLOW }, 0)
    }
}

pub fn cidr_contains(addr: [u8; 4], prefix: u8, ip: [u8; 4]) -> bool {
    if prefix == 0 {
        return true;
    }
    let bits = prefix.min(32);
    let mask = if bits == 32 { u32::MAX } else { u32::MAX << (32 - bits) };
    (u32::from_be_bytes(addr) & mask) == (u32::from_be_bytes(ip) & mask)
}

fn rule_matches(rule: &Rule, snap: &Snapshot, ctx: &PacketCtx, state_bit: u16) -> bool {
    if rule.proto != PROTO_ANY && rule.proto != ctx.proto {
        return false;
    }
    if !snap.addr_matches(&rule.src, ctx.src_ip) || !snap.addr_matches(&rule.dst, ctx.dst_ip) {
        return false;
    }
    let is_tcp_udp = ctx.proto == PROTO_TCP || ctx.proto == PROTO_UDP;
    if (rule.sport != PortMatch::Any || rule.dport != PortMatch::Any) && !is_tcp_udp {
        return false;
    }
    if !rule.sport.matches(ctx.src_port) || !rule.dport.matches(ctx.dst_port) {
        return false;
    }
    if rule.proto == PROTO_TCP && rule.tcp_mask != 0 {
        if ctx.tcp_flags & rule.tcp_mask != rule.tcp_require {
            return false;
        }
    }
    if rule.proto == PROTO_ICMP {
        if rule.icmp_type != 255 && ctx.icmp_type != rule.icmp_type {
            return false;
        }
        if rule.icmp_code != 255 && ctx.icmp_code != rule.icmp_code {
            return false;
        }
    }
    if rule.state_mask != STATE_ANY && rule.state_mask & state_bit == 0 {
        return false;
    }
    let owner_ok = match rule.owner {
        OwnerMatch::Any => true,
        OwnerMatch::Uid(u) => ctx.has_owner != 0 && ctx.owner_uid == u,
        OwnerMatch::App(h1, h2) => ctx.has_app != 0 && ctx.owner_app_hash == h1 && ctx.owner_app_hash2 == h2,
        OwnerMatch::System(s) => ctx.service == s,
    };
    if !owner_ok {
        return false;
    }
    match rule.iface {
        IfaceMatch::Any => {}
        IfaceMatch::Wire => {
            if ctx.iface == 2 {
                return false;
            }
        }
        IfaceMatch::Lo => {
            if ctx.iface != 2 {
                return false;
            }
        }
    }
    if ctx.pkt_len < rule.len_min {
        return false;
    }
    if rule.len_max != 0 && ctx.pkt_len > rule.len_max {
        return false;
    }
    true
}

/// Validate a rule before add/apply (design §11.3). Err = static reason.
pub fn validate_rule(rule: &Rule, snap: &Snapshot) -> Result<(), &'static str> {
    if rule.label.len() > MAX_LABEL {
        return Err("label too long");
    }
    if !rule
        .label
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_' | b'.' | b'-'))
    {
        return Err("label charset invalid");
    }
    if !matches!(rule.proto, PROTO_ANY | PROTO_ICMP | PROTO_TCP | PROTO_UDP) {
        return Err("invalid proto");
    }
    for m in [&rule.src, &rule.dst] {
        match m {
            AddrMatch::Cidr { prefix, .. } if *prefix > 32 => return Err("prefix > 32"),
            AddrMatch::Set(id) => {
                if *id == 0 || *id as usize > MAX_SETS || snap.sets[(*id - 1) as usize].is_empty() {
                    return Err("unknown set");
                }
            }
            _ => {}
        }
    }
    for p in [&rule.sport, &rule.dport] {
        if let PortMatch::Range(lo, hi) = p {
            if lo > hi {
                return Err("port range inverted");
            }
            if *lo == 0 {
                return Err("port 0 not allowed when configured");
            }
        }
        if let PortMatch::Single(0) = p {
            return Err("port 0 use Any");
        }
    }
    if rule.proto == PROTO_ICMP && (rule.sport != PortMatch::Any || rule.dport != PortMatch::Any) {
        return Err("icmp rules cannot match ports");
    }
    if rule.proto != PROTO_TCP && rule.tcp_mask != 0 {
        return Err("tcp flags on non-tcp rule");
    }
    if rule.tcp_require & !rule.tcp_mask != 0 {
        return Err("tcp required flags outside mask");
    }
    if rule.proto != PROTO_ICMP && (rule.icmp_type != 255 || rule.icmp_code != 255) {
        return Err("icmp fields on non-icmp rule");
    }
    let known_states = STATE_NEW | STATE_ESTABLISHED | STATE_RELATED | STATE_INVALID;
    if rule.state_mask != STATE_ANY && (rule.state_mask == 0 || rule.state_mask & !known_states != 0) {
        return Err("invalid state mask");
    }
    if rule.len_max != 0 && rule.len_min > rule.len_max {
        return Err("length range inverted");
    }
    Ok(())
}

/// Double-buffered store: publish swaps generations, previous retained
/// for rollback (design §11.9, §23.5).
pub struct PolicyStore {
    active: Snapshot,
    previous: Option<Snapshot>,
    next_id: u64,
}

impl PolicyStore {
    pub fn new(initial: Snapshot) -> Self {
        let next_id = initial.rules.iter().map(|r| r.id).max().unwrap_or(0) + 1;
        Self { active: initial, previous: None, next_id }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.active
    }

    pub fn publish(&mut self, mut next: Snapshot) {
        next.generation = self.active.generation + 1;
        let prev = core::mem::replace(&mut self.active, next);
        self.previous = Some(prev);
        self.next_id = self.active.rules.iter().map(|r| r.id).max().unwrap_or(0).max(self.next_id);
    }

    pub fn rollback(&mut self) -> bool {
        match self.previous.take() {
            Some(prev) => {
                self.active = prev;
                true
            }
            None => false,
        }
    }

    /// Clear the dirty flag in place (a successful persist must not bump
    /// the generation or clone the snapshot).
    pub fn mark_clean(&mut self) {
        self.active.dirty = false;
    }

    pub fn add_rule(&mut self, mut rule: Rule) -> Result<u64, &'static str> {
        validate_rule(&rule, &self.active)?;
        if self.active.rules.len() >= MAX_RULES {
            return Err("rule table full");
        }
        rule.id = self.next_id;
        self.next_id += 1;
        let id = rule.id;
        let mut next = self.active.clone();
        next.rules.push(rule);
        next.dirty = true;
        next.profile = "custom".to_string();
        self.publish(next);
        Ok(id)
    }

    pub fn delete_rule(&mut self, id: u64) -> Result<(), &'static str> {
        if !self.active.rules.iter().any(|r| r.id == id) {
            return Err("unknown rule id");
        }
        let mut next = self.active.clone();
        next.rules.retain(|r| r.id != id);
        next.dirty = true;
        next.profile = "custom".to_string();
        self.publish(next);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voidgate_abi::{HOOK_LOCAL_IN, HOOK_LOCAL_OUT};

    fn ctx_in(proto: u8, src: [u8; 4], dst_port: u16) -> PacketCtx {
        let mut c = PacketCtx::new(HOOK_LOCAL_IN);
        c.proto = proto;
        c.src_ip = src;
        c.dst_ip = [10, 0, 0, 2];
        c.dst_port = dst_port;
        c
    }

    fn rule(id: u64, output: bool, proto: u8, dst: AddrMatch, dport: PortMatch, action: Action) -> Rule {
        Rule {
            id,
            enabled: true,
            output,
            label: "t".into(),
            proto,
            src: AddrMatch::Any,
            dst,
            sport: PortMatch::Any,
            dport,
            tcp_require: 0,
            tcp_mask: 0,
            icmp_type: 255,
            icmp_code: 255,
            state_mask: STATE_ANY,
            owner: OwnerMatch::Any,
            iface: IfaceMatch::Any,
            len_min: 0,
            len_max: 0,
            action,
            log: false,
            hits: 0,
        }
    }

    #[test]
    fn desktop_default_drops_inbound_new_allows_ping() {
        let snap = Snapshot::desktop();
        let (v, _) = snap.evaluate_chain(&ctx_in(PROTO_TCP, [203, 0, 113, 9], 22), PktClass::New);
        assert_eq!(v, VERDICT_DROP);
        let mut ping = ctx_in(PROTO_ICMP, [203, 0, 113, 9], 0);
        ping.icmp_type = 8;
        let (v, id) = snap.evaluate_chain(&ping, PktClass::New);
        assert_eq!(v, VERDICT_ALLOW);
        assert_eq!(id, 1);
    }

    #[test]
    fn src_dst_ports_are_independent_regression() {
        // Old either-port bug: rule dport=443 must NOT match src_port=443.
        let mut snap = Snapshot::empty();
        snap.rules.push(rule(1, false, PROTO_TCP, AddrMatch::Any, PortMatch::Single(443), Action::Allow));
        let mut c = ctx_in(PROTO_TCP, [1, 2, 3, 4], 50000);
        c.src_port = 443;
        let (v, _) = snap.evaluate_chain(&c, PktClass::New);
        assert_eq!(v, VERDICT_DROP, "src port 443 must not satisfy dport rule");
        c.src_port = 50000;
        c.dst_port = 443;
        let (v, _) = snap.evaluate_chain(&c, PktClass::New);
        assert_eq!(v, VERDICT_ALLOW);
    }

    #[test]
    fn first_match_wins_and_disabled_skipped() {
        let mut snap = Snapshot::empty();
        snap.default_in_drop = false;
        let mut r1 = rule(1, false, PROTO_TCP, AddrMatch::Any, PortMatch::Any, Action::Drop);
        r1.enabled = false;
        snap.rules.push(r1);
        snap.rules.push(rule(2, false, PROTO_TCP, AddrMatch::Any, PortMatch::Any, Action::Allow));
        let (v, id) = snap.evaluate_chain(&ctx_in(PROTO_TCP, [1, 1, 1, 1], 80), PktClass::New);
        assert_eq!((v, id), (VERDICT_ALLOW, 2));
    }

    #[test]
    fn disabled_keeps_chain_defaults_never_blanket_allow() {
        // Master-off bypasses rules but not the defaults: flipping
        // enabled=0 in a mutable policy file must not open a
        // default-deny inbound chain by itself.
        let mut snap = Snapshot::empty(); // default_in_drop = true
        snap.enabled = false;
        assert_eq!(
            snap.evaluate_chain(&ctx_in(PROTO_TCP, [1, 2, 3, 4], 22), PktClass::New).0,
            VERDICT_DROP
        );
        // The signed `off` profile records allow defaults, so it opens.
        snap.default_in_drop = false;
        assert_eq!(
            snap.evaluate_chain(&ctx_in(PROTO_TCP, [1, 2, 3, 4], 22), PktClass::New).0,
            VERDICT_ALLOW
        );
    }

    #[test]
    fn cidr_and_set_matching() {
        assert!(cidr_contains([10, 0, 0, 0], 8, [10, 9, 9, 9]));
        assert!(!cidr_contains([10, 0, 0, 0], 8, [11, 0, 0, 1]));
        assert!(cidr_contains([203, 0, 113, 7], 32, [203, 0, 113, 7]));
        assert!(cidr_contains([0, 0, 0, 0], 0, [8, 8, 8, 8]));
    }

    #[test]
    fn validation_rejects_bad_rules() {
        let snap = Snapshot::empty();
        let mut bad = rule(1, false, PROTO_TCP, AddrMatch::Cidr { addr: [1, 1, 1, 1], prefix: 33 }, PortMatch::Any, Action::Allow);
        assert!(validate_rule(&bad, &snap).is_err());
        bad.dst = AddrMatch::Any;
        bad.proto = PROTO_ICMP;
        bad.dport = PortMatch::Single(80);
        assert!(validate_rule(&bad, &snap).is_err(), "icmp+ports must reject");
        bad.dport = PortMatch::Any;
        bad.sport = PortMatch::Range(100, 50);
        assert!(validate_rule(&bad, &snap).is_err());
    }

    #[test]
    fn store_rollback_restores_previous() {
        let mut store = PolicyStore::new(Snapshot::desktop());
        let id = store.add_rule(rule(0, false, PROTO_TCP, AddrMatch::Any, PortMatch::Single(22), Action::Allow)).unwrap();
        assert!(store.snapshot().rules.iter().any(|r| r.id == id));
        assert!(store.rollback());
        assert!(!store.snapshot().rules.iter().any(|r| r.id == id));
        assert!(!store.rollback());
    }

    #[test]
    fn lockdown_dns_tag_pattern() {
        let mut snap = Snapshot::empty();
        snap.default_out_drop = true;
        let mut dns_rule = rule(1, true, PROTO_UDP, AddrMatch::Any, PortMatch::Single(53), Action::Allow);
        dns_rule.owner = OwnerMatch::System(SVC_DNS_CONST);
        snap.rules.push(dns_rule);
        let mut c = PacketCtx::new(HOOK_LOCAL_OUT);
        c.proto = PROTO_UDP;
        c.dst_ip = [1, 1, 1, 1];
        c.dst_port = 53;
        c.service = SVC_DNS_CONST;
        let (v, _) = snap.evaluate_chain(&c, PktClass::New);
        assert_eq!(v, VERDICT_ALLOW);
        c.service = voidgate_abi::SVC_NONE;
        let (v, _) = snap.evaluate_chain(&c, PktClass::New);
        assert_eq!(v, VERDICT_DROP, "app UDP:53 without dns tag must drop under lockdown");
    }

    const SVC_DNS_CONST: u32 = voidgate_abi::SVC_DNS;
}
