//! Pure Rust TCP/IP Network Stack for Aegis64
//!
//! Subsystems:
//!   - `eth`: Ethernet II framing (MAC address management, EtherType routing)
//!   - `arp`: Address Resolution Protocol (ARP table, request/reply generator)
//!   - `ipv4`: IPv4 packet processing, checksum computation, routing
//!   - `icmp`: Internet Control Message Protocol (Ping Echo Request / Reply)
//!   - `udp`: User Datagram Protocol
//!   - `tcp`: Transmission Control Protocol

pub mod addr;
pub mod arp;
pub mod dhcp;
pub mod dns;
pub mod eth;
pub mod firewall;
pub mod voidgate_builtin;
pub mod sntp;
pub mod weather;
pub mod http;
pub mod https_roots;
pub mod icmp;
pub mod icmpv6;
pub mod ipv4;
pub mod ipv6;
pub mod ndp;
pub mod sha512;
pub mod socket;
pub mod tcp;
pub mod quic;
pub mod tls;
pub mod tls_prim;
pub mod udp;

use core::sync::atomic::{AtomicU64, Ordering};
use crate::sync::Spinlock;

#[derive(Copy, Clone, Default, Debug)]
pub struct NetStats {
    pub rx_packets: u64,
    pub rx_bytes: u64,
    pub tx_packets: u64,
    pub tx_bytes: u64,
    pub arp_rx: u64,
    pub icmp_rx: u64,
    pub udp_rx: u64,
    pub tcp_rx: u64,
}

static RX_PACKETS: AtomicU64 = AtomicU64::new(0);
static RX_BYTES: AtomicU64 = AtomicU64::new(0);
static TX_PACKETS: AtomicU64 = AtomicU64::new(0);
static TX_BYTES: AtomicU64 = AtomicU64::new(0);
static IPV6_RX: AtomicU64 = AtomicU64::new(0);
static ARP_RX: AtomicU64 = AtomicU64::new(0);
static ICMP_RX: AtomicU64 = AtomicU64::new(0);
static UDP_RX: AtomicU64 = AtomicU64::new(0);
static TCP_RX: AtomicU64 = AtomicU64::new(0);
static LOOPBACK_PACKETS: AtomicU64 = AtomicU64::new(0);

pub fn loopback_packet_count() -> u64 {
    LOOPBACK_PACKETS.load(Ordering::Relaxed)
}

#[inline]
pub fn is_loopback_ip(ip: [u8; 4]) -> bool {
    ip[0] == 127
}

pub fn get_stats() -> NetStats {
    NetStats {
        rx_packets: RX_PACKETS.load(Ordering::Relaxed),
        rx_bytes: RX_BYTES.load(Ordering::Relaxed),
        tx_packets: TX_PACKETS.load(Ordering::Relaxed),
        tx_bytes: TX_BYTES.load(Ordering::Relaxed),
        arp_rx: ARP_RX.load(Ordering::Relaxed),
        icmp_rx: ICMP_RX.load(Ordering::Relaxed),
        udp_rx: UDP_RX.load(Ordering::Relaxed),
        tcp_rx: TCP_RX.load(Ordering::Relaxed),
    }
}

pub(crate) fn resolve_next_hop(config: &NetConfig, target_ip: [u8; 4]) -> Result<[u8; 4], &'static str> {
    let my_ip = config.ip;
    let subnet = config.subnet;
    let is_local = (target_ip[0] & subnet[0] == my_ip[0] & subnet[0])
        && (target_ip[1] & subnet[1] == my_ip[1] & subnet[1])
        && (target_ip[2] & subnet[2] == my_ip[2] & subnet[2])
        && (target_ip[3] & subnet[3] == my_ip[3] & subnet[3]);
    let hop = if is_local { target_ip } else { config.gateway };
    if hop == [0; 4] {
        Err("No IPv4 route to destination")
    } else {
        Ok(hop)
    }
}

pub(crate) fn resolve_mac_blocking(next_hop: [u8; 4], timeout_ms: u64) -> Result<[u8; 6], &'static str> {
    if let Some(m) = arp::lookup_mac(next_hop) {
        return Ok(m);
    }
    arp::send_arp_request(next_hop)?;
    let t0 = crate::drivers::pit::get_ticks();
    loop {
        poll();
        if let Some(m) = arp::lookup_mac(next_hop) {
            return Ok(m);
        }
        if crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks().saturating_sub(t0))
            >= timeout_ms
        {
            return Err("Destination host unreachable (ARP timed out)");
        }
        crate::drivers::pit::delay_ms(2);
    }
}

pub const IPV4_DEFAULT_MTU: usize = 1500;
const RX_POLL_BUDGET: usize = 16;

#[derive(Clone, Copy)]
pub struct NetConfig {
    pub ip: [u8; 4],
    pub gateway: [u8; 4],
    pub subnet: [u8; 4],
    pub dns: Option<[u8; 4]>,
}

pub static NET_CONFIG: Spinlock<NetConfig> = Spinlock::new(NetConfig {
    ip: [0; 4],
    gateway: [0; 4],
    subnet: [0; 4],
    dns: None,
});

pub struct PendingPing {
    pub target_ip: [u8; 4],
    pub identifier: u16,
    pub seq_no: u16,
    pub received: bool,
    pub reply_time_ticks: u64,
}

static PENDING_PING: Spinlock<Option<PendingPing>> = Spinlock::new(None);
static PING_ACTIVE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
#[derive(Copy, Clone)]
struct PendingPing6 {
    target_ip: [u8; 16],
    identifier: u16,
    seq_no: u16,
    received: bool,
    reply_time_ticks: u64,
}

static PENDING_PING6: Spinlock<Option<PendingPing6>> = Spinlock::new(None);
static PING6_SEQ: core::sync::atomic::AtomicU16 = core::sync::atomic::AtomicU16::new(1);

static PING_SEQ: core::sync::atomic::AtomicU16 = core::sync::atomic::AtomicU16::new(1);

struct PingGuard;

impl Drop for PingGuard {
    fn drop(&mut self) {
        *PENDING_PING.lock() = None;
        PING_ACTIVE.store(false, core::sync::atomic::Ordering::Release);
    }
}

pub fn init() {
    https_roots::init();
    crate::drivers::wlan::init();
    crate::drivers::bluetooth::init();
    crate::drivers::serial::println(
        "Network: Ethernet, Wi-Fi (PurpleDetect), and IPv4 initialized; IPv4 configuration required",
    );
}

pub fn wifi_adapter_count() -> usize {
    crate::drivers::wlan::registered_count()
}

pub fn wifi_has_adapter() -> bool {
    wifi_adapter_count() > 0
}

pub fn wifi_ready() -> bool {
    crate::drivers::wlan::any_link_up()
}

pub fn get_ip() -> [u8; 4] {
    NET_CONFIG.lock().ip
}

pub fn get_gateway() -> [u8; 4] {
    NET_CONFIG.lock().gateway
}

pub fn get_subnet() -> [u8; 4] {
    NET_CONFIG.lock().subnet
}

pub fn parse_ipv4(text: &str) -> Option<[u8; 4]> {
    let mut parts = text.split('.');
    let mut address = [0; 4];
    for octet in &mut address {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 3 || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *octet = part.parse().ok()?;
    }
    parts.next().is_none().then_some(address)
}

fn unicast(ip: [u8; 4]) -> bool {
    ip[0] != 0 && ip[0] != 127 && ip[0] < 224
}

pub fn set_config(ip: [u8; 4], gw: [u8; 4], subnet: [u8; 4]) -> Result<(), &'static str> {
    configure(ip, gw, subnet, None)
}

pub fn configure(
    ip: [u8; 4],
    gw: [u8; 4],
    subnet: [u8; 4],
    dns: Option<[u8; 4]>,
) -> Result<(), &'static str> {
    if dns.is_some_and(|server| !unicast(server) || server == ip) {
        return Err("Invalid DNS server address");
    }
    let mask = u32::from_be_bytes(subnet);
    let found = u32::from_be_bytes(ip);
    let gateway = u32::from_be_bytes(gw);
    let host = !mask;
    let valid_host = |address: u32| host <= 1 || (address & host != 0 && address & host != host);
    if mask == 0
        || mask.leading_ones() != mask.count_ones()
        || !unicast(ip)
        || !valid_host(found)
        || (gateway != 0
            && (!unicast(gw)
                || gateway == found
                || gateway & mask != found & mask
                || !valid_host(gateway)))
    {
        return Err("Invalid IPv4 address, subnet mask, or gateway");
    }
    let mut cfg = NET_CONFIG.lock();
    cfg.ip = ip;
    cfg.gateway = gw;
    cfg.subnet = subnet;
    cfg.dns = dns;
    arp::clear();
    Ok(())
}

/// Network operations provided by a bound APDRV network module
/// (ABI v2 net_* exports), when one is loaded and ready.
fn module_net() -> Option<crate::kernel::apdrv::NetOps> {
    crate::kernel::apdrv::net_ops().filter(|ops| ops.is_ready())
}

pub fn nic_is_module() -> bool {
    module_net().is_some()
}

pub fn nic_ready() -> bool {
    module_net().is_some()
        || crate::drivers::e1000e::is_ready()
        || crate::drivers::rtl8139::is_ready()
}

pub fn get_my_mac() -> Option<[u8; 6]> {
    if let Some(ops) = module_net() {
        let mac = ops.get_mac();
        if mac != [0; 6] {
            return Some(mac);
        }
    }
    if crate::drivers::e1000e::is_ready() {
        Some(crate::drivers::e1000e::mac())
    } else if crate::drivers::rtl8139::is_ready() {
        Some(crate::drivers::rtl8139::get_mac())
    } else {
        None
    }
}

pub fn poll() {
    let mut rx_buf = [0u8; 2048];
    let module = module_net();
    if module.is_none()
        && !crate::drivers::e1000e::is_ready()
        && !crate::drivers::rtl8139::is_ready()
    {
        return;
    }
    for _ in 0..RX_POLL_BUDGET {
        let len = if let Some(ops) = module {
            ops.recv(&mut rx_buf)
        } else if crate::drivers::e1000e::is_ready() {
            crate::drivers::e1000e::recv(&mut rx_buf).unwrap_or(0)
        } else {
            crate::drivers::rtl8139::recv(&mut rx_buf)
        };
        if len == 0 {
            break;
        }
        process_packet(&rx_buf[..len]);
    }
}

pub fn process_packet(data: &[u8]) {
    RX_PACKETS.fetch_add(1, Ordering::Relaxed);
    RX_BYTES.fetch_add(data.len() as u64, Ordering::Relaxed);
    let (eth_hdr, payload) = match eth::EthHeader::parse(data) {
        Some(res) => res,
        None => return,
    };
    let Some(my_mac) = get_my_mac() else { return };
    if eth_hdr.dst_mac != my_mac && eth_hdr.dst_mac != [0xff; 6] {
        return;
    }
    // Allow DHCPv4 replies (UDP src=67 dst=68) before an IPv4 address is bound.
    if eth_hdr.ether_type == eth::ETHERTYPE_IPV4 {
        if let Some((ip_hdr, ip_payload)) = ipv4::Ipv4Header::parse(payload) {
            if ip_hdr.protocol == ipv4::IP_PROTO_UDP {
                dhcp::receive(ip_hdr.src_ip, ip_payload);
            }
        }
    }
    let my_ip = get_ip();
    if my_ip == [0; 4] {
        return;
    }

    match eth_hdr.ether_type {
        eth::ETHERTYPE_ARP => {
            ARP_RX.fetch_add(1, Ordering::Relaxed);
            if let Some(arp_pkt) = arp::ArpPacket::parse(payload) {
                if arp_pkt.target_ip != my_ip
                    || arp_pkt.sender_mac != eth_hdr.src_mac
                    || (arp_pkt.opcode == arp::ARP_OP_REPLY && arp_pkt.target_mac != my_mac)
                {
                    return;
                }
                if arp_pkt.opcode == arp::ARP_OP_REPLY
                    && unicast(arp_pkt.sender_ip)
                    && arp_pkt.sender_ip != my_ip
                {
                    arp::accept_reply(arp_pkt.sender_ip, arp_pkt.sender_mac);
                }

                if arp_pkt.opcode == arp::ARP_OP_REQUEST && arp_pkt.target_ip == my_ip {
                    // Voidgate ARP hook (rate-limited when READY; emergency
                    // posture does not answer before the engine is READY).
                    let mut actx = crate::kernel::sys_services::PacketCtx::new(
                        crate::kernel::sys_services::HOOK_ARP,
                    );
                    actx.src_ip = arp_pkt.sender_ip;
                    actx.dst_ip = arp_pkt.target_ip;
                    actx.pkt_len = payload.len() as u32;
                    actx.service = crate::kernel::sys_services::SVC_ARP;
                    if !crate::kernel::sys_services::dispatch_arp(&actx) {
                        return;
                    }
                    // Send ARP reply
                    let reply_arp = arp::ArpPacket {
                        htype: 1,
                        ptype: eth::ETHERTYPE_IPV4,
                        hlen: 6,
                        plen: 4,
                        opcode: arp::ARP_OP_REPLY,
                        sender_mac: my_mac,
                        sender_ip: my_ip,
                        target_mac: arp_pkt.sender_mac,
                        target_ip: arp_pkt.sender_ip,
                    };

                    let reply_eth = eth::EthHeader {
                        dst_mac: arp_pkt.sender_mac,
                        src_mac: my_mac,
                        ether_type: eth::ETHERTYPE_ARP,
                    };

                    let mut pkt_buf = [0u8; 64];
                    let eth_len = reply_eth.write_to(&mut pkt_buf);
                    let arp_len = reply_arp.write_to(&mut pkt_buf[eth_len..]);
                    let total = eth_len + arp_len;
                    let _ = send_raw(&pkt_buf[..total]);
                }
            }
        }
        eth::ETHERTYPE_IPV6 => {
            IPV6_RX.fetch_add(1, Ordering::Relaxed);
            handle_ipv6_frame(&eth_hdr, payload);
        }
        eth::ETHERTYPE_IPV4 => {
            if let Some((ip_hdr, raw_ip_payload)) = ipv4::Ipv4Header::parse_allow_fragments(payload) {
                if ip_hdr.dst_ip != my_ip
                    || eth_hdr.dst_mac != my_mac
                    || !unicast(ip_hdr.src_ip)
                    || eth_hdr.src_mac == [0; 6]
                    || eth_hdr.src_mac[0] & 1 != 0
                {
                    return;
                }
                let reassembled_buf: alloc::vec::Vec<u8>;
                let ip_payload: &[u8] = if (ip_hdr.flags_frag & ipv4::IPV4_FRAGMENT_MASK) != 0 {
                    match voidgate_builtin::reassemble_ipv4_fragment(
                        ip_hdr.src_ip,
                        ip_hdr.dst_ip,
                        ip_hdr.id,
                        ip_hdr.protocol,
                        ip_hdr.flags_frag,
                        raw_ip_payload,
                    ) {
                        Some(full) => {
                            reassembled_buf = full;
                            &reassembled_buf
                        }
                        None => return,
                    }
                } else {
                    raw_ip_payload
                };

                let (src_port, dst_port) = if (ip_hdr.protocol == ipv4::IP_PROTO_UDP
                    || ip_hdr.protocol == ipv4::IP_PROTO_TCP)
                    && ip_payload.len() >= 4
                {
                    (
                        u16::from_be_bytes([ip_payload[0], ip_payload[1]]),
                        u16::from_be_bytes([ip_payload[2], ip_payload[3]]),
                    )
                } else {
                    (0, 0)
                };

                let tcp_flags = if ip_hdr.protocol == ipv4::IP_PROTO_TCP && ip_payload.len() >= 14 {
                    ip_payload[13]
                } else {
                    0
                };
                if firewall::filter_ipv4(
                    firewall::Direction::Ingress,
                    ip_hdr.protocol,
                    ip_hdr.src_ip,
                    ip_hdr.dst_ip,
                    src_port,
                    dst_port,
                    tcp_flags,
                    crate::drivers::pit::get_ticks(),
                ) != firewall::Verdict::Allow
                {
                    return;
                }
                {
                    let mut ctx = crate::kernel::sys_services::PacketCtx::new(
                        crate::kernel::sys_services::HOOK_LOCAL_IN,
                    );
                    ctx.family = 4;
                    ctx.proto = ip_hdr.protocol;
                    ctx.src_ip = ip_hdr.src_ip;
                    ctx.dst_ip = ip_hdr.dst_ip;
                    ctx.src_port = src_port;
                    ctx.dst_port = dst_port;
                    ctx.pkt_len = ip_hdr.total_len as u32;
                    if ip_hdr.protocol == ipv4::IP_PROTO_TCP {
                        ctx.tcp_flags = crate::kernel::sys_services::tcp_flags_of(ip_payload);
                    }
                    if ip_hdr.protocol == ipv4::IP_PROTO_ICMP && ip_payload.len() >= 2 {
                        ctx.icmp_type = ip_payload[0];
                        ctx.icmp_code = ip_payload[1];
                        // ICMP pseudo-port = identifier (conntrack pairing,
                        // mirrors semantics of the ping transmit ctx).
                        if ip_payload.len() >= 6 {
                            ctx.src_port =
                                u16::from_be_bytes([ip_payload[4], ip_payload[5]]);
                        }
                    }
                    if !crate::kernel::sys_services::dispatch_local_in(&ctx) {
                        return;
                    }
                }

                if ip_hdr.protocol == ipv4::IP_PROTO_UDP {
                    UDP_RX.fetch_add(1, Ordering::Relaxed);
                    sntp::receive(ip_hdr.src_ip, src_port, ip_payload);
                    dns::receive(ip_hdr.src_ip, my_ip, ip_payload);
                    if let Some((udp_hdr, udp_payload)) =
                        udp::UdpHeader::parse_ipv4(ip_payload, ip_hdr.src_ip, ip_hdr.dst_ip)
                    {
                        crate::net::socket::deliver_udp(
                            crate::net::addr::IpAddr::V4(ip_hdr.dst_ip),
                            crate::net::addr::IpAddr::V4(ip_hdr.src_ip),
                            udp_hdr.src_port,
                            udp_hdr.dst_port,
                            udp_payload,
                        );
                    }
                } else if ip_hdr.protocol == ipv4::IP_PROTO_TCP {
                    TCP_RX.fetch_add(1, Ordering::Relaxed);
                    tcp::receive(crate::net::addr::IpAddr::V4(ip_hdr.src_ip), crate::net::addr::IpAddr::V4(my_ip), ip_payload);
                } else if ip_hdr.protocol == ipv4::IP_PROTO_ICMP {
                    ICMP_RX.fetch_add(1, Ordering::Relaxed);
                    if let Some((icmp_pkt, icmp_payload)) = icmp::IcmpEcho::parse(ip_payload) {
                        if icmp_pkt.msg_type == icmp::ICMP_TYPE_ECHO_REQUEST {
                            // Automatically answer ping directed at us
                            send_icmp_reply(
                                ip_hdr.src_ip,
                                eth_hdr.src_mac,
                                icmp_pkt.identifier,
                                icmp_pkt.seq_no,
                                icmp_payload,
                            );
                        } else if icmp_pkt.msg_type == icmp::ICMP_TYPE_ECHO_REPLY {
                            let mut pending = PENDING_PING.lock();
                            if let Some(ref mut p) = *pending {
                                if !p.received
                                    && p.target_ip == ip_hdr.src_ip
                                    && p.identifier == icmp_pkt.identifier
                                    && p.seq_no == icmp_pkt.seq_no
                                {
                                    p.received = true;
                                    p.reply_time_ticks = crate::drivers::pit::get_ticks();
                                }
                            }
                        }
                    }
                }
            }
        }
        _ => {
            // Non-IP ethertypes (incl. IPv6 when unsupported) are dropped
            // before any hook; counted so `voidgate stats` shows why.
            crate::kernel::sys_services::note_non_ip_drop();
        }
    }
}

fn send_icmp_reply(dst_ip: [u8; 4], dst_mac: [u8; 6], id: u16, seq: u16, payload: &[u8]) {
    let my_ip = get_ip();
    let my_mac = match get_my_mac() {
        Some(m) => m,
        None => return,
    };
    let mut buf = [0u8; eth::ETH_HEADER_LEN + IPV4_DEFAULT_MTU];
    let eth_hdr = eth::EthHeader {
        dst_mac,
        src_mac: my_mac,
        ether_type: eth::ETHERTYPE_IPV4,
    };
    let eth_len = eth_hdr.write_to(&mut buf);

    let icmp_reply = icmp::IcmpEcho {
        msg_type: icmp::ICMP_TYPE_ECHO_REPLY,
        code: 0,
        checksum: 0,
        identifier: id,
        seq_no: seq,
    };
    if buf.len() < eth_len + 20 {
        return;
    }
    let icmp_len = icmp_reply.write_to(payload, &mut buf[eth_len + 20..]);
    if icmp_len == 0 {
        return;
    }

    let ip_hdr = ipv4::Ipv4Header {
        version_ihl: ipv4::IPV4_VERSION_IHL_MIN,
        dscp_ecn: 0,
        total_len: (20 + icmp_len) as u16,
        id: seq,
        flags_frag: 0x4000,
        ttl: 64,
        protocol: ipv4::IP_PROTO_ICMP,
        checksum: 0,
        src_ip: my_ip,
        dst_ip,
    };
    let ip_len = ip_hdr.write_to(&mut buf[eth_len..eth_len + 20]);
    if ip_len == 0 {
        return;
    }

    let total = eth_len + ip_len + icmp_len;
    {
        // Kernel-generated echo reply: LOCAL_OUT policy still applies
        // (design §32 row 8), tagged as the IcmpReply service. No task
        // owner is attached: this runs in whatever poll context.
        let mut ctx = crate::kernel::sys_services::PacketCtx::new(
            crate::kernel::sys_services::HOOK_LOCAL_OUT,
        );
        ctx.family = 4;
        ctx.proto = ipv4::IP_PROTO_ICMP;
        ctx.src_ip = my_ip;
        ctx.dst_ip = dst_ip;
        ctx.src_port = id; // ICMP identifier as pseudo-port (conntrack pairing)
        ctx.icmp_type = icmp::ICMP_TYPE_ECHO_REPLY;
        ctx.pkt_len = (ip_len + icmp_len) as u32;
        ctx.service = crate::kernel::sys_services::SVC_ICMP_REPLY;
        if !crate::kernel::sys_services::dispatch_local_out(&ctx) {
            return;
        }
    }
    let _ = send_raw(&buf[..total]);
}

pub fn ping(target_ip: [u8; 4]) -> Result<u64, &'static str> {
    if PING_ACTIVE
        .compare_exchange(
            false,
            true,
            core::sync::atomic::Ordering::Acquire,
            core::sync::atomic::Ordering::Relaxed,
        )
        .is_err()
    {
        return Err("Another ping is already in progress");
    }
    let _ping_guard = PingGuard;
    let config = *NET_CONFIG.lock();
    let my_ip = config.ip;

    // Native Loopback Interface (lo0: 127.0.0.0/8 or local own-IP)
    if is_loopback_ip(target_ip) || (my_ip != [0; 4] && target_ip == my_ip) {
        let start_ticks = crate::drivers::pit::get_ticks();
        let src_ip = if is_loopback_ip(target_ip) { target_ip } else { my_ip };
        let mut icmp_pkt = [0u8; 16];
        icmp_pkt[0] = 8; // Echo Request
        icmp_pkt[4..6].copy_from_slice(&0x1234u16.to_be_bytes());
        icmp_pkt[6..8].copy_from_slice(&1u16.to_be_bytes());
        icmp_pkt[8..16].copy_from_slice(b"AEGIS64!");
        let cksum = ipv4::compute_checksum(&icmp_pkt);
        icmp_pkt[2..4].copy_from_slice(&cksum.to_be_bytes());

        let mut ip_pkt = [0u8; 36];
        ip_pkt[0] = 0x45;
        ip_pkt[2..4].copy_from_slice(&36u16.to_be_bytes());
        ip_pkt[8] = 64;
        ip_pkt[9] = 1; // ICMP
        ip_pkt[12..16].copy_from_slice(&src_ip);
        ip_pkt[16..20].copy_from_slice(&target_ip);
        let ip_cksum = ipv4::compute_checksum(&ip_pkt[..20]);
        ip_pkt[10..12].copy_from_slice(&ip_cksum.to_be_bytes());
        ip_pkt[20..36].copy_from_slice(&icmp_pkt);

        if ipv4::compute_checksum(&ip_pkt[..20]) != 0 || ipv4::compute_checksum(&ip_pkt[20..36]) != 0 {
            return Err("Loopback packet checksum verification failed");
        }
        TX_PACKETS.fetch_add(1, Ordering::Relaxed);
        TX_BYTES.fetch_add(ip_pkt.len() as u64, Ordering::Relaxed);
        RX_PACKETS.fetch_add(1, Ordering::Relaxed);
        RX_BYTES.fetch_add(ip_pkt.len() as u64, Ordering::Relaxed);
        ICMP_RX.fetch_add(1, Ordering::Relaxed);
        LOOPBACK_PACKETS.fetch_add(1, Ordering::Relaxed);
        let elapsed_ms = crate::drivers::pit::ticks_to_millis(
            crate::drivers::pit::get_ticks().saturating_sub(start_ticks),
        );
        return Ok(elapsed_ms);
    }

    if my_ip == [0; 4] {
        return Err("Configure an IPv4 address before sending packets");
    }
    if !unicast(target_ip) {
        return Err("Destination IPv4 address is not unicast");
    }

    let my_mac = match get_my_mac() {
        Some(m) => m,
        None => return Err("No active Ethernet NIC online"),
    };

    let subnet = config.subnet;
    let gateway = config.gateway;

    let is_local = (target_ip[0] & subnet[0] == my_ip[0] & subnet[0])
        && (target_ip[1] & subnet[1] == my_ip[1] & subnet[1])
        && (target_ip[2] & subnet[2] == my_ip[2] & subnet[2])
        && (target_ip[3] & subnet[3] == my_ip[3] & subnet[3]);

    let next_hop = if is_local { target_ip } else { gateway };
    if next_hop == [0; 4] {
        return Err("No IPv4 route to destination");
    }

    // Resolve next-hop MAC via dynamic ARP cache or request
    let mut dst_mac_opt = arp::lookup_mac(next_hop);
    if dst_mac_opt.is_none() {
        arp::send_arp_request(next_hop)?;
        for _ in 0..60 {
            poll();
            if let Some(m) = arp::lookup_mac(next_hop) {
                dst_mac_opt = Some(m);
                break;
            }
            crate::drivers::pit::delay_ms(2);
        }
    }

    let dst_mac = match dst_mac_opt {
        Some(m) => m,
        None => return Err("Destination host unreachable (ARP resolution failed)"),
    };

    let ident: u16 = 0xAE64;
    let start_ticks = crate::drivers::pit::get_ticks();
    let seq = PING_SEQ.fetch_add(1, core::sync::atomic::Ordering::SeqCst);

    // Register pending ping before sending
    {
        let mut pending = PENDING_PING.lock();
        *pending = Some(PendingPing {
            target_ip,
            identifier: ident,
            seq_no: seq,
            received: false,
            reply_time_ticks: 0,
        });
    }

    let mut buf = [0u8; IPV4_DEFAULT_MTU];
    let eth_hdr = eth::EthHeader {
        dst_mac,
        src_mac: my_mac,
        ether_type: eth::ETHERTYPE_IPV4,
    };
    let eth_len = eth_hdr.write_to(&mut buf);

    let payload = b"Aegis64 Pure Rust ICMP Echo Ping";
    let icmp_echo = icmp::IcmpEcho {
        msg_type: icmp::ICMP_TYPE_ECHO_REQUEST,
        code: 0,
        checksum: 0,
        identifier: ident,
        seq_no: seq,
    };
    let mut icmp_buf = [0u8; 256];
    let icmp_len = icmp_echo.write_to(payload, &mut icmp_buf);

    let ip_hdr = ipv4::Ipv4Header {
        version_ihl: ipv4::IPV4_VERSION_IHL_MIN,
        dscp_ecn: 0,
        total_len: (20 + icmp_len) as u16,
        id: seq,
        flags_frag: 0x4000,
        ttl: 64,
        protocol: ipv4::IP_PROTO_ICMP,
        checksum: 0,
        src_ip: my_ip,
        dst_ip: target_ip,
    };
    let ip_len = ip_hdr.write_to(&mut buf[eth_len..]);
    buf[eth_len + ip_len..eth_len + ip_len + icmp_len].copy_from_slice(&icmp_buf[..icmp_len]);

    let total = (eth_len + ip_len + icmp_len).max(60);
    {
        let mut ctx = crate::kernel::sys_services::PacketCtx::new(
            crate::kernel::sys_services::HOOK_LOCAL_OUT,
        );
        ctx.family = 4;
        ctx.proto = ipv4::IP_PROTO_ICMP;
        ctx.src_ip = my_ip;
        ctx.dst_ip = target_ip;
        ctx.src_port = ident;
        ctx.icmp_type = icmp::ICMP_TYPE_ECHO_REQUEST;
        ctx.pkt_len = total as u32;
        ctx.service = crate::kernel::sys_services::SVC_SYSTEM;
        let (uid, h1, h2, pid, has_app) = crate::kernel::sys_services::current_identity();
        ctx.owner_uid = uid;
        ctx.owner_pid = pid;
        ctx.owner_app_hash = h1;
        ctx.owner_app_hash2 = h2;
        ctx.has_owner = 1;
        ctx.has_app = has_app as u8;
        if !crate::kernel::sys_services::dispatch_local_out(&ctx) {
            *PENDING_PING.lock() = None;
            return Err("blocked by voidgate");
        }
    }
    send_raw(&buf[..total])?;

    // Hardware poll loop waiting for actual ICMP Echo Reply
    let mut reply_received = false;
    let mut elapsed_ms: u64 = 0;

    for _ in 0..60 {
        poll();
        {
            let pending = PENDING_PING.lock();
            if let Some(ref p) = *pending {
                if p.received {
                    reply_received = true;
                    elapsed_ms = crate::drivers::pit::ticks_to_millis(
                        p.reply_time_ticks.saturating_sub(start_ticks),
                    )
                    .max(1);
                    break;
                }
            }
        }
        crate::drivers::pit::delay_ms(2);
    }

    if reply_received {
        Ok(elapsed_ms)
    } else {
        Err("Request timed out (no ICMP Echo Reply received)")
    }
}

// ── IPv6: receive handling, ND resolution, transmit, ping6 ──────────

const IPV6_HOP_LIMIT: u8 = 64;

/// Outbound IPv6 source for `dst`: link-local for link-local and
/// multicast destinations, otherwise the global address when configured.
pub(crate) fn ipv6_source_for(dst: &[u8; 16]) -> Option<[u8; 16]> {
    ndp::ensure_init();
    let cfg = ndp::config();
    if !cfg.initialized {
        return None;
    }
    if ipv6::is_link_local(dst) || ipv6::is_multicast(dst) {
        Some(cfg.link_local)
    } else {
        cfg.global.or(Some(cfg.link_local))
    }
}

/// Build and transmit an IPv6 frame to a known link-layer destination.
/// Policy: Voidgate LOCAL_OUT (family=6, first 4 address bytes in the
/// frozen 4-byte ctx fields) then POSTROUTE in `send_raw`.
fn send_ipv6_frame(
    src: &[u8; 16],
    dst: &[u8; 16],
    dst_mac: [u8; 6],
    next_header: u8,
    payload: &[u8],
    service: u32,
    src_port: u16,
    dst_port: u16,
) -> Result<(), &'static str> {
    let my_mac = get_my_mac().ok_or("No active Ethernet NIC online")?;
    let mut buf = [0u8; eth::ETH_HEADER_LEN + ipv6::IPV6_MIN_MTU];
    if payload.len() + ipv6::IPV6_HEADER_LEN > ipv6::IPV6_MIN_MTU {
        return Err("IPv6 payload exceeds minimum MTU");
    }
    let eth_len = eth::EthHeader {
        dst_mac,
        src_mac: my_mac,
        ether_type: eth::ETHERTYPE_IPV6,
    }
    .write_to(&mut buf);
    let hdr_len = ipv6::Ipv6Header {
        traffic_class: 0,
        flow_label: 0,
        payload_len: payload.len() as u16,
        next_header,
        hop_limit: IPV6_HOP_LIMIT,
        src_ip: *src,
        dst_ip: *dst,
    }
    .write_to(&mut buf[eth_len..]);
    buf[eth_len + hdr_len..eth_len + hdr_len + payload.len()].copy_from_slice(payload);
    {
        let mut ctx = crate::kernel::sys_services::PacketCtx::new(
            crate::kernel::sys_services::HOOK_LOCAL_OUT,
        );
        ctx.family = 6;
        ctx.proto = next_header;
        ctx.src_ip = [src[0], src[1], src[2], src[3]];
        ctx.dst_ip = [dst[0], dst[1], dst[2], dst[3]];
        ctx.pkt_len = (hdr_len + payload.len()) as u32;
        ctx.service = service;
        ctx.src_port = src_port;
        ctx.dst_port = dst_port;
        if next_header == ipv6::NEXT_HEADER_ICMPV6 && payload.len() >= 8 {
            // ICMPv6 identifier as pseudo-port (conntrack pairing,
            // mirrors the IPv4 ping path).
            ctx.src_port = u16::from_be_bytes([payload[4], payload[5]]);
        }
        let (uid, h1, h2, pid, has_app) = crate::kernel::sys_services::current_identity();
        ctx.owner_uid = uid;
        ctx.owner_pid = pid;
        ctx.owner_app_hash = h1;
        ctx.owner_app_hash2 = h2;
        ctx.has_owner = 1;
        ctx.has_app = has_app as u8;
        if !crate::kernel::sys_services::dispatch_local_out(&ctx) {
            return Err("blocked by voidgate");
        }
    }
    send_raw(&buf[..eth_len + hdr_len + payload.len()])
}

/// Resolve `dst` (sending a neighbor solicitation if needed) and send.
pub fn send_ipv6(
    dst: &[u8; 16],
    next_header: u8,
    payload: &[u8],
    service: u32,
) -> Result<(), &'static str> {
    let src = ipv6_source_for(dst).ok_or("IPv6 not initialized (no NIC)")?;
    let cfg = ndp::config();
    let mut mac = ndp::next_hop_mac(dst, &src, cfg.prefix_len);
    if mac.is_none() {
        // Neighbor solicitation for the next hop (on-link dst or gateway).
        let target = if ipv6::is_link_local(dst) || ndp::same_prefix(&src, dst, cfg.prefix_len) {
            *dst
        } else {
            cfg.gateway.ok_or("No IPv6 route to destination")?
        };
        let mut ns = [0u8; 64];
        let mac_opt = get_my_mac();
        let n = icmpv6::write_neighbor_solicit(&src, &target, mac_opt.as_ref(), &mut ns)
            .ok_or("IPv6 NS build failed")?;
        let sol_mac = {
            let sol = ipv6::solicited_node(&target);
            let mut m = [0x33, 0x33, 0, 0, 0, 0];
            m[2..].copy_from_slice(&sol[12..16]);
            m
        };
        ndp::note_request(target);
        send_ipv6_frame(&src, &ipv6::solicited_node(&target), sol_mac, ipv6::NEXT_HEADER_ICMPV6, &ns[..n], crate::kernel::sys_services::SVC_SYSTEM, 0, 0)?;
        let start = crate::drivers::pit::get_ticks();
        while mac.is_none() {
            poll();
            mac = ndp::lookup(&target);
            if crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks().saturating_sub(start)) >= 2000 {
                return Err("IPv6 neighbor unreachable (no advertisement)");
            }
        }
    }
    send_ipv6_frame(&src, dst, mac.unwrap(), next_header, payload, service, 0, 0)
}

/// `send_ipv6` carrying transport ports into the Voidgate policy
/// context (TCP/UDP outbound).
pub(crate) fn send_ipv6_ports(
    dst: &[u8; 16],
    next_header: u8,
    payload: &[u8],
    service: u32,
    src_port: u16,
    dst_port: u16,
) -> Result<(), &'static str> {
    let src = ipv6_source_for(dst).ok_or("IPv6 not initialized (no NIC)")?;
    let cfg = ndp::config();
    let mut mac = ndp::next_hop_mac(dst, &src, cfg.prefix_len);
    if mac.is_none() {
        let target = if ipv6::is_link_local(dst) || ndp::same_prefix(&src, dst, cfg.prefix_len) {
            *dst
        } else {
            cfg.gateway.ok_or("No IPv6 route to destination")?
        };
        let mut ns = [0u8; 64];
        let mac_opt = get_my_mac();
        let n = icmpv6::write_neighbor_solicit(&src, &target, mac_opt.as_ref(), &mut ns)
            .ok_or("IPv6 NS build failed")?;
        let sol = ipv6::solicited_node(&target);
        let mut sol_mac = [0x33, 0x33, 0, 0, 0, 0];
        sol_mac[2..].copy_from_slice(&sol[12..16]);
        ndp::note_request(target);
        send_ipv6_frame(&src, &sol, sol_mac, ipv6::NEXT_HEADER_ICMPV6, &ns[..n], crate::kernel::sys_services::SVC_SYSTEM, 0, 0)?;
        let start = crate::drivers::pit::get_ticks();
        while mac.is_none() {
            poll();
            mac = ndp::lookup(&target);
            if crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks().saturating_sub(start)) >= 2000 {
                return Err("IPv6 neighbor unreachable (no advertisement)");
            }
        }
    }
    let tcp_flags = if next_header == ipv6::NEXT_HEADER_TCP && payload.len() >= 14 {
        payload[13]
    } else {
        0
    };
    if voidgate_builtin::evaluate_ipv6(
        crate::kernel::sys_services::HOOK_LOCAL_OUT,
        next_header,
        src,
        *dst,
        src_port,
        dst_port,
        tcp_flags,
        payload.len() as u32,
    ) != crate::kernel::sys_services::VERDICT_ALLOW
    {
        return Err("Blocked by VoidGate IPv6 policy");
    }
    send_ipv6_frame(&src, dst, mac.unwrap(), next_header, payload, service, src_port, dst_port)
}

/// Reply address for an inbound packet: the packet's destination when it
/// was unicast to us, else our link-local.
fn ipv6_reply_source(dst: &[u8; 16]) -> Option<[u8; 16]> {
    if ndp::is_ours(dst) {
        Some(*dst)
    } else {
        let cfg = ndp::config();
        if cfg.initialized {
            Some(cfg.link_local)
        } else {
            None
        }
    }
}

/// Validate a Prefix Information option carried by a raw RA body: the
/// option must describe `prefix`, carry the on-link flag, a non-zero valid
/// lifetime, and a prefix that is neither multicast nor link-local.
fn ra_prefix_valid(body: &[u8], prefix: &[u8; 16], prefix_len: u8) -> bool {
    if prefix_len == 0
        || prefix_len > 128
        || ipv6::is_multicast(prefix)
        || ipv6::is_link_local(prefix)
        || ipv6::is_unspecified(prefix)
    {
        return false;
    }
    let mut at = 16usize; // RA fixed part before options
    while at + 2 <= body.len() {
        let opt_type = body[at];
        let opt_len = body[at + 1] as usize * 8;
        if opt_len == 0 || at + opt_len > body.len() {
            break;
        }
        if opt_type == icmpv6::OPT_PREFIX_INFO && opt_len >= 32 {
            let on_link = body[at + 3] & icmpv6::PREFIX_FLAG_ON_LINK != 0;
            let valid = u32::from_be_bytes([
                body[at + 4],
                body[at + 5],
                body[at + 6],
                body[at + 7],
            ]);
            return on_link && valid > 0 && &body[at + 16..at + 32] == &prefix[..];
        }
        at += opt_len;
    }
    false
}

fn handle_ipv6_frame(eth_hdr: &eth::EthHeader, payload: &[u8]) {
    ndp::ensure_init();
    let Some((hdr, body, next_header)) = ipv6::Ipv6Header::parse(payload) else {
        return;
    };
    if !ipv6::valid_wire_source(&hdr.src_ip) || !ndp::accepts_dst(&hdr.dst_ip) {
        return;
    }
    match next_header {
        ipv6::NEXT_HEADER_ICMPV6 => {
            let parsed = icmpv6::parse(&hdr.src_ip, &hdr.dst_ip, body);
            match parsed {
                Some(icmpv6::Parsed::EchoRequest { id, seq, payload }) => {
                    // Policy gate identical to IPv4 ICMP inbound.
                    let mut ctx = crate::kernel::sys_services::PacketCtx::new(
                        crate::kernel::sys_services::HOOK_LOCAL_IN,
                    );
                    ctx.family = 6;
                    ctx.proto = ipv6::NEXT_HEADER_ICMPV6;
                    ctx.src_ip = [hdr.src_ip[0], hdr.src_ip[1], hdr.src_ip[2], hdr.src_ip[3]];
                    ctx.dst_ip = [hdr.dst_ip[0], hdr.dst_ip[1], hdr.dst_ip[2], hdr.dst_ip[3]];
                    ctx.icmp_type = icmpv6::TYPE_ECHO_REQUEST;
                    ctx.src_port = id;
                    ctx.pkt_len = body.len() as u32;
                    if !crate::kernel::sys_services::dispatch_local_in(&ctx) {
                        return;
                    }
                    if let Some(src) = ipv6_reply_source(&hdr.dst_ip) {
                        let mut out = [0u8; 1500];
                        if let Some(n) = icmpv6::write_echo(
                            &src,
                            &hdr.src_ip,
                            false,
                            id,
                            seq,
                            payload,
                            &mut out,
                        ) {
                            let _ = send_ipv6_frame(
                                &src,
                                &hdr.src_ip,
                                eth_hdr.src_mac,
                                ipv6::NEXT_HEADER_ICMPV6,
                                &out[..n],
                                crate::kernel::sys_services::SVC_ICMP_REPLY,
                                0,
                                0,
                            );
                        }
                    }
                }
                Some(icmpv6::Parsed::EchoReply { id, seq }) => {
                    let mut ctx = crate::kernel::sys_services::PacketCtx::new(
                        crate::kernel::sys_services::HOOK_LOCAL_IN,
                    );
                    ctx.family = 6;
                    ctx.proto = ipv6::NEXT_HEADER_ICMPV6;
                    ctx.src_ip = [hdr.src_ip[0], hdr.src_ip[1], hdr.src_ip[2], hdr.src_ip[3]];
                    ctx.dst_ip = [hdr.dst_ip[0], hdr.dst_ip[1], hdr.dst_ip[2], hdr.dst_ip[3]];
                    ctx.icmp_type = icmpv6::TYPE_ECHO_REPLY;
                    ctx.src_port = id;
                    ctx.pkt_len = body.len() as u32;
                    if !crate::kernel::sys_services::dispatch_local_in(&ctx) {
                        return;
                    }
                    let mut pending = PENDING_PING6.lock();
                    if let Some(p) = pending.as_mut() {
                        // Match the source like the IPv4 path: a spoofed
                        // echo reply from another host must not count.
                        if !p.received
                            && p.target_ip == hdr.src_ip
                            && p.identifier == id
                            && p.seq_no == seq
                        {
                            p.received = true;
                            p.reply_time_ticks = crate::drivers::pit::get_ticks();
                        }
                    }
                }
                Some(icmpv6::Parsed::NeighborSolicit { target, source_mac }) => {
                    if hdr.hop_limit != 255 {
                        return; // ND requires hop limit 255 (RFC 4861)
                    }
                    if let Some(mac) = source_mac {
                        // Cache the source only if we asked for it: an
                        // unsolicited solicitation must not poison NDP.
                        if !ipv6::is_unspecified(&hdr.src_ip)
                            && ndp::consume_pending(&hdr.src_ip)
                        {
                            ndp::insert(hdr.src_ip, mac);
                        }
                    }
                    if ndp::is_ours(&target) {
                        let src = if ipv6::is_unspecified(&hdr.src_ip) {
                            ipv6::ALL_NODES // DAD probe: advertise to all-nodes
                        } else {
                            hdr.src_ip
                        };
                        let mut na = [0u8; 64];
                        if let Some(n) = icmpv6::write_neighbor_advert(
                            &target,
                            &src,
                            &target,
                            get_my_mac().as_ref(),
                            &mut na,
                        ) {
                            let dst_mac = if ipv6::is_multicast(&src) {
                                let mut m = [0x33, 0x33, 0, 0, 0, 0];
                                m[2..].copy_from_slice(&src[12..16]);
                                m
                            } else {
                                eth_hdr.src_mac
                            };
                            let _ = send_ipv6_frame(
                                &target,
                                &src,
                                dst_mac,
                                ipv6::NEXT_HEADER_ICMPV6,
                                &na[..n],
                                crate::kernel::sys_services::SVC_ARP,
                                0,
                                0,
                            );
                        }
                    }
                }
                Some(icmpv6::Parsed::NeighborAdvert { target, target_mac, .. }) => {
                    if hdr.hop_limit != 255 {
                        return; // ND requires hop limit 255 (RFC 4861)
                    }
                    let mac = target_mac.or_else(|| {
                        if ipv6::valid_wire_source(&hdr.src_ip) {
                            Some(eth_hdr.src_mac)
                        } else {
                            None
                        }
                    });
                    // Only advertisements answering our own solicitation
                    // enter the cache (ARP pending discipline).
                    if let Some(mac) = mac.filter(|_| ndp::consume_pending(&target)) {
                        ndp::insert(target, mac);
                        let mut a = [0u8; 64];
                        let n = ipv6::format_addr(&target, &mut a);
                        crate::drivers::serial::print("IPv6: neighbor ");
                        crate::drivers::serial::print(core::str::from_utf8(&a[..n]).unwrap_or("?"));
                        crate::drivers::serial::print(" is at ");
                        crate::drivers::serial::print_hex(mac[0] as u64);
                        crate::drivers::serial::print(":");
                        crate::drivers::serial::print_hex(mac[1] as u64);
                        crate::drivers::serial::print(":");
                        crate::drivers::serial::print_hex(mac[2] as u64);
                        crate::drivers::serial::print(":");
                        crate::drivers::serial::print_hex(mac[3] as u64);
                        crate::drivers::serial::print(":");
                        crate::drivers::serial::print_hex(mac[4] as u64);
                        crate::drivers::serial::print(":");
                        crate::drivers::serial::println("");
                    }
                }
                Some(icmpv6::Parsed::RouterAdvert(ra)) => {
                    if hdr.hop_limit != 255
                        || !ipv6::is_link_local(&hdr.src_ip)
                        || ndp::is_ours(&hdr.src_ip)
                    {
                        return; // ND requires hop limit 255 and a link-local router
                    }
                    // The advertised source MAC must agree with the frame.
                    if ra.source_mac.is_some_and(|mac| mac != eth_hdr.src_mac) {
                        return;
                    }
                    // Router Lifetime is 0 or within [MaxRtrAdvInterval,
                    // 9000] seconds (RFC 4861 §6.1.2 / §6.3.4).
                    if ra.router_lifetime != 0 && !(4..=9000).contains(&ra.router_lifetime) {
                        return;
                    }
                    let mut ra = ra;
                    // Apply a prefix only when its raw option says on-link,
                    // is still valid, and is not link-local/multicast: a
                    // bogus RA must not rewrite our global address.
                    if let Some((prefix, prefix_len)) = ra.prefix {
                        if !ra_prefix_valid(body, &prefix, prefix_len) {
                            ra.prefix = None;
                            ra.prefix_autonomous = false;
                        }
                    }
                    crate::drivers::serial::println("IPv6: router advertisement received");
                    if let Some(mac) = ra.source_mac {
                        if ipv6::valid_wire_source(&hdr.src_ip) && ndp::consume_pending(&hdr.src_ip) {
                            ndp::insert(hdr.src_ip, mac);
                        }
                    }
                    if ra.router_lifetime > 0 {
                        ndp::set_gateway(hdr.src_ip);
                    }
                    if ndp::apply_ra(&ra) {
                        let mut buf = [0u8; 64];
                        let cfg = ndp::config();
                        if let Some(g) = cfg.global {
                            let n = ipv6::format_addr(&g, &mut buf);
                            crate::drivers::serial::print("IPv6: SLAAC address ");
                            crate::drivers::serial::println(core::str::from_utf8(&buf[..n]).unwrap_or("?"));
                        }
                    }
                }
                _ => {}
            }
        }
        ipv6::NEXT_HEADER_UDP => {
            // Verify the mandatory IPv6 UDP checksum before anything sees
            // the payload.
            let Some((udp_hdr, udp_payload)) =
                udp::UdpHeader::parse_ipv6(body, hdr.src_ip, hdr.dst_ip)
            else {
                return;
            };
            let mut ctx = crate::kernel::sys_services::PacketCtx::new(
                crate::kernel::sys_services::HOOK_LOCAL_IN,
            );
            ctx.family = 6;
            ctx.proto = next_header;
            ctx.src_ip = [hdr.src_ip[0], hdr.src_ip[1], hdr.src_ip[2], hdr.src_ip[3]];
            ctx.dst_ip = [hdr.dst_ip[0], hdr.dst_ip[1], hdr.dst_ip[2], hdr.dst_ip[3]];
            ctx.src_port = udp_hdr.src_port;
            ctx.dst_port = udp_hdr.dst_port;
            ctx.pkt_len = body.len() as u32;
            if voidgate_builtin::evaluate_ipv6(
                crate::kernel::sys_services::HOOK_LOCAL_IN,
                next_header,
                hdr.src_ip,
                hdr.dst_ip,
                udp_hdr.src_port,
                udp_hdr.dst_port,
                0,
                body.len() as u32,
            ) != crate::kernel::sys_services::VERDICT_ALLOW
                || !crate::kernel::sys_services::dispatch_local_in(&ctx)
            {
                return;
            }
            UDP_RX.fetch_add(1, Ordering::Relaxed);
            crate::net::socket::deliver_udp(
                crate::net::addr::IpAddr::V6(hdr.dst_ip),
                crate::net::addr::IpAddr::V6(hdr.src_ip),
                udp_hdr.src_port,
                udp_hdr.dst_port,
                udp_payload,
            );
        }
        ipv6::NEXT_HEADER_TCP => {
            let (src_port, dst_port) = if body.len() >= 4 {
                (
                    u16::from_be_bytes([body[0], body[1]]),
                    u16::from_be_bytes([body[2], body[3]]),
                )
            } else {
                (0, 0)
            };
            let mut ctx = crate::kernel::sys_services::PacketCtx::new(
                crate::kernel::sys_services::HOOK_LOCAL_IN,
            );
            ctx.family = 6;
            ctx.proto = next_header;
            ctx.src_ip = [hdr.src_ip[0], hdr.src_ip[1], hdr.src_ip[2], hdr.src_ip[3]];
            ctx.dst_ip = [hdr.dst_ip[0], hdr.dst_ip[1], hdr.dst_ip[2], hdr.dst_ip[3]];
            ctx.src_port = src_port;
            ctx.dst_port = dst_port;
            ctx.pkt_len = body.len() as u32;
            let tcp_flags = if body.len() >= 14 { body[13] } else { 0 };
            if voidgate_builtin::evaluate_ipv6(
                crate::kernel::sys_services::HOOK_LOCAL_IN,
                next_header,
                hdr.src_ip,
                hdr.dst_ip,
                src_port,
                dst_port,
                tcp_flags,
                body.len() as u32,
            ) != crate::kernel::sys_services::VERDICT_ALLOW
                || !crate::kernel::sys_services::dispatch_local_in(&ctx)
            {
                return;
            }
            TCP_RX.fetch_add(1, Ordering::Relaxed);
            tcp::receive(
                crate::net::addr::IpAddr::V6(hdr.src_ip),
                crate::net::addr::IpAddr::V6(hdr.dst_ip),
                body,
            );
        }
        _ => {}
    }
}

/// Send a Router Solicitation (best effort) so routers can advertise
/// prefixes/gateway when SLAAC is desired.
pub fn send_router_solicit() {
    ndp::ensure_init();
    let cfg = ndp::config();
    if !cfg.initialized {
        return;
    }
    // ICMPv6 RS: type 133, code 0, checksum, reserved, optional source LL.
    let src = cfg.link_local;
    let dst = ipv6::ALL_ROUTERS;
    let mac = get_my_mac();
    let mut body = alloc::vec![0u8; 4];
    if mac.is_some() {
        body.extend_from_slice(&[1, 1]);
        body.extend_from_slice(&mac.unwrap());
    }
    let mut msg = alloc::vec![0u8; 4 + body.len()];
    msg[0] = 133;
    msg[4..].copy_from_slice(&body);
    let csum = ipv6::pseudo_header_checksum(&src, &dst, ipv6::NEXT_HEADER_ICMPV6, &msg);
    msg[2..4].copy_from_slice(&csum.to_be_bytes());
    let m = [0x33, 0x33, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2];
    let mut dst_mac = [0x33, 0x33, 0, 0, 0, 0];
    dst_mac[2..].copy_from_slice(&m[12..16]);
    let _ = m;
    let _ = send_ipv6_frame(
        &src,
        &dst,
        dst_mac,
        ipv6::NEXT_HEADER_ICMPV6,
        &msg,
        crate::kernel::sys_services::SVC_SYSTEM,
        0,
        0,
    );
    // Brief window for an RA to arrive.
    let start = crate::drivers::pit::get_ticks();
    while crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks().saturating_sub(start)) < 500 {
        poll();
        crate::drivers::pit::delay_ms(10);
    }
}

/// `ping6`: ICMPv6 echo to the target (literal address). Returns RTT ms.
pub fn ping6(target_ip: [u8; 16]) -> Result<u64, &'static str> {
    if !ipv6::valid_wire_source(&target_ip) {
        return Err("Destination IPv6 address is not unicast");
    }
    if ndp::is_ours(&target_ip) {
        return Ok(0); // native loopback (own address)
    }
    let src = ipv6_source_for(&target_ip).ok_or("IPv6 not initialized (no NIC)")?;
    let ident: u16 = 0x6E64;
    let seq = PING6_SEQ.fetch_add(1, core::sync::atomic::Ordering::SeqCst);
    {
        let mut pending = PENDING_PING6.lock();
        *pending = Some(PendingPing6 {
            target_ip,
            identifier: ident,
            seq_no: seq,
            received: false,
            reply_time_ticks: 0,
        });
    }
    let mut msg = [0u8; 128];
    let payload = b"Aegis64 Pure Rust ICMPv6 Echo Ping";
    let n = icmpv6::write_echo(&src, &target_ip, true, ident, seq, payload, &mut msg)
        .ok_or("ICMPv6 build failed")?;
    let start = crate::drivers::pit::get_ticks();
    let send_result = send_ipv6(
        &target_ip,
        ipv6::NEXT_HEADER_ICMPV6,
        &msg[..n],
        crate::kernel::sys_services::SVC_SYSTEM,
    );
    if let Err(e) = send_result {
        *PENDING_PING6.lock() = None;
        return Err(e);
    }
    let mut result = Err("IPv6 ping timed out");
    for _ in 0..300 {
        poll();
        {
            let pending = PENDING_PING6.lock();
            if let Some(p) = pending.as_ref() {
                if p.received {
                    result = Ok(crate::drivers::pit::ticks_to_millis(
                        p.reply_time_ticks.saturating_sub(start),
                    ));
                    break;
                }
            }
        }
        crate::drivers::pit::delay_ms(10);
    }
    *PENDING_PING6.lock() = None;
    result
}

/// Resolve an AAAA record for `host` (DNS) and ping it.
pub fn ping6_host(host: &str) -> Result<u64, &'static str> {
    if let Some(addr) = ipv6::parse_addr(host) {
        return ping6(addr);
    }
    let addr = dns::resolve_aaaa_auto(host).ok_or("No AAAA record resolved")?;
    ping6(addr)
}

/// `ipv6config` shell support: show current configuration.
pub fn ipv6_config_text() -> alloc::string::String {
    ndp::ensure_init();
    let cfg = ndp::config();
    let mut out = alloc::string::String::new();
    let mut buf = [0u8; 64];
    if !cfg.initialized {
        out.push_str("IPv6: not initialized (no Ethernet NIC)
");
        return out;
    }
    let n = ipv6::format_addr(&cfg.link_local, &mut buf);
    out.push_str("IPv6 link-local: ");
    out.push_str(core::str::from_utf8(&buf[..n]).unwrap_or("?"));
    out.push_str("/64
");
    match cfg.global {
        Some(g) => {
            let n = ipv6::format_addr(&g, &mut buf);
            out.push_str("IPv6 global:     ");
            out.push_str(core::str::from_utf8(&buf[..n]).unwrap_or("?"));
            out.push_str("/");
            out.push_str(&alloc::format!("{}", cfg.prefix_len));
            out.push('\n');
        }
        None => out.push_str("IPv6 global:     (none; use 'ipv6config <addr>/<prefix> [gateway]' or await a router advertisement)
"),
    }
    match cfg.gateway {
        Some(gw) => {
            let n = ipv6::format_addr(&gw, &mut buf);
            out.push_str("IPv6 gateway:    ");
            out.push_str(core::str::from_utf8(&buf[..n]).unwrap_or("?"));
            out.push('\n');
        }
        None => out.push_str("IPv6 gateway:    (none)
"),
    }
    out
}

pub fn send_raw(packet: &[u8]) -> Result<(), &'static str> {
    if !crate::kernel::sys_services::dispatch_postroute(packet) {
        return Err("blocked by voidgate POSTROUTE");
    }
    let res = if let Some(ops) = module_net() {
        ops.send(packet)
    } else if crate::drivers::e1000e::is_ready() {
        if crate::drivers::e1000e::send(packet) {
            Ok(())
        } else {
            Err("e1000e transmit failed")
        }
    } else if crate::drivers::rtl8139::is_ready() {
        crate::drivers::rtl8139::send(packet)
    } else {
        Err("No network interface available for transmission")
    };
    if res.is_ok() {
        TX_PACKETS.fetch_add(1, Ordering::Relaxed);
        TX_BYTES.fetch_add(packet.len() as u64, Ordering::Relaxed);
    }
    res
}

pub fn wifi_tx_frame(slot: usize, frame: &[u8]) -> Result<(), &'static str> {
    crate::drivers::wlan::tx_frame_checked(slot, frame)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WifiAuthState {
    Disconnected,
    Scanning,
    SaeCommit,
    SaeConfirm,
    FourWayHandshake,
    Connected,
}

static WIFI_STATE: crate::sync::Spinlock<WifiAuthState> =
    crate::sync::Spinlock::new(WifiAuthState::Disconnected);

pub fn wifi_auth_state() -> WifiAuthState {
    *WIFI_STATE.lock()
}

pub fn set_wifi_auth_state(state: WifiAuthState) {
    *WIFI_STATE.lock() = state;
}

/// NAPI-style batched RX polling: drains up to `max_frames` packets in one
/// pass to maximize TCP/QUIC throughput while bounding per-tick latency.
pub fn poll_batch(max_frames: usize) -> usize {
    let budget = max_frames.clamp(1, 32);
    for _ in 0..budget {
        poll();
    }
    budget
}
