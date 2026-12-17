//! Voidgate core evaluator (design §12): implicit chain → conntrack
//! classify → user chains → verdict, composing policy/conntrack/
//! ratelimit/logging. Also hosts the READY self-test battery (D.1) and
//! the control-op facade used by kernel stubs.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use vg_conntrack::{Class as CtClass, Conntrack};
use vg_logging::LogRing;
use vg_policy::{PktClass, Rule, Snapshot};
use vg_ratelimit::RateLimiters;
use voidgate_abi::{
    PacketCtx, HOOK_BOOTSTRAP, HOOK_LOCAL_IN, HOOK_LOCAL_OUT, SVC_DNS, VERDICT_ALLOW, VERDICT_DROP,
    VERDICT_REJECT,
};

pub struct EngineState {
    pub conntrack: Conntrack,
    pub ratelimit: RateLimiters,
    pub logging: LogRing,
    pub dropped_in: u64,
    pub dropped_out: u64,
    pub implicit_allow: u64,
    pub bootstrap_allow: u64,
    pub icmp_ratelimited: u64,
    pub icmp_err_ratelimited: u64,
}

impl EngineState {
    pub fn new() -> Self {
        Self {
            conntrack: Conntrack::new(),
            ratelimit: RateLimiters::new(),
            logging: LogRing::new(),
            dropped_in: 0,
            dropped_out: 0,
            implicit_allow: 0,
            bootstrap_allow: 0,
            icmp_ratelimited: 0,
            icmp_err_ratelimited: 0,
        }
    }
}

fn log_implicit(ctx: &PacketCtx, state: &mut EngineState, verdict: u32) {
    if state.ratelimit.global_log.allow(ctx.tick) {
        state
            .logging
            .push(LogRing::from_ctx(ctx, verdict, vg_logging::RULE_IMPLICIT, 3));
    }
}

fn is_martian(ctx: &PacketCtx) -> bool {
    let src = ctx.src_ip;
    let dst = ctx.dst_ip;
    let inbound = ctx.hook == HOOK_LOCAL_IN;
    if inbound {
        if src == [0, 0, 0, 0] || src[0] & 0xF0 == 0xE0 || src == [255, 255, 255, 255] {
            return true;
        }
        if src[0] == 127 {
            return true; // loopback from the wire
        }
        if src == dst {
            return true;
        }
        if dst == [255, 255, 255, 255] || dst == [0, 0, 0, 0] || dst[0] & 0xF0 == 0xE0 {
            return true;
        }
        // Own-IP-as-source spoof is checked by the caller when known; the
        // engine cannot know own IP from ctx alone (kernel pre-check).
        false
    } else {
        // Outbound: src 0.0.0.0 only valid for a DHCP client send.
        let dhcp_client = ctx.proto == 17 && ctx.dst_port == 67 && ctx.src_ip == [0, 0, 0, 0];
        if !dhcp_client && src == [0, 0, 0, 0] {
            return true;
        }
        // Broadcast/multicast destinations only legitimate for DHCP-client shape.
        let dhcp_broadcast = dst == [255, 255, 255, 255]
            && ctx.proto == 17
            && ctx.dst_port == 67
            && ctx.src_ip == [0, 0, 0, 0];
        if !dhcp_broadcast && (dst == [255, 255, 255, 255] || dst[0] & 0xF0 == 0xE0) {
            return true;
        }
        src[0] & 0xF0 == 0xE0
    }
}

fn to_pkt_class(c: CtClass) -> PktClass {
    match c {
        CtClass::New => PktClass::New,
        CtClass::Established => PktClass::Established,
        CtClass::Related => PktClass::Related,
        CtClass::Invalid => PktClass::Invalid,
    }
}

/// Full evaluation (design §12). `log_suppressed` counters live in stats.
pub fn evaluate(ctx: &PacketCtx, snap: &Snapshot, state: &mut EngineState) -> u32 {
    // BOOTSTRAP hook: kernel pending-txn validation already ran; engine
    // confirms + counts. (Emergency path in kernel handles pre-READY.)
    if ctx.hook == HOOK_BOOTSTRAP {
        state.bootstrap_allow += 1;
        return VERDICT_ALLOW;
    }
    // I2/I3 martians.
    if is_martian(ctx) {
        count_drop(ctx, state, vg_logging::RULE_IMPLICIT, 3);
        log_implicit(ctx, state, VERDICT_DROP);
        return VERDICT_DROP;
    }
    // I6: ICMP echo-request to us token bucket (before classification).
    if ctx.hook == HOOK_LOCAL_IN && ctx.proto == 1 && ctx.icmp_type == 8 {
        if !state.ratelimit.icmp_to_us.allow(ctx.tick) {
            state.icmp_ratelimited += 1;
            count_drop(ctx, state, vg_logging::RULE_IMPLICIT, 3);
            log_implicit(ctx, state, VERDICT_DROP);
            return VERDICT_DROP;
        }
    }
    // ICMP errors to us (anything but echo request/reply) are separately
    // rate-limited (design §17) so a spoofed error flood stays bounded.
    if ctx.hook == HOOK_LOCAL_IN && ctx.proto == 1 && ctx.icmp_type != 8 && ctx.icmp_type != 0 {
        if !state.ratelimit.icmp_errors.allow(ctx.tick) {
            state.icmp_err_ratelimited += 1;
            count_drop(ctx, state, vg_logging::RULE_IMPLICIT, 3);
            log_implicit(ctx, state, VERDICT_DROP);
            return VERDICT_DROP;
        }
    }
    // Inbound-new limiter (D.5): applies to flows that would be New.
    let class = state.conntrack.classify(ctx);
    if ctx.hook == HOOK_LOCAL_IN && class == CtClass::New && ctx.proto != 1 {
        if !state.ratelimit.inbound_new.allow(ctx.tick) {
            count_drop(ctx, state, vg_logging::RULE_IMPLICIT, 0);
            log_implicit(ctx, state, VERDICT_DROP);
            return VERDICT_DROP;
        }
    }
    // I5: Established/Related always allow (user DROP cannot override).
    if class == CtClass::Established || class == CtClass::Related {
        state.implicit_allow += 1;
        state.conntrack.observe(ctx);
        return VERDICT_ALLOW;
    }
    let pkt_class = to_pkt_class(class);
    let (verdict, rule_id) = snap.evaluate_chain(ctx, pkt_class);
    let final_verdict = if verdict == VERDICT_REJECT && !state.ratelimit.reject_gen.allow(ctx.tick) {
        VERDICT_DROP
    } else {
        verdict
    };
    // Logging: rule.log or REJECT always sampled (global + per-rule buckets
    // are applied by the logging service caller; here global bucket gates).
    let class_u8 = match pkt_class {
        PktClass::New => 0,
        PktClass::Established => 1,
        PktClass::Related => 2,
        PktClass::Invalid => 3,
    };
    let want_log = final_verdict == VERDICT_REJECT
        || snap.rules.iter().any(|r| r.id == rule_id && r.log);
    if want_log && state.ratelimit.global_log.allow(ctx.tick) {
        state.logging.push(LogRing::from_ctx(ctx, final_verdict, rule_id, class_u8));
    }
    if final_verdict == VERDICT_ALLOW {
        state.conntrack.observe(ctx);
    } else {
        count_drop(ctx, state, rule_id, class_u8);
    }
    final_verdict
}

fn count_drop(ctx: &PacketCtx, state: &mut EngineState, _rule: u64, _class: u8) {
    if ctx.hook == HOOK_LOCAL_IN {
        state.dropped_in += 1;
    } else {
        state.dropped_out += 1;
    }
}

/// READY self-test battery (hardening D.1). Runs pure evaluate() vectors
/// against fresh state; vg-bootstrap init must pass this before the
/// engine may flip READY. Returns false on any mismatch.
pub fn self_test_battery() -> bool {
    let mut state = EngineState::new();
    let desktop = Snapshot::desktop();
    let mut ok = true;
    let check = |label: &str, got: u32, want: u32, ok: &mut bool| {
        if got != want {
            // (label retained for diagnostics in caller logs)
            let _ = label;
            *ok = false;
        }
    };
    // 1. Inbound-new TCP under desktop defaults ⇒ DROP.
    let mut c = PacketCtx::new(HOOK_LOCAL_IN);
    c.proto = 6;
    c.src_ip = [203, 0, 113, 9];
    c.dst_ip = [10, 0, 0, 2];
    c.src_port = 51000;
    c.dst_port = 22;
    c.tcp_flags = 0x02;
    c.tick = 1000;
    check("inbound-new-drop", evaluate(&c, &desktop, &mut state), VERDICT_DROP, &mut ok);
    // 2. Inbound ping (rule 1) ⇒ ALLOW.
    let mut ping = PacketCtx::new(HOOK_LOCAL_IN);
    ping.proto = 1;
    ping.src_ip = [203, 0, 113, 9];
    ping.dst_ip = [10, 0, 0, 2];
    ping.icmp_type = 8;
    ping.tick = 1010;
    check("ping-in-allow", evaluate(&ping, &desktop, &mut state), VERDICT_ALLOW, &mut ok);
    // 3. Martian: wire loopback source ⇒ DROP.
    let mut mart = PacketCtx::new(HOOK_LOCAL_IN);
    mart.proto = 17;
    mart.src_ip = [127, 0, 0, 1];
    mart.dst_ip = [10, 0, 0, 2];
    mart.dst_port = 53;
    mart.tick = 1020;
    check("martian-loopback", evaluate(&mart, &desktop, &mut state), VERDICT_DROP, &mut ok);
    // 4. Established bypass: outbound SYN allow (desktop out=allow),
    //    inbound SYN-ACK then classifies Established ⇒ ALLOW even though
    //    inbound default is DROP.
    let mut syn = PacketCtx::new(HOOK_LOCAL_OUT);
    syn.proto = 6;
    syn.src_ip = [10, 0, 0, 2];
    syn.dst_ip = [93, 184, 216, 34];
    syn.src_port = 50000;
    syn.dst_port = 443;
    syn.tcp_flags = 0x02;
    syn.tick = 2000;
    check("out-syn-allow", evaluate(&syn, &desktop, &mut state), VERDICT_ALLOW, &mut ok);
    let mut synack = PacketCtx::new(HOOK_LOCAL_IN);
    synack.proto = 6;
    synack.src_ip = [93, 184, 216, 34];
    synack.dst_ip = [10, 0, 0, 2];
    synack.src_port = 443;
    synack.dst_port = 50000;
    synack.tcp_flags = 0x12;
    synack.tick = 2010;
    check("established-allow", evaluate(&synack, &desktop, &mut state), VERDICT_ALLOW, &mut ok);
    // 5. Lockdown DNS tag pattern.
    let mut lockdown = Snapshot::empty();
    lockdown.default_out_drop = true;
    lockdown.rules.push(Rule {
        id: 1, enabled: true, output: true, label: "dns".into(), proto: 17,
        src: vg_policy::AddrMatch::Any, dst: vg_policy::AddrMatch::Any,
        sport: vg_policy::PortMatch::Any, dport: vg_policy::PortMatch::Single(53),
        tcp_require: 0, tcp_mask: 0, icmp_type: 255, icmp_code: 255,
        state_mask: vg_policy::STATE_ANY, owner: vg_policy::OwnerMatch::System(SVC_DNS),
        iface: vg_policy::IfaceMatch::Any, len_min: 0, len_max: 0,
        action: vg_policy::Action::Allow, log: false, hits: 0,
    });
    let mut dns = PacketCtx::new(HOOK_LOCAL_OUT);
    dns.proto = 17;
    dns.src_ip = [10, 0, 0, 2];
    dns.dst_ip = [1, 1, 1, 1];
    dns.dst_port = 53;
    dns.service = SVC_DNS;
    dns.tick = 3000;
    check("lockdown-dns-allow", evaluate(&dns, &lockdown, &mut state), VERDICT_ALLOW, &mut ok);
    let mut app53 = dns;
    app53.service = voidgate_abi::SVC_NONE;
    app53.tick = 3010;
    check("lockdown-app53-drop", evaluate(&app53, &lockdown, &mut state), VERDICT_DROP, &mut ok);
    ok
}

// NOTE: no apsvc entrypoints here — vg-core is a logic library composed
// into the vg-engine module (see vg-engine module docs).

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_test_battery_passes() {
        assert!(self_test_battery(), "D.1 self-test battery must pass on the reference evaluator");
    }

    #[test]
    fn established_bypasses_user_drop() {
        // I5: established flows ALLOW even against an Input DROP-all rule.
        let mut state = EngineState::new();
        let mut snap = Snapshot::empty();
        // outbound allow to create flow
        let mut syn = PacketCtx::new(HOOK_LOCAL_OUT);
        syn.proto = 6; syn.src_ip = [10, 0, 0, 2]; syn.dst_ip = [1, 2, 3, 4];
        syn.src_port = 40000; syn.dst_port = 80; syn.tcp_flags = 0x02; syn.tick = 100;
        assert_eq!(evaluate(&syn, &snap, &mut state), VERDICT_ALLOW);
        // now add DROP-all input and expect established still allowed
        snap.rules.push(Rule {
            id: 1, enabled: true, output: false, label: "dropall".into(), proto: 0,
            src: vg_policy::AddrMatch::Any, dst: vg_policy::AddrMatch::Any,
            sport: vg_policy::PortMatch::Any, dport: vg_policy::PortMatch::Any,
            tcp_require: 0, tcp_mask: 0, icmp_type: 255, icmp_code: 255,
            state_mask: vg_policy::STATE_ANY, owner: vg_policy::OwnerMatch::Any,
            iface: vg_policy::IfaceMatch::Any, len_min: 0, len_max: 0,
            action: vg_policy::Action::Drop, log: false, hits: 0,
        });
        let mut synack = PacketCtx::new(HOOK_LOCAL_IN);
        synack.proto = 6; synack.src_ip = [1, 2, 3, 4]; synack.dst_ip = [10, 0, 0, 2];
        synack.src_port = 80; synack.dst_port = 40000; synack.tcp_flags = 0x12; synack.tick = 200;
        assert_eq!(evaluate(&synack, &snap, &mut state), VERDICT_ALLOW);
    }
}
