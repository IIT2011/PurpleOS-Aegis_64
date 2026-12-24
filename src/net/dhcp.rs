//! Pure Rust DHCPv4 Client (RFC 2131) for Aegis64

use super::{eth, ipv4, udp};
use crate::drivers::pit;
use crate::sync::Spinlock;

pub const DHCP_CLIENT_PORT: u16 = 68;
pub const DHCP_SERVER_PORT: u16 = 67;

const DHCP_OP_BOOTREQUEST: u8 = 1;
const DHCP_OP_BOOTREPLY: u8 = 2;
const DHCP_MAGIC_COOKIE: [u8; 4] = [99, 130, 83, 99];

const OPT_SUBNET_MASK: u8 = 1;
const OPT_ROUTER: u8 = 3;
const OPT_DNS_SERVER: u8 = 6;
const OPT_REQUESTED_IP: u8 = 50;
const OPT_LEASE_TIME: u8 = 51;
const OPT_MSG_TYPE: u8 = 53;
const OPT_SERVER_ID: u8 = 54;
const OPT_PARAM_REQ_LIST: u8 = 55;
const OPT_END: u8 = 255;

const DHCPDISCOVER: u8 = 1;
const DHCPOFFER: u8 = 2;
const DHCPREQUEST: u8 = 3;
const DHCPACK: u8 = 5;
const DHCPNAK: u8 = 6;

#[derive(Copy, Clone, Debug)]
pub struct DhcpLease {
    pub ip: [u8; 4],
    pub subnet: [u8; 4],
    pub gateway: [u8; 4],
    pub dns: Option<[u8; 4]>,
    pub server_ip: [u8; 4],
    pub lease_secs: u32,
}

#[derive(Copy, Clone)]
struct PendingDhcp {
    xid: u32,
    mac: [u8; 6],
    offer: Option<DhcpLease>,
    ack: Option<DhcpLease>,
    nak: bool,
}

static PENDING_DHCP: Spinlock<Option<PendingDhcp>> = Spinlock::new(None);
static LAST_LEASE: Spinlock<Option<DhcpLease>> = Spinlock::new(None);

pub fn last_lease() -> Option<DhcpLease> {
    *LAST_LEASE.lock()
}

fn next_xid() -> u32 {
    let mut b = [0u8; 4];
    crate::crypto::fill_random(&mut b);
    let x = u32::from_be_bytes(b);
    if x == 0 {
        0xAE64_2131
    } else {
        x
    }
}

fn send_dhcp_packet(
    mac: [u8; 6],
    xid: u32,
    msg_type: u8,
    requested_ip: Option<[u8; 4]>,
    server_id: Option<[u8; 4]>,
) -> Result<(), &'static str> {
    let mut bootp = [0u8; 320];
    bootp[0] = DHCP_OP_BOOTREQUEST;
    bootp[1] = 1; // Ethernet
    bootp[2] = 6; // MAC length
    bootp[4..8].copy_from_slice(&xid.to_be_bytes());
    bootp[10..12].copy_from_slice(&0x8000u16.to_be_bytes()); // Broadcast flag
    bootp[28..34].copy_from_slice(&mac);
    bootp[236..240].copy_from_slice(&DHCP_MAGIC_COOKIE);

    let mut pos = 240usize;
    bootp[pos] = OPT_MSG_TYPE;
    bootp[pos + 1] = 1;
    bootp[pos + 2] = msg_type;
    pos += 3;

    if let Some(ip) = requested_ip {
        bootp[pos] = OPT_REQUESTED_IP;
        bootp[pos + 1] = 4;
        bootp[pos + 2..pos + 6].copy_from_slice(&ip);
        pos += 6;
    }
    if let Some(sid) = server_id {
        bootp[pos] = OPT_SERVER_ID;
        bootp[pos + 1] = 4;
        bootp[pos + 2..pos + 6].copy_from_slice(&sid);
        pos += 6;
    }

    // Parameter Request List: Subnet(1), Router(3), DNS(6)
    bootp[pos] = OPT_PARAM_REQ_LIST;
    bootp[pos + 1] = 3;
    bootp[pos + 2] = OPT_SUBNET_MASK;
    bootp[pos + 3] = OPT_ROUTER;
    bootp[pos + 4] = OPT_DNS_SERVER;
    pos += 5;

    bootp[pos] = OPT_END;
    let payload_len = (pos + 1).max(300);

    let mut frame = [0u8; 640];
    let eth_len = eth::EthHeader {
        dst_mac: [0xFF; 6],
        src_mac: mac,
        ether_type: eth::ETHERTYPE_IPV4,
    }
    .write_to(&mut frame);

    let ip_hdr_len = ipv4::IPV4_HEADER_MIN_LEN;
    let udp_len = udp::UdpHeader {
        src_port: DHCP_CLIENT_PORT,
        dst_port: DHCP_SERVER_PORT,
        length: 0,
        checksum: 0,
    }
    .write_ipv4(
        &bootp[..payload_len],
        [0, 0, 0, 0],
        [255, 255, 255, 255],
        &mut frame[eth_len + ip_hdr_len..],
    );
    if udp_len == 0 {
        return Err("Failed to serialize DHCP UDP packet");
    }

    ipv4::Ipv4Header {
        version_ihl: ipv4::IPV4_VERSION_IHL_MIN,
        dscp_ecn: 0,
        total_len: (ip_hdr_len + udp_len) as u16,
        id: (xid & 0xFFFF) as u16,
        flags_frag: 0x4000,
        ttl: 64,
        protocol: ipv4::IP_PROTO_UDP,
        checksum: 0,
        src_ip: [0, 0, 0, 0],
        dst_ip: [255, 255, 255, 255],
    }
    .write_to(&mut frame[eth_len..eth_len + ip_hdr_len]);

    {
        // Voidgate LOCAL_OUT for DHCP client traffic. The service tag is
        // what the emergency posture and the lockdown profile recognise;
        // no task owner is attached (kernel client).
        let mut ctx = crate::kernel::sys_services::PacketCtx::new(
            crate::kernel::sys_services::HOOK_LOCAL_OUT,
        );
        ctx.family = 4;
        ctx.proto = ipv4::IP_PROTO_UDP;
        ctx.src_ip = [0, 0, 0, 0];
        ctx.dst_ip = [255, 255, 255, 255];
        ctx.src_port = DHCP_CLIENT_PORT;
        ctx.dst_port = DHCP_SERVER_PORT;
        ctx.pkt_len = (ip_hdr_len + udp_len) as u32;
        ctx.service = crate::kernel::sys_services::SVC_DHCP;
        if !crate::kernel::sys_services::dispatch_local_out(&ctx) {
            return Err("blocked by voidgate");
        }
    }
    super::send_raw(&frame[..eth_len + ip_hdr_len + udp_len])
}

pub(super) fn receive(source_ip: [u8; 4], packet: &[u8]) {
    let Some((udp_hdr, payload)) = udp::UdpHeader::parse(packet) else {
        return;
    };
    if udp_hdr.src_port != DHCP_SERVER_PORT || udp_hdr.dst_port != DHCP_CLIENT_PORT {
        return;
    }
    if payload.len() < 244 || payload[0] != DHCP_OP_BOOTREPLY || payload[236..240] != DHCP_MAGIC_COOKIE {
        return;
    }
    let xid = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);

    let mut pending_guard = PENDING_DHCP.lock();
    let Some(pending) = pending_guard.as_mut() else {
        return;
    };
    if pending.xid != xid || payload[28..34] != pending.mac {
        return;
    }

    let yiaddr = [payload[16], payload[17], payload[18], payload[19]];
    // Voidgate BOOTSTRAP hook: pending-transaction validation above
    // (xid + chaddr) is the kernel part; engine confirms (and counts).
    // Pre-READY emergency posture allows exactly this validated shape.
    {
        let mut ctx = crate::kernel::sys_services::PacketCtx::new(
            crate::kernel::sys_services::HOOK_BOOTSTRAP,
        );
        ctx.family = 4;
        ctx.proto = 17;
        ctx.src_ip = source_ip;
        ctx.dst_ip = yiaddr;
        ctx.src_port = 67;
        ctx.dst_port = 68;
        ctx.pkt_len = payload.len() as u32;
        ctx.service = crate::kernel::sys_services::SVC_DHCP;
        ctx.has_owner = 1;
        if !crate::kernel::sys_services::dispatch_bootstrap(&ctx) {
            return;
        }
    }
    let mut msg_type = 0u8;
    let mut subnet = [255, 255, 255, 0];
    let mut gateway = [0u8; 4];
    let mut dns: Option<[u8; 4]> = None;
    let mut server_id = source_ip;
    let mut lease_secs = 86400u32;

    let mut i = 240usize;
    while i < payload.len() {
        let opt = payload[i];
        if opt == 0 {
            i += 1;
            continue;
        }
        if opt == OPT_END {
            break;
        }
        if i + 1 >= payload.len() {
            break;
        }
        let len = payload[i + 1] as usize;
        if i + 2 + len > payload.len() {
            break;
        }
        let val = &payload[i + 2..i + 2 + len];
        match opt {
            OPT_MSG_TYPE if len >= 1 => msg_type = val[0],
            OPT_SUBNET_MASK if len >= 4 => subnet.copy_from_slice(&val[..4]),
            OPT_ROUTER if len >= 4 => gateway.copy_from_slice(&val[..4]),
            OPT_DNS_SERVER if len >= 4 => dns = Some([val[0], val[1], val[2], val[3]]),
            OPT_LEASE_TIME if len >= 4 => {
                lease_secs = u32::from_be_bytes([val[0], val[1], val[2], val[3]])
            }
            OPT_SERVER_ID if len >= 4 => server_id.copy_from_slice(&val[..4]),
            _ => {}
        }
        i += 2 + len;
    }

    let lease = DhcpLease {
        ip: yiaddr,
        subnet,
        gateway,
        dns,
        server_ip: server_id,
        lease_secs,
    };

    match msg_type {
        DHCPOFFER => pending.offer = Some(lease),
        DHCPACK => {
            if let Some(offer) = pending.offer {
                if lease.server_ip == offer.server_ip {
                    pending.ack = Some(lease);
                }
            }
        }
        DHCPNAK => pending.nak = true,
        _ => {}
    }
}

pub fn discover_and_acquire() -> Result<DhcpLease, &'static str> {
    let mac = super::get_my_mac().ok_or("No active Ethernet NIC online")?;
    let xid = next_xid();

    {
        let mut guard = PENDING_DHCP.lock();
        if guard.is_some() {
            return Err("DHCP acquisition already in progress");
        }
        *guard = Some(PendingDhcp {
            xid,
            mac,
            offer: None,
            ack: None,
            nak: false,
        });
    }

    struct DhcpCleanup;
    impl Drop for DhcpCleanup {
        fn drop(&mut self) {
            *PENDING_DHCP.lock() = None;
        }
    }
    let _cleanup = DhcpCleanup;

    // 1. Send DHCPDISCOVER
    send_dhcp_packet(mac, xid, DHCPDISCOVER, None, None)?;
    let start = pit::get_ticks();
    let offer = loop {
        super::poll();
        if let Some(o) = PENDING_DHCP.lock().as_ref().and_then(|p| p.offer) {
            break o;
        }
        if pit::ticks_to_millis(pit::get_ticks().saturating_sub(start)) >= 2500 {
            return Err("DHCPDISCOVER timed out (no DHCPOFFER received)");
        }
        pit::delay_ms(5);
    };

    // 2. Send DHCPREQUEST
    send_dhcp_packet(mac, xid, DHCPREQUEST, Some(offer.ip), Some(offer.server_ip))?;
    let start_req = pit::get_ticks();
    let ack = loop {
        super::poll();
        {
            let guard = PENDING_DHCP.lock();
            if let Some(p) = guard.as_ref() {
                if p.nak {
                    return Err("DHCP server declined request (DHCPNAK)");
                }
                if let Some(a) = p.ack {
                    break a;
                }
            }
        }
        if pit::ticks_to_millis(pit::get_ticks().saturating_sub(start_req)) >= 2500 {
            return Err("DHCPREQUEST timed out (no DHCPACK received)");
        }
        pit::delay_ms(5);
    };

    super::configure(ack.ip, ack.gateway, ack.subnet, ack.dns)?;
    *LAST_LEASE.lock() = Some(ack);
    Ok(ack)
}
