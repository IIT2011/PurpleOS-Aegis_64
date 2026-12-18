//! Connection tracking (design §15): initiator-first tuples, TCP/UDP/ICMP
//! classification, timeouts, bounded eviction. Pure logic over caller-
//! supplied ticks (100 Hz kernel PIT units; comparisons signed-diff safe).

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::vec::Vec;
use voidgate_abi::{PacketCtx, HOOK_LOCAL_IN, HOOK_LOCAL_OUT};

pub const MAX_FLOWS: usize = 128;
pub const TCP_SYN_SENT_TIMEOUT: u64 = 30 * 100;
pub const TCP_ESTABLISHED_TIMEOUT: u64 = 300 * 100;
pub const TCP_CLOSING_TIMEOUT: u64 = 10 * 100;
pub const UDP_TIMEOUT: u64 = 30 * 100;
pub const ICMP_TIMEOUT: u64 = 5 * 100;

pub const TCP_FIN: u8 = 0x01;
pub const TCP_SYN: u8 = 0x02;
pub const TCP_RST: u8 = 0x04;
pub const TCP_ACK: u8 = 0x10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    New,
    Established,
    Related,
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TcpState {
    SynSent,
    Established,
    Closing,
}

#[derive(Clone, Debug)]
struct Flow {
    proto: u8,
    family: u32,
    ip_a: [u8; 4],
    port_a: u16, // initiator source port (or ICMP id)
    ip_b: [u8; 4],
    port_b: u16,
    state: FlowState,
    initiator_uid: u16,
    initiator_app1: u64,
    initiator_app2: u64,
    initiator_service: u32,
    has_owner: bool,
    last_tick: u64,
    generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlowState {
    Tcp(TcpState),
    Udp,
    Icmp,
}

impl Flow {
    fn timeout(&self) -> u64 {
        match self.state {
            FlowState::Tcp(TcpState::SynSent) => TCP_SYN_SENT_TIMEOUT,
            FlowState::Tcp(TcpState::Established) => TCP_ESTABLISHED_TIMEOUT,
            FlowState::Tcp(TcpState::Closing) => TCP_CLOSING_TIMEOUT,
            FlowState::Udp => UDP_TIMEOUT,
            FlowState::Icmp => ICMP_TIMEOUT,
        }
    }
    fn expired(&self, tick: u64) -> bool {
        (tick.wrapping_sub(self.last_tick) as i64) > self.timeout() as i64
    }
    fn matches(&self, ctx: &PacketCtx) -> Option<bool> {
        // Some(true)=forward (initiator direction), Some(false)=reverse, None=no match.
        // A flow is only ever about one L3 protocol and one address
        // family: a TCP segment must never match a UDP flow (or an
        // ICMP echo a UDP flow that happens to share the pseudo-port).
        if self.proto != ctx.proto || self.family != ctx.family {
            return None;
        }
        let (a_ip, a_port) = (ctx.src_ip, ctx.src_port);
        let (b_ip, b_port) = (ctx.dst_ip, ctx.dst_port);
        if ctx.proto == 1 {
            // ICMP: pseudo-port = identifier; echo types 8 (req) / 0 (reply).
            let id = ctx.src_port;
            if self.ip_a == a_ip && self.ip_b == b_ip && self.port_a == id {
                return Some(true);
            }
            if self.ip_a == b_ip && self.ip_b == a_ip && self.port_a == id {
                return Some(false);
            }
            return None;
        }
        if self.ip_a == a_ip && self.port_a == a_port && self.ip_b == b_ip && self.port_b == b_port {
            Some(true)
        } else if self.ip_a == b_ip && self.port_a == b_port && self.ip_b == a_ip && self.port_b == a_port {
            Some(false)
        } else {
            None
        }
    }
}

#[derive(Clone, Default)]
pub struct Conntrack {
    flows: Vec<Flow>,
    generation: u32,
    pub evictions: u64,
    pub table_full_events: u64,
}

impl Conntrack {
    pub fn new() -> Self {
        // Pre-reserve the whole table so flow creation never allocates in
        // the packet path (design §29.3); the table is bounded at
        // MAX_FLOWS and eviction reuses capacity.
        Self {
            flows: Vec::with_capacity(MAX_FLOWS),
            generation: 0,
            evictions: 0,
            table_full_events: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.flows.len()
    }

    /// Classify a packet ctx (does not mutate except creation on observe).
    pub fn classify(&self, ctx: &PacketCtx) -> Class {
        let tick = ctx.tick;
        for flow in &self.flows {
            if flow.expired(tick) {
                continue;
            }
            let Some(forward) = flow.matches(ctx) else { continue };
            return match flow.state {
                FlowState::Tcp(TcpState::SynSent) => {
                    if !forward && (ctx.tcp_flags & TCP_SYN) != 0 && (ctx.tcp_flags & TCP_ACK) != 0 {
                        Class::Established
                    } else if forward {
                        Class::New
                    } else {
                        Class::Invalid
                    }
                }
                FlowState::Tcp(_) => Class::Established,
                FlowState::Udp => {
                    if forward {
                        Class::New
                    } else {
                        Class::Established
                    }
                }
                FlowState::Icmp => {
                    if forward {
                        Class::New
                    } else if ctx.icmp_type == 0 {
                        Class::Related
                    } else {
                        Class::Invalid
                    }
                }
            };
        }
        // No flow: reply-shaped packets are Invalid, initiations are New.
        if ctx.hook == HOOK_LOCAL_IN {
            let reply_shaped = match ctx.proto {
                6 => (ctx.tcp_flags & (TCP_SYN | TCP_ACK | TCP_RST)) != 0,
                1 => ctx.icmp_type == 0,
                _ => false,
            };
            if reply_shaped {
                return Class::Invalid;
            }
        }
        Class::New
    }

    /// Record an ALLOWed packet: create/refresh flow + TCP state transitions.
    pub fn observe(&mut self, ctx: &PacketCtx) {
        let tick = ctx.tick;
        // Refresh existing (forward or reverse).
        for flow in self.flows.iter_mut() {
            if flow.expired(tick) {
                continue;
            }
            if let Some(forward) = flow.matches(ctx) {
                flow.last_tick = tick;
                if let FlowState::Tcp(state) = &mut flow.state {
                    match state {
                        TcpState::SynSent => {
                            if !forward && (ctx.tcp_flags & (TCP_SYN | TCP_ACK)) == (TCP_SYN | TCP_ACK) {
                                *state = TcpState::Established;
                            }
                        }
                        TcpState::Established => {
                            if (ctx.tcp_flags & TCP_RST) != 0 || (ctx.tcp_flags & TCP_FIN) != 0 {
                                *state = TcpState::Closing;
                            }
                        }
                        TcpState::Closing => {}
                    }
                }
                return;
            }
        }
        // Create only for initiations: outbound any-proto, inbound ICMP echo-request.
        let initiate = ctx.hook == HOOK_LOCAL_OUT
            || (ctx.hook == HOOK_LOCAL_IN && ctx.proto == 1 && ctx.icmp_type == 8);
        if !initiate {
            if ctx.hook == HOOK_LOCAL_IN && self.flows.len() >= MAX_FLOWS {
                self.table_full_events += 1;
            }
            return;
        }
        if self.flows.len() >= MAX_FLOWS {
            if ctx.hook == HOOK_LOCAL_IN {
                self.table_full_events += 1;
                return; // inbound-new never evicts (§15.6)
            }
            // Evict per §15.6: expired first, then Closing, else stalest.
            let rank = |f: &Flow| -> (u8, u64) {
                if f.expired(tick) {
                    (0, f.last_tick)
                } else if matches!(f.state, FlowState::Tcp(TcpState::Closing)) {
                    (1, f.last_tick)
                } else {
                    (2, f.last_tick)
                }
            };
            let victim = self
                .flows
                .iter()
                .enumerate()
                .min_by_key(|(_, f)| rank(f))
                .map(|(i, _)| i);
            match victim {
                Some(i) => {
                    self.flows.remove(i);
                    self.evictions += 1;
                }
                None => return,
            }
        }
        self.generation = self.generation.wrapping_add(1);
        let state = match ctx.proto {
            6 => FlowState::Tcp(TcpState::SynSent),
            17 => FlowState::Udp,
            1 => FlowState::Icmp,
            _ => return,
        };
        self.flows.push(Flow {
            proto: ctx.proto,
            family: ctx.family,
            ip_a: ctx.src_ip,
            port_a: ctx.src_port,
            ip_b: ctx.dst_ip,
            port_b: ctx.dst_port,
            state,
            initiator_uid: ctx.owner_uid,
            initiator_app1: ctx.owner_app_hash,
            initiator_app2: ctx.owner_app_hash2,
            initiator_service: ctx.service,
            has_owner: ctx.has_owner != 0,
            last_tick: tick,
            generation: self.generation,
        });
    }

    pub fn flush(&mut self) {
        self.flows.clear();
    }

    /// Owner of the flow matching ctx (for inbound-reply attribution, §19.3).
    pub fn initiator_owner(&self, ctx: &PacketCtx) -> Option<(u16, u64, u64, u32)> {
        let tick = ctx.tick;
        for flow in &self.flows {
            if !flow.expired(tick) && flow.matches(ctx) == Some(false) {
                return Some((flow.initiator_uid, flow.initiator_app1, flow.initiator_app2, flow.initiator_service));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voidgate_abi::{HOOK_LOCAL_IN, HOOK_LOCAL_OUT};

    fn out(proto: u8, src: [u8; 4], sport: u16, dst: [u8; 4], dport: u16, tick: u64) -> PacketCtx {
        let mut c = PacketCtx::new(HOOK_LOCAL_OUT);
        c.proto = proto;
        c.src_ip = src; c.dst_ip = dst; c.src_port = sport; c.dst_port = dport; c.tick = tick;
        c
    }
    fn in_(proto: u8, src: [u8; 4], sport: u16, dst: [u8; 4], dport: u16, tick: u64) -> PacketCtx {
        let mut c = out(proto, src, sport, dst, dport, tick);
        c.hook = HOOK_LOCAL_IN;
        c
    }

    #[test]
    fn tcp_lifecycle_synsent_established_closing() {
        let mut ct = Conntrack::new();
        let mut syn = out(6, [10, 0, 0, 2], 50000, [93, 184, 216, 34], 443, 100);
        syn.tcp_flags = TCP_SYN;
        assert_eq!(ct.classify(&syn), Class::New);
        ct.observe(&syn);
        let mut synack = in_(6, [93, 184, 216, 34], 443, [10, 0, 0, 2], 50000, 110);
        synack.tcp_flags = TCP_SYN | TCP_ACK;
        assert_eq!(ct.classify(&synack), Class::Established);
        ct.observe(&synack);
        let mut data = in_(6, [93, 184, 216, 34], 443, [10, 0, 0, 2], 50000, 200);
        data.tcp_flags = TCP_ACK;
        assert_eq!(ct.classify(&data), Class::Established);
        let mut fin = out(6, [10, 0, 0, 2], 50000, [93, 184, 216, 34], 443, 300);
        fin.tcp_flags = TCP_FIN | TCP_ACK;
        ct.observe(&fin);
        // Closing still classifies Established until expiry (10s = 1000 ticks).
        assert_eq!(ct.classify(&data), Class::Established);
        let mut late = in_(6, [93, 184, 216, 34], 443, [10, 0, 0, 2], 50000, 300 + 1001);
        late.tcp_flags = TCP_ACK;
        assert_ne!(ct.classify(&late), Class::Established);
    }

    #[test]
    fn udp_reverse_is_established() {
        let mut ct = Conntrack::new();
        let q = out(17, [10, 0, 0, 2], 53000, [1, 1, 1, 1], 53, 100);
        ct.observe(&q);
        let r = in_(17, [1, 1, 1, 1], 53, [10, 0, 0, 2], 53000, 120);
        assert_eq!(ct.classify(&r), Class::Established);
        // Unsolicited inbound UDP => New.
        let u = in_(17, [8, 8, 8, 8], 53, [10, 0, 0, 2], 53000, 130);
        assert_eq!(ct.classify(&u), Class::New);
    }

    #[test]
    fn flow_protocol_and_family_never_cross_match() {
        let mut ct = Conntrack::new();
        let q = out(17, [10, 0, 0, 2], 50000, [1, 1, 1, 1], 53, 100);
        ct.observe(&q);
        // Same 4-tuple but TCP: the UDP flow must not classify it Established.
        let tcp = in_(6, [1, 1, 1, 1], 53, [10, 0, 0, 2], 50000, 110);
        assert_eq!(ct.classify(&tcp), Class::New);
        // ICMP echo reusing the UDP pseudo-port must not match either.
        let mut icmp = in_(1, [1, 1, 1, 1], 50000, [10, 0, 0, 2], 0, 120);
        icmp.icmp_type = 8;
        assert_eq!(ct.classify(&icmp), Class::New);
        // Same tuple in another address family is a different flow.
        let mut v6 = out(17, [10, 0, 0, 2], 50000, [1, 1, 1, 1], 53, 130);
        v6.family = 6;
        assert_eq!(ct.classify(&v6), Class::New);
    }

    #[test]
    fn unsolicited_synack_is_invalid_and_icmp_pairing() {
        let ct = Conntrack::new();
        let mut sa = in_(6, [1, 2, 3, 4], 443, [10, 0, 0, 2], 50000, 100);
        sa.tcp_flags = TCP_SYN | TCP_ACK;
        assert_eq!(ct.classify(&sa), Class::Invalid);
        let mut ct = Conntrack::new();
        let mut echo = out(1, [10, 0, 0, 2], 0x1234, [8, 8, 8, 8], 0, 100);
        echo.icmp_type = 8;
        ct.observe(&echo);
        let mut reply = in_(1, [8, 8, 8, 8], 0x1234, [10, 0, 0, 2], 0, 150);
        reply.icmp_type = 0;
        assert_eq!(ct.classify(&reply), Class::Related);
    }

    #[test]
    fn inbound_new_never_evicts() {
        let mut ct = Conntrack::new();
        for i in 0..MAX_FLOWS {
            let c = out(17, [10, 0, 0, 2], 40000 + i as u16, [1, 1, 1, 1], 53, 100);
            ct.observe(&c);
        }
        assert_eq!(ct.len(), MAX_FLOWS);
        let before = ct.len();
        let inbound = in_(17, [9, 9, 9, 9], 53, [10, 0, 0, 2], 40000, 200);
        ct.observe(&inbound);
        assert_eq!(ct.len(), before, "inbound-new must not evict");
        assert_eq!(ct.table_full_events, 1);
    }
}
