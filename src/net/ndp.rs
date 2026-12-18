//! IPv6 Neighbor Discovery cache and address configuration.
//!
//! Addresses: link-local (fe80::/64, EUI-64 from the NIC MAC) always
//! exists once a MAC is known; a global address comes from router
//! advertisements (SLAAC) or static configuration (`ipv6config`).
//!
//! Cache: bounded (16 entries), LRU-ish by last-use tick. Entries are
//! created only from solicited advertisements or valid neighbor
//! solicitations, mirroring the IPv4 ARP discipline.

use alloc::vec::Vec;

use super::icmpv6::{self, RaInfo};
use super::ipv6;
use crate::sync::Spinlock;

const MAX_NEIGHBORS: usize = 16;

#[derive(Clone, Copy)]
struct Neighbor {
    addr: [u8; 16],
    mac: [u8; 6],
    last_used: u64,
}

#[derive(Clone, Copy)]
pub struct Ipv6Config {
    pub link_local: [u8; 16],
    pub global: Option<[u8; 16]>,
    pub prefix_len: u8,
    pub gateway: Option<[u8; 16]>,
    pub initialized: bool,
}

static CONFIG: Spinlock<Ipv6Config> = Spinlock::new(Ipv6Config {
    link_local: [0; 16],
    global: None,
    prefix_len: 64,
    gateway: None,
    initialized: false,
});

static CACHE: Spinlock<[Option<Neighbor>; MAX_NEIGHBORS]> = Spinlock::new([None; MAX_NEIGHBORS]);
static CACHE_TICK: Spinlock<u64> = Spinlock::new(0);

/// Addresses we sent a neighbor solicitation for, with the tick of the
/// request: an advertisement is only cached while its target is pending
/// (IPv4 ARP discipline, design note in the module header). Bounded.
static PENDING: Spinlock<[Option<([u8; 16], u64)>; 8]> = Spinlock::new([None; 8]);
const PENDING_TTL_TICKS: u64 = 500; // 5 s at 100 Hz

/// Record that a neighbor solicitation was just sent for `addr`.
pub fn note_request(addr: [u8; 16]) {
    let now = crate::drivers::pit::get_ticks();
    let mut pending = PENDING.lock();
    let mut free: Option<usize> = None;
    for (i, slot) in pending.iter_mut().enumerate() {
        match slot {
            Some((a, t)) if *a == addr => {
                *t = now;
                return;
            }
            Some((_, t)) if now.wrapping_sub(*t) as i64 > PENDING_TTL_TICKS as i64 => {
                free = Some(i);
            }
            None if free.is_none() => free = Some(i),
            _ => {}
        }
    }
    if let Some(i) = free {
        pending[i] = Some((addr, now));
    }
}

/// True iff `addr` was solicited recently; consumes the pending entry so a
/// single solicitation admits a single advertisement.
pub fn consume_pending(addr: &[u8; 16]) -> bool {
    let now = crate::drivers::pit::get_ticks();
    let mut pending = PENDING.lock();
    for slot in pending.iter_mut() {
        if let Some((a, t)) = slot {
            if a == addr && (now.wrapping_sub(*t) as i64) <= PENDING_TTL_TICKS as i64 {
                *slot = None;
                return true;
            }
        }
    }
    false
}

/// Ensure link-local is derived from the current MAC (idempotent).
pub fn ensure_init() {
    let mut cfg = CONFIG.lock();
    if cfg.initialized {
        return;
    }
    if let Some(mac) = super::get_my_mac() {
        cfg.link_local = ipv6::link_local_from_mac(&mac[..].try_into().unwrap_or([0; 6]));
        // macOS-style stable address without EUI-64 exposure would need a
        // hash; EUI-64 is kept for determinism and documented.
        cfg.initialized = true;
    }
}

pub fn config() -> Ipv6Config {
    ensure_init();
    *CONFIG.lock()
}

/// All addresses owned by this host (link-local + optional global).
pub fn my_addrs() -> Vec<[u8; 16]> {
    ensure_init();
    let cfg = *CONFIG.lock();
    let mut out = Vec::new();
    if cfg.initialized {
        out.push(cfg.link_local);
    }
    if let Some(g) = cfg.global {
        out.push(g);
    }
    out
}

pub fn is_ours(addr: &[u8; 16]) -> bool {
    my_addrs().iter().any(|a| a == addr)
}

/// True when `addr` is one of our addresses or a multicast group we
/// joined (all-nodes, all-routers is NOT joined; solicited-node for
/// each of our addresses).
pub fn accepts_dst(addr: &[u8; 16]) -> bool {
    if is_ours(addr) {
        return true;
    }
    if *addr == ipv6::ALL_NODES {
        return true;
    }
    my_addrs().iter().any(|a| ipv6::solicited_node(a) == *addr)
}

/// Monotonic use counter: both lookups and inserts advance it, so
/// eviction really is least-recently-used instead of insertion order.
fn next_tick() -> u64 {
    let mut tick = CACHE_TICK.lock();
    *tick = tick.wrapping_add(1);
    *tick
}

pub fn lookup(addr: &[u8; 16]) -> Option<[u8; 6]> {
    let now = next_tick();
    let mut cache = CACHE.lock();
    let mut best: Option<usize> = None;
    for (i, entry) in cache.iter().enumerate() {
        if let Some(n) = entry {
            if n.addr == *addr {
                best = Some(i);
            }
        }
    }
    if let Some(i) = best {
        let n = cache[i].as_mut().unwrap();
        n.last_used = now;
        return Some(n.mac);
    }
    None
}

pub fn insert(addr: [u8; 16], mac: [u8; 6]) {
    let now = next_tick();
    let mut cache = CACHE.lock();
    let mut victim: Option<usize> = None;
    let mut oldest = u64::MAX;
    for (i, entry) in cache.iter_mut().enumerate() {
        match entry {
            Some(n) if n.addr == addr => {
                if n.mac != mac {
                    n.mac = mac; // MAC change: update (NDP has no lock-in)
                }
                n.last_used = now;
                return;
            }
            Some(n) => {
                if n.last_used < oldest {
                    oldest = n.last_used;
                    victim = Some(i);
                }
            }
            None => {
                victim = Some(i);
                oldest = 0;
                break;
            }
        }
    }
    if let Some(i) = victim {
        cache[i] = Some(Neighbor { addr, mac, last_used: now });
    }
}

/// Static configuration from `ipv6config <addr>/<prefix> [gateway]`.
pub fn configure_static(addr: [u8; 16], prefix_len: u8, gateway: Option<[u8; 16]>) -> Result<(), &'static str> {
    ensure_init();
    if !CONFIG.lock().initialized {
        return Err("No Ethernet NIC for IPv6");
    }
    if ipv6::is_multicast(&addr) || ipv6::is_unspecified(&addr) {
        return Err("Invalid IPv6 address");
    }
    if prefix_len > 128 {
        return Err("Invalid IPv6 prefix length");
    }
    if let Some(gw) = gateway {
        if !ipv6::valid_wire_source(&gw) {
            return Err("Invalid IPv6 gateway");
        }
    }
    let mut cfg = CONFIG.lock();
    cfg.global = Some(addr);
    cfg.prefix_len = prefix_len;
    if gateway.is_some() {
        cfg.gateway = gateway;
    }
    drop(cfg);
    // Ask routers for a Router Advertisement (best effort); an RA can
    // supply the real gateway/prefix via SLAAC.
    super::send_router_solicit();
    Ok(())
}

/// Apply a router advertisement: SLAAC address from the advertised
/// prefix (EUI-64 interface id) and the router as default gateway.
/// Returns true when the address changed.
pub fn apply_ra(ra: &RaInfo) -> bool {
    ensure_init();
    if !CONFIG.lock().initialized {
        return false;
    }
    let mut changed = false;
    if let Some((prefix, prefix_len)) = ra.prefix {
        if ra.prefix_autonomous && prefix_len == 64 {
            let mut addr = prefix;
            if let Some(mac) = super::get_my_mac() {
                addr[8..].copy_from_slice(&ipv6::eui64_from_mac(&mac[..].try_into().unwrap_or([0; 6])));
            }
            let mut cfg = CONFIG.lock();
            if cfg.global != Some(addr) {
                cfg.global = Some(addr);
                cfg.prefix_len = 64;
                changed = true;
            }
        }
    }
    if ra.router_lifetime > 0 {
        if let Some(mac) = ra.source_mac {
            // The router's link-local source is the gateway; derive it
            // from the RA source address passed by the caller.
            let _ = mac;
        }
    }
    changed
}

pub fn set_gateway(addr: [u8; 16]) {
    CONFIG.lock().gateway = Some(addr);
}

/// Outgoing next-hop MAC for `dst`: multicast mapped directly,
/// on-link resolved, else gateway.
pub fn next_hop_mac(dst: &[u8; 16], src: &[u8; 16], prefix_len: u8) -> Option<[u8; 6]> {
    if ipv6::is_multicast(dst) {
        let mut mac = [0x33, 0x33, 0, 0, 0, 0];
        mac[2..].copy_from_slice(&dst[12..16]);
        return Some(mac);
    }
    let on_link = if ipv6::is_link_local(dst) {
        true
    } else {
        same_prefix(src, dst, prefix_len)
    };
    if on_link {
        return lookup(dst);
    }
    if let Some(gw) = config().gateway {
        return lookup(&gw);
    }
    None
}

pub fn same_prefix(a: &[u8; 16], b: &[u8; 16], prefix_len: u8) -> bool {
    let bytes = (prefix_len as usize).min(128) / 8;
    let bits = (prefix_len as usize).min(128) % 8;
    if a[..bytes] != b[..bytes] {
        return false;
    }
    if bits == 0 {
        return true;
    }
    let mask = 0xFFu8 << (8 - bits);
    a[bytes] & mask == b[bytes] & mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_matching() {
        let a = ipv6::parse_addr("fec0::15").unwrap();
        let b = ipv6::parse_addr("fec0::2").unwrap();
        let c = ipv6::parse_addr("2001:db8::1").unwrap();
        assert!(same_prefix(&a, &b, 64));
        assert!(!same_prefix(&a, &c, 64));
        assert!(same_prefix(&a, &c, 0));
        // Non-multiple-of-8 prefix.
        let x = ipv6::parse_addr("2001:db8::1").unwrap();
        let y = ipv6::parse_addr("2001:db9::1").unwrap();
        assert!(same_prefix(&x, &y, 16));
        assert!(!same_prefix(&x, &y, 20));
    }
}
