//! VOIDGATE1 persistence (design §23): canonical text encode/decode,
//! CRC32 trailer, SHA-256 generation hash-chain, A/B slot selection.
//! Pure logic over snapshot types from `vg-policy`.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use vg_policy::{Action, AddrMatch, OwnerMatch, PortMatch, Rule, Snapshot, STATE_ANY};

pub const MAX_POLICY_BYTES: usize = 8192;
pub const MAX_LINE: usize = 128;
pub const GENESIS_PREV_HEX: &str = "0000000000000000000000000000000000000000000000000000000000000000";

fn sha256_hex(data: &[u8]) -> String {
    // Small self-contained SHA-256 (FIPS 180-4) — modules must not depend
    // on kernel crypto availability at link time for host tests; the
    // kernel-side vg_sha256 import mirrors this algorithm.
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([block[i * 4], block[i * 4 + 1], block[i * 4 + 2], block[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1); d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        for (i, v) in [a, b, c, d, e, f, g, hh].iter().enumerate() {
            h[i] = h[i].wrapping_add(*v);
        }
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn addr_str(m: &AddrMatch) -> String {
    match m {
        AddrMatch::Any => "any".to_string(),
        AddrMatch::Cidr { addr, prefix } => format!("cidr:{}.{}.{}.{}/{}", addr[0], addr[1], addr[2], addr[3], prefix),
        AddrMatch::Set(id) => format!("set:{id}"),
    }
}

fn port_str(p: &PortMatch) -> String {
    match p {
        PortMatch::Any => "any".to_string(),
        PortMatch::Single(v) => format!("{v}"),
        PortMatch::Range(lo, hi) => format!("{lo}-{hi}"),
    }
}

fn state_str(mask: u16) -> String {
    if mask == STATE_ANY {
        return "any".to_string();
    }
    let mut parts = Vec::new();
    if mask & vg_policy::STATE_NEW != 0 { parts.push("new"); }
    if mask & vg_policy::STATE_ESTABLISHED != 0 { parts.push("established"); }
    if mask & vg_policy::STATE_RELATED != 0 { parts.push("related"); }
    if mask & vg_policy::STATE_INVALID != 0 { parts.push("invalid"); }
    parts.join(",")
}

fn parse_addr(s: &str) -> Result<AddrMatch, &'static str> {
    if s == "any" {
        return Ok(AddrMatch::Any);
    }
    if let Some(rest) = s.strip_prefix("cidr:") {
        let (ip, prefix) = rest.split_once('/').ok_or("bad cidr")?;
        let addr = parse_ipv4(ip)?; // strict: exactly four octets
        let prefix: u8 = prefix.parse().map_err(|_| "bad prefix")?;
        if prefix > 32 { return Err("bad prefix"); }
        return Ok(AddrMatch::Cidr { addr, prefix });
    }
    if let Some(rest) = s.strip_prefix("set:") {
        let id: u32 = rest.parse().map_err(|_| "bad set id")?;
        return Ok(AddrMatch::Set(id));
    }
    Err("bad addr match")
}

fn parse_port(s: &str) -> Result<PortMatch, &'static str> {
    if s == "any" {
        return Ok(PortMatch::Any);
    }
    if let Some((lo, hi)) = s.split_once('-') {
        let lo: u16 = lo.parse().map_err(|_| "bad port")?;
        let hi: u16 = hi.parse().map_err(|_| "bad port")?;
        return Ok(PortMatch::Range(lo, hi));
    }
    Ok(PortMatch::Single(s.parse().map_err(|_| "bad port")?))
}

fn parse_ipv4(s: &str) -> Result<[u8; 4], &'static str> {
    let mut addr = [0u8; 4];
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() != 4 { return Err("bad ipv4"); }
    for (i, part) in parts.iter().enumerate() {
        addr[i] = part.parse().map_err(|_| "bad ipv4")?;
    }
    Ok(addr)
}

/// Canonical VOIDGATE1 encode (deterministic order, CRC32 trailer).
/// Fails when the result would exceed `MAX_POLICY_BYTES`, the same cap
/// `decode` enforces: a text that cannot load back must never be
/// persisted into a slot (it would silently turn into "no policy" on the
/// next boot).
pub fn encode(snap: &Snapshot, prev_sha256_hex: &str) -> Result<String, &'static str> {
    let mut out = String::new();
    out.push_str("VOIDGATE1\n");
    out.push_str(&format!("generation={}\n", snap.generation));
    out.push_str(&format!("prev_sha256={prev_sha256_hex}\n"));
    out.push_str(&format!("profile={}\n", snap.profile));
    out.push_str(&format!("enabled={}\n", if snap.enabled { 1 } else { 0 }));
    out.push_str(&format!("default_in={}\n", if snap.default_in_drop { "drop" } else { "allow" }));
    out.push_str(&format!("default_out={}\n", if snap.default_out_drop { "drop" } else { "allow" }));
    for (i, set) in snap.sets.iter().enumerate() {
        if set.is_empty() {
            continue;
        }
        for (addr, prefix) in set {
            out.push_str(&format!("set.{}.cidr={}.{}.{}.{}/{}\n", i + 1, addr[0], addr[1], addr[2], addr[3], prefix));
        }
    }
    let mut rules: Vec<&Rule> = snap.rules.iter().collect();
    rules.sort_by_key(|r| r.id);
    for r in rules {
        out.push_str(&format!("rule.{}.chain={}\n", r.id, if r.output { "output" } else { "input" }));
        out.push_str(&format!("rule.{}.enabled={}\n", r.id, if r.enabled { 1 } else { 0 }));
        out.push_str(&format!("rule.{}.action={}\n", r.id, match r.action { Action::Allow => "allow", Action::Drop => "drop", Action::Reject => "reject" }));
        out.push_str(&format!("rule.{}.log={}\n", r.id, if r.log { 1 } else { 0 }));
        out.push_str(&format!("rule.{}.proto={}\n", r.id, match r.proto { 0 => "any", 1 => "icmp", 6 => "tcp", 17 => "udp", _ => "any" }));
        out.push_str(&format!("rule.{}.src={}\n", r.id, addr_str(&r.src)));
        out.push_str(&format!("rule.{}.dst={}\n", r.id, addr_str(&r.dst)));
        out.push_str(&format!("rule.{}.sport={}\n", r.id, port_str(&r.sport)));
        out.push_str(&format!("rule.{}.dport={}\n", r.id, port_str(&r.dport)));
        out.push_str(&format!("rule.{}.tcpflags={}/{}\n", r.id, r.tcp_require, r.tcp_mask));
        out.push_str(&format!("rule.{}.icmp={}/{}\n", r.id, r.icmp_type, r.icmp_code));
        out.push_str(&format!("rule.{}.state={}\n", r.id, state_str(r.state_mask)));
        out.push_str(&format!("rule.{}.owner={}\n", r.id, match r.owner {
            OwnerMatch::Any => "any".to_string(),
            OwnerMatch::Uid(u) => format!("uid:{u}"),
            OwnerMatch::App(h1, h2) => format!("app:{h1:016x}:{h2:016x}"),
            OwnerMatch::System(s) => format!("system:{s}"),
        }));
        out.push_str(&format!("rule.{}.iface={}\n", r.id, match r.iface { vg_policy::IfaceMatch::Any => "any", vg_policy::IfaceMatch::Wire => "wire", vg_policy::IfaceMatch::Lo => "lo" }));
        out.push_str(&format!("rule.{}.len={}-{}\n", r.id, r.len_min, r.len_max));
        out.push_str(&format!("rule.{}.label={}\n", r.id, r.label));
    }
    let crc = crc32_ieee(out.as_bytes());
    out.push_str(&format!("crc32={crc:08x}\n"));
    if out.len() > MAX_POLICY_BYTES {
        return Err("policy file too large");
    }
    Ok(out)
}

pub struct Decoded {
    pub snapshot: Snapshot,
    pub generation: u64,
    pub prev_sha256: String,
    pub crc_ok: bool,
}

/// Strict decode: header, CRC over preceding bytes, full grammar
/// validation via vg-policy rules. Err = static reason.
pub fn decode(text: &str) -> Result<Decoded, &'static str> {
    if text.len() > MAX_POLICY_BYTES {
        return Err("policy file too large");
    }
    let (body, crc_line) = text.rsplit_once("crc32=").ok_or("missing crc32")?;
    // The CRC trailer must be the final content: exactly 8 hex digits
    // followed by at most whitespace.
    let crc_str = crc_line.trim();
    if crc_str.len() != 8 || !crc_str.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("bad crc32");
    }
    let expected = u32::from_str_radix(crc_str, 16).map_err(|_| "bad crc32")?;
    if crc32_ieee(body.as_bytes()) != expected {
        return Err("crc32 mismatch");
    }
    let mut snap = Snapshot::empty();
    let mut generation = 0u64;
    let mut prev = GENESIS_PREV_HEX.to_string();
    // Every header key is required exactly once.
    const H_GENERATION: u32 = 1 << 0;
    const H_PREV: u32 = 1 << 1;
    const H_PROFILE: u32 = 1 << 2;
    const H_ENABLED: u32 = 1 << 3;
    const H_DEFAULT_IN: u32 = 1 << 4;
    const H_DEFAULT_OUT: u32 = 1 << 5;
    const H_ALL: u32 = (1 << 6) - 1;
    let mut header_seen = 0u32;
    let mut saw_magic = false;
    // Rule blocks must be complete: every field the encoder emits.
    const R_CHAIN: u32 = 1 << 0;
    const R_ENABLED: u32 = 1 << 1;
    const R_ACTION: u32 = 1 << 2;
    const R_LOG: u32 = 1 << 3;
    const R_PROTO: u32 = 1 << 4;
    const R_SRC: u32 = 1 << 5;
    const R_DST: u32 = 1 << 6;
    const R_SPORT: u32 = 1 << 7;
    const R_DPORT: u32 = 1 << 8;
    const R_TCPFLAGS: u32 = 1 << 9;
    const R_ICMP: u32 = 1 << 10;
    const R_STATE: u32 = 1 << 11;
    const R_OWNER: u32 = 1 << 12;
    const R_IFACE: u32 = 1 << 13;
    const R_LEN: u32 = 1 << 14;
    const R_LABEL: u32 = 1 << 15;
    const R_ALL: u32 = (1 << 16) - 1;
    let mut rules: alloc::collections::BTreeMap<u64, (Rule, u32)> = alloc::collections::BTreeMap::new();
    let blank = |id: u64| Rule {
        id, enabled: false, output: false, label: String::new(), proto: 0,
        src: AddrMatch::Any, dst: AddrMatch::Any, sport: PortMatch::Any, dport: PortMatch::Any,
        tcp_require: 0, tcp_mask: 0, icmp_type: 255, icmp_code: 255, state_mask: STATE_ANY,
        owner: OwnerMatch::Any, iface: vg_policy::IfaceMatch::Any, len_min: 0, len_max: 0,
        // Fail-safe placeholder: an incomplete block is rejected below,
        // so this never becomes a live rule.
        action: Action::Drop, log: false, hits: 0,
    };
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if !saw_magic {
            if line != "VOIDGATE1" {
                return Err("missing VOIDGATE1 header");
            }
            saw_magic = true;
            continue;
        }
        if line.len() > MAX_LINE {
            return Err("policy line too long");
        }
        let Some((key, value)) = line.split_once('=') else { return Err("malformed line") };
        match key {
            "generation" => {
                mark_once(&mut header_seen, H_GENERATION)?;
                generation = value.parse().map_err(|_| "bad generation")?;
            }
            "prev_sha256" => {
                mark_once(&mut header_seen, H_PREV)?;
                if value.len() != 64 || !value.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err("bad prev_sha256");
                }
                prev = value.to_string();
            }
            "profile" => {
                mark_once(&mut header_seen, H_PROFILE)?;
                if !matches!(value, "desktop" | "server" | "lockdown" | "developer" | "off" | "custom") {
                    return Err("bad profile");
                }
                snap.profile = value.to_string();
            }
            "enabled" => {
                mark_once(&mut header_seen, H_ENABLED)?;
                match value {
                    "0" => snap.enabled = false,
                    "1" => snap.enabled = true,
                    _ => return Err("bad enabled"),
                }
            }
            "default_in" => {
                mark_once(&mut header_seen, H_DEFAULT_IN)?;
                snap.default_in_drop = match value {
                    "drop" => true,
                    "allow" => false,
                    _ => return Err("bad default_in"),
                };
            }
            "default_out" => {
                mark_once(&mut header_seen, H_DEFAULT_OUT)?;
                snap.default_out_drop = match value {
                    "drop" => true,
                    "allow" => false,
                    _ => return Err("bad default_out"),
                };
            }
            _ => {
                if let Some(rest) = key.strip_prefix("set.") {
                    let mut parts = rest.split('.');
                    let id: u32 = parts.next().and_then(|s| s.parse().ok()).ok_or("bad set id")?;
                    if id == 0 || id as usize > vg_policy::MAX_SETS {
                        return Err("set id out of range");
                    }
                    if parts.next() != Some("cidr") || parts.next().is_some() {
                        return Err("bad set key");
                    }
                    let Some((ip_s, prefix_s)) = value.rsplit_once('/') else { return Err("bad set cidr") };
                    let ip = parse_ipv4(ip_s)?;
                    let prefix: u8 = prefix_s.parse().map_err(|_| "bad set prefix")?;
                    if prefix > 32 { return Err("bad set prefix"); }
                    let set = &mut snap.sets[(id - 1) as usize];
                    if set.len() >= vg_policy::MAX_SET_CIDRS {
                        return Err("set full");
                    }
                    if !set.contains(&(ip, prefix)) {
                        set.push((ip, prefix));
                    }
                } else if let Some(rest) = key.strip_prefix("rule.") {
                    let mut parts = rest.split('.');
                    let id: u64 = parts.next().and_then(|s| s.parse().ok()).ok_or("bad rule id")?;
                    let field = parts.next().ok_or("bad rule key")?;
                    let (r, seen) = rules.entry(id).or_insert_with(|| (blank(id), 0));
                    match field {
                        "chain" => {
                            mark_once(seen, R_CHAIN)?;
                            r.output = match value {
                                "input" => false,
                                "output" => true,
                                _ => return Err("bad chain"),
                            };
                        }
                        "enabled" => {
                            mark_once(seen, R_ENABLED)?;
                            r.enabled = match value {
                                "0" => false,
                                "1" => true,
                                _ => return Err("bad enabled"),
                            };
                        }
                        "action" => {
                            mark_once(seen, R_ACTION)?;
                            r.action = match value {
                                "allow" => Action::Allow,
                                "drop" => Action::Drop,
                                "reject" => Action::Reject,
                                _ => return Err("bad action"),
                            }
                        }
                        "log" => {
                            mark_once(seen, R_LOG)?;
                            r.log = match value {
                                "0" => false,
                                "1" => true,
                                _ => return Err("bad log"),
                            };
                        }
                        "proto" => {
                            mark_once(seen, R_PROTO)?;
                            r.proto = match value {
                                "any" => 0, "icmp" => 1, "tcp" => 6, "udp" => 17,
                                _ => return Err("bad proto"),
                            }
                        }
                        "src" => {
                            mark_once(seen, R_SRC)?;
                            r.src = parse_addr(value)?;
                        }
                        "dst" => {
                            mark_once(seen, R_DST)?;
                            r.dst = parse_addr(value)?;
                        }
                        "sport" => {
                            mark_once(seen, R_SPORT)?;
                            r.sport = parse_port(value)?;
                        }
                        "dport" => {
                            mark_once(seen, R_DPORT)?;
                            r.dport = parse_port(value)?;
                        }
                        "tcpflags" => {
                            mark_once(seen, R_TCPFLAGS)?;
                            let (req, mask) = value.split_once('/').ok_or("bad tcpflags")?;
                            r.tcp_require = req.trim().parse().map_err(|_| "bad tcpflags")?;
                            r.tcp_mask = mask.trim().parse().map_err(|_| "bad tcpflags")?;
                        }
                        "icmp" => {
                            mark_once(seen, R_ICMP)?;
                            let (ty, code) = value.split_once('/').ok_or("bad icmp")?;
                            r.icmp_type = ty.trim().parse().map_err(|_| "bad icmp")?;
                            r.icmp_code = code.trim().parse().map_err(|_| "bad icmp")?;
                        }
                        "state" => {
                            mark_once(seen, R_STATE)?;
                            if value == "any" {
                                r.state_mask = STATE_ANY;
                            } else {
                                let mut mask = 0u16;
                                for part in value.split(',') {
                                    mask |= match part.trim() {
                                        "new" => vg_policy::STATE_NEW,
                                        "established" => vg_policy::STATE_ESTABLISHED,
                                        "related" => vg_policy::STATE_RELATED,
                                        "invalid" => vg_policy::STATE_INVALID,
                                        _ => return Err("bad state"),
                                    };
                                }
                                r.state_mask = mask;
                            }
                        }
                        "owner" => {
                            mark_once(seen, R_OWNER)?;
                            r.owner = if value == "any" {
                                OwnerMatch::Any
                            } else if let Some(u) = value.strip_prefix("uid:") {
                                OwnerMatch::Uid(u.parse().map_err(|_| "bad owner uid")?)
                            } else if let Some(rest) = value.strip_prefix("app:") {
                                let mut it = rest.split(':');
                                let h1 = u64::from_str_radix(it.next().ok_or("bad app hash")?, 16).map_err(|_| "bad app hash")?;
                                let h2 = u64::from_str_radix(it.next().ok_or("bad app hash")?, 16).map_err(|_| "bad app hash")?;
                                if it.next().is_some() { return Err("bad app hash"); }
                                OwnerMatch::App(h1, h2)
                            } else if let Some(s) = value.strip_prefix("system:") {
                                let svc = match s {
                                    "dns" => voidgate_abi::SVC_DNS,
                                    "dhcp" => voidgate_abi::SVC_DHCP,
                                    "http" => voidgate_abi::SVC_HTTP,
                                    "https" => voidgate_abi::SVC_HTTPS,
                                    "icmp-reply" => voidgate_abi::SVC_ICMP_REPLY,
                                    "arp" => voidgate_abi::SVC_ARP,
                                    "system" => voidgate_abi::SVC_SYSTEM,
                                    other => other.parse().map_err(|_| "bad system owner")?,
                                };
                                OwnerMatch::System(svc)
                            } else {
                                return Err("bad owner");
                            };
                        }
                        "iface" => {
                            mark_once(seen, R_IFACE)?;
                            r.iface = match value {
                                "any" => vg_policy::IfaceMatch::Any,
                                "wire" => vg_policy::IfaceMatch::Wire,
                                "lo" => vg_policy::IfaceMatch::Lo,
                                _ => return Err("bad iface"),
                            }
                        }
                        "len" => {
                            mark_once(seen, R_LEN)?;
                            let (lo, hi) = value.split_once('-').ok_or("bad len")?;
                            r.len_min = lo.trim().parse().map_err(|_| "bad len")?;
                            r.len_max = hi.trim().parse().map_err(|_| "bad len")?;
                        }
                        "label" => {
                            mark_once(seen, R_LABEL)?;
                            r.label = value.to_string();
                        }
                        _ => return Err("unknown rule field"),
                    }
                } else {
                    return Err("unknown key");
                }
            }
        }
    }
    if !saw_magic {
        return Err("missing VOIDGATE1 header");
    }
    if header_seen != H_ALL {
        return Err("incomplete policy header");
    }
    let mut out_rules = Vec::with_capacity(rules.len());
    for (id, (rule, seen)) in rules {
        if id == 0 {
            return Err("rule id 0 reserved");
        }
        if seen != R_ALL {
            return Err("incomplete rule block");
        }
        out_rules.push(rule);
    }
    snap.rules = out_rules;
    for rule in &snap.rules {
        vg_policy::validate_rule(rule, &snap)?;
    }
    if snap.rules.len() > vg_policy::MAX_RULES {
        return Err("too many rules");
    }
    snap.generation = generation;
    Ok(Decoded { snapshot: snap, generation, prev_sha256: prev, crc_ok: true })
}

fn mark_once(seen: &mut u32, bit: u32) -> Result<(), &'static str> {
    if *seen & bit != 0 {
        return Err("duplicate key");
    }
    *seen |= bit;
    Ok(())
}

/// Pick the active A/B slot. When both slots decode, the hash chain is
/// enforced: the active slot's `prev_sha256` must equal the SHA-256 of
/// the other slot's bytes (after a normal save exactly the newer slot
/// chains to the older one). If neither chains, the pair is suspect
/// (copied/tampered slots) and is rejected entirely so the caller falls
/// back to the signed desktop profile rather than trusting it.
pub fn select_slot(a: Option<&str>, b: Option<&str>) -> Option<(usize, Decoded)> {
    let da = a.and_then(|t| decode(t).ok());
    let db = b.and_then(|t| decode(t).ok());
    match (da, db) {
        (Some(x), Some(y)) => {
            let a_text = a?;
            let b_text = b?;
            let chain_a = x.prev_sha256 == sha256_hex(b_text.as_bytes());
            let chain_b = y.prev_sha256 == sha256_hex(a_text.as_bytes());
            match (chain_a, chain_b) {
                (true, false) => Some((0, x)),
                (false, true) => Some((1, y)),
                (true, true) => Some(if x.generation >= y.generation { (0, x) } else { (1, y) }),
                // Neither slot chains to the other: fail closed.
                (false, false) => None,
            }
        }
        (Some(x), None) => Some((0, x)),
        (None, Some(y)) => Some((1, y)),
        (None, None) => None,
    }
}

pub fn sha256_of(text: &str) -> String {
    sha256_hex(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn roundtrip_desktop() {
        let snap = Snapshot::desktop();
        let text = encode(&snap, GENESIS_PREV_HEX).unwrap();
        let decoded = decode(&text).unwrap();
        assert!(decoded.crc_ok);
        assert_eq!(decoded.snapshot.rules.len(), 1);
        assert_eq!(decoded.snapshot.rules[0].label, "ping-in");
        assert!(decoded.snapshot.default_in_drop);
    }

    #[test]
    fn corrupt_crc_rejected() {
        let snap = Snapshot::desktop();
        let text = encode(&snap, GENESIS_PREV_HEX).unwrap();
        let tampered = text.replace("ping-in", "ping-ou");
        assert!(decode(&tampered).is_err());
    }

    #[test]
    fn slot_selection_prefers_newer_and_chain() {
        let mut gen1 = Snapshot::desktop();
        gen1.generation = 1;
        let a_text = encode(&gen1, GENESIS_PREV_HEX).unwrap();
        let mut gen2 = gen1.clone();
        gen2.generation = 2;
        let b_text = encode(&gen2, &sha256_of(&a_text)).unwrap();
        let (slot, decoded) = select_slot(Some(&a_text), Some(&b_text)).unwrap();
        assert_eq!(slot, 1);
        assert_eq!(decoded.generation, 2);
        // Corrupt newer slot -> fall back to older.
        let corrupt = b_text.replace("desktop", "deskXop");
        let (slot, _) = select_slot(Some(&a_text), Some(&corrupt)).unwrap();
        assert_eq!(slot, 0);
    }

    #[test]
    fn dns_owner_roundtrip() {
        let mut snap = Snapshot::empty();
        snap.rules.push(Rule {
            id: 5, enabled: true, output: true, label: "dns".into(), proto: 17,
            src: AddrMatch::Any, dst: AddrMatch::Any, sport: PortMatch::Any, dport: PortMatch::Single(53),
            tcp_require: 0, tcp_mask: 0, icmp_type: 255, icmp_code: 255, state_mask: STATE_ANY,
            owner: OwnerMatch::System(voidgate_abi::SVC_DNS), iface: vg_policy::IfaceMatch::Any,
            len_min: 0, len_max: 0, action: Action::Allow, log: false, hits: 0,
        });
        let text = encode(&snap, GENESIS_PREV_HEX).unwrap();
        let decoded = decode(&text).unwrap();
        assert_eq!(decoded.snapshot.rules[0].owner, OwnerMatch::System(voidgate_abi::SVC_DNS));
    }

    fn desktop_text() -> String {
        encode(&Snapshot::desktop(), GENESIS_PREV_HEX).unwrap()
    }

    #[test]
    fn strict_rejects_duplicate_and_malformed() {
        let text = desktop_text();
        // Duplicate header key.
        let dup = text.replace("enabled=1", "enabled=1\nenabled=1");
        assert!(decode(&dup).is_err(), "duplicate header key must reject");
        // Duplicate rule field.
        let dup_rule = text.replace("rule.1.log=0", "rule.1.log=0\nrule.1.log=0");
        assert!(decode(&dup_rule).is_err(), "duplicate rule field must reject");
        // Bad prev_sha256.
        let bad_prev = text.replace(GENESIS_PREV_HEX, "xyz");
        assert!(decode(&bad_prev).is_err());
        // Trailing garbage after the CRC trailer.
        let trailing = format!("{text}garbage");
        assert!(decode(&trailing).is_err());
        // Short CIDR form must not silently become a /8 host.
        let short = text.replace("rule.1.src=any", "rule.1.src=cidr:10/8");
        assert!(decode(&short).is_err(), "cidr needs four octets");
    }

    #[test]
    fn incomplete_rule_block_rejected() {
        let text = desktop_text();
        // Remove one required field from rule 1.
        let missing = text
            .lines()
            .filter(|l| !l.starts_with("rule.1.action="))
            .map(|l| format!("{l}\n"))
            .collect::<String>();
        // Fix up the CRC by re-encoding the body.
        let (body, _) = missing.rsplit_once("crc32=").unwrap();
        let fixed = format!("{body}crc32={:08x}\n", crc32_ieee(body.as_bytes()));
        assert!(decode(&fixed).is_err(), "incomplete rule block must reject");
    }

    #[test]
    fn encode_rejects_what_decode_would_reject() {
        // ~40 fully-populated rules encode well past MAX_POLICY_BYTES.
        let mut snap = Snapshot::empty();
        for id in 1..=40u64 {
            snap.rules.push(Rule {
                id, enabled: true, output: id % 2 == 0,
                label: "012345678901234567890123".into(), proto: 6,
                src: AddrMatch::Any, dst: AddrMatch::Any,
                sport: PortMatch::Any, dport: PortMatch::Single(443),
                tcp_require: 0, tcp_mask: 0, icmp_type: 255, icmp_code: 255,
                state_mask: STATE_ANY, owner: OwnerMatch::Any,
                iface: vg_policy::IfaceMatch::Any, len_min: 0, len_max: 0,
                action: Action::Allow, log: false, hits: 0,
            });
        }
        let out = encode(&snap, GENESIS_PREV_HEX);
        assert!(out.is_err(), "encode must not emit text decode rejects");
        if let Ok(text) = out {
            assert!(text.len() <= MAX_POLICY_BYTES);
        }
    }

    #[test]
    fn unchained_ab_pair_is_rejected() {
        let a = desktop_text();
        let mut other = Snapshot::desktop();
        other.generation = 9;
        // Neither slot's prev points at the other's bytes.
        let b = encode(&other, GENESIS_PREV_HEX).unwrap();
        assert!(select_slot(Some(&a), Some(&b)).is_none(), "unchained pair must fail closed");
        // A genuine chain is still accepted.
        let chained = encode(&other, &sha256_of(&a)).unwrap();
        let (slot, dec) = select_slot(Some(&a), Some(&chained)).unwrap();
        assert_eq!(slot, 1);
        assert_eq!(dec.generation, 9);
    }
}
