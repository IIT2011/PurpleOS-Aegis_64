use super::{arp, eth, ipv4, udp, NET_CONFIG};
use crate::{arch::x86_64::cpu::cpuid, drivers::pit, sync::Spinlock};

const DNS_PORT: u16 = 53;
const HEADER: usize = 12;
const MAX_NAME: usize = 255;
const TIMEOUT_MS: u64 = 1500;
const CACHE_SIZE: usize = 64;
const CACHE_TTL_MS: u64 = 60_000;
static QUERY: Spinlock<Option<Query>> = Spinlock::new(None);
static DNS_CACHE: Spinlock<[Option<DnsCacheEntry>; CACHE_SIZE]> = Spinlock::new([None; CACHE_SIZE]);

#[derive(Copy, Clone)]
struct DnsCacheEntry {
    host: [u8; 64],
    host_len: usize,
    ip: [u8; 4],
    ticks: u64,
}

#[derive(Copy, Clone)]
enum DnsAnswer {
    A([u8; 4]),
    Aaaa([u8; 16]),
}

struct Query {
    server: [u8; 4],
    port: u16,
    id: u16,
    qtype: u16,
    name: [u8; MAX_NAME],
    len: usize,
    answer: Option<DnsAnswer>,
}

pub fn host(target: &str) -> &str {
    if let Some((scheme, rest)) = target.split_once("://") {
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
            return rest.split(['/', '?', '#']).next().unwrap_or("");
        }
    }
    target
}

fn encode(host: &str, out: &mut [u8; MAX_NAME]) -> Option<usize> {
    let mut pos = 0;
    for label in host.strip_suffix('.').unwrap_or(host).split('.') {
        let len = label.len();
        if !(1..=63).contains(&len)
            || pos + len + 1 >= out.len()
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return None;
        }
        out[pos] = len as u8;
        out[pos + 1..pos + 1 + len].copy_from_slice(label.as_bytes());
        pos += len + 1;
    }
    out[pos] = 0;
    Some(pos + 1)
}

fn random() -> Option<u32> {
    if cpuid(0, 0).eax >= 1 && cpuid(1, 0).ecx & (1 << 30) != 0 {
        for _ in 0..10 {
            let value: u32;
            let success: u8;
            unsafe {
                core::arch::asm!("rdrand {value:e}", "setc {success}", value = out(reg) value,
                    success = out(reg_byte) success, options(nostack, nomem));
            }
            if success != 0 {
                return Some(value);
            }
        }
    }
    let mut bytes = [0u8; 4];
    crate::crypto::fill_random(&mut bytes);
    Some(u32::from_be_bytes(bytes))
}

fn cache_lookup(host: &str) -> Option<[u8; 4]> {
    let now = pit::get_ticks();
    let cache = DNS_CACHE.lock();
    for entry in cache.iter().flatten() {
        if pit::ticks_to_millis(now.saturating_sub(entry.ticks)) < CACHE_TTL_MS {
            if let Ok(name) = core::str::from_utf8(&entry.host[..entry.host_len]) {
                if name.eq_ignore_ascii_case(host) {
                    return Some(entry.ip);
                }
            }
        }
    }
    None
}

fn cache_store(host: &str, ip: [u8; 4]) {
    if host.len() > 64 {
        return;
    }
    let mut buf = [0u8; 64];
    buf[..host.len()].copy_from_slice(host.as_bytes());
    let now = pit::get_ticks();
    let new_entry = DnsCacheEntry {
        host: buf,
        host_len: host.len(),
        ip,
        ticks: now,
    };
    let mut cache = DNS_CACHE.lock();
    for slot in cache.iter_mut() {
        if let Some(existing) = slot {
            if let Ok(n) = core::str::from_utf8(&existing.host[..existing.host_len]) {
                if n.eq_ignore_ascii_case(host) {
                    *slot = Some(new_entry);
                    return;
                }
            }
        } else {
            *slot = Some(new_entry);
            return;
        }
    }
    let mut oldest_idx = 0usize;
    let mut oldest_tick = u64::MAX;
    for (idx, slot) in cache.iter().enumerate() {
        if let Some(e) = slot {
            if e.ticks < oldest_tick {
                oldest_tick = e.ticks;
                oldest_idx = idx;
            }
        }
    }
    cache[oldest_idx] = Some(new_entry);
}

pub fn resolve_auto(host: &str) -> Result<[u8; 4], &'static str> {
    if crate::net::voidgate_builtin::dns_should_block(host) {
        return Err("Blocked by VoidGate DNS filter");
    }
    if let Some(ip) = super::parse_ipv4(host) {
        return Ok(ip);
    }
    if let Some(cached) = cache_lookup(host) {
        return Ok(cached);
    }
    let cfg = *NET_CONFIG.lock();
    let server = cfg
        .dns
        .or_else(|| if cfg.ip[..3] == [10, 0, 2] { Some([10, 0, 2, 3]) } else { None })
        .unwrap_or([1, 1, 1, 1]);
    resolve(host, server)
}

pub fn resolve(host: &str, server: [u8; 4]) -> Result<[u8; 4], &'static str> {
    if crate::net::voidgate_builtin::dns_should_block(host) {
        return Err("Blocked by VoidGate DNS filter");
    }
    match resolve_query(host, server, 1)? {
        DnsAnswer::A(ip) => Ok(ip),
        _ => Err("Unexpected DNS answer type"),
    }
}

/// Resolve an AAAA (IPv6) record using the configured DNS server.
pub fn resolve_aaaa_auto(host: &str) -> Option<[u8; 16]> {
    if crate::net::voidgate_builtin::dns_should_block(host) {
        return None;
    }
    if let Some(addr) = super::ipv6::parse_addr(host) {
        return Some(addr);
    }
    let cfg = *NET_CONFIG.lock();
    let server = cfg
        .dns
        .or_else(|| if cfg.ip[..3] == [10, 0, 2] { Some([10, 0, 2, 3]) } else { None })
        .unwrap_or([1, 1, 1, 1]);
    match resolve_query(host, server, 28) {
        Ok(DnsAnswer::Aaaa(addr)) => Some(addr),
        _ => None,
    }
}

fn resolve_query(host: &str, server: [u8; 4], qtype: u16) -> Result<DnsAnswer, &'static str> {
    if qtype == 1 {
        if let Some(cached) = cache_lookup(host) {
            return Ok(DnsAnswer::A(cached));
        }
    }
    let mut name = [0; MAX_NAME];
    let len = encode(host, &mut name).ok_or("Invalid hostname or HTTP(S) address")?;
    let config = *NET_CONFIG.lock();
    let mac = super::get_my_mac().ok_or("No active Ethernet interface")?;
    if config.ip == [0; 4] {
        return Err("Configure IPv4 before resolving a hostname");
    }
    if !super::unicast(server) || server == config.ip {
        return Err("Invalid DNS server address");
    }
    let random = random().ok_or("Secure DNS query randomness unavailable")?;
    let id = random as u16;
    let port = 49152 + ((random >> 16) as u16 & 0x3fff);
    let mut pending = QUERY.lock();
    if pending.is_some() {
        return Err("A DNS query is already pending");
    }
    *pending = Some(Query {
        server,
        port,
        id,
        qtype,
        name,
        len,
        answer: None,
    });
    drop(pending);
    let result = exchange(config, mac, server, port, id, qtype, &name[..len]);
    *QUERY.lock() = None;
    if let (Ok(DnsAnswer::A(ip)), 1) = (&result, qtype) {
        cache_store(host, *ip);
    }
    result
}

fn exchange(
    config: super::NetConfig,
    mac: [u8; 6],
    server: [u8; 4],
    port: u16,
    id: u16,
    qtype: u16,
    name: &[u8],
) -> Result<DnsAnswer, &'static str> {
    let mask = u32::from_be_bytes(config.subnet);
    let hop = if (u32::from_be_bytes(config.ip) ^ u32::from_be_bytes(server)) & mask == 0 {
        server
    } else {
        config.gateway
    };
    if hop == [0; 4] {
        return Err("No IPv4 route to the DNS server");
    }
    if arp::lookup_mac(hop).is_none() {
        arp::send_arp_request(hop)?;
    }
    let start = pit::get_ticks();
    let destination = loop {
        super::poll();
        if let Some(mac) = arp::lookup_mac(hop) {
            break mac;
        }
        if elapsed(start) >= TIMEOUT_MS {
            return Err("DNS next-hop ARP timed out");
        }
        pit::delay_ms(2);
    };

    let mut query = [0; HEADER + MAX_NAME + 4];
    query[..2].copy_from_slice(&id.to_be_bytes());
    query[2] = 1; // Recursion desired
    query[5] = 1; // One question
    let end = HEADER + name.len();
    query[HEADER..end].copy_from_slice(name);
    query[end..end + 2].copy_from_slice(&qtype.to_be_bytes());
    query[end + 2..end + 4].copy_from_slice(&[0, 1]); // IN
    let mut frame = [0; 512];
    let eth_len = eth::EthHeader {
        dst_mac: destination,
        src_mac: mac,
        ether_type: eth::ETHERTYPE_IPV4,
    }
    .write_to(&mut frame);
    let ip_len = ipv4::IPV4_HEADER_MIN_LEN;
    let udp_len = udp::UdpHeader {
        src_port: port,
        dst_port: DNS_PORT,
        length: 0,
        checksum: 0,
    }
    .write_ipv4(
        &query[..end + 4],
        config.ip,
        server,
        &mut frame[eth_len + ip_len..],
    );
    ipv4::Ipv4Header {
        version_ihl: ipv4::IPV4_VERSION_IHL_MIN,
        dscp_ecn: 0,
        total_len: (ip_len + udp_len) as u16,
        id,
        flags_frag: 0x4000,
        ttl: 64,
        protocol: ipv4::IP_PROTO_UDP,
        checksum: 0,
        src_ip: config.ip,
        dst_ip: server,
    }
    .write_to(&mut frame[eth_len..eth_len + ip_len]);
    {
        let mut ctx = crate::kernel::sys_services::PacketCtx::new(crate::kernel::sys_services::HOOK_LOCAL_OUT);
        ctx.family = 4;
        ctx.proto = super::ipv4::IP_PROTO_UDP;
        ctx.src_ip = config.ip;
        ctx.dst_ip = server;
        ctx.src_port = port;
        ctx.dst_port = DNS_PORT;
        ctx.service = crate::kernel::sys_services::SVC_DNS;
        ctx.pkt_len = (ip_len + udp_len) as u32;
        if !crate::kernel::sys_services::dispatch_local_out(&ctx) {
            return Err("DNS blocked by voidgate");
        }
    }
    super::send_raw(&frame[..eth_len + ip_len + udp_len])?;
    let start = pit::get_ticks();
    loop {
        super::poll();
        if let Some(answer) = QUERY.lock().as_ref().and_then(|q| q.answer) {
            return Ok(answer);
        }
        if elapsed(start) >= TIMEOUT_MS {
            return Err("No usable DNS reply");
        }
        pit::delay_ms(2);
    }
}

fn elapsed(start: u64) -> u64 {
    pit::ticks_to_millis(pit::get_ticks().saturating_sub(start))
}

pub(super) fn receive(source: [u8; 4], destination: [u8; 4], packet: &[u8]) {
    let Some((udp, bytes)) = udp::UdpHeader::parse_ipv4(packet, source, destination) else {
        return;
    };
    let mut pending = QUERY.lock();
    let Some(q) = pending.as_mut() else { return };
    if source == q.server
        && udp.src_port == DNS_PORT
        && udp.dst_port == q.port
        && q.answer.is_none()
    {
        q.answer = answer(bytes, q.id, q.qtype, &q.name[..q.len]);
    }
}

fn word(bytes: &[u8], pos: usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        bytes.get(pos..pos + 2)?.try_into().ok()?,
    ))
}

fn name(bytes: &[u8], cursor: &mut usize, out: &mut [u8; MAX_NAME]) -> Option<usize> {
    let mut pos = *cursor;
    let mut written = 0;
    let mut jumped = false;
    for _ in 0..MAX_NAME {
        let len = usize::from(*bytes.get(pos)?);
        if len & 0xc0 == 0xc0 {
            let next = usize::from(word(bytes, pos)? & 0x3fff);
            if next < HEADER || next >= pos {
                return None;
            }
            if !jumped {
                *cursor = pos + 2;
                jumped = true;
            }
            pos = next;
            continue;
        }
        if len > 63 || written + len >= out.len() {
            return None;
        }
        out[written] = len as u8;
        written += 1;
        pos += 1;
        if len == 0 {
            if !jumped {
                *cursor = pos;
            }
            return Some(written);
        }
        out[written..written + len].copy_from_slice(bytes.get(pos..pos + len)?);
        written += len;
        pos += len;
    }
    None
}

fn answer(bytes: &[u8], id: u16, qtype: u16, question: &[u8]) -> Option<DnsAnswer> {
    if word(bytes, 0)? != id || word(bytes, 2)? & 0xfa0f != 0x8000 || word(bytes, 4)? != 1 {
        return None;
    }
    let mut cursor = HEADER;
    let mut owner = [0; MAX_NAME];
    let qlen = name(bytes, &mut cursor, &mut owner)?;
    let expected_q = {
        let mut q = [0u8; 4];
        q[0..2].copy_from_slice(&qtype.to_be_bytes());
        q[2..4].copy_from_slice(&[0, 1]);
        q
    };
    if !owner[..qlen].eq_ignore_ascii_case(question)
        || bytes.get(cursor..cursor + 4)? != expected_q
    {
        return None;
    }
    let start = cursor + 4;
    let mut expected = [0; MAX_NAME];
    expected[..qlen].copy_from_slice(question);
    let mut expected_len = qlen;
    for _ in 0..8 {
        cursor = start;
        let mut alias = None;
        for _ in 0..word(bytes, 6)? {
            let len = name(bytes, &mut cursor, &mut owner)?;
            let kind = word(bytes, cursor)?;
            let class = word(bytes, cursor + 2)?;
            let size = usize::from(word(bytes, cursor + 8)?);
            let data = cursor + 10;
            cursor = data + size;
            let payload = bytes.get(data..cursor)?;
            if class != 1 || !owner[..len].eq_ignore_ascii_case(&expected[..expected_len]) {
                continue;
            }
            if kind == 1 && size == 4 {
                let ip: [u8; 4] = payload.try_into().ok()?;
                if super::unicast(ip) {
                    return Some(DnsAnswer::A(ip));
                }
            }
            if kind == 28 && size == 16 {
                let addr: [u8; 16] = payload.try_into().ok()?;
                if super::ipv6::valid_wire_source(&addr) {
                    return Some(DnsAnswer::Aaaa(addr));
                }
            }
            if kind == 5 {
                alias = Some((data, cursor));
            }
        }
        let (mut pos, end) = alias?;
        expected_len = name(bytes, &mut pos, &mut expected)?;
        if pos != end {
            return None;
        }
    }
    None
}
