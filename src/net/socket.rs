//! Kernel BSD-Style Socket Subsystem (AF_INET, SOCK_STREAM & SOCK_DGRAM)

use super::{eth, firewall, ipv4, tcp, udp};
use crate::sync::Spinlock;

pub const AF_INET: i32 = 2;
pub const SOCK_STREAM: i32 = 1;
pub const SOCK_DGRAM: i32 = 2;
pub const MAX_SOCKETS: usize = 32;

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum SocketKind {
    Stream,
    Dgram,
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum SocketState {
    Unused,
    Open,
    Bound,
    Listening,
    Connected,
}

#[derive(Copy, Clone)]
pub struct KernelSocket {
    pub state: SocketState,
    pub kind: SocketKind,
    pub local_ip: [u8; 4],
    pub local_port: u16,
    pub remote_ip: [u8; 4],
    pub remote_port: u16,
    pub rx_buf: [u8; 4096],
    pub rx_len: usize,
    pub rx_off: usize,
    pub peer_sid: Option<usize>,
    pub closed_by_peer: bool,
    pub pending_accept: [Option<usize>; 8],
}

impl KernelSocket {
    const EMPTY: Self = Self {
        state: SocketState::Unused,
        kind: SocketKind::Stream,
        local_ip: [0; 4],
        local_port: 0,
        remote_ip: [0; 4],
        remote_port: 0,
        rx_buf: [0; 4096],
        rx_len: 0,
        rx_off: 0,
        peer_sid: None,
        closed_by_peer: false,
        pending_accept: [None; 8],
    };
}

static SOCKETS: Spinlock<[KernelSocket; MAX_SOCKETS]> =
    Spinlock::new([KernelSocket::EMPTY; MAX_SOCKETS]);
static mut NEXT_EPHEMERAL_PORT: u16 = 49152;

fn alloc_ephemeral_port() -> u16 {
    unsafe {
        let p = NEXT_EPHEMERAL_PORT;
        NEXT_EPHEMERAL_PORT = if p >= 65000 { 49152 } else { p + 1 };
        p
    }
}

pub fn create(domain: i32, sock_type: i32) -> Result<usize, i64> {
    if domain != AF_INET {
        return Err(-97); // -EAFNOSUPPORT
    }
    let kind = match sock_type & 0xF {
        SOCK_STREAM => SocketKind::Stream,
        SOCK_DGRAM => SocketKind::Dgram,
        _ => return Err(-94), // -ESOCKTNOSUPPORT
    };
    let mut socks = SOCKETS.lock();
    let idx = socks
        .iter()
        .position(|s| s.state == SocketState::Unused)
        .ok_or(-24i64)?; // -EMFILE
    let mut s = KernelSocket::EMPTY;
    s.state = SocketState::Open;
    s.kind = kind;
    s.local_port = alloc_ephemeral_port();
    socks[idx] = s;
    Ok(idx)
}

pub fn bind(sid: usize, ip: [u8; 4], port: u16) -> Result<(), i64> {
    let mut socks = SOCKETS.lock();
    if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
        return Err(-9); // -EBADF
    }
    socks[sid].local_ip = ip;
    if port != 0 {
        socks[sid].local_port = port;
    }
    socks[sid].state = SocketState::Bound;
    Ok(())
}

pub fn listen(sid: usize, _backlog: i32) -> Result<(), i64> {
    let mut socks = SOCKETS.lock();
    if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
        return Err(-9); // -EBADF
    }
    if socks[sid].kind != SocketKind::Stream {
        return Err(-95); // -EOPNOTSUPP
    }
    if socks[sid].state != SocketState::Bound && socks[sid].state != SocketState::Listening {
        return Err(-22); // -EINVAL
    }
    socks[sid].state = SocketState::Listening;
    Ok(())
}

pub fn accept(sid: usize) -> Result<(usize, [u8; 4], u16), i64> {
    loop {
        {
            let mut socks = SOCKETS.lock();
            if sid >= MAX_SOCKETS || socks[sid].state != SocketState::Listening {
                return Err(-22); // -EINVAL
            }
            for slot in 0..socks[sid].pending_accept.len() {
                if let Some(child_sid) = socks[sid].pending_accept[slot] {
                    socks[sid].pending_accept[slot] = None;
                    let rip = socks[child_sid].remote_ip;
                    let rport = socks[child_sid].remote_port;
                    return Ok((child_sid, rip, rport));
                }
            }
        }
        crate::kernel::task::sleep(1);
    }
}

pub fn local_addr(sid: usize) -> Result<([u8; 4], u16), i64> {
    let socks = SOCKETS.lock();
    if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
        return Err(-9);
    }
    Ok((socks[sid].local_ip, socks[sid].local_port))
}

pub fn peer_addr(sid: usize) -> Result<([u8; 4], u16), i64> {
    let socks = SOCKETS.lock();
    if sid >= MAX_SOCKETS || socks[sid].state != SocketState::Connected {
        return Err(-107); // -ENOTCONN
    }
    Ok((socks[sid].remote_ip, socks[sid].remote_port))
}

pub fn connect(sid: usize, ip: [u8; 4], port: u16) -> Result<(), i64> {
    let mut socks = SOCKETS.lock();
    if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
        return Err(-9); // -EBADF
    }
    if port == 0 {
        return Err(-22); // -EINVAL
    }
    if socks[sid].kind == SocketKind::Stream && (ip == [127, 0, 0, 1] || ip == [0, 0, 0, 0]) {
        let listener_idx = socks.iter().position(|s| {
            s.state == SocketState::Listening
                && s.local_port == port
                && (s.local_ip == [127, 0, 0, 1] || s.local_ip == [0, 0, 0, 0])
        });
        if let Some(lsid) = listener_idx {
            let free_slot = socks[lsid].pending_accept.iter().position(|p| p.is_none());
            let child_idx = socks
                .iter()
                .position(|s| s.state == SocketState::Unused);
            if let (Some(q_slot), Some(csid)) = (free_slot, child_idx) {
                let cport = socks[sid].local_port;
                let mut child = KernelSocket::EMPTY;
                child.state = SocketState::Connected;
                child.kind = SocketKind::Stream;
                child.local_ip = [127, 0, 0, 1];
                child.local_port = port;
                child.remote_ip = [127, 0, 0, 1];
                child.remote_port = cport;
                child.peer_sid = Some(sid);
                socks[csid] = child;
                socks[lsid].pending_accept[q_slot] = Some(csid);

                socks[sid].local_ip = [127, 0, 0, 1];
                socks[sid].remote_ip = [127, 0, 0, 1];
                socks[sid].remote_port = port;
                socks[sid].peer_sid = Some(csid);
                socks[sid].state = SocketState::Connected;
                return Ok(());
            }
            return Err(-11); // -EAGAIN
        }
        return Err(-111); // -ECONNREFUSED
    }
    socks[sid].remote_ip = ip;
    socks[sid].remote_port = port;
    socks[sid].state = SocketState::Connected;
    Ok(())
}

pub fn send(sid: usize, data: &[u8]) -> Result<usize, i64> {
    let (kind, local_port, remote_ip, remote_port, state, peer_sid) = {
        let socks = SOCKETS.lock();
        if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
            return Err(-9);
        }
        let s = &socks[sid];
        (s.kind, s.local_port, s.remote_ip, s.remote_port, s.state, s.peer_sid)
    };
    if state != SocketState::Connected {
        return Err(-107); // -ENOTCONN
    }
    if let Some(peer) = peer_sid {
        let mut socks = SOCKETS.lock();
        if peer >= MAX_SOCKETS || socks[peer].state == SocketState::Unused {
            return Err(-32); // -EPIPE
        }
        let avail = socks[peer].rx_buf.len().saturating_sub(socks[peer].rx_len);
        let n = data.len().min(avail);
        let start = socks[peer].rx_len;
        socks[peer].rx_buf[start..start + n].copy_from_slice(&data[..n]);
        socks[peer].rx_len += n;
        return Ok(n);
    }
    let cfg = *super::NET_CONFIG.lock();
    if cfg.ip == [0; 4] {
        return Err(-101); // -ENETUNREACH
    }
    let proto = if kind == SocketKind::Stream { 6 } else { 17 };
    if !firewall::check_packet(
        firewall::FwDirection::Outbound,
        proto,
        cfg.ip,
        remote_ip,
        local_port,
        remote_port,
    ) {
        return Err(-1); // -EPERM (blocked by firewall)
    }

    match kind {
        SocketKind::Stream => {
            let mut rx_tmp = [0u8; 4096];
            match tcp::tcp_exchange(remote_ip, remote_port, data, &mut rx_tmp, 3000) {
                Ok(n) => {
                    let mut socks = SOCKETS.lock();
                    if sid < MAX_SOCKETS && socks[sid].state == SocketState::Connected {
                        let take = n.min(socks[sid].rx_buf.len());
                        socks[sid].rx_buf[..take].copy_from_slice(&rx_tmp[..take]);
                        socks[sid].rx_len = take;
                        socks[sid].rx_off = 0;
                    }
                    Ok(data.len())
                }
                Err(_) => Err(-111), // -ECONNREFUSED
            }
        }
        SocketKind::Dgram => {
            let my_mac = super::get_my_mac().ok_or(-101i64)?;
            let next_hop = super::resolve_next_hop(&cfg, remote_ip).map_err(|_| -101i64)?;
            let dst_mac = super::resolve_mac_blocking(next_hop, 1500).map_err(|_| -113i64)?;
            let payload_len = data.len().min(1400);
            let udp_len = udp::UDP_HEADER_LEN + payload_len;
            let ip_len = ipv4::IPV4_HEADER_MIN_LEN + udp_len;
            let mut frame = [0u8; 1514];
            let eth_len = eth::EthHeader {
                dst_mac,
                src_mac: my_mac,
                ether_type: eth::ETHERTYPE_IPV4,
            }
            .write_to(&mut frame);
            let ip_hdr = ipv4::Ipv4Header {
                version_ihl: 0x45,
                dscp_ecn: 0,
                total_len: ip_len as u16,
                id: 1,
                flags_frag: 0x4000,
                ttl: 64,
                protocol: ipv4::IP_PROTO_UDP,
                checksum: 0,
                src_ip: cfg.ip,
                dst_ip: remote_ip,
            };
            ip_hdr.write_to(&mut frame[eth_len..eth_len + ipv4::IPV4_HEADER_MIN_LEN]);
            let udp_start = eth_len + ipv4::IPV4_HEADER_MIN_LEN;
            udp::UdpHeader {
                src_port: local_port,
                dst_port: remote_port,
                length: udp_len as u16,
                checksum: 0,
            }
            .write_ipv4(
                &data[..payload_len],
                cfg.ip,
                remote_ip,
                &mut frame[udp_start..udp_start + udp_len],
            );
            super::send_raw(&frame[..eth_len + ip_len]).map_err(|_| -5i64)?;
            Ok(payload_len)
        }
    }
}

pub fn recv(sid: usize, out: &mut [u8]) -> Result<usize, i64> {
    loop {
        {
            let mut socks = SOCKETS.lock();
            if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
                return Err(-9);
            }
            let s = &mut socks[sid];
            if s.rx_off < s.rx_len {
                let avail = s.rx_len - s.rx_off;
                let n = avail.min(out.len());
                out[..n].copy_from_slice(&s.rx_buf[s.rx_off..s.rx_off + n]);
                s.rx_off += n;
                if s.rx_off >= s.rx_len {
                    s.rx_len = 0;
                    s.rx_off = 0;
                }
                return Ok(n);
            }
            if s.peer_sid.is_none() || s.closed_by_peer {
                return Ok(0);
            }
        }
        crate::kernel::task::sleep(1);
    }
}

pub fn close(sid: usize) {
    let mut socks = SOCKETS.lock();
    if sid < MAX_SOCKETS {
        if let Some(peer) = socks[sid].peer_sid {
            if peer < MAX_SOCKETS && socks[peer].state != SocketState::Unused {
                socks[peer].closed_by_peer = true;
                if socks[peer].peer_sid == Some(sid) {
                    socks[peer].peer_sid = None;
                }
            }
        }
        let pending = socks[sid].pending_accept;
        for child_opt in pending {
            if let Some(child) = child_opt {
                if child < MAX_SOCKETS && socks[child].state != SocketState::Unused {
                    if let Some(cpeer) = socks[child].peer_sid {
                        if cpeer < MAX_SOCKETS && socks[cpeer].state != SocketState::Unused {
                            socks[cpeer].closed_by_peer = true;
                            if socks[cpeer].peer_sid == Some(child) {
                                socks[cpeer].peer_sid = None;
                            }
                        }
                    }
                    socks[child] = KernelSocket::EMPTY;
                }
            }
        }
        socks[sid] = KernelSocket::EMPTY;
    }
}
