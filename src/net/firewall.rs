//! Kernel Packet-Filter Firewall (Inbound & Outbound IPv4/TCP/UDP/ICMP)

use crate::sync::Spinlock;
use core::sync::atomic::{AtomicU64, Ordering};

pub const MAX_FW_RULES: usize = 32;

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum FwDirection {
    Inbound = 0,
    Outbound = 1,
    Both = 2,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum FwProto {
    Any = 0,
    Icmp = 1,
    Tcp = 6,
    Udp = 17,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum FwAction {
    Allow = 0,
    Deny = 1,
}

#[derive(Copy, Clone)]
pub struct FwRule {
    pub in_use: bool,
    pub direction: FwDirection,
    pub proto: FwProto,
    pub action: FwAction,
    pub ip: [u8; 4],
    pub prefix_len: u8,
    pub port: u16,
    pub hits: u64,
}

impl FwRule {
    pub const EMPTY: Self = Self {
        in_use: false,
        direction: FwDirection::Both,
        proto: FwProto::Any,
        action: FwAction::Allow,
        ip: [0; 4],
        prefix_len: 0,
        port: 0,
        hits: 0,
    };

    fn matches(
        &self,
        dir: FwDirection,
        proto: u8,
        src_ip: [u8; 4],
        dst_ip: [u8; 4],
        src_port: u16,
        dst_port: u16,
    ) -> bool {
        if !self.in_use {
            return false;
        }
        if self.direction != FwDirection::Both && self.direction != dir {
            return false;
        }
        let proto_ok = match self.proto {
            FwProto::Any => true,
            FwProto::Icmp => proto == 1,
            FwProto::Tcp => proto == 6,
            FwProto::Udp => proto == 17,
        };
        if !proto_ok {
            return false;
        }
        if self.prefix_len > 0 {
            let check_ip = if dir == FwDirection::Inbound {
                src_ip
            } else {
                dst_ip
            };
            let bits = self.prefix_len.min(32);
            let mask = if bits == 32 {
                u32::MAX
            } else {
                u32::MAX << (32 - bits)
            };
            let a = u32::from_be_bytes(check_ip) & mask;
            let b = u32::from_be_bytes(self.ip) & mask;
            if a != b {
                return false;
            }
        }
        if self.port != 0 && self.port != dst_port && self.port != src_port {
            return false;
        }
        true
    }
}

struct FirewallState {
    enabled: bool,
    default_in: FwAction,
    default_out: FwAction,
    rules: [FwRule; MAX_FW_RULES],
}

impl FirewallState {
    const fn new() -> Self {
        Self {
            enabled: true,
            default_in: FwAction::Allow,
            default_out: FwAction::Allow,
            rules: [FwRule::EMPTY; MAX_FW_RULES],
        }
    }
}

static FIREWALL: Spinlock<FirewallState> = Spinlock::new(FirewallState::new());
static DROPPED_IN: AtomicU64 = AtomicU64::new(0);
static DROPPED_OUT: AtomicU64 = AtomicU64::new(0);

pub fn add_rule(
    direction: FwDirection,
    proto: FwProto,
    action: FwAction,
    ip: [u8; 4],
    prefix_len: u8,
    port: u16,
) -> Result<usize, &'static str> {
    let mut fw = FIREWALL.lock();
    let idx = fw
        .rules
        .iter()
        .position(|r| !r.in_use)
        .ok_or("Firewall rule table full")?;
    fw.rules[idx] = FwRule {
        in_use: true,
        direction,
        proto,
        action,
        ip,
        prefix_len: prefix_len.min(32),
        port,
        hits: 0,
    };
    Ok(idx)
}

pub fn remove_rule(id: usize) -> Result<(), &'static str> {
    let mut fw = FIREWALL.lock();
    if id >= MAX_FW_RULES || !fw.rules[id].in_use {
        return Err("Invalid firewall rule ID");
    }
    fw.rules[id] = FwRule::EMPTY;
    Ok(())
}

pub fn set_enabled(enabled: bool) {
    FIREWALL.lock().enabled = enabled;
}

pub fn set_default_policy(dir: FwDirection, action: FwAction) {
    let mut fw = FIREWALL.lock();
    match dir {
        FwDirection::Inbound => fw.default_in = action,
        FwDirection::Outbound => fw.default_out = action,
        FwDirection::Both => {
            fw.default_in = action;
            fw.default_out = action;
        }
    }
}

pub fn check_packet(
    dir: FwDirection,
    proto: u8,
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    src_port: u16,
    dst_port: u16,
) -> bool {
    let mut fw = FIREWALL.lock();
    if !fw.enabled {
        return true;
    }
    let mut matched_action = None;
    for rule in fw.rules.iter_mut() {
        if rule.matches(dir, proto, src_ip, dst_ip, src_port, dst_port) {
            rule.hits = rule.hits.saturating_add(1);
            matched_action = Some(rule.action);
            break;
        }
    }
    let action = matched_action.unwrap_or(match dir {
        FwDirection::Inbound => fw.default_in,
        FwDirection::Outbound | FwDirection::Both => fw.default_out,
    });
    if action == FwAction::Deny {
        match dir {
            FwDirection::Inbound => {
                DROPPED_IN.fetch_add(1, Ordering::Relaxed);
            }
            FwDirection::Outbound | FwDirection::Both => {
                DROPPED_OUT.fetch_add(1, Ordering::Relaxed);
            }
        }
        false
    } else {
        true
    }
}

pub fn stats() -> (bool, usize, u64, u64) {
    let fw = FIREWALL.lock();
    let count = fw.rules.iter().filter(|r| r.in_use).count();
    (
        fw.enabled,
        count,
        DROPPED_IN.load(Ordering::Relaxed),
        DROPPED_OUT.load(Ordering::Relaxed),
    )
}
