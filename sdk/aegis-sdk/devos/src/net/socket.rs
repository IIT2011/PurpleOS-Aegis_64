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
    pub tcp_nodelay: bool,
    pub reuse_addr: bool,
    pub keepalive: bool,
    pub recv_timeout_ticks: u64,
    pub send_timeout_ticks: u64,
    pub read_shutdown: bool,
    pub write_shutdown: bool,
    pub pending_fds: [Option<usize>; 8],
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
        tcp_nodelay: false,
        reuse_addr: false,
        keepalive: false,
        recv_timeout_ticks: 0,
        send_timeout_ticks: 0,
        read_shutdown: false,
        write_shutdown: false,
        pending_fds: [None; 8],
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
    let (kind, local_port, remote_ip, remote_port, state, peer_sid, write_shutdown) = {
        let socks = SOCKETS.lock();
        if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
            return Err(-9);
        }
        let s = &socks[sid];
        (
            s.kind,
            s.local_port,
            s.remote_ip,
            s.remote_port,
            s.state,
            s.peer_sid,
            s.write_shutdown,
        )
    };
    if write_shutdown {
        return Err(-32); // -EPIPE
    }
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
        SocketKind::Dgram => send_dgram_frame(cfg.ip, local_port, remote_ip, remote_port, data),
    }
}

/// Non-blocking send to a loopback peer: copies as much as fits in the
/// peer buffer right now, or `-EAGAIN` when full.
fn peer_try_send(sid: usize, data: &[u8]) -> Result<usize, i64> {
    let (peer_sid, state, write_shutdown) = {
        let socks = SOCKETS.lock();
        if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
            return Err(-9);
        }
        let s = &socks[sid];
        (s.peer_sid, s.state, s.write_shutdown)
    };
    if write_shutdown {
        return Err(-32); // -EPIPE
    }
    if state != SocketState::Connected {
        return Err(-107); // -ENOTCONN
    }
    let peer = peer_sid.ok_or(-107i64)?;
    let mut socks = SOCKETS.lock();
    if peer >= MAX_SOCKETS || socks[peer].state == SocketState::Unused {
        return Err(-32); // -EPIPE
    }
    let avail = socks[peer].rx_buf.len().saturating_sub(socks[peer].rx_len);
    if avail == 0 {
        return Err(-11); // -EAGAIN
    }
    let n = data.len().min(avail);
    let start = socks[peer].rx_len;
    socks[peer].rx_buf[start..start + n].copy_from_slice(&data[..n]);
    socks[peer].rx_len += n;
    Ok(n)
}

/// `send` with a `MSG_DONTWAIT` option: loopback peers get true non-blocking
/// semantics; remote stream sockets fall back to `send` (the exchange-based
/// TCP path has no kernel TX buffer to absorb would-block sends).
pub fn send_with_flags(sid: usize, data: &[u8], dontwait: bool) -> Result<usize, i64> {
    if dontwait {
        let has_peer = {
            let socks = SOCKETS.lock();
            if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
                return Err(-9);
            }
            socks[sid].peer_sid.is_some()
        };
        if has_peer {
            return peer_try_send(sid, data);
        }
    }
    send(sid, data)
}

fn send_dgram_frame(
    src_ip: [u8; 4],
    local_port: u16,
    remote_ip: [u8; 4],
    remote_port: u16,
    data: &[u8],
) -> Result<usize, i64> {
    let cfg = *super::NET_CONFIG.lock();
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
        src_ip,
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
        src_ip,
        remote_ip,
        &mut frame[udp_start..udp_start + udp_len],
    );
    super::send_raw(&frame[..eth_len + ip_len]).map_err(|_| -5i64)?;
    Ok(payload_len)
}

/// Sends to an explicit destination (`sendto` semantics). Connected stream
/// sockets delegate to `send`; unconnected stream sockets connect first
/// (matching Linux); connected datagram sockets reject a different dest.
pub fn send_to(
    sid: usize,
    ip: [u8; 4],
    port: u16,
    data: &[u8],
    dontwait: bool,
) -> Result<usize, i64> {
    let (kind, state, remote_ip, remote_port, peer_sid, write_shutdown) = {
        let socks = SOCKETS.lock();
        if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
            return Err(-9);
        }
        let s = &socks[sid];
        (
            s.kind,
            s.state,
            s.remote_ip,
            s.remote_port,
            s.peer_sid,
            s.write_shutdown,
        )
    };
    if write_shutdown {
        return Err(-32); // -EPIPE
    }
    if peer_sid.is_some() {
        return if dontwait {
            peer_try_send(sid, data)
        } else {
            send(sid, data)
        };
    }
    match kind {
        SocketKind::Stream => {
            if state != SocketState::Connected {
                connect(sid, ip, port)?;
            } else if remote_ip != ip || remote_port != port {
                return Err(-106); // -EISCONN
            }
            send(sid, data)
        }
        SocketKind::Dgram => {
            if state == SocketState::Connected && (remote_ip != ip || remote_port != port) {
                return Err(-106); // -EISCONN
            }
            let cfg = *super::NET_CONFIG.lock();
            if cfg.ip == [0; 4] {
                return Err(-101); // -ENETUNREACH
            }
            let local_port = {
                let socks = SOCKETS.lock();
                socks[sid].local_port
            };
            if !firewall::check_packet(
                firewall::FwDirection::Outbound,
                17,
                cfg.ip,
                ip,
                local_port,
                port,
            ) {
                return Err(-1); // -EPERM (blocked by firewall)
            }
            send_dgram_frame(cfg.ip, local_port, ip, port, data)
        }
    }
}

/// One non-blocking receive attempt: `-EAGAIN` instead of sleeping.
pub fn try_recv(sid: usize, out: &mut [u8]) -> Result<usize, i64> {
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
    if s.peer_sid.is_none() || s.closed_by_peer || s.read_shutdown {
        return Ok(0);
    }
    Err(-11) // -EAGAIN
}

/// Receives and reports the source address (`recvfrom` semantics).
pub fn recv_from(
    sid: usize,
    out: &mut [u8],
    dontwait: bool,
) -> Result<(usize, [u8; 4], u16), i64> {
    let n = if dontwait {
        try_recv(sid, out)?
    } else if recv_timeout_ticks_of(sid) > 0 {
        recv_with_timeout(sid, out, recv_timeout_ticks_of(sid))?
    } else {
        recv(sid, out)?
    };
    let (ip, port) = {
        let socks = SOCKETS.lock();
        if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
            return Err(-9);
        }
        let s = &socks[sid];
        if let Some(peer) = s.peer_sid {
            if peer < MAX_SOCKETS && socks[peer].state != SocketState::Unused {
                (socks[peer].local_ip, socks[peer].local_port)
            } else {
                (s.remote_ip, s.remote_port)
            }
        } else {
            (s.remote_ip, s.remote_port)
        }
    };
    Ok((n, ip, port))
}

fn recv_timeout_ticks_of(sid: usize) -> u64 {
    let socks = SOCKETS.lock();
    if sid < MAX_SOCKETS {
        socks[sid].recv_timeout_ticks
    } else {
        0
    }
}

fn recv_with_timeout(sid: usize, out: &mut [u8], timeout_ticks: u64) -> Result<usize, i64> {
    let start = crate::drivers::pit::get_ticks();
    loop {
        match try_recv(sid, out) {
            Err(-11) => {
                if crate::drivers::pit::get_ticks().saturating_sub(start) >= timeout_ticks {
                    return Err(-11); // -EAGAIN
                }
                crate::kernel::task::sleep(1);
            }
            other => return other,
        }
    }
}

pub fn shutdown(sid: usize, how: i32) -> Result<(), i64> {
    // SHUT_RD = 0, SHUT_WR = 1, SHUT_RDWR = 2
    if !(0..=2).contains(&how) {
        return Err(-22); // -EINVAL
    }
    let mut socks = SOCKETS.lock();
    if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
        return Err(-9); // -EBADF
    }
    if how == 0 || how == 2 {
        socks[sid].read_shutdown = true;
    }
    if how == 1 || how == 2 {
        socks[sid].write_shutdown = true;
        if let Some(peer) = socks[sid].peer_sid {
            if peer < MAX_SOCKETS && socks[peer].state != SocketState::Unused {
                socks[peer].closed_by_peer = true;
            }
        }
    }
    Ok(())
}

pub const SOL_SOCKET: i32 = 1;
pub const IPPROTO_TCP: i32 = 6;
pub const SO_REUSEADDR: i32 = 2;
pub const SO_KEEPALIVE: i32 = 9;
pub const SO_RCVTIMEO: i32 = 20;
pub const SO_SNDTIMEO: i32 = 21;
pub const TCP_NODELAY: i32 = 1;

pub fn set_option(sid: usize, level: i32, name: i32, value: u32, ticks: u64) -> Result<(), i64> {
    let mut socks = SOCKETS.lock();
    if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
        return Err(-9);
    }
    let s = &mut socks[sid];
    match (level, name) {
        (SOL_SOCKET, SO_REUSEADDR) => s.reuse_addr = value != 0,
        (SOL_SOCKET, SO_KEEPALIVE) => s.keepalive = value != 0,
        (SOL_SOCKET, SO_RCVTIMEO) => s.recv_timeout_ticks = ticks,
        (SOL_SOCKET, SO_SNDTIMEO) => s.send_timeout_ticks = ticks,
        (IPPROTO_TCP, TCP_NODELAY) => s.tcp_nodelay = value != 0,
        _ => return Err(-92), // -ENOPROTOOPT
    }
    Ok(())
}

pub fn get_option(sid: usize, level: i32, name: i32) -> Result<u32, i64> {
    let socks = SOCKETS.lock();
    if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
        return Err(-9);
    }
    let s = &socks[sid];
    match (level, name) {
        (SOL_SOCKET, SO_REUSEADDR) => Ok(s.reuse_addr as u32),
        (SOL_SOCKET, SO_KEEPALIVE) => Ok(s.keepalive as u32),
        (SOL_SOCKET, SO_RCVTIMEO) => Ok(s.recv_timeout_ticks.min(u32::MAX as u64) as u32),
        (SOL_SOCKET, SO_SNDTIMEO) => Ok(s.send_timeout_ticks.min(u32::MAX as u64) as u32),
        (IPPROTO_TCP, TCP_NODELAY) => Ok(s.tcp_nodelay as u32),
        _ => Err(-92), // -ENOPROTOOPT
    }
}

pub fn recv(sid: usize, out: &mut [u8]) -> Result<usize, i64> {
    let timeout = recv_timeout_ticks_of(sid);
    if timeout > 0 {
        return recv_with_timeout(sid, out, timeout);
    }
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
            if s.peer_sid.is_none() || s.closed_by_peer || s.read_shutdown {
                return Ok(0);
            }
        }
        crate::kernel::task::sleep(1);
    }
}

/// Queues open-file-description indices received via SCM_RIGHTS for the
/// next recvmsg on the peer socket (control data travels with the data to
/// the receiver; without a loopback peer it queues on the sender itself,
/// which is a documented loopback-only simplification). The caller holds
/// one OFD reference per queued descriptor (transferred here).
pub fn queue_pass_fds(sid: usize, descs: &[usize]) -> Result<(), i64> {
    let mut socks = SOCKETS.lock();
    if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
        return Err(-9);
    }
    let target = socks[sid].peer_sid.unwrap_or(sid);
    if target >= MAX_SOCKETS || socks[target].state == SocketState::Unused {
        return Err(-32); // -EPIPE
    }
    let free = socks[target].pending_fds.iter().filter(|o| o.is_none()).count();
    if descs.len() > free {
        return Err(-28); // -ENOSPC
    }
    let mut it = descs.iter();
    for slot in socks[target].pending_fds.iter_mut() {
        if slot.is_none() {
            if let Some(d) = it.next() {
                *slot = Some(*d);
            }
        }
    }
    Ok(())
}

/// Drains queued SCM_RIGHTS descriptors (ownership of the transferred
/// references passes to the caller).
pub fn take_pass_fds(sid: usize, out: &mut [usize; 8]) -> usize {
    let mut socks = SOCKETS.lock();
    if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
        return 0;
    }
    let mut n = 0usize;
    for slot in socks[sid].pending_fds.iter_mut() {
        if let Some(d) = slot.take() {
            out[n] = d;
            n += 1;
        }
    }
    n
}

pub fn close(sid: usize) {
    let passed = {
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
            let passed = socks[sid].pending_fds;
            socks[sid] = KernelSocket::EMPTY;
            passed
        } else {
            [None; 8]
        }
    };
    // Release queued SCM_RIGHTS references that were never received.
    let mut indices = [None; crate::kernel::posix::MAX_FD_PER_TASK];
    for (i, d) in passed.iter().flatten().enumerate() {
        indices[i] = Some(*d);
    }
    crate::kernel::posix::release_fd_indices(&indices);
}
