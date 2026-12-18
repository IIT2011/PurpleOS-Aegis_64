//! Voidgate combined engine module (`voidgate.core`).
//!
//! Implementation note (honest architecture): the design document
//! describes 13 individually-loadable services. This crate ships the
//! *logic* of the Phase-1 services as separate host-tested crates
//! (`vg-policy`, `vg-conntrack`, `vg-ratelimit`, `vg-logging`,
//! `vg-persist`, `vg-core`) composed here into ONE loadable `.apsvc`
//! module, because the kernel service registry passes untyped ops
//! pointers with no inter-module symbol binding — there is no safe way
//! for a `vg-core` module to call typed `vg-policy` functions in another
//! module. The composed module registers `voidgate.core`, runs the D.1
//! self-test battery, loads A/B persisted policy, and only then flips
//! the kernel READY gate. Logic crates remain the unit-tested source of
//! truth; this crate is composition + control surface only.
//!
//! Control buffer contract (shared with kernel Category-12 stubs and
//! the shell delegation in `sys_services`):
//!   bytes 0..4  version (=1)
//!   bytes 4..8  buffer length (capacity; kernel writes actual `len`)
//!   bytes 8..   op payload (in) / result (out); return >= 0 = bytes
//!               used incl. 8-byte header, < 0 = -errno.
//! Shell text (`OP_SHELL_TEXT`): bytes 4..8 = capacity (512),
//!   8..12 = text length, text at 12; response written at 12.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use vg_core::EngineState as CoreState;
use vg_policy::{
    Action, AddrMatch, IfaceMatch, OwnerMatch, PktClass, PolicyStore, PortMatch, Rule, Snapshot,
    STATE_ANY, PROTO_ICMP, PROTO_UDP,
};
use voidgate_abi::{
    PacketCtx, VoidgateStats, HOOK_ARP, HOOK_BOOTSTRAP, HOOK_LOCAL_IN, HOOK_LOCAL_OUT, HOOK_POSTROUTE,
    OP_ADD_RULE, OP_CONNTRACK, OP_DEL_RULE, OP_FLUSH, OP_GET_LOG, OP_GET_POLICY, OP_GET_STATS,
    OP_LIST_RULES, OP_LOG_CONSUME, OP_PERSIST, OP_PROMPT_OP, OP_SET_DEFAULTS, OP_SET_OP,
    OP_SET_PROFILE, OP_SHELL_TEXT, OP_TEST_PACKET, SVC_DNS, SVC_DHCP, VERDICT_ALLOW, VERDICT_DROP,
};

pub const NAME: &str = "voidgate.core";

const EINVAL: i64 = -22;
const ENOSYS: i64 = -38;
const EIO: i64 = -5;

/// Profile names the engine knows how to apply.
pub const PROFILE_NAMES: [&str; 5] = ["desktop", "server", "lockdown", "developer", "off"];

fn mk_rule(
    id: u64,
    output: bool,
    proto: u8,
    dport: PortMatch,
    action: Action,
    label: &str,
) -> Rule {
    Rule {
        id,
        enabled: true,
        output,
        label: label.to_string(),
        proto,
        src: AddrMatch::Any,
        dst: AddrMatch::Any,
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

/// Built-in profiles (staged copies: `profiles/*.rules`; keep in sync —
/// persist encode of a built-in selection must decode identically).
pub fn builtin_profile(name: &str) -> Option<Snapshot> {
    match name {
        "desktop" => Some(Snapshot::desktop()),
        "server" => {
            let mut s = Snapshot::desktop();
            s.profile = "server".to_string();
            Some(s)
        }
        "lockdown" => {
            let mut s = Snapshot::empty();
            s.profile = "lockdown".to_string();
            s.default_in_drop = true;
            s.default_out_drop = true;
            let mut dhcp = mk_rule(1, true, PROTO_UDP, PortMatch::Single(67), Action::Allow, "dhcp-client");
            dhcp.owner = OwnerMatch::System(SVC_DHCP);
            let mut dns = mk_rule(2, true, PROTO_UDP, PortMatch::Single(53), Action::Allow, "dns");
            dns.owner = OwnerMatch::System(SVC_DNS);
            let ntp = mk_rule(3, true, PROTO_UDP, PortMatch::Single(123), Action::Allow, "ntp-ish");
            let mut ping = mk_rule(4, false, PROTO_ICMP, PortMatch::Any, Action::Allow, "ping-in");
            ping.icmp_type = 8;
            // DHCP replies are BOOTSTRAP-gated in the kernel before
            // LOCAL_IN; this rule is defense-in-depth/documentation.
            let dhcpr = mk_rule(5, false, PROTO_UDP, PortMatch::Single(68), Action::Allow, "dhcp-reply");
            s.rules = alloc::vec![dhcp, dns, ntp, ping, dhcpr];
            Some(s)
        }
        "developer" => {
            let mut s = Snapshot::empty();
            s.profile = "developer".to_string();
            s.default_in_drop = false;
            s.default_out_drop = false;
            Some(s)
        }
        "off" => {
            let mut s = Snapshot::empty();
            s.profile = "off".to_string();
            s.enabled = false;
            s.default_in_drop = false;
            s.default_out_drop = false;
            Some(s)
        }
        _ => None,
    }
}

pub struct Engine {
    store: PolicyStore,
    core: CoreState,
    /// Profiles loaded from the signed files under
    /// `/System/Services/Voidgate/profiles/` (empty in host tests).
    /// The staged files are authoritative; `builtin_profile` is only a
    /// development fallback.
    profiles: Vec<(String, Snapshot)>,
    /// Profile names whose staged file failed verification/decoding:
    /// applying them by name must error, never silently fall back.
    profile_errors: Vec<String>,
    /// 0 = slot A active, 1 = slot B active, usize::MAX = none persisted.
    active_slot: usize,
    /// SHA-256 hex of the active slot's text (hash-chain `prev` for the
    /// next persist), or genesis zeros before first persist.
    active_text_sha: String,
    /// (entries peeked, ring generation at peek) for the D.7
    /// consume-after-copy step.
    last_log_peek: Option<(usize, u64)>,
}

impl Engine {
    /// Fresh engine from explicit slot texts (None = absent/invalid).
    /// Falls back to the embedded desktop seed when neither slot decodes.
    pub fn load_slots(a: Option<&str>, b: Option<&str>) -> Engine {
        let (snapshot, active_slot, active_text_sha) = match vg_persist::select_slot(a, b) {
            Some((idx, decoded)) => {
                let text = if idx == 0 { a.unwrap() } else { b.unwrap() };
                (decoded.snapshot, idx, vg_persist::sha256_of(text))
            }
            None => (
                Snapshot::desktop(),
                usize::MAX,
                vg_persist::GENESIS_PREV_HEX.to_string(),
            ),
        };
        Engine {
            store: PolicyStore::new(snapshot),
            core: CoreState::new(),
            profiles: Vec::new(),
            profile_errors: Vec::new(),
            active_slot,
            active_text_sha,
            last_log_peek: None,
        }
    }

    /// Install a profile decoded from a signed staged file.
    pub fn install_profile(&mut self, name: &str, snap: Snapshot) {
        self.profiles.retain(|(n, _)| n != name);
        self.profile_errors.retain(|n| n != name);
        self.profiles.push((name.to_string(), snap));
    }

    /// Record that a staged profile exists but failed verification.
    pub fn mark_profile_error(&mut self, name: &str) {
        if !self.profile_errors.iter().any(|n| n == name) {
            self.profile_errors.push(name.to_string());
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        self.store.snapshot()
    }

    /// True when neither persisted slot was loadable (the snapshot came
    /// from the desktop fallback or the embedded seed).
    pub fn policy_slots_missing(&self) -> bool {
        self.active_slot == usize::MAX
    }

    pub fn evaluate(&mut self, ctx: &PacketCtx) -> u32 {
        match ctx.hook {
            HOOK_BOOTSTRAP => {
                // Kernel pending-DHCP-transaction validation (xid/MAC/ports)
                // ran in dhcp.rs before this dispatch; the engine confirms.
                self.core.bootstrap_allow += 1;
                VERDICT_ALLOW
            }
            HOOK_ARP => {
                if self.core.ratelimit.arp_requests.allow(ctx.tick) {
                    VERDICT_ALLOW
                } else {
                    self.core.dropped_in += 1;
                    VERDICT_DROP
                }
            }
            HOOK_POSTROUTE => {
                if voidgate_abi::postroute_sane(ctx) {
                    VERDICT_ALLOW
                } else {
                    self.core.dropped_out += 1;
                    VERDICT_DROP
                }
            }
            HOOK_LOCAL_IN | HOOK_LOCAL_OUT => {
                vg_core::evaluate(ctx, self.store.snapshot(), &mut self.core)
            }
            _ => VERDICT_DROP,
        }
    }

    pub fn fill_stats(&self, out: &mut VoidgateStats) {
        let snap = self.store.snapshot();
        out.version = 1;
        out.struct_len = core::mem::size_of::<VoidgateStats>() as u32;
        out.enabled = snap.enabled as u32;
        out.rule_count = snap.rules.len() as u32;
        out.dropped_in = self.core.dropped_in;
        out.dropped_out = self.core.dropped_out;
        out.flows = self.core.conntrack.len() as u32;
        out.generation = snap.generation;
    }

    pub fn set_profile(&mut self, name: &str) -> Result<(), &'static str> {
        if self.profile_errors.iter().any(|n| n == name) {
            return Err("profile failed verification");
        }
        let snap = self
            .profiles
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, s)| s.clone())
            .or_else(|| builtin_profile(name))
            .ok_or("unknown profile")?;
        self.store.publish(snap);
        Ok(())
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        let mut next = self.store.snapshot().clone();
        next.enabled = enabled;
        if !enabled {
            next.profile = "off".to_string();
        }
        self.store.publish(next);
    }

    pub fn set_defaults(&mut self, in_drop: bool, out_drop: bool) {
        let mut next = self.store.snapshot().clone();
        next.default_in_drop = in_drop;
        next.default_out_drop = out_drop;
        next.profile = "custom".to_string();
        self.store.publish(next);
    }

    /// Add one rule given persist-grammar rule lines
    /// (`rule.<any>.chain=...` etc.), or a full VOIDGATE1 text to
    /// replace the snapshot wholesale. Returns new rule id (or 0).
    pub fn add_rule_text(&mut self, text: &str) -> Result<u64, &'static str> {
        let text = text.trim();
        if text.starts_with("VOIDGATE1") {
            let decoded = vg_persist::decode(text)?;
            self.store.publish(decoded.snapshot);
            return Ok(0);
        }
        let cur = self.store.snapshot();
        // Header first (the decoder requires VOIDGATE1 as the first
        // non-empty line), then carried-over sets, then the new rule text.
        let mut with_sets = String::new();
        with_sets.push_str("VOIDGATE1\n");
        with_sets.push_str("generation=1\n");
        with_sets.push_str(&format!("prev_sha256={}\n", vg_persist::GENESIS_PREV_HEX));
        with_sets.push_str("profile=custom\n");
        with_sets.push_str(&format!("enabled={}\n", if cur.enabled { 1 } else { 0 }));
        with_sets.push_str(&format!(
            "default_in={}\n",
            if cur.default_in_drop { "drop" } else { "allow" }
        ));
        with_sets.push_str(&format!(
            "default_out={}\n",
            if cur.default_out_drop { "drop" } else { "allow" }
        ));
        // Carry over sets so set: references validate.
        for (i, set) in cur.sets.iter().enumerate() {
            for (addr, prefix) in set {
                with_sets.push_str(&format!(
                    "set.{}.cidr={}.{}.{}.{}/{}\n",
                    i + 1, addr[0], addr[1], addr[2], addr[3], prefix
                ));
            }
        }
        with_sets.push_str(text);
        if !with_sets.ends_with('\n') {
            with_sets.push('\n');
        }
        let crc = vg_persist::crc32_ieee(with_sets.as_bytes());
        with_sets.push_str(&format!("crc32={crc:08x}\n"));
        let decoded = vg_persist::decode(&with_sets)?;
        let rule = decoded
            .snapshot
            .rules
            .into_iter()
            .next()
            .ok_or("no rule in payload")?;
        self.store.add_rule(rule)
    }

    pub fn delete_rule(&mut self, id: u64) -> Result<(), &'static str> {
        self.store.delete_rule(id)
    }

    pub fn flow_count(&self) -> usize {
        self.core.conntrack.len()
    }

    pub fn flush(&mut self) {
        self.core.conntrack.flush();
        let _ = self.core.logging.drain(usize::MAX);
    }

    /// Dry-run: evaluate a copy of conntrack state; no mutation of self.
    pub fn test_packet(&self, ctx: &PacketCtx) -> (u32, u64) {
        let class = self.core.conntrack.classify(ctx);
        let pkt_class = match class {
            vg_conntrack::Class::New => PktClass::New,
            vg_conntrack::Class::Established => PktClass::Established,
            vg_conntrack::Class::Related => PktClass::Related,
            vg_conntrack::Class::Invalid => PktClass::Invalid,
        };
        let snap = self.store.snapshot();
        // Chain result is computed against the *pre-evaluation* state so
        // the reported rule is the one a real packet would have matched.
        let (_, matched) = snap.evaluate_chain(ctx, pkt_class);
        let rule_id = match class {
            vg_conntrack::Class::Established | vg_conntrack::Class::Related => u64::MAX,
            _ => matched,
        };
        let mut temp = CoreState {
            conntrack: self.core.conntrack.clone(),
            ratelimit: self.core.ratelimit,
            logging: self.core.logging.clone(),
            dropped_in: 0,
            dropped_out: 0,
            implicit_allow: 0,
            bootstrap_allow: 0,
            icmp_ratelimited: 0,
            icmp_err_ratelimited: 0,
        };
        let verdict = match ctx.hook {
            HOOK_LOCAL_IN | HOOK_LOCAL_OUT => vg_core::evaluate(ctx, snap, &mut temp),
            _ => VERDICT_DROP,
        };
        (verdict, rule_id)
    }

    /// Prepare the inactive slot's text for PERSIST (hash-chained).
    /// Returns (inactive slot, canonical text, source generation): the
    /// commit step only clears `dirty` if the generation is unchanged.
    pub fn persist_prepare(&self) -> Result<(usize, String, u64), &'static str> {
        let inactive = if self.active_slot == 0 { 1 } else { 0 };
        let text = vg_persist::encode(self.store.snapshot(), &self.active_text_sha)?;
        Ok((inactive, text, self.store.snapshot().generation))
    }

    /// Mark a slot write committed. `src_generation` is the generation
    /// the text was encoded from; if policy changed while the (unlocked)
    /// VFS write ran, `dirty` stays set so the newer changes are not
    /// lost.
    pub fn persist_commit(&mut self, slot: usize, text: &str, src_generation: u64) {
        self.active_slot = slot;
        self.active_text_sha = vg_persist::sha256_of(text);
        if self.store.snapshot().generation == src_generation {
            self.store.mark_clean();
        }
    }

    /// Serialize up to `max_entries` oldest log entries (48 bytes each,
    /// LE, see OP_GET_LOG docs) WITHOUT consuming them. The kernel stub
    /// calls `consume_log` only after its copy-out to user space
    /// succeeded (hardening D.7, at-least-once delivery).
    pub fn peek_log_binary(&mut self, max_entries: usize, out: &mut [u8]) -> usize {
        // Only entries that fully fit are peeked, so the kernel's
        // consume count always matches what was copied.
        let max_entries = max_entries.min(out.len() / 48);
        let entries = self.core.logging.peek(max_entries);
        self.last_log_peek = Some((entries.len(), self.core.logging.generation()));
        let mut written = 0usize;
        for e in &entries {
            if written + 48 > out.len() {
                // Entries past capacity are lost (documented: caller
                // sizes buffer; ring is best-effort diagnostics).
                break;
            }
            let b = &mut out[written..written + 48];
            b[0..8].copy_from_slice(&e.tick.to_le_bytes());
            b[8..12].copy_from_slice(&e.hook.to_le_bytes());
            b[12..16].copy_from_slice(&e.verdict.to_le_bytes());
            b[16..24].copy_from_slice(&e.rule_id.to_le_bytes());
            b[24] = e.proto;
            b[25] = e.icmp_type;
            b[26] = e.classification;
            b[27] = 0;
            b[28..32].copy_from_slice(&e.src_ip);
            b[32..36].copy_from_slice(&e.dst_ip);
            b[36..38].copy_from_slice(&e.src_port.to_le_bytes());
            b[38..40].copy_from_slice(&e.dst_port.to_le_bytes());
            b[40..42].copy_from_slice(&e.owner_uid.to_le_bytes());
            b[42..48].copy_from_slice(&e.owner_app_hash.to_le_bytes()[0..6]);
            written += 48;
        }
        written
    }

    /// Drop `n` oldest log entries after a successful copy-out, but only
    /// if the ring is unchanged since the matching peek (no loss; a
    /// duplicate read is acceptable per D.7).
    pub fn consume_log(&mut self, n: usize) {
        if let Some((peeked, seq)) = self.last_log_peek.take() {
            if peeked == n && self.core.logging.generation() == seq {
                self.core.logging.consume(n);
            }
        }
    }

    pub fn shell_text(&mut self, text: &str) -> String {
        let mut parts = text.split_whitespace();
        let sub = parts.next().unwrap_or("status");
        match sub {
            "status" | "" => {
                let snap = self.store.snapshot();
                format!(
                    "voidgate: READY\nprofile={} enabled={} generation={} rules={} flows={}\ndropped_in={} dropped_out={} implicit_allow={}\n",
                    snap.profile,
                    snap.enabled as u32,
                    snap.generation,
                    snap.rules.len(),
                    self.core.conntrack.len(),
                    self.core.dropped_in,
                    self.core.dropped_out,
                    self.core.implicit_allow,
                )
            }
            "rules" | "list" => {
                let snap = self.store.snapshot();
                let mut out = format!(
                    "profile={} default_in={} default_out={}\n",
                    snap.profile,
                    if snap.default_in_drop { "drop" } else { "allow" },
                    if snap.default_out_drop { "drop" } else { "allow" },
                );
                for r in &snap.rules {
                    out.push_str(&format!(
                        "id={} {} {} proto={} label={} hits={}\n",
                        r.id,
                        if r.output { "output" } else { "input" },
                        match r.action {
                            Action::Allow => "allow",
                            Action::Drop => "drop",
                            Action::Reject => "reject",
                        },
                        r.proto,
                        r.label,
                        r.hits
                    ));
                }
                out
            }
            "profile" => match parts.next() {
                Some(name) => match self.set_profile(name) {
                    Ok(()) => format!("voidgate: profile {name} applied (run 'voidgate save' to persist)\n"),
                    Err(e) => format!("voidgate: {e}\n"),
                },
                None => "voidgate: usage: voidgate profile <desktop|server|lockdown|developer|off>\n".to_string(),
            },
            "defaults" => {
                let (a, b) = (parts.next(), parts.next());
                match (a, b) {
                    (Some(i), Some(o)) => {
                        let parse = |s: &str| match s {
                            "drop" => Some(true),
                            "allow" => Some(false),
                            _ => None,
                        };
                        match (parse(i), parse(o)) {
                            (Some(ind), Some(ond)) => {
                                self.set_defaults(ind, ond);
                                "voidgate: defaults updated (run 'voidgate save' to persist)\n".to_string()
                            }
                            _ => "voidgate: usage: voidgate defaults <allow|drop> <allow|drop>\n".to_string(),
                        }
                    }
                    _ => "voidgate: usage: voidgate defaults <allow|drop> <allow|drop>\n".to_string(),
                }
            }
            "enable" => {
                self.set_enabled(true);
                "voidgate: enabled (run 'voidgate save' to persist)\n".to_string()
            }
            "disable" => {
                self.set_enabled(false);
                "voidgate: disabled (run 'voidgate save' to persist)\n".to_string()
            }
            "flush" => {
                self.flush();
                "voidgate: conntrack + log flushed\n".to_string()
            }
            "save" | "persist" => {
                let (_slot, text, _gen) = match self.persist_prepare() {
                    Ok(v) => v,
                    Err(e) => return format!("voidgate: {e}\n"),
                };
                // Target entrypoint performs the VFS write for OP_PERSIST;
                // shell save goes through control_op path in the kernel
                // glue below, which is intercepted identically. Here we
                // only report readiness (pure shell_text is host-safe).
                let _ = text.len();
                "voidgate: persist prepared (generation={})\n".replace(
                    "{}",
                    &self.store.snapshot().generation.to_string(),
                )
            }
            "stats" => {
                let mut st = VoidgateStats::default();
                self.fill_stats(&mut st);
                format!(
                    "enabled={} rules={} dropped_in={} dropped_out={} flows={} generation={}\n",
                    st.enabled, st.rule_count, st.dropped_in, st.dropped_out, st.flows, st.generation
                )
            }
            "log" => {
                let n = self.core.logging.len();
                format!("voidgate: {} log entries buffered (use GET_LOG syscall to drain)\n", n)
            }
            "help" => {
                "voidgate status|rules|profile <name>|defaults <in> <out>|enable|disable|flush|save|stats (see docs/VOIDGATE_FIREWALL_DESIGN.md)\n".to_string()
            }
            other => format!("voidgate: unknown subcommand '{other}' (try 'voidgate help')\n"),
        }
    }
}

// ── Control ops over the shared kernel buffer ────────────────────────

fn rd_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(buf[off..off + 4].try_into().unwrap())
}
fn rd_u64(buf: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(buf[off..off + 8].try_into().unwrap())
}
fn wr_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}
fn wr_u64(buf: &mut [u8], off: usize, v: u64) {
    buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

/// Pure control-op implementation (host-testable; target entrypoint
/// wraps it with the lock + VFS persist write). `buf` includes the
/// 8-byte header described in module docs.
pub fn control_op(eng: &mut Engine, op: u32, buf: &mut [u8]) -> i64 {
    if buf.len() < 8 {
        return EINVAL;
    }
    // Structs start with [version u32=1][len u32]; a mismatched version
    // is rejected, never interpreted (design §24.2).
    if rd_u32(buf, 0) != 1 {
        return EINVAL;
    }
    let cap = (rd_u32(buf, 4) as usize).min(buf.len());
    match op {
        OP_GET_POLICY => {
            let snap = eng.store.snapshot();
            if cap < 36 {
                return EINVAL;
            }
            let prof = snap.profile.as_bytes();
            let n = prof.len().min(cap - 36);
            wr_u32(buf, 8, snap.enabled as u32);
            wr_u32(buf, 12, snap.default_in_drop as u32);
            wr_u32(buf, 16, snap.default_out_drop as u32);
            wr_u32(buf, 20, snap.rules.len() as u32);
            wr_u64(buf, 24, snap.generation);
            wr_u32(buf, 32, n as u32);
            buf[36..36 + n].copy_from_slice(&prof[..n]);
            (36 + n) as i64
        }
        OP_SET_PROFILE => {
            let Some(payload) = buf.get(8..cap) else { return EINVAL };
            let name = match core::str::from_utf8(payload) {
                Ok(s) => s.trim().to_string(),
                Err(_) => return EINVAL,
            };
            match eng.set_profile(&name) {
                Ok(()) => 8,
                Err(_) => EINVAL,
            }
        }
        OP_ADD_RULE => {
            // The reply carries the new rule id at offset 8.
            if cap < 16 {
                return EINVAL;
            }
            let Some(payload) = buf.get(8..cap) else { return EINVAL };
            let text = match core::str::from_utf8(payload) {
                Ok(s) => s.to_string(),
                Err(_) => return EINVAL,
            };
            match eng.add_rule_text(&text) {
                Ok(id) => {
                    wr_u64(buf, 8, id);
                    16
                }
                Err(_) => EINVAL,
            }
        }
        OP_DEL_RULE => {
            if cap < 16 {
                return EINVAL;
            }
            let id = rd_u64(buf, 8);
            match eng.delete_rule(id) {
                Ok(()) => 8,
                Err(_) => EINVAL,
            }
        }
        OP_LIST_RULES => {
            let text = eng.shell_text("rules");
            let end = cap.min(buf.len());
            if end < 8 {
                return EINVAL;
            }
            let out = &mut buf[8..end];
            let n = text.len().min(out.len());
            out[..n].copy_from_slice(&text.as_bytes()[..n]);
            (8 + n) as i64
        }
        OP_SET_DEFAULTS => {
            if cap < 16 {
                return EINVAL;
            }
            eng.set_defaults(rd_u32(buf, 8) != 0, rd_u32(buf, 12) != 0);
            8
        }
        OP_FLUSH => {
            eng.flush();
            8
        }
        OP_GET_STATS => {
            if cap < 8 + 48 {
                return EINVAL;
            }
            let mut st = VoidgateStats::default();
            eng.fill_stats(&mut st);
            let b = &mut buf[8..8 + 48];
            b[0..4].copy_from_slice(&st.version.to_le_bytes());
            b[4..8].copy_from_slice(&st.struct_len.to_le_bytes());
            b[8..12].copy_from_slice(&st.enabled.to_le_bytes());
            b[12..16].copy_from_slice(&st.rule_count.to_le_bytes());
            b[16..24].copy_from_slice(&st.dropped_in.to_le_bytes());
            b[24..32].copy_from_slice(&st.dropped_out.to_le_bytes());
            b[32..36].copy_from_slice(&st.flows.to_le_bytes());
            b[36..40].copy_from_slice(&0u32.to_le_bytes());
            b[40..48].copy_from_slice(&st.generation.to_le_bytes());
            8 + 48
        }
        OP_CONNTRACK => {
            if cap < 12 {
                return EINVAL;
            }
            match rd_u32(buf, 8) {
                0 => {
                    wr_u32(buf, 8, eng.flow_count() as u32);
                    12
                }
                1 => {
                    eng.core.conntrack.flush();
                    8
                }
                _ => EINVAL,
            }
        }
        OP_PERSIST => {
            // Pure part: report generation. The target entrypoint
            // intercepts OP_PERSIST to perform the actual VFS write
            // via persist_prepare/persist_commit.
            if cap < 16 {
                return EINVAL;
            }
            let gen = eng.store.snapshot().generation;
            wr_u64(buf, 8, gen);
            16
        }
        OP_TEST_PACKET => {
            if cap < 8 + 80 {
                return EINVAL;
            }
            let ctx: PacketCtx = unsafe {
                core::ptr::read_unaligned(buf[8..88].as_ptr() as *const PacketCtx)
            };
            let (verdict, rule_id) = eng.test_packet(&ctx);
            wr_u32(buf, 8, verdict);
            wr_u64(buf, 12, rule_id);
            20
        }
        OP_SET_OP => {
            if cap < 12 {
                return EINVAL;
            }
            eng.set_enabled(rd_u32(buf, 8) != 0);
            8
        }
        OP_GET_LOG => {
            let out_len = cap.saturating_sub(8);
            let n = eng.peek_log_binary(usize::MAX, &mut buf[8..8 + out_len]);
            (8 + n) as i64
        }
        OP_LOG_CONSUME => {
            if cap < 12 {
                return EINVAL;
            }
            eng.consume_log(rd_u32(buf, 8) as usize);
            8
        }
        OP_PROMPT_OP => ENOSYS, // Phase 4, not enabled in this build
        OP_SHELL_TEXT => {
            if cap < 12 {
                return EINVAL;
            }
            let tlen = (rd_u32(buf, 8) as usize).min(cap - 12);
            let text = match core::str::from_utf8(&buf[12..12 + tlen]) {
                Ok(s) => s.to_string(),
                Err(_) => return EINVAL,
            };
            // `save` via shell must persist on target: handled by the
            // extern entrypoint wrapper (it re-routes through
            // OP_PERSIST semantics). Pure response here is generated
            // after persist in the wrapper; for host tests the pure
            // shell_text response is sufficient.
            let resp = eng.shell_text(&text);
            let end = cap.min(buf.len());
            let out = &mut buf[12..end];
            let n = resp.len().min(out.len());
            out[..n].copy_from_slice(&resp.as_bytes()[..n]);
            n as i64
        }
        _ => ENOSYS,
    }
}

// ── Kernel-heap global allocator shim (target only) ──────────────────
// The module's alloc-backed types allocate from the kernel heap via the
// `vg_alloc`/`vg_dealloc` imports. Must be a crate-root static.
#[cfg(target_os = "none")]
struct VgAllocator;

#[cfg(target_os = "none")]
unsafe impl alloc::alloc::GlobalAlloc for VgAllocator {
    unsafe fn alloc(&self, layout: alloc::alloc::Layout) -> *mut u8 {
        extern "C" { fn vg_alloc(size: usize, align: usize) -> *mut u8; }
        if layout.size() == 0 {
            return layout.align() as *mut u8;
        }
        unsafe { vg_alloc(layout.size(), layout.align()) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: alloc::alloc::Layout) {
        extern "C" { fn vg_dealloc(ptr: *mut u8, size: usize, align: usize); }
        if ptr.is_null() || layout.size() == 0 {
            return;
        }
        unsafe { vg_dealloc(ptr, layout.size(), layout.align()) }
    }
    unsafe fn alloc_zeroed(&self, layout: alloc::alloc::Layout) -> *mut u8 {
        extern "C" { fn vg_alloc_zeroed(size: usize, align: usize) -> *mut u8; }
        if layout.size() == 0 {
            return layout.align() as *mut u8;
        }
        unsafe { vg_alloc_zeroed(layout.size(), layout.align()) }
    }
}

#[cfg(target_os = "none")]
#[panic_handler]
fn vg_panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

#[cfg(target_os = "none")]
#[global_allocator]
static GLOBAL: VgAllocator = VgAllocator;

// ── Target entrypoints (kernel .apsvc module) ────────────────────────

#[cfg(target_os = "none")]
mod entrypoints {
    use super::*;
    use core::sync::atomic::{AtomicBool, AtomicI64, Ordering};

    extern "C" {
        fn svc_register(name: *const u8, name_len: u32, ops: *const core::ffi::c_void, abi_major: u32) -> i64;
        fn svc_unregister(handle: i64) -> i32;
        fn svc_set_voidgate_ready() -> i32;
        fn vg_alloc(size: usize, align: usize) -> *mut u8;
        fn vg_alloc_zeroed(size: usize, align: usize) -> *mut u8;
        fn vg_dealloc(ptr: *mut u8, size: usize, align: usize);
        fn vg_vfs_read(path: *const u8, path_len: u32, out: *mut u8, out_cap: u32) -> i64;
        fn vg_vfs_write(path: *const u8, path_len: u32, data: *const u8, data_len: u32) -> i64;
        fn vg_vfs_file_size(path: *const u8, path_len: u32) -> i64;
        fn vg_verify_control_file(
            path: *const u8,
            path_len: u32,
            purpose: *const u8,
            purpose_len: u32,
            data: *const u8,
            data_len: u32,
        ) -> i32;
        fn vg_audit_record(kind: u8, pid: u32, code: u64, detail: *const u8, detail_len: u32);
    }

    const PROFILE_DOMAIN: &[u8] = b"PurpleOS/VOIDGATE-PROFILE/v1\0";
    const POLICY_A: &[u8] = b"/System/Services/Voidgate/policy/voidgate.rules.a";
    const POLICY_B: &[u8] = b"/System/Services/Voidgate/policy/voidgate.rules.b";

    fn audit(detail: &str) {
        unsafe {
            vg_audit_record(7, 0, 0, detail.as_ptr(), detail.len() as u32);
        }
    }


    static mut ENGINE: Option<Engine> = None;
    static LOCK: AtomicBool = AtomicBool::new(false);
    static HANDLE: AtomicI64 = AtomicI64::new(0);

    fn lock() {
        while LOCK
            .compare_exchange_weak(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            core::hint::spin_loop();
        }
    }
    fn unlock() {
        LOCK.store(false, Ordering::SeqCst);
    }

    extern "C" fn engine_evaluate(ctx: *const PacketCtx) -> u32 {
        if ctx.is_null() {
            return VERDICT_DROP;
        }
        lock();
        let v = match unsafe { ENGINE.as_mut() } {
            Some(eng) => eng.evaluate(unsafe { &*ctx }),
            None => VERDICT_DROP,
        };
        unlock();
        v
    }

    extern "C" fn engine_control(op: u32, arg: *mut u8) -> i64 {
        if arg.is_null() {
            return EINVAL;
        }
        if op == OP_PERSIST {
            return persist_op(arg);
        }
        lock();
        let rc = engine_control_locked(op, arg);
        unlock();
        rc
    }

    /// Persistence performs VFS I/O, so it must not run under the engine
    /// lock (the same lock the packet path takes): prepare under lock,
    /// write unlocked, commit under lock.
    fn persist_op(arg: *mut u8) -> i64 {
        if rd_u32_from(arg, 0) != 1 || (rd_u32_from(arg, 4) as usize) < 16 {
            return EINVAL;
        }
        lock();
        let prepared = match unsafe { ENGINE.as_mut() } {
            Some(e) => Some(e.persist_prepare()),
            None => None,
        };
        unlock();
        let Some(prepared) = prepared else { return ENOSYS };
        let Ok((slot, text, src_gen)) = prepared else { return EINVAL };
        let path: &[u8] = if slot == 0 { POLICY_A } else { POLICY_B };
        let n = unsafe {
            vg_vfs_write(path.as_ptr(), path.len() as u32, text.as_ptr(), text.len() as u32)
        };
        if n != text.len() as i64 {
            return EIO;
        }
        lock();
        let rc = match unsafe { ENGINE.as_mut() } {
            Some(e) => {
                e.persist_commit(slot, &text, src_gen);
                let gen = e.store.snapshot().generation;
                unsafe {
                    core::ptr::copy_nonoverlapping(gen.to_le_bytes().as_ptr(), arg.add(8), 8);
                }
                16
            }
            None => ENOSYS,
        };
        unlock();
        rc
    }

    fn engine_control_locked(op: u32, arg: *mut u8) -> i64 {
        let Some(eng) = (unsafe { ENGINE.as_mut() }) else {
            return ENOSYS;
        };
        if rd_u32_from(arg, 0) != 1 {
            return EINVAL;
        }
        if op == OP_SHELL_TEXT {
            // Intercept `save` so it actually persists on target.
            let cap = rd_u32_from(arg, 4) as usize;
            if cap >= 12 {
                let tlen = (rd_u32_from(arg, 8) as usize).min(cap - 12);
                let text = unsafe { core::slice::from_raw_parts(arg.add(12), tlen) };
                if let Ok(s) = core::str::from_utf8(text) {
                    if s.trim() == "save" || s.trim() == "persist" {
                        let Ok((slot, ptext, src_gen)) = eng.persist_prepare() else {
                            return EINVAL;
                        };
                        let path: &[u8] = if slot == 0 { POLICY_A } else { POLICY_B };
                        let n = unsafe {
                            vg_vfs_write(
                                path.as_ptr(),
                                path.len() as u32,
                                ptext.as_ptr(),
                                ptext.len() as u32,
                            )
                        };
                        if n != ptext.len() as i64 {
                            return EIO;
                        }
                        eng.persist_commit(slot, &ptext, src_gen);
                        let resp = b"voidgate: saved\n";
                        let out = unsafe { core::slice::from_raw_parts_mut(arg.add(12), cap - 12) };
                        let m = resp.len().min(out.len());
                        out[..m].copy_from_slice(&resp[..m]);
                        return m as i64;
                    }
                }
            }
        }
        let len = rd_u32_from(arg, 4) as usize;
        if len < 8 || len > 65536 {
            return EINVAL;
        }
        let buf = unsafe { core::slice::from_raw_parts_mut(arg, len) };
        control_op(eng, op, buf)
    }

    fn rd_u32_from(arg: *mut u8, off: usize) -> u32 {
        let b = unsafe { core::slice::from_raw_parts(arg.add(off), 4) };
        u32::from_le_bytes(b.try_into().unwrap())
    }

    extern "C" fn engine_get_stats(out: *mut u8) -> i64 {
        if out.is_null() {
            return EINVAL;
        }
        lock();
        let rc = match unsafe { ENGINE.as_ref() } {
            Some(eng) => {
                let mut st = VoidgateStats::default();
                eng.fill_stats(&mut st);
                let buf = unsafe { core::slice::from_raw_parts_mut(out, 48) };
                buf[0..4].copy_from_slice(&st.version.to_le_bytes());
                buf[4..8].copy_from_slice(&st.struct_len.to_le_bytes());
                buf[8..12].copy_from_slice(&st.enabled.to_le_bytes());
                buf[12..16].copy_from_slice(&st.rule_count.to_le_bytes());
                buf[16..24].copy_from_slice(&st.dropped_in.to_le_bytes());
                buf[24..32].copy_from_slice(&st.dropped_out.to_le_bytes());
                buf[32..36].copy_from_slice(&st.flows.to_le_bytes());
                buf[36..40].copy_from_slice(&0u32.to_le_bytes());
                buf[40..48].copy_from_slice(&st.generation.to_le_bytes());
                0
            }
            None => ENOSYS,
        };
        unlock();
        rc
    }

    static OPS: voidgate_abi::VoidgateOps = voidgate_abi::VoidgateOps {
        abi_major: voidgate_abi::SVC_ABI_MAJOR,
        abi_minor: 0,
        evaluate: Some(engine_evaluate),
        control: Some(engine_control),
        get_stats: Some(engine_get_stats),
    };

    fn read_file(path: &[u8]) -> Option<String> {
        let size = unsafe { vg_vfs_file_size(path.as_ptr(), path.len() as u32) };
        if size <= 0 || size > 16384 {
            return None;
        }
        let mut buf = alloc::vec![0u8; size as usize];
        let n = unsafe { vg_vfs_read(path.as_ptr(), path.len() as u32, buf.as_mut_ptr(), buf.len() as u32) };
        if n != size {
            return None;
        }
        String::from_utf8(buf).ok()
    }

    #[no_mangle]
    pub extern "C" fn apsvc_init() -> i32 {
        // D.1: the evaluator self-test battery must pass before READY.
        if !vg_core::self_test_battery() {
            return -1;
        }
        let a = read_file(POLICY_A);
        let b = read_file(POLICY_B);
        let mut eng = Engine::load_slots(a.as_deref(), b.as_deref());

        // Profiles are signed data files: verify each with AegisDetect
        // (domain-separated) before it can ever be applied. A file that
        // exists but fails verification is poisoned by name, never
        // silently replaced by the built-in copy.
        for name in PROFILE_NAMES {
            let path = alloc::format!("/System/Services/Voidgate/profiles/{name}.rules");
            let Some(text) = read_file(path.as_bytes()) else { continue };
            let verified = unsafe {
                vg_verify_control_file(
                    path.as_ptr(),
                    path.len() as u32,
                    PROFILE_DOMAIN.as_ptr(),
                    PROFILE_DOMAIN.len() as u32,
                    text.as_ptr(),
                    text.len() as u32,
                )
            } == 1;
            if !verified {
                eng.mark_profile_error(name);
                audit("voidgate:profile-verify-failed");
                continue;
            }
            match vg_persist::decode(&text) {
                Ok(d) => eng.install_profile(name, d.snapshot),
                Err(_) => {
                    eng.mark_profile_error(name);
                    audit("voidgate:profile-decode-failed");
                }
            }
        }
        if eng.policy_slots_missing() {
            audit("voidgate:policy-fallback");
            // Fallback chain §23.4: signed desktop profile, then seed.
            if eng.set_profile("desktop").is_ok() {
                audit("voidgate:desktop-profile");
            }
        } else {
            audit("voidgate:policy-loaded");
        }

        unsafe { ENGINE = Some(eng) };
        let name = NAME.as_bytes();
        let rc = unsafe {
            svc_register(
                name.as_ptr(),
                name.len() as u32,
                &OPS as *const _ as *const core::ffi::c_void,
                voidgate_abi::SVC_ABI_MAJOR,
            )
        };
        if rc <= 0 {
            unsafe { ENGINE = None };
            return -1;
        }
        HANDLE.store(rc, Ordering::SeqCst);
        if unsafe { svc_set_voidgate_ready() } != 0 {
            let _ = unsafe { svc_unregister(rc) };
            unsafe { ENGINE = None };
            return -1;
        }
        0
    }

    #[no_mangle]
    pub extern "C" fn apsvc_fini() -> i32 {
        let h = HANDLE.load(Ordering::SeqCst);
        if h > 0 {
            let _ = unsafe { svc_unregister(h) };
            HANDLE.store(0, Ordering::SeqCst);
        }
        lock();
        unsafe { ENGINE = None };
        unlock();
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vg_policy::PROTO_TCP;
    use voidgate_abi::{HOOK_LOCAL_IN, HOOK_LOCAL_OUT, SVC_NONE, VERDICT_ALLOW, VERDICT_DROP};

    fn in_tcp(src_port: u16, dst_port: u16, flags: u8) -> PacketCtx {
        let mut c = PacketCtx::new(HOOK_LOCAL_IN);
        c.proto = PROTO_TCP;
        c.src_ip = [203, 0, 113, 9];
        c.dst_ip = [10, 0, 0, 2];
        c.src_port = src_port;
        c.dst_port = dst_port;
        c.tcp_flags = flags;
        c.tick = 1000;
        c
    }
    fn out_tcp(dst_port: u16, flags: u8) -> PacketCtx {
        let mut c = PacketCtx::new(HOOK_LOCAL_OUT);
        c.proto = PROTO_TCP;
        c.src_ip = [10, 0, 0, 2];
        c.dst_ip = [93, 184, 216, 34];
        c.src_port = 50000;
        c.dst_port = dst_port;
        c.tcp_flags = flags;
        c.tick = 1000;
        c
    }

    #[test]
    fn desktop_seed_drops_inbound_allows_established() {
        let mut eng = Engine::load_slots(None, None);
        assert_eq!(eng.snapshot().profile, "desktop");
        assert_eq!(eng.evaluate(&in_tcp(51000, 22, 0x02)), VERDICT_DROP);
        assert_eq!(eng.evaluate(&out_tcp(443, 0x02)), VERDICT_ALLOW);
        let mut synack = in_tcp(443, 50000, 0x12);
        synack.src_ip = [93, 184, 216, 34];
        synack.dst_ip = [10, 0, 0, 2];
        assert_eq!(eng.evaluate(&synack), VERDICT_ALLOW, "established must bypass inbound default");
    }

    #[test]
    fn lockdown_dns_service_tag() {
        let mut eng = Engine::load_slots(None, None);
        eng.set_profile("lockdown").unwrap();
        let mut dns = PacketCtx::new(HOOK_LOCAL_OUT);
        dns.proto = PROTO_UDP;
        dns.src_ip = [10, 0, 0, 2];
        dns.dst_ip = [1, 1, 1, 1];
        dns.dst_port = 53;
        dns.service = SVC_DNS;
        dns.tick = 10;
        assert_eq!(eng.evaluate(&dns), VERDICT_ALLOW);
        let mut app53 = dns;
        app53.service = SVC_NONE;
        app53.tick = 20;
        assert_eq!(eng.evaluate(&app53), VERDICT_DROP);
    }

    #[test]
    fn persist_roundtrip_via_slots() {
        let mut eng = Engine::load_slots(None, None);
        eng.set_profile("lockdown").unwrap();
        let (slot, text, gen) = eng.persist_prepare().unwrap();
        assert_eq!(slot, 0);
        eng.persist_commit(slot, &text, gen);
        let mut loaded = Engine::load_slots(Some(&text), None);
        assert_eq!(loaded.snapshot().profile, "lockdown");
        assert!(!loaded.snapshot().default_out_drop == false);
        // Second persist writes the other slot with chain link.
        let (slot2, text2, gen2) = loaded.persist_prepare().unwrap();
        assert_eq!(slot2, 1);
        loaded.persist_commit(slot2, &text2, gen2);
        let again = Engine::load_slots(Some(&text), Some(&text2));
        assert_eq!(again.snapshot().profile, "lockdown");
    }

    #[test]
    fn control_stats_and_shell() {
        let mut eng = Engine::load_slots(None, None);
        let mut buf = alloc::vec![0u8; 256];
        wr_u32(&mut buf, 0, 1);
        wr_u32(&mut buf, 4, 256);
        assert!(control_op(&mut eng, OP_GET_STATS, &mut buf) >= 0);
        assert_eq!(rd_u32(&buf, 8 + 8), 1, "stats.enabled");
        let out = eng.shell_text("status");
        assert!(out.contains("READY"), "{out}");
        let out = eng.shell_text("rules");
        assert!(out.contains("ping-in"), "{out}");
    }

    #[test]
    fn control_op_rejects_short_declared_lengths() {
        let mut eng = Engine::load_slots(None, None);
        // Header declares an empty payload: every op must return EINVAL
        // instead of slicing buf[8..cap] with cap < 8.
        for op in [OP_SET_PROFILE, OP_ADD_RULE, OP_LIST_RULES, OP_PERSIST] {
            let mut buf = alloc::vec![0u8; 8];
            wr_u32(&mut buf, 0, 1);
            wr_u32(&mut buf, 4, 0);
            assert_eq!(control_op(&mut eng, op, &mut buf), EINVAL, "op {op}");
        }
        // 8-byte buffer with a consistent declared length: ops whose
        // reply is written at offset 8..16 must still refuse.
        for op in [OP_ADD_RULE, OP_PERSIST] {
            let mut buf = alloc::vec![0u8; 8];
            wr_u32(&mut buf, 0, 1);
            wr_u32(&mut buf, 4, 8);
            assert_eq!(control_op(&mut eng, op, &mut buf), EINVAL, "op {op}");
        }
    }

    #[test]
    fn add_and_delete_rule_via_text() {
        let mut eng = Engine::load_slots(None, None);
        let payload = "rule.7.chain=input\nrule.7.enabled=1\nrule.7.action=allow\nrule.7.log=0\nrule.7.proto=tcp\nrule.7.src=any\nrule.7.dst=any\nrule.7.sport=any\nrule.7.dport=22\nrule.7.tcpflags=0/0\nrule.7.icmp=255/255\nrule.7.state=any\nrule.7.owner=any\nrule.7.iface=any\nrule.7.len=0-0\nrule.7.label=ssh-in\n";
        let id = eng.add_rule_text(payload).unwrap();
        assert!(eng.snapshot().rules.iter().any(|r| r.id == id && r.label == "ssh-in"));
        // New ship: inbound-new SSH now allowed by user rule before default? Note src/dst ports: dport 22.
        let mut c = in_tcp(51000, 22, 0x02);
        c.tick = 5000;
        assert_eq!(eng.test_packet(&c).0, VERDICT_ALLOW);
        eng.delete_rule(id).unwrap();
        assert!(!eng.snapshot().rules.iter().any(|r| r.id == id));
    }

    #[test]
    fn martian_and_bootstrap_hooks() {
        let mut eng = Engine::load_slots(None, None);
        let mut boot = PacketCtx::new(HOOK_BOOTSTRAP);
        boot.proto = PROTO_UDP;
        boot.tick = 1;
        assert_eq!(eng.evaluate(&boot), VERDICT_ALLOW);
        let mut mart = in_tcp(40000, 53, 0);
        mart.proto = PROTO_UDP;
        mart.src_ip = [127, 0, 0, 1];
        assert_eq!(eng.evaluate(&mart), VERDICT_DROP);
    }

    #[test]
    fn builtin_profiles_encode_decode() {
        for name in ["desktop", "server", "lockdown", "developer", "off"] {
            let snap = builtin_profile(name).unwrap();
            let text = vg_persist::encode(&snap, vg_persist::GENESIS_PREV_HEX).unwrap();
            let dec = vg_persist::decode(&text).unwrap();
            assert_eq!(dec.snapshot.profile, name, "{name}");
            assert_eq!(dec.snapshot.rules.len(), snap.rules.len(), "{name}");
        }
    }
}
