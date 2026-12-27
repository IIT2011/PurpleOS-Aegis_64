//! Complete Built-in VoidGate Stateful Firewall, IPv6 Conntrack, Fragment
//! Reassembler, Anti-DoH / TLS-SNI Guard, AegisFS Persistence & Prompt Queue.
//!
//! Activates automatically at boot when no external signed `.apsvc` VoidGate
//! module overrides `voidgate.core`, closing all 4 security gaps:
//! 1. Full IPv6 stateful conntrack + IPv4 fragment reassembly & anti-evasion
//! 2. Anti-DoH / DoT guard + TLS SNI domain filter
//! 3. CRC32-verified AegisFS persistence (`/System/Configuration/voidgate.conf`)
//! 4. Interactive frosted desktop Allow / Always Allow / Deny prompt queue

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use crate::kernel::sys_services::{
    PacketCtx, VoidgateOps, VoidgateStats, HOOK_ARP, HOOK_BOOTSTRAP, HOOK_LOCAL_IN,
    HOOK_LOCAL_OUT, HOOK_POSTROUTE, SVC_ABI_MAJOR, SVC_DHCP, SVC_DNS, VERDICT_ALLOW,
    VERDICT_DROP, VERDICT_PROMPT, VG_OP_ADD_RULE, VG_OP_CONNTRACK,
    VG_OP_DEL_RULE, VG_OP_FLUSH, VG_OP_GET_LOG, VG_OP_GET_POLICY, VG_OP_GET_STATS,
    VG_OP_LIST_RULES, VG_OP_LOG_CONSUME, VG_OP_PERSIST, VG_OP_PROMPT_OP,
    VG_OP_SET_DEFAULTS, VG_OP_SET_PROFILE, VG_OP_SHELL_TEXT, VG_OP_TEST_PACKET,
};
use crate::sync::Spinlock;

const CONNTRACK_CAP: usize = 256;
const CONNTRACK6_CAP: usize = 128;
const RULES_CAP: usize = 64;
const LOG_RING_CAP: usize = 64;
const APP_POLICY_CAP: usize = 32;
const FRAG_SLOTS: usize = 16;
const FRAG_MAX_LEN: usize = 4096;
const FRAG_TIMEOUT_TICKS: u64 = 15 * 100; // 15s @ 100Hz
const CONNTRACK_IDLE_TICKS: u64 = 120 * 100; // 120s @ 100Hz
const CONFIG_DIR: &str = "/System/Configuration";
const CONFIG_PATH: &str = "/System/Configuration/voidgate.conf";

/// Well-known public DoH/DoT resolvers (blocked on 443/853 when `strict_dns` is on).
const KNOWN_DOH_V4: &[[u8; 4]] = &[
    [1, 1, 1, 1],
    [1, 0, 0, 1],
    [8, 8, 8, 8],
    [8, 8, 4, 4],
    [9, 9, 9, 9],
    [149, 112, 112, 112],
    [94, 140, 14, 14],
    [94, 140, 15, 15],
    [208, 67, 222, 222],
    [208, 67, 220, 220],
];

const KNOWN_DOH_V6: &[[u8; 16]] = &[
    [0x26, 0x06, 0x47, 0x00, 0x47, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0x11, 0x11], // Cloudflare
    [0x20, 0x01, 0x48, 0x60, 0x48, 0x60, 0, 0, 0, 0, 0, 0, 0, 0, 0x88, 0x88], // Google
    [0x26, 0x20, 0x00, 0xfe, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xfe],          // Quad9
];

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Profile {
    Desktop = 0,
    Public = 1,
    Lockdown = 2,
    Permissive = 3,
}

impl Profile {
    fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Public,
            2 => Self::Lockdown,
            3 => Self::Permissive,
            _ => Self::Desktop,
        }
    }

    fn from_name(s: &str) -> Option<Self> {
        match s {
            "desktop" => Some(Self::Desktop),
            "public" => Some(Self::Public),
            "lockdown" => Some(Self::Lockdown),
            "permissive" => Some(Self::Permissive),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Public => "public",
            Self::Lockdown => "lockdown",
            Self::Permissive => "permissive",
        }
    }
}

#[derive(Clone, Copy)]
struct FlowEntry {
    in_use: bool,
    proto: u8,
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    src_port: u16,
    dst_port: u16,
    packets: u64,
    bytes: u64,
    last_tick: u64,
    established: bool,
}

impl FlowEntry {
    const EMPTY: Self = Self {
        in_use: false,
        proto: 0,
        src_ip: [0; 4],
        dst_ip: [0; 4],
        src_port: 0,
        dst_port: 0,
        packets: 0,
        bytes: 0,
        last_tick: 0,
        established: false,
    };
}

#[derive(Clone, Copy)]
struct Flow6Entry {
    in_use: bool,
    proto: u8,
    src_ip: [u8; 16],
    dst_ip: [u8; 16],
    src_port: u16,
    dst_port: u16,
    packets: u64,
    bytes: u64,
    last_tick: u64,
    established: bool,
}

impl Flow6Entry {
    const EMPTY: Self = Self {
        in_use: false,
        proto: 0,
        src_ip: [0; 16],
        dst_ip: [0; 16],
        src_port: 0,
        dst_port: 0,
        packets: 0,
        bytes: 0,
        last_tick: 0,
        established: false,
    };
}

#[derive(Clone, Copy)]
struct RuleEntry {
    id: u32,
    hook: u32,
    proto: u8,
    dst_port: u16,
    verdict: u32,
    hits: u64,
}

#[derive(Clone)]
struct AppPolicyEntry {
    hash1: u64,
    hash2: u64,
    allow: bool,
    once_only: bool,
    label: String,
}

#[derive(Clone, Copy)]
struct LogEntry {
    tick: u64,
    hook: u32,
    verdict: u32,
    proto: u8,
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    src_port: u16,
    dst_port: u16,
    pkt_len: u32,
    owner_pid: u32,
}

/// Live interactive prompt shown in the frosted compositor modal.
#[derive(Clone)]
pub struct PendingPrompt {
    pub id: u32,
    pub hash1: u64,
    pub hash2: u64,
    pub app_name: String,
    pub dst_ip: [u8; 4],
    pub dst_port: u16,
    pub proto: u8,
    pub tick: u64,
}

struct FragSlot {
    in_use: bool,
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    id: u16,
    proto: u8,
    last_tick: u64,
    total_len: Option<usize>,
    received_bytes: usize,
    buf: Vec<u8>,
    ranges: Vec<(usize, usize)>,
}

impl FragSlot {
    fn new() -> Self {
        Self {
            in_use: false,
            src_ip: [0; 4],
            dst_ip: [0; 4],
            id: 0,
            proto: 0,
            last_tick: 0,
            total_len: None,
            received_bytes: 0,
            buf: Vec::new(),
            ranges: Vec::new(),
        }
    }
}

struct TokenBucket {
    tokens: u32,
    cap: u32,
    refill_per_sec: u32,
    last_tick: u64,
}

impl TokenBucket {
    const fn new(cap: u32, refill_per_sec: u32) -> Self {
        Self { tokens: cap, cap, refill_per_sec, last_tick: 0 }
    }

    fn take(&mut self, now: u64) -> bool {
        let elapsed = now.saturating_sub(self.last_tick);
        if elapsed >= 10 {
            let add = ((elapsed * self.refill_per_sec as u64) / 100) as u32;
            self.tokens = self.tokens.saturating_add(add).min(self.cap);
            self.last_tick = now;
        }
        if self.tokens > 0 {
            self.tokens -= 1;
            true
        } else {
            false
        }
    }
}

struct VoidgateState {
    enabled: bool,
    profile: Profile,
    default_in: u32,
    default_out: u32,
    strict_dns: bool,
    prompt_mode: bool,
    next_rule_id: u32,
    next_prompt_id: u32,
    dropped_in: u64,
    dropped_out: u64,
    allowed_total: u64,
    dns_blocked: u64,
    frags_dropped: u64,
    flows: [FlowEntry; CONNTRACK_CAP],
    flows6: [Flow6Entry; CONNTRACK6_CAP],
    rules: Vec<RuleEntry>,
    app_policies: Vec<AppPolicyEntry>,
    dns_blocklist: Vec<String>,
    dns_filter_enabled: bool,
    pending_prompts: Vec<PendingPrompt>,
    logs: Vec<LogEntry>,
    syn_bucket: TokenBucket,
    icmp_bucket: TokenBucket,
    arp_bucket: TokenBucket,
}

impl VoidgateState {
    const fn new() -> Self {
        Self {
            enabled: true,
            profile: Profile::Desktop,
            default_in: VERDICT_DROP,
            default_out: VERDICT_ALLOW,
            strict_dns: true,
            prompt_mode: false,
            next_rule_id: 1,
            next_prompt_id: 1,
            dropped_in: 0,
            dropped_out: 0,
            allowed_total: 0,
            dns_blocked: 0,
            frags_dropped: 0,
            flows: [FlowEntry::EMPTY; CONNTRACK_CAP],
            flows6: [Flow6Entry::EMPTY; CONNTRACK6_CAP],
            rules: Vec::new(),
            app_policies: Vec::new(),
            dns_blocklist: Vec::new(),
            dns_filter_enabled: true,
            pending_prompts: Vec::new(),
            logs: Vec::new(),
            syn_bucket: TokenBucket::new(128, 64),
            icmp_bucket: TokenBucket::new(64, 32),
            arp_bucket: TokenBucket::new(64, 32),
        }
    }

    fn set_profile(&mut self, p: Profile) {
        self.profile = p;
        match p {
            Profile::Desktop | Profile::Public => {
                self.default_in = VERDICT_DROP;
                self.default_out = VERDICT_ALLOW;
            }
            Profile::Lockdown => {
                self.default_in = VERDICT_DROP;
                self.default_out = VERDICT_DROP;
            }
            Profile::Permissive => {
                self.default_in = VERDICT_ALLOW;
                self.default_out = VERDICT_ALLOW;
            }
        }
    }

    fn active_flow_count(&self) -> u32 {
        let v4 = self.flows.iter().filter(|f| f.in_use).count();
        let v6 = self.flows6.iter().filter(|f| f.in_use).count();
        (v4 + v6) as u32
    }

    fn conntrack_match_or_insert(&mut self, ctx: &PacketCtx, create: bool) -> bool {
        let now = ctx.tick;
        let mut free_slot: Option<usize> = None;
        let mut oldest_slot: usize = 0;
        let mut oldest_tick: u64 = u64::MAX;

        for (i, f) in self.flows.iter_mut().enumerate() {
            if f.in_use && now.saturating_sub(f.last_tick) > CONNTRACK_IDLE_TICKS {
                f.in_use = false;
            }
            if !f.in_use {
                if free_slot.is_none() { free_slot = Some(i); }
                continue;
            }
            if f.last_tick < oldest_tick {
                oldest_tick = f.last_tick;
                oldest_slot = i;
            }
            let fwd = f.proto == ctx.proto && f.src_ip == ctx.src_ip && f.dst_ip == ctx.dst_ip
                && f.src_port == ctx.src_port && f.dst_port == ctx.dst_port;
            let rev = f.proto == ctx.proto && f.src_ip == ctx.dst_ip && f.dst_ip == ctx.src_ip
                && f.src_port == ctx.dst_port && f.dst_port == ctx.src_port;
            if fwd || rev {
                f.packets = f.packets.saturating_add(1);
                f.bytes = f.bytes.saturating_add(ctx.pkt_len as u64);
                f.last_tick = now;
                if rev { f.established = true; }
                return true;
            }
        }

        if create {
            let idx = free_slot.unwrap_or(oldest_slot);
            self.flows[idx] = FlowEntry {
                in_use: true,
                proto: ctx.proto,
                src_ip: ctx.src_ip,
                dst_ip: ctx.dst_ip,
                src_port: ctx.src_port,
                dst_port: ctx.dst_port,
                packets: 1,
                bytes: ctx.pkt_len as u64,
                last_tick: now,
                established: false,
            };
        }
        false
    }

    fn conntrack6_match_or_insert(
        &mut self,
        proto: u8,
        src_ip: [u8; 16],
        dst_ip: [u8; 16],
        src_port: u16,
        dst_port: u16,
        pkt_len: u32,
        now: u64,
        create: bool,
    ) -> bool {
        let mut free_slot: Option<usize> = None;
        let mut oldest_slot: usize = 0;
        let mut oldest_tick: u64 = u64::MAX;

        for (i, f) in self.flows6.iter_mut().enumerate() {
            if f.in_use && now.saturating_sub(f.last_tick) > CONNTRACK_IDLE_TICKS {
                f.in_use = false;
            }
            if !f.in_use {
                if free_slot.is_none() { free_slot = Some(i); }
                continue;
            }
            if f.last_tick < oldest_tick {
                oldest_tick = f.last_tick;
                oldest_slot = i;
            }
            let fwd = f.proto == proto && f.src_ip == src_ip && f.dst_ip == dst_ip
                && f.src_port == src_port && f.dst_port == dst_port;
            let rev = f.proto == proto && f.src_ip == dst_ip && f.dst_ip == src_ip
                && f.src_port == dst_port && f.dst_port == src_port;
            if fwd || rev {
                f.packets = f.packets.saturating_add(1);
                f.bytes = f.bytes.saturating_add(pkt_len as u64);
                f.last_tick = now;
                if rev { f.established = true; }
                return true;
            }
        }

        if create {
            let idx = free_slot.unwrap_or(oldest_slot);
            self.flows6[idx] = Flow6Entry {
                in_use: true,
                proto,
                src_ip,
                dst_ip,
                src_port,
                dst_port,
                packets: 1,
                bytes: pkt_len as u64,
                last_tick: now,
                established: false,
            };
        }
        false
    }

    fn record_log(&mut self, ctx: &PacketCtx, verdict: u32) {
        if self.logs.len() >= LOG_RING_CAP {
            self.logs.remove(0);
        }
        self.logs.push(LogEntry {
            tick: ctx.tick,
            hook: ctx.hook,
            verdict,
            proto: ctx.proto,
            src_ip: ctx.src_ip,
            dst_ip: ctx.dst_ip,
            src_port: ctx.src_port,
            dst_port: ctx.dst_port,
            pkt_len: ctx.pkt_len,
            owner_pid: ctx.owner_pid,
        });
    }

    fn serialize_config(&self) -> String {
        let mut body = String::new();
        body.push_str("# VoidGate Persistent Policy v1\n");
        body.push_str(&format!("profile={}\n", self.profile.name()));
        body.push_str(&format!("enabled={}\n", if self.enabled { 1 } else { 0 }));
        body.push_str(&format!("strict_dns={}\n", if self.strict_dns { 1 } else { 0 }));
        body.push_str(&format!("prompt_mode={}\n", if self.prompt_mode { 1 } else { 0 }));
        for r in &self.rules {
            body.push_str(&format!("rule={},{},{},{}\n", r.hook, r.proto, r.dst_port, r.verdict));
        }
        for d in &self.dns_blocklist {
            body.push_str(&format!("dns_block={}\n", d));
        }
        for ap in &self.app_policies {
            if !ap.once_only {
                body.push_str(&format!(
                    "app={:016x},{:016x},{},{}\n",
                    ap.hash1,
                    ap.hash2,
                    if ap.allow { 1 } else { 0 },
                    ap.label
                ));
            }
        }
        let crc = crc32(body.as_bytes());
        body.push_str(&format!("crc32={:08x}\n", crc));
        body
    }

    fn apply_config_text(&mut self, text: &str) -> bool {
        let Some(crc_pos) = text.rfind("crc32=") else { return false };
        let body = &text[..crc_pos];
        let crc_line = text[crc_pos + 6..].trim();
        let Ok(expected) = u32::from_str_radix(crc_line, 16) else { return false };
        if crc32(body.as_bytes()) != expected {
            return false;
        }
        self.rules.clear();
        self.dns_blocklist.clear();
        self.app_policies.clear();
        self.next_rule_id = 1;

        for line in body.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') { continue; }
            let Some((k, v)) = line.split_once('=') else { continue };
            match k {
                "profile" => if let Some(p) = Profile::from_name(v) { self.set_profile(p); },
                "enabled" => self.enabled = v != "0",
                "strict_dns" => self.strict_dns = v != "0",
                "prompt_mode" => self.prompt_mode = v == "1",
                "dns_block" => {
                    let d = v.trim().trim_end_matches('.').to_ascii_lowercase();
                    if !d.is_empty() && !self.dns_blocklist.iter().any(|x| x == &d) {
                        self.dns_blocklist.push(d);
                    }
                }
                "rule" => {
                    let parts: Vec<&str> = v.split(',').collect();
                    if parts.len() == 4 && self.rules.len() < RULES_CAP {
                        if let (Ok(hook), Ok(proto), Ok(port), Ok(verdict)) = (
                            parts[0].parse::<u32>(),
                            parts[1].parse::<u8>(),
                            parts[2].parse::<u16>(),
                            parts[3].parse::<u32>(),
                        ) {
                            let id = self.next_rule_id;
                            self.next_rule_id = self.next_rule_id.wrapping_add(1).max(1);
                            self.rules.push(RuleEntry { id, hook, proto, dst_port: port, verdict, hits: 0 });
                        }
                    }
                }
                "app" => {
                    let parts: Vec<&str> = v.splitn(4, ',').collect();
                    if parts.len() == 4 && self.app_policies.len() < APP_POLICY_CAP {
                        if let (Ok(h1), Ok(h2)) = (
                            u64::from_str_radix(parts[0], 16),
                            u64::from_str_radix(parts[1], 16),
                        ) {
                            self.app_policies.push(AppPolicyEntry {
                                hash1: h1,
                                hash2: h2,
                                allow: parts[2] == "1",
                                once_only: false,
                                label: parts[3].to_string(),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        true
    }

    fn evaluate(&mut self, ctx: &PacketCtx) -> u32 {
        if !self.enabled {
            self.allowed_total = self.allowed_total.saturating_add(1);
            return VERDICT_ALLOW;
        }

        if ctx.src_ip[0] == 127 && ctx.dst_ip[0] == 127 {
            self.allowed_total = self.allowed_total.saturating_add(1);
            return VERDICT_ALLOW;
        }

        if ctx.hook == HOOK_ARP {
            if self.arp_bucket.take(ctx.tick) { return VERDICT_ALLOW; }
            self.dropped_in = self.dropped_in.saturating_add(1);
            return VERDICT_DROP;
        }

        if ctx.hook == HOOK_POSTROUTE {
            if ctx.dst_ip == [255, 255, 255, 255] && !(ctx.proto == 17 && ctx.dst_port == 67) {
                self.dropped_out = self.dropped_out.saturating_add(1);
                return VERDICT_DROP;
            }
            return VERDICT_ALLOW;
        }

        if ctx.hook == HOOK_BOOTSTRAP {
            return if ctx.service == SVC_DHCP || ctx.service == SVC_DNS { VERDICT_ALLOW } else { VERDICT_DROP };
        }

        // Anti-DoH / DoT guard on outbound traffic when `strict_dns` is enabled.
        if self.strict_dns && ctx.hook == HOOK_LOCAL_OUT && (ctx.dst_port == 443 || ctx.dst_port == 853) {
            if KNOWN_DOH_V4.iter().any(|ip| *ip == ctx.dst_ip) {
                self.dropped_out = self.dropped_out.saturating_add(1);
                self.dns_blocked = self.dns_blocked.saturating_add(1);
                self.record_log(ctx, VERDICT_DROP);
                return VERDICT_DROP;
            }
        }

        // Inbound SYN / ICMP flood token buckets.
        if ctx.hook == HOOK_LOCAL_IN {
            if ctx.proto == 6 && (ctx.tcp_flags & 0x02) != 0 && (ctx.tcp_flags & 0x10) == 0 {
                if !self.syn_bucket.take(ctx.tick) {
                    self.dropped_in = self.dropped_in.saturating_add(1);
                    self.record_log(ctx, VERDICT_DROP);
                    return VERDICT_DROP;
                }
            }
            if ctx.proto == 1 && !self.icmp_bucket.take(ctx.tick) {
                self.dropped_in = self.dropped_in.saturating_add(1);
                return VERDICT_DROP;
            }
        }

        // Stateful conntrack fast path.
        if self.conntrack_match_or_insert(ctx, false) {
            self.allowed_total = self.allowed_total.saturating_add(1);
            return VERDICT_ALLOW;
        }

        // Per-app identity policy + optional interactive desktop prompt.
        if ctx.hook == HOOK_LOCAL_OUT && ctx.has_app != 0 {
            if let Some(pos) = self.app_policies.iter().position(|ap| {
                ap.hash1 == ctx.owner_app_hash && ap.hash2 == ctx.owner_app_hash2
            }) {
                let allow = self.app_policies[pos].allow;
                if self.app_policies[pos].once_only {
                    self.app_policies.remove(pos);
                }
                if allow {
                    self.conntrack_match_or_insert(ctx, true);
                    self.allowed_total = self.allowed_total.saturating_add(1);
                    return VERDICT_ALLOW;
                } else {
                    self.dropped_out = self.dropped_out.saturating_add(1);
                    self.record_log(ctx, VERDICT_DROP);
                    return VERDICT_DROP;
                }
            } else if self.prompt_mode && ctx.dst_port != 53 && ctx.dst_port != 67 {
                // Enqueue an interactive desktop prompt for this unknown app (deduplicated).
                let already = self.pending_prompts.iter().any(|p| {
                    p.hash1 == ctx.owner_app_hash && p.hash2 == ctx.owner_app_hash2
                });
                if !already && self.pending_prompts.len() < 8 {
                    let id = self.next_prompt_id;
                    self.next_prompt_id = self.next_prompt_id.wrapping_add(1).max(1);
                    self.pending_prompts.push(PendingPrompt {
                        id,
                        hash1: ctx.owner_app_hash,
                        hash2: ctx.owner_app_hash2,
                        app_name: format!("App #{}", ctx.owner_pid),
                        dst_ip: ctx.dst_ip,
                        dst_port: ctx.dst_port,
                        proto: ctx.proto,
                        tick: ctx.tick,
                    });
                }
                self.dropped_out = self.dropped_out.saturating_add(1);
                return VERDICT_PROMPT;
            }
        }

        // Explicit first-match rules.
        for r in &mut self.rules {
            if r.hook != ctx.hook { continue; }
            if r.proto != 0 && r.proto != ctx.proto { continue; }
            if r.dst_port != 0 && r.dst_port != ctx.dst_port { continue; }
            r.hits = r.hits.saturating_add(1);
            let v = r.verdict;
            if v == VERDICT_ALLOW {
                self.conntrack_match_or_insert(ctx, true);
                self.allowed_total = self.allowed_total.saturating_add(1);
            } else {
                if ctx.hook == HOOK_LOCAL_IN { self.dropped_in = self.dropped_in.saturating_add(1); }
                else { self.dropped_out = self.dropped_out.saturating_add(1); }
                self.record_log(ctx, v);
            }
            return v;
        }

        if self.profile == Profile::Lockdown
            && ctx.hook == HOOK_LOCAL_OUT
            && (ctx.service == SVC_DHCP || ctx.service == SVC_DNS || ctx.dst_port == 53 || ctx.dst_port == 67)
        {
            self.conntrack_match_or_insert(ctx, true);
            self.allowed_total = self.allowed_total.saturating_add(1);
            return VERDICT_ALLOW;
        }

        let verdict = if ctx.hook == HOOK_LOCAL_IN { self.default_in } else { self.default_out };
        if verdict == VERDICT_ALLOW {
            self.conntrack_match_or_insert(ctx, true);
            self.allowed_total = self.allowed_total.saturating_add(1);
        } else {
            if ctx.hook == HOOK_LOCAL_IN { self.dropped_in = self.dropped_in.saturating_add(1); }
            else { self.dropped_out = self.dropped_out.saturating_add(1); }
            self.record_log(ctx, verdict);
        }
        verdict
    }
}

static STATE: Spinlock<VoidgateState> = Spinlock::new(VoidgateState::new());
static FRAG_TABLE: Spinlock<Vec<FragSlot>> = Spinlock::new(Vec::new());

fn crc32(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Persist current VoidGate rules, profile, app policies, and DNS blocklist to AegisFS.
pub fn save_to_vfs() -> bool {
    let text = STATE.lock().serialize_config();
    let _ = crate::fs::vfs::mkdir(CONFIG_DIR);
    crate::fs::vfs::write(CONFIG_PATH, text.as_bytes()).is_ok()
}

/// Load persisted VoidGate policy from `/System/Configuration/voidgate.conf` at boot.
pub fn load_from_vfs() -> bool {
    let Ok(size) = crate::fs::vfs::file_size(CONFIG_PATH) else {
        return false;
    };
    if size == 0 || size > 64 * 1024 {
        return false;
    }
    let mut bytes = alloc::vec![0u8; size];
    let Ok(n) = crate::fs::vfs::read(CONFIG_PATH, &mut bytes) else {
        return false;
    };
    bytes.truncate(n);
    let Ok(text) = core::str::from_utf8(&bytes) else {
        return false;
    };
    STATE.lock().apply_config_text(text)
}

/// Evaluate an IPv6 packet against VoidGate's 128-slot IPv6 stateful conntrack,
/// rate limiters, Anti-DoH IPv6 guard, and profile/port rules.
pub fn evaluate_ipv6(
    hook: u32,
    proto: u8,
    src_ip: [u8; 16],
    dst_ip: [u8; 16],
    src_port: u16,
    dst_port: u16,
    tcp_flags: u8,
    pkt_len: u32,
) -> u32 {
    let now = crate::drivers::pit::get_ticks();
    let mut st = STATE.lock();
    if !st.enabled {
        st.allowed_total = st.allowed_total.saturating_add(1);
        return VERDICT_ALLOW;
    }
    // Always allow IPv6 loopback (::1) and link-local NDP (ICMPv6 = 58).
    let is_loopback = src_ip == [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]
        && dst_ip == [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
    if is_loopback {
        return VERDICT_ALLOW;
    }
    if proto == 58 {
        if hook == HOOK_LOCAL_IN && !st.icmp_bucket.take(now) {
            st.dropped_in = st.dropped_in.saturating_add(1);
            return VERDICT_DROP;
        }
        return VERDICT_ALLOW;
    }
    // Anti-DoH IPv6 guard.
    if st.strict_dns && hook == HOOK_LOCAL_OUT && (dst_port == 443 || dst_port == 853) {
        if KNOWN_DOH_V6.iter().any(|ip| *ip == dst_ip) {
            st.dropped_out = st.dropped_out.saturating_add(1);
            st.dns_blocked = st.dns_blocked.saturating_add(1);
            return VERDICT_DROP;
        }
    }
    // SYN flood guard on IPv6 inbound.
    if hook == HOOK_LOCAL_IN && proto == 6 && (tcp_flags & 0x02) != 0 && (tcp_flags & 0x10) == 0 {
        if !st.syn_bucket.take(now) {
            st.dropped_in = st.dropped_in.saturating_add(1);
            return VERDICT_DROP;
        }
    }
    // Stateful IPv6 conntrack fast path.
    if st.conntrack6_match_or_insert(proto, src_ip, dst_ip, src_port, dst_port, pkt_len, now, false) {
        st.allowed_total = st.allowed_total.saturating_add(1);
        return VERDICT_ALLOW;
    }
    // Check explicit rules.
    for r in &mut st.rules {
        if r.hook == hook && (r.proto == 0 || r.proto == proto) && (r.dst_port == 0 || r.dst_port == dst_port) {
            r.hits = r.hits.saturating_add(1);
            let v = r.verdict;
            if v == VERDICT_ALLOW {
                st.conntrack6_match_or_insert(proto, src_ip, dst_ip, src_port, dst_port, pkt_len, now, true);
                st.allowed_total = st.allowed_total.saturating_add(1);
            } else if hook == HOOK_LOCAL_IN {
                st.dropped_in = st.dropped_in.saturating_add(1);
            } else {
                st.dropped_out = st.dropped_out.saturating_add(1);
            }
            return v;
        }
    }
    let verdict = if hook == HOOK_LOCAL_IN { st.default_in } else { st.default_out };
    if verdict == VERDICT_ALLOW {
        st.conntrack6_match_or_insert(proto, src_ip, dst_ip, src_port, dst_port, pkt_len, now, true);
        st.allowed_total = st.allowed_total.saturating_add(1);
    } else if hook == HOOK_LOCAL_IN {
        st.dropped_in = st.dropped_in.saturating_add(1);
    } else {
        st.dropped_out = st.dropped_out.saturating_add(1);
    }
    verdict
}

/// IPv4 Fragment Reassembly & Anti-Evasion Gate (RFC 1858 tiny-fragment &
/// overlapping Teardrop fragment defense). Returns `Some(full_payload)` when
/// all fragments of a valid datagram have arrived, or `None` while buffering
/// or if an evasion fragment was dropped.
pub fn reassemble_ipv4_fragment(
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    id: u16,
    proto: u8,
    flags_frag: u16,
    payload: &[u8],
) -> Option<Vec<u8>> {
    let mf = (flags_frag & 0x2000) != 0;
    let frag_off = ((flags_frag & 0x1FFF) as usize) * 8;

    // Anti-evasion: drop RFC 1858 tiny initial fragments (TCP/UDP header split).
    if frag_off == 0 && mf && payload.len() < 20 {
        STATE.lock().frags_dropped += 1;
        return None;
    }
    let end = frag_off.checked_add(payload.len())?;
    if end > FRAG_MAX_LEN || payload.is_empty() {
        STATE.lock().frags_dropped += 1;
        return None;
    }

    let now = crate::drivers::pit::get_ticks();
    let mut table = FRAG_TABLE.lock();
    if table.is_empty() {
        for _ in 0..FRAG_SLOTS {
            table.push(FragSlot::new());
        }
    }

    // Expire stale fragment slots and find matching or free slot.
    let mut target: Option<usize> = None;
    let mut free_idx: Option<usize> = None;
    for (i, slot) in table.iter_mut().enumerate() {
        if slot.in_use && now.saturating_sub(slot.last_tick) > FRAG_TIMEOUT_TICKS {
            slot.in_use = false;
        }
        if slot.in_use && slot.src_ip == src_ip && slot.dst_ip == dst_ip && slot.id == id && slot.proto == proto {
            target = Some(i);
            break;
        }
        if !slot.in_use && free_idx.is_none() {
            free_idx = Some(i);
        }
    }

    let idx = match target {
        Some(i) => i,
        None => {
            let i = free_idx.unwrap_or(0);
            let s = &mut table[i];
            s.in_use = true;
            s.src_ip = src_ip;
            s.dst_ip = dst_ip;
            s.id = id;
            s.proto = proto;
            s.last_tick = now;
            s.total_len = None;
            s.received_bytes = 0;
            s.buf.clear();
            s.ranges.clear();
            i
        }
    };

    let slot = &mut table[idx];
    // Anti-evasion: drop overlapping fragments (Teardrop / overlapping-offset).
    for &(rs, re) in &slot.ranges {
        if frag_off < re && end > rs {
            slot.in_use = false;
            STATE.lock().frags_dropped += 1;
            return None;
        }
    }
    if slot.buf.len() < end {
        slot.buf.resize(end, 0);
    }
    slot.buf[frag_off..end].copy_from_slice(payload);
    slot.ranges.push((frag_off, end));
    slot.received_bytes += payload.len();
    slot.last_tick = now;
    if !mf {
        slot.total_len = Some(end);
    }
    if let Some(total) = slot.total_len {
        if slot.received_bytes == total {
            let complete = core::mem::take(&mut slot.buf);
            slot.in_use = false;
            return Some(complete);
        }
    }
    None
}

/// Check whether a domain is blocked by VoidGate's DNS suffix filter.
pub fn dns_should_block(host: &str) -> bool {
    let mut st = STATE.lock();
    if !st.enabled || !st.dns_filter_enabled || st.dns_blocklist.is_empty() {
        return false;
    }
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let blocked = st.dns_blocklist.iter().any(|s| {
        h == *s || (h.len() > s.len() && h.ends_with(s.as_str()) && h.as_bytes()[h.len() - s.len() - 1] == b'.')
    });
    if blocked {
        st.dns_blocked = st.dns_blocked.saturating_add(1);
    }
    blocked
}

/// TLS SNI hostname filter (catches blocked domains even if DNS was bypassed via raw IP).
pub fn sni_should_block(sni: &str) -> bool {
    dns_should_block(sni)
}

/// Return the front pending interactive firewall prompt for the desktop modal, if any.
pub fn pending_prompt() -> Option<PendingPrompt> {
    STATE.lock().pending_prompts.first().cloned()
}

/// Resolve an interactive desktop firewall prompt (`remember = true` persists to AegisFS).
pub fn resolve_prompt(id: u32, allow: bool, remember: bool) -> bool {
    let should_save;
    {
        let mut st = STATE.lock();
        let Some(pos) = st.pending_prompts.iter().position(|p| p.id == id) else {
            return false;
        };
        let p = st.pending_prompts.remove(pos);
        st.app_policies.retain(|ap| !(ap.hash1 == p.hash1 && ap.hash2 == p.hash2));
        if st.app_policies.len() < APP_POLICY_CAP {
            st.app_policies.push(AppPolicyEntry {
                hash1: p.hash1,
                hash2: p.hash2,
                allow,
                once_only: !remember,
                label: p.app_name,
            });
        }
        should_save = remember;
    }
    if should_save {
        let _ = save_to_vfs();
    }
    true
}

extern "C" fn builtin_evaluate(ctx: *const PacketCtx) -> u32 {
    if ctx.is_null() { return VERDICT_DROP; }
    let pkt = unsafe { &*ctx };
    STATE.lock().evaluate(pkt)
}

extern "C" fn builtin_get_stats(out: *mut u8) -> i64 {
    if out.is_null() { return -22; }
    let st = STATE.lock();
    let stats = VoidgateStats {
        version: 1,
        struct_len: core::mem::size_of::<VoidgateStats>() as u32,
        enabled: if st.enabled { 1 } else { 0 },
        rule_count: st.rules.len() as u32,
        dropped_in: st.dropped_in,
        dropped_out: st.dropped_out,
        flows: st.active_flow_count(),
        generation: st.next_rule_id as u64,
    };
    unsafe { core::ptr::write_unaligned(out as *mut VoidgateStats, stats); }
    core::mem::size_of::<VoidgateStats>() as i64
}

extern "C" fn builtin_control(op: u32, arg: *mut u8) -> i64 {
    if arg.is_null() { return -22; }
    let cap = unsafe { u32::from_le_bytes(*(arg.add(4) as *const [u8; 4])) } as usize;
    if !(8..=4096).contains(&cap) { return -22; }
    let buf = unsafe { core::slice::from_raw_parts_mut(arg, cap) };

    match op {
        VG_OP_GET_POLICY => {
            if cap < 24 { return -22; }
            let st = STATE.lock();
            buf[8..12].copy_from_slice(&(st.profile as u32).to_le_bytes());
            buf[12..16].copy_from_slice(&st.default_in.to_le_bytes());
            buf[16..20].copy_from_slice(&st.default_out.to_le_bytes());
            buf[20..24].copy_from_slice(&(st.rules.len() as u32).to_le_bytes());
            24
        }
        VG_OP_SET_PROFILE => {
            if cap < 12 { return -22; }
            let p = Profile::from_u32(u32::from_le_bytes(buf[8..12].try_into().unwrap()));
            STATE.lock().set_profile(p);
            let _ = save_to_vfs();
            12
        }
        VG_OP_ADD_RULE => {
            if cap < 20 { return -22; }
            let id = {
                let mut st = STATE.lock();
                if st.rules.len() >= RULES_CAP { return -28; }
                let hook = u32::from_le_bytes(buf[8..12].try_into().unwrap());
                let proto = buf[12];
                let dst_port = u16::from_le_bytes(buf[14..16].try_into().unwrap());
                let verdict = u32::from_le_bytes(buf[16..20].try_into().unwrap());
                let id = st.next_rule_id;
                st.next_rule_id = st.next_rule_id.wrapping_add(1).max(1);
                st.rules.push(RuleEntry { id, hook, proto, dst_port, verdict, hits: 0 });
                id
            };
            let _ = save_to_vfs();
            buf[8..12].copy_from_slice(&id.to_le_bytes());
            12
        }
        VG_OP_DEL_RULE => {
            if cap < 12 { return -22; }
            let id = u32::from_le_bytes(buf[8..12].try_into().unwrap());
            let removed = {
                let mut st = STATE.lock();
                let before = st.rules.len();
                st.rules.retain(|r| r.id != id);
                st.rules.len() < before
            };
            if removed {
                let _ = save_to_vfs();
                12
            } else {
                -2
            }
        }
        VG_OP_LIST_RULES => {
            let st = STATE.lock();
            let mut pos = 8usize;
            for r in &st.rules {
                if pos + 20 > cap { break; }
                buf[pos..pos + 4].copy_from_slice(&r.id.to_le_bytes());
                buf[pos + 4..pos + 8].copy_from_slice(&r.hook.to_le_bytes());
                buf[pos + 8] = r.proto;
                buf[pos + 9] = 0;
                buf[pos + 10..pos + 12].copy_from_slice(&r.dst_port.to_le_bytes());
                buf[pos + 12..pos + 16].copy_from_slice(&r.verdict.to_le_bytes());
                buf[pos + 16..pos + 20].copy_from_slice(&(r.hits as u32).to_le_bytes());
                pos += 20;
            }
            pos as i64
        }
        VG_OP_SET_DEFAULTS => {
            if cap < 16 { return -22; }
            {
                let mut st = STATE.lock();
                st.default_in = u32::from_le_bytes(buf[8..12].try_into().unwrap());
                st.default_out = u32::from_le_bytes(buf[12..16].try_into().unwrap());
            }
            let _ = save_to_vfs();
            16
        }
        VG_OP_FLUSH => {
            {
                let mut st = STATE.lock();
                st.rules.clear();
                for f in &mut st.flows { f.in_use = false; }
                for f in &mut st.flows6 { f.in_use = false; }
            }
            let _ = save_to_vfs();
            8
        }
        VG_OP_GET_STATS => {
            if cap < core::mem::size_of::<VoidgateStats>() { return -22; }
            builtin_get_stats(arg)
        }
        VG_OP_CONNTRACK => {
            let count = STATE.lock().active_flow_count();
            if cap >= 12 { buf[8..12].copy_from_slice(&count.to_le_bytes()); }
            12
        }
        VG_OP_PERSIST => {
            if save_to_vfs() { 8 } else { -5 }
        }
        VG_OP_PROMPT_OP => {
            if cap < 16 { return -22; }
            let id = u32::from_le_bytes(buf[8..12].try_into().unwrap());
            let action = u32::from_le_bytes(buf[12..16].try_into().unwrap());
            // action: 0 = deny, 1 = allow once, 2 = always allow
            let ok = resolve_prompt(id, action > 0, action != 1);
            if ok { 16 } else { -2 }
        }
        VG_OP_TEST_PACKET => {
            if cap < 8 + core::mem::size_of::<PacketCtx>() { return -22; }
            let ctx = unsafe { core::ptr::read_unaligned(buf.as_ptr().add(8) as *const PacketCtx) };
            let v = STATE.lock().evaluate(&ctx);
            buf[8..12].copy_from_slice(&v.to_le_bytes());
            12
        }
        VG_OP_GET_LOG => {
            let st = STATE.lock();
            let mut pos = 8usize;
            for e in &st.logs {
                if pos + 48 > cap { break; }
                buf[pos..pos + 8].copy_from_slice(&e.tick.to_le_bytes());
                buf[pos + 8..pos + 12].copy_from_slice(&e.hook.to_le_bytes());
                buf[pos + 12..pos + 16].copy_from_slice(&e.verdict.to_le_bytes());
                buf[pos + 16] = e.proto;
                buf[pos + 20..pos + 24].copy_from_slice(&e.src_ip);
                buf[pos + 24..pos + 28].copy_from_slice(&e.dst_ip);
                buf[pos + 28..pos + 30].copy_from_slice(&e.src_port.to_le_bytes());
                buf[pos + 30..pos + 32].copy_from_slice(&e.dst_port.to_le_bytes());
                buf[pos + 32..pos + 36].copy_from_slice(&e.pkt_len.to_le_bytes());
                buf[pos + 36..pos + 40].copy_from_slice(&e.owner_pid.to_le_bytes());
                pos += 48;
            }
            pos as i64
        }
        VG_OP_LOG_CONSUME => {
            if cap < 12 { return -22; }
            let n = u32::from_le_bytes(buf[8..12].try_into().unwrap()) as usize;
            let mut st = STATE.lock();
            let drop_n = n.min(st.logs.len());
            st.logs.drain(0..drop_n);
            8
        }
        VG_OP_SHELL_TEXT => {
            if cap < 16 { return -22; }
            let cmd_len = (u32::from_le_bytes(buf[8..12].try_into().unwrap()) as usize).min(cap - 12);
            let cmd = core::str::from_utf8(&buf[12..12 + cmd_len]).unwrap_or("").trim().to_string();
            let resp = handle_shell_text(&cmd);
            let rb = resp.as_bytes();
            let take = rb.len().min(cap - 12);
            buf[8..12].copy_from_slice(&(take as u32).to_le_bytes());
            buf[12..12 + take].copy_from_slice(&rb[..take]);
            (12 + take) as i64
        }
        _ => -38,
    }
}

fn handle_shell_text(cmd: &str) -> String {
    let mut parts = cmd.split_whitespace();
    let sub = parts.next().unwrap_or("status");
    let mut should_save = false;
    let resp = {
        let mut st = STATE.lock();
        match sub {
            "status" | "stats" => format!(
                "VoidGate READY | profile={} | strict_dns={} | prompt={} | rules={} | flows={} (v4+v6) | allow={} | drop_in={} | drop_out={} | dns_blocked={} | frags_dropped={}",
                st.profile.name(), st.strict_dns, st.prompt_mode, st.rules.len(),
                st.active_flow_count(), st.allowed_total, st.dropped_in, st.dropped_out,
                st.dns_blocked, st.frags_dropped,
            ),
            "profile" => match parts.next().and_then(Profile::from_name) {
                Some(p) => { st.set_profile(p); should_save = true; format!("VoidGate profile set to {}", p.name()) }
                None => format!("Current profile: {} (desktop | public | lockdown | permissive)", st.profile.name()),
            },
            "prompt" => match parts.next() {
                Some("on") => { st.prompt_mode = true; should_save = true; "VoidGate interactive Allow/Deny prompts enabled".to_string() }
                Some("off") => { st.prompt_mode = false; should_save = true; "VoidGate interactive prompts disabled".to_string() }
                Some("test") => {
                    let id = st.next_prompt_id;
                    st.next_prompt_id = st.next_prompt_id.wrapping_add(1).max(1);
                    st.pending_prompts.push(PendingPrompt {
                        id, hash1: 0xAA, hash2: 0xBB, app_name: "SampleApp".to_string(),
                        dst_ip: [93, 184, 216, 34], dst_port: 443, proto: 6,
                        tick: crate::drivers::pit::get_ticks(),
                    });
                    "VoidGate test desktop prompt queued".to_string()
                }
                _ => format!("Interactive prompts: {} (use: voidgate prompt on|off|test)", st.prompt_mode),
            },
            "enable" => { st.enabled = true; should_save = true; "VoidGate enabled".to_string() }
            "disable" => { st.enabled = false; should_save = true; "VoidGate disabled".to_string() }
            "flush" => {
                st.rules.clear();
                for f in &mut st.flows { f.in_use = false; }
                for f in &mut st.flows6 { f.in_use = false; }
                should_save = true;
                "VoidGate rules and IPv4/IPv6 conntrack flushed".to_string()
            }
            "conntrack" => format!("Active flows (IPv4+IPv6): {} / {}", st.active_flow_count(), CONNTRACK_CAP + CONNTRACK6_CAP),
            "save" => { should_save = true; "Saving VoidGate policy to /System/Configuration/voidgate.conf".to_string() }
            "reload" => {
                drop(st);
                return if load_from_vfs() {
                    "VoidGate policy reloaded from /System/Configuration/voidgate.conf".to_string()
                } else {
                    "No valid persisted policy found at /System/Configuration/voidgate.conf".to_string()
                };
            }
            "dns" => match parts.next() {
                Some("strict") => match parts.next() {
                    Some("on") => { st.strict_dns = true; should_save = true; "VoidGate Anti-DoH / Strict DNS enabled".to_string() }
                    Some("off") => { st.strict_dns = false; should_save = true; "VoidGate Anti-DoH / Strict DNS disabled".to_string() }
                    _ => format!("Strict DNS (Anti-DoH): {}", st.strict_dns),
                },
                Some("block") => if let Some(dom) = parts.next() {
                    let d = dom.trim().trim_end_matches('.').to_ascii_lowercase();
                    if !st.dns_blocklist.iter().any(|x| x == &d) { st.dns_blocklist.push(d.clone()); }
                    should_save = true;
                    format!("VoidGate DNS+SNI blocked suffix: {}", d)
                } else { "Usage: voidgate dns block <domain>".to_string() },
                Some("unblock") => if let Some(dom) = parts.next() {
                    let d = dom.trim().trim_end_matches('.').to_ascii_lowercase();
                    st.dns_blocklist.retain(|x| x != &d);
                    should_save = true;
                    format!("VoidGate DNS+SNI unblocked suffix: {}", d)
                } else { "Usage: voidgate dns unblock <domain>".to_string() },
                Some("list") => if st.dns_blocklist.is_empty() {
                    "VoidGate DNS+SNI blocklist is empty".to_string()
                } else {
                    format!("Blocked suffixes ({}): {}", st.dns_blocklist.len(), st.dns_blocklist.join(", "))
                },
                _ => "Usage: voidgate dns <strict on|off | block|unblock|list>".to_string(),
            },
            "app" => match (parts.next(), parts.next()) {
                (Some("allow"), Some(app_id)) => {
                    let (h1, h2) = crate::kernel::sys_services::app_hashes(app_id);
                    st.app_policies.retain(|p| !(p.hash1 == h1 && p.hash2 == h2));
                    if st.app_policies.len() < APP_POLICY_CAP {
                        st.app_policies.push(AppPolicyEntry { hash1: h1, hash2: h2, allow: true, once_only: false, label: app_id.to_string() });
                    }
                    should_save = true;
                    format!("VoidGate app policy: ALLOW {}", app_id)
                }
                (Some("deny"), Some(app_id)) => {
                    let (h1, h2) = crate::kernel::sys_services::app_hashes(app_id);
                    st.app_policies.retain(|p| !(p.hash1 == h1 && p.hash2 == h2));
                    if st.app_policies.len() < APP_POLICY_CAP {
                        st.app_policies.push(AppPolicyEntry { hash1: h1, hash2: h2, allow: false, once_only: false, label: app_id.to_string() });
                    }
                    should_save = true;
                    format!("VoidGate app policy: DENY {}", app_id)
                }
                _ => "Usage: voidgate app <allow|deny> <app_id>".to_string(),
            },
            _ => "VoidGate: status | profile | prompt on|off|test | dns strict|block|unblock|list | app allow|deny <id> | conntrack | save | reload | flush".to_string(),
        }
    };
    if should_save {
        let _ = save_to_vfs();
    }
    resp
}

static BUILTIN_OPS: VoidgateOps = VoidgateOps {
    abi_major: SVC_ABI_MAJOR,
    abi_minor: 0,
    evaluate: Some(builtin_evaluate),
    control: Some(builtin_control),
    get_stats: Some(builtin_get_stats),
};

pub fn ops() -> &'static VoidgateOps {
    &BUILTIN_OPS
}
