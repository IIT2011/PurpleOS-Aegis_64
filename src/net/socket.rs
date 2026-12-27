//! Kernel BSD-Style Socket Subsystem (AF_INET / AF_INET6, SOCK_STREAM &
//! SOCK_DGRAM). IPv6 sockets are dual-stack: IPv4 destinations are accepted
//! as v4-mapped addresses (`::ffff:a.b.c.d`) unless the address family is
//! explicitly AF_INET.

use super::addr::IpAddr;
use super::{eth, ipv4, ipv6, tcp, udp};
use crate::sync::Spinlock;

pub const AF_UNIX: i32 = 1;
pub const AF_INET: i32 = 2;
pub const AF_INET6: i32 = 10;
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
    /// Address family the socket was created with (AF_INET/AF_INET6).
    pub family: u16,
    pub local_ip: IpAddr,
    pub local_port: u16,
    pub remote_ip: IpAddr,
    pub remote_port: u16,
    /// Source of the last received datagram (recvfrom on unconnected UDP).
    pub rx_src_ip: IpAddr,
    pub rx_src_port: u16,
    pub rx_buf: [u8; 4096],
    pub rx_len: usize,
    pub rx_off: usize,
    /// Datagram boundaries for SOCK_DGRAM receives (one entry per
    /// queued datagram; the data lives concatenated in rx_buf).
    pub rx_msg_len: [u16; 8],
    pub rx_msg_count: usize,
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
        family: 2,
        local_ip: IpAddr::V4([0; 4]),
        local_port: 0,
        remote_ip: IpAddr::V4([0; 4]),
        remote_port: 0,
        rx_src_ip: IpAddr::V4([0; 4]),
        rx_src_port: 0,
        rx_buf: [0; 4096],
        rx_len: 0,
        rx_off: 0,
        rx_msg_len: [0; 8],
        rx_msg_count: 0,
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

/// Append bytes to a socket's receive buffer. Datagram sockets keep
/// message boundaries in `rx_msg_len` (a datagram that does not fit is
/// truncated, like recv() without MSG_WAITALL); stream sockets are a
/// byte pipe. Returns the number of bytes accepted.
fn enqueue_rx(socks: &mut [KernelSocket; MAX_SOCKETS], sid: usize, data: &[u8]) -> usize {
    if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
        return 0;
    }
    let s = &mut socks[sid];
    let avail = s.rx_buf.len().saturating_sub(s.rx_len);
    let n = data.len().min(avail);
    if s.kind == SocketKind::Dgram {
        if s.rx_msg_count >= s.rx_msg_len.len() || n == 0 {
            return 0;
        }
        s.rx_msg_len[s.rx_msg_count] = n as u16;
        s.rx_msg_count += 1;
    }
    s.rx_buf[s.rx_len..s.rx_len + n].copy_from_slice(&data[..n]);
    s.rx_len += n;
    n
}
static NEXT_EPHEMERAL_PORT: core::sync::atomic::AtomicU16 =
    core::sync::atomic::AtomicU16::new(49152);

fn alloc_ephemeral_port() -> u16 {
    use core::sync::atomic::Ordering;
    let entropy = crate::arch::x86_64::cpu::rdrand64()
        .unwrap_or_else(crate::arch::x86_64::cpu::rdtsc);
    let step = ((entropy & 0x3F) as u16).max(1);
    let prev = NEXT_EPHEMERAL_PORT.fetch_add(step, Ordering::AcqRel);
    let span = 65000u16 - 49152u16;
    49152u16 + (prev.wrapping_sub(49152) % span)
}

pub fn create(domain: i32, sock_type: i32) -> Result<usize, i64> {
    if domain != AF_UNIX && domain != AF_INET && domain != AF_INET6 {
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
    s.family = domain as u16;
    s.local_port = alloc_ephemeral_port();
    socks[idx] = s;
    Ok(idx)
}

/// True when an existing socket contends for `port` with a socket of
/// `kind` bound to `ip`: same transport, and overlapping addresses (a
/// wildcard address covers every specific address).
fn bind_conflicts(existing: &KernelSocket, ip: IpAddr, kind: SocketKind, port: u16) -> bool {
    existing.local_port == port
        && existing.kind == kind
        && (existing.local_ip.is_unspecified()
            || ip.is_unspecified()
            || existing.local_ip == ip
            || (existing.local_ip.as_v4().is_some() && existing.local_ip.as_v4() == ip.as_v4()))
}

pub fn bind(sid: usize, ip: IpAddr, port: u16) -> Result<(), i64> {
    let mut socks = SOCKETS.lock();
    if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
        return Err(-9); // -EBADF
    }
    let family = socks[sid].family;
    let ip = ip.for_family(family).ok_or(-22i64)?; // -EINVAL: address family mismatch
    if port != 0 {
        // Enforce port uniqueness; SO_REUSEADDR on both sockets opts out
        // (e.g. multicast receivers). TCP and UDP port spaces are separate.
        let kind = socks[sid].kind;
        let reuse = socks[sid].reuse_addr;
        for i in 0..MAX_SOCKETS {
            if i == sid {
                continue;
            }
            let other = socks[i];
            // Sockets that actually own the port: bound/listening ones and
            // connected datagram sockets (which still receive via
            // deliver_udp). Accepted stream children share the listener's
            // port but do not contend with it.
            let uses_port = matches!(other.state, SocketState::Bound | SocketState::Listening)
                || (other.kind == SocketKind::Dgram && other.state == SocketState::Connected);
            if !uses_port {
                continue;
            }
            if bind_conflicts(&other, ip, kind, port) && !(reuse && other.reuse_addr) {
                return Err(-98); // -EADDRINUSE
            }
        }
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
    if socks[sid].state == SocketState::Bound {
        // Two active listeners on one address/port are never allowed,
        // even with SO_REUSEADDR (that is SO_REUSEPORT semantics).
        let ip = socks[sid].local_ip;
        let port = socks[sid].local_port;
        for i in 0..MAX_SOCKETS {
            if i == sid {
                continue;
            }
            if socks[i].state == SocketState::Listening
                && bind_conflicts(&socks[i], ip, SocketKind::Stream, port)
            {
                return Err(-98); // -EADDRINUSE
            }
        }
    }
    socks[sid].state = SocketState::Listening;
    Ok(())
}

/// One non-blocking accept attempt: `None` when no connection is queued.
pub fn try_accept(sid: usize) -> Result<Option<(usize, IpAddr, u16)>, i64> {
    let mut socks = SOCKETS.lock();
    if sid >= MAX_SOCKETS || socks[sid].state != SocketState::Listening {
        return Err(-22); // -EINVAL
    }
    for slot in 0..socks[sid].pending_accept.len() {
        if let Some(child_sid) = socks[sid].pending_accept[slot] {
            socks[sid].pending_accept[slot] = None;
            let rip = socks[child_sid].remote_ip;
            let rport = socks[child_sid].remote_port;
            return Ok(Some((child_sid, rip, rport)));
        }
    }
    Ok(None)
}

pub fn accept(sid: usize) -> Result<(usize, IpAddr, u16), i64> {
    let start = crate::drivers::pit::get_ticks();
    loop {
        if let Some(conn) = try_accept(sid)? {
            return Ok(conn);
        }
        // A bounded accept (SO_RCVTIMEO on the listener) lets a
        // service stay responsive instead of sleeping forever.
        let timeout = {
            let socks = SOCKETS.lock();
            if sid >= MAX_SOCKETS {
                return Err(-9);
            }
            socks[sid].recv_timeout_ticks
        };
        if timeout > 0
            && crate::drivers::pit::ticks_to_millis(
                crate::drivers::pit::get_ticks().saturating_sub(start),
            ) >= crate::drivers::pit::ticks_to_millis(timeout)
        {
            return Err(-11); // -EAGAIN
        }
        crate::kernel::task::sleep(1);
    }
}

pub fn local_addr(sid: usize) -> Result<(IpAddr, u16), i64> {
    let socks = SOCKETS.lock();
    if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
        return Err(-9);
    }
    Ok((socks[sid].local_ip, socks[sid].local_port))
}

pub fn peer_addr(sid: usize) -> Result<(IpAddr, u16), i64> {
    let socks = SOCKETS.lock();
    if sid >= MAX_SOCKETS || socks[sid].state != SocketState::Connected {
        return Err(-107); // -ENOTCONN
    }
    Ok((socks[sid].remote_ip, socks[sid].remote_port))
}

pub fn connect(sid: usize, ip: IpAddr, port: u16) -> Result<(), i64> {
    let mut socks = SOCKETS.lock();
    if sid >= MAX_SOCKETS || socks[sid].state == SocketState::Unused {
        return Err(-9); // -EBADF
    }
    if port == 0 {
        return Err(-22); // -EINVAL
    }
    let family = socks[sid].family;
    let ip = ip.for_family(family).ok_or(-22i64)?;
    let loopback = match ip.as_v4() {
        // Native IPv4 or v4-mapped on a dual-stack socket.
        Some(a) => a == [127, 0, 0, 1] || a == [0, 0, 0, 0],
        None => ip.is_loopback() || ip.as_v6() == Some([0; 16]),
    };
    if socks[sid].kind == SocketKind::Stream && loopback {
        let listener_idx = socks.iter().position(|s| {
            s.state == SocketState::Listening
                && s.local_port == port
                && (s.local_ip.is_unspecified()
                    || (s.local_ip.is_loopback() && s.local_ip.family() == ip.family()))
                && (s.family == ip.family() || s.family == AF_INET6 as u16)
        });
        if let Some(lsid) = listener_idx {
            let free_slot = socks[lsid].pending_accept.iter().position(|p| p.is_none());
            let child_idx = socks
                .iter()
                .position(|s| s.state == SocketState::Unused);
            if let (Some(q_slot), Some(csid)) = (free_slot, child_idx) {
                let cport = socks[sid].local_port;
                let loop_ip = loopback_form(ip);
                let mut child = KernelSocket::EMPTY;
                child.state = SocketState::Connected;
                child.kind = SocketKind::Stream;
                child.family = ip.family();
                child.local_ip = loop_ip;
                child.local_port = port;
                child.remote_ip = loop_ip;
                child.remote_port = cport;
                child.peer_sid = Some(sid);
                socks[csid] = child;
                socks[lsid].pending_accept[q_slot] = Some(csid);

                socks[sid].local_ip = loop_ip;
                socks[sid].remote_ip = loop_ip;
                socks[sid].remote_port = port;
                socks[sid].peer_sid = Some(csid);
                socks[sid].state = SocketState::Connected;
                return Ok(());
            }
            return Err(-11); // -EAGAIN
        }
        return Err(-111); // -ECONNREFUSED
    }
    if socks[sid].kind == SocketKind::Dgram && loopback {
        if let Some(peer) = dgram_peer(&socks, sid, ip, port) {
            if socks[sid].local_ip.is_unspecified() {
                socks[sid].local_ip = loopback_form(ip);
            }
            socks[sid].remote_ip = ip;
            socks[sid].remote_port = port;
            socks[sid].peer_sid = Some(peer);
            socks[peer].peer_sid = Some(sid);
            socks[sid].state = SocketState::Connected;
            return Ok(());
        }
    }
    socks[sid].remote_ip = ip;
    socks[sid].remote_port = port;
    socks[sid].state = SocketState::Connected;
    Ok(())
}

/// Loopback form of `ip`: `127.0.0.1`, `::1`, or the v4-mapped form of
/// `127.0.0.1` when the caller asked for a v4-mapped destination.
fn loopback_form(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => IpAddr::V4([127, 0, 0, 1]),
        IpAddr::V6(a) if ip.is_v4_mapped() => {
            let _ = a;
            IpAddr::V6([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 127, 0, 0, 1])
        }
        IpAddr::V6(_) => IpAddr::V6([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]),
    }
}

/// A bound datagram socket that can receive loopback traffic for
/// `ip:port`, excluding `self_sid`.
fn dgram_peer(
    socks: &[KernelSocket; MAX_SOCKETS],
    self_sid: usize,
    ip: IpAddr,
    port: u16,
) -> Option<usize> {
    socks.iter().enumerate().position(|(i, s)| {
        let family_ok = match s.family {
            f if f == AF_INET as u16 => ip.as_v4().is_some(),
            f if f == AF_INET6 as u16 => true,
            _ => false,
        };
        i != self_sid
            && s.state != SocketState::Unused
            && s.kind == SocketKind::Dgram
            && s.peer_sid.is_none()
            && s.local_port == port
            && family_ok
            && (s.local_ip.is_unspecified()
                || s.local_ip == ip
                || (s.local_ip.as_v4().is_some() && s.local_ip.as_v4() == ip.as_v4()))
    })
}

pub fn send(sid: usize, data: &[u8]) -> Result<usize, i64> {
    if SOCKETS.lock().get(sid).map(|s| s.family == AF_UNIX as u16).unwrap_or(false) {
        return unix_send(sid, data);
    }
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
        return Ok(enqueue_rx(&mut socks, peer, data));
    }
    let Some(remote_v4) = remote_ip.as_v4() else {
        // IPv6 destination: the v6 send paths perform their own
        // Voidgate LOCAL_OUT policy dispatch.
        let remote6 = remote_ip.as_v6().unwrap();
        return match kind {
            SocketKind::Stream => {
                let mut rx_tmp = [0u8; 4096];
                match tcp::tcp_exchange6(remote6, remote_port, data, &mut rx_tmp, 3000) {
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
            SocketKind::Dgram => send_dgram_frame6(local_port, remote6, remote_port, data),
        };
    };
    let cfg = *super::NET_CONFIG.lock();
    if cfg.ip == [0; 4] {
        return Err(-101); // -ENETUNREACH
    }
    let proto = if kind == SocketKind::Stream { 6 } else { 17 };
    {
        let mut ctx = crate::kernel::sys_services::PacketCtx::new(crate::kernel::sys_services::HOOK_LOCAL_OUT);
        ctx.family = 4;
        ctx.proto = proto;
        ctx.src_ip = cfg.ip;
        ctx.dst_ip = remote_v4;
        ctx.src_port = local_port;
        ctx.dst_port = remote_port;
        let (uid, h1, h2, pid, has_app) = crate::kernel::sys_services::current_identity();
        ctx.owner_uid = uid;
        ctx.owner_pid = pid;
        ctx.owner_app_hash = h1;
        ctx.owner_app_hash2 = h2;
        ctx.has_owner = 1;
        ctx.has_app = has_app as u8;
        if !crate::kernel::sys_services::dispatch_local_out(&ctx) {
            return Err(-1); // -EPERM (blocked by voidgate)
        }
    }

    match kind {
        SocketKind::Stream => {
            let mut rx_tmp = [0u8; 4096];
            match tcp::tcp_exchange(remote_v4, remote_port, data, &mut rx_tmp, 3000) {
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
        SocketKind::Dgram => send_dgram_frame(cfg.ip, local_port, remote_v4, remote_port, data),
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
    let n = enqueue_rx(&mut socks, peer, data);
    if n == 0 {
        return Err(-11); // -EAGAIN
    }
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

/// Send one UDP datagram over IPv6 (or over IPv4 when the destination is
/// v4-mapped). The IPv6 UDP checksum is mandatory (RFC 8200 §8.1).
fn send_dgram_frame6(
    local_port: u16,
    remote_ip: [u8; 16],
    remote_port: u16,
    data: &[u8],
) -> Result<usize, i64> {
    if let Some(v4) = IpAddr::V6(remote_ip).as_v4() {
        let cfg = *super::NET_CONFIG.lock();
        if cfg.ip == [0; 4] {
            return Err(-101); // -ENETUNREACH
        }
        {
            let mut ctx = crate::kernel::sys_services::PacketCtx::new(
                crate::kernel::sys_services::HOOK_LOCAL_OUT,
            );
            ctx.family = 4;
            ctx.proto = 17;
            ctx.src_ip = cfg.ip;
            ctx.dst_ip = v4;
            ctx.src_port = local_port;
            ctx.dst_port = remote_port;
            let (uid, h1, h2, pid, has_app) = crate::kernel::sys_services::current_identity();
            ctx.owner_uid = uid;
            ctx.owner_pid = pid;
            ctx.owner_app_hash = h1;
            ctx.owner_app_hash2 = h2;
            ctx.has_owner = 1;
            ctx.has_app = has_app as u8;
            if !crate::kernel::sys_services::dispatch_local_out(&ctx) {
                return Err(-1); // -EPERM (blocked by voidgate)
            }
        }
        return send_dgram_frame(cfg.ip, local_port, v4, remote_port, data);
    }
    let src = super::ipv6_source_for(&remote_ip).ok_or(-101i64)?;
    let payload_len = data.len().min(1400);
    let udp_len = udp::UDP_HEADER_LEN + payload_len;
    let mut buf = [0u8; udp::UDP_HEADER_LEN + 1400];
    let len = udp::UdpHeader {
        src_port: local_port,
        dst_port: remote_port,
        length: udp_len as u16,
        checksum: 0,
    }
    .write_to(&data[..payload_len], &mut buf);
    if len == 0 {
        return Err(-5); // -EIO
    }
    let csum = ipv6::pseudo_header_checksum(&src, &remote_ip, ipv6::NEXT_HEADER_UDP, &buf[..len]);
    let csum = if csum == 0 { u16::MAX } else { csum };
    buf[6..8].copy_from_slice(&csum.to_be_bytes());
    super::send_ipv6(
        &remote_ip,
        ipv6::NEXT_HEADER_UDP,
        &buf[..len],
        crate::kernel::sys_services::SVC_SYSTEM,
    )
    .map_err(|_| -101i64)?;
    Ok(payload_len)
}

/// Deliver an inbound UDP datagram to every matching datagram socket.
/// Returns true when at least one socket accepted it.
pub fn deliver_udp(
    dst_ip: IpAddr,
    src_ip: IpAddr,
    src_port: u16,
    dst_port: u16,
    payload: &[u8],
) -> bool {
    let mut socks = SOCKETS.lock();
    let mut delivered = false;
    for sid in 0..MAX_SOCKETS {
        let (family, match_ok) = {
            let s = &socks[sid];
            let bound = s.state == SocketState::Bound || s.state == SocketState::Connected;
            let local_ok = s.local_ip.is_unspecified()
                || s.local_ip == dst_ip
                || (s.local_ip.as_v4().is_some() && s.local_ip.as_v4() == dst_ip.as_v4());
            let peer_ok = s.state != SocketState::Connected
                || (s.remote_port == src_port
                    && (s.remote_ip == src_ip
                        || (s.remote_ip.as_v4().is_some() && s.remote_ip.as_v4() == src_ip.as_v4())));
            // AF_INET sockets are IPv4-only; AF_INET6 sockets are
            // dual-stack (IPv4 arrives as v4-mapped).
            let family_ok = match s.family {
                f if f == AF_INET as u16 => dst_ip.as_v4().is_some(),
                f if f == AF_INET6 as u16 => true,
                _ => false,
            };
            (
                s.family,
                s.state != SocketState::Unused
                    && s.kind == SocketKind::Dgram
                    && s.peer_sid.is_none()
                    && s.local_port == dst_port
                    && bound
                    && family_ok
                    && local_ok
                    && peer_ok,
            )
        };
        if !match_ok {
            continue;
        }
        if enqueue_rx(&mut socks, sid, payload) > 0 {
            socks[sid].rx_src_ip = src_ip.for_family(family).unwrap_or(src_ip);
            socks[sid].rx_src_port = src_port;
            delivered = true;
        }
    }
    delivered
}

/// Sends to an explicit destination (`sendto` semantics). Connected stream
/// sockets delegate to `send`; unconnected stream sockets connect first
/// (matching Linux); connected datagram sockets reject a different dest.
pub fn send_to(
    sid: usize,
    ip: IpAddr,
    port: u16,
    data: &[u8],
    dontwait: bool,
) -> Result<usize, i64> {
    let (kind, state, remote_ip, remote_port, peer_sid, write_shutdown, family) = {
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
            s.family,
        )
    };
    let ip = ip.for_family(family).ok_or(-22i64)?;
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
            let mut socks = SOCKETS.lock();
            if ip.is_loopback() || ip.is_unspecified() {
                if let Some(peer) = dgram_peer(&socks, sid, ip, port) {
                    let local = if socks[sid].local_ip.is_unspecified() {
                        loopback_form(ip)
                    } else {
                        socks[sid].local_ip
                    };
                    let src_port = socks[sid].local_port;
                    let n = enqueue_rx(&mut socks, peer, data);
                    if n > 0 {
                        socks[peer].rx_src_ip = local;
                        socks[peer].rx_src_port = src_port;
                    }
                    return Ok(n);
                }
            }
            let local_port = socks[sid].local_port;
            drop(socks);
            if let Some(dst6) = ip.as_v6() {
                return send_dgram_frame6(local_port, dst6, port, data);
            }
            let ip = ip.as_v4().unwrap();
            let cfg = *super::NET_CONFIG.lock();
            if cfg.ip == [0; 4] {
                return Err(-101); // -ENETUNREACH
            }
            {
                let mut ctx = crate::kernel::sys_services::PacketCtx::new(crate::kernel::sys_services::HOOK_LOCAL_OUT);
                ctx.family = 4;
                ctx.proto = 17;
                ctx.src_ip = cfg.ip;
                ctx.dst_ip = ip;
                ctx.src_port = local_port;
                ctx.dst_port = port;
                let (uid, h1, h2, pid, has_app) = crate::kernel::sys_services::current_identity();
                ctx.owner_uid = uid;
                ctx.owner_pid = pid;
                ctx.owner_app_hash = h1;
                ctx.owner_app_hash2 = h2;
                ctx.has_owner = 1;
                ctx.has_app = has_app as u8;
                if !crate::kernel::sys_services::dispatch_local_out(&ctx) {
                    return Err(-1); // -EPERM (blocked by voidgate)
                }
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
    if s.kind == SocketKind::Dgram && s.rx_msg_count > 0 {
        let msg = s.rx_msg_len[0] as usize;
        let n = msg.min(out.len());
        out[..n].copy_from_slice(&s.rx_buf[s.rx_off..s.rx_off + n]);
        // Consume the whole datagram even when truncated.
        s.rx_off += msg;
        for i in 1..s.rx_msg_count {
            s.rx_msg_len[i - 1] = s.rx_msg_len[i];
        }
        s.rx_msg_count -= 1;
        if s.rx_off >= s.rx_len {
            s.rx_len = 0;
            s.rx_off = 0;
        }
        return Ok(n);
    }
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
) -> Result<(usize, IpAddr, u16), i64> {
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
        } else if !s.rx_src_ip.is_unspecified() {
            (s.rx_src_ip, s.rx_src_port)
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
    if SOCKETS.lock().get(sid).map(|s| s.family == AF_UNIX as u16).unwrap_or(false) {
        return unix_recv(sid, out);
    }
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
            if s.kind == SocketKind::Dgram && s.rx_msg_count > 0 {
                let msg = s.rx_msg_len[0] as usize;
                let n = msg.min(out.len());
                out[..n].copy_from_slice(&s.rx_buf[s.rx_off..s.rx_off + n]);
                s.rx_off += msg;
                for i in 1..s.rx_msg_count {
                    s.rx_msg_len[i - 1] = s.rx_msg_len[i];
                }
                s.rx_msg_count -= 1;
                if s.rx_off >= s.rx_len {
                    s.rx_len = 0;
                    s.rx_off = 0;
                }
                return Ok(n);
            }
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

/// Dual-stack socket self-test used by the `sock6` shell command.
/// Every entry is a named check with its real runtime outcome.
pub fn selftest() -> alloc::vec::Vec<(&'static str, bool)> {
    let mut results: alloc::vec::Vec<(&'static str, bool)> = alloc::vec::Vec::new();
    let v6_loop = IpAddr::V6([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);

    // --- UDP over IPv6 loopback: delivery, source address, boundaries ---
    let mut udp_ok = false;
    let mut src_ok = false;
    let mut boundary_ok = false;
    if let (Ok(a), Ok(b)) = (create(AF_INET6, SOCK_DGRAM), create(AF_INET6, SOCK_DGRAM)) {
        if bind(a, v6_loop, 0).is_ok() {
            if let Ok((la, pa)) = local_addr(a) {
                let mut buf = [0u8; 64];
                if send_to(b, la, pa, b"first", true) == Ok(5)
                    && send_to(b, la, pa, b"second", true) == Ok(6)
                {
                    if let Ok((n, src, _)) = recv_from(a, &mut buf, true) {
                        udp_ok = n == 5 && &buf[..5] == b"first";
                        src_ok = src == v6_loop || src.is_unspecified();
                    }
                    let mut small = [0u8; 2];
                    let truncated = recv_from(a, &mut small, true).map(|(n, _, _)| n) == Ok(2);
                    let intact = send_to(b, la, pa, b"xyz", true) == Ok(3)
                        && matches!(recv_from(a, &mut buf, true), Ok((3, _, _)) if &buf[..3] == b"xyz");
                    boundary_ok = truncated && intact;
                }
            }
        }
        close(a);
        close(b);
    }
    results.push(("udp6 loopback delivery", udp_ok));
    results.push(("udp6 recvfrom source address", src_ok));
    results.push(("udp6 datagram boundaries (truncate keeps next)", boundary_ok));

    // --- TCP over IPv6 loopback: connect/accept/echo both ways ---
    let mut tcp_ok = false;
    if let (Ok(l), Ok(c)) = (create(AF_INET6, SOCK_STREAM), create(AF_INET6, SOCK_STREAM)) {
        if bind(l, v6_loop, 0).is_ok() && listen(l, 1).is_ok() {
            if let Ok((_, lp)) = local_addr(l) {
                if connect(c, v6_loop, lp).is_ok() {
                    if let Ok((s, _, _)) = accept(l) {
                        let mut buf = [0u8; 16];
                        tcp_ok = send(c, b"ping") == Ok(4)
                            && matches!(recv(s, &mut buf), Ok(4) if &buf[..4] == b"ping")
                            && send(s, b"pong") == Ok(4)
                            && matches!(recv(c, &mut buf), Ok(4) if &buf[..4] == b"pong");
                        close(s);
                    }
                }
            }
        }
        close(l);
        close(c);
    }
    results.push(("tcp6 loopback connect/accept/echo", tcp_ok));

    // --- Dual-stack: AF_INET6 socket talking to 127.0.0.1 ---
    let mut dual_ok = false;
    if let (Ok(l), Ok(c)) = (create(AF_INET6, SOCK_STREAM), create(AF_INET6, SOCK_STREAM)) {
        if bind(l, IpAddr::V6([0; 16]), 0).is_ok() && listen(l, 1).is_ok() {
            if let Ok((_, lp)) = local_addr(l) {
                if connect(c, IpAddr::V4([127, 0, 0, 1]), lp).is_ok() {
                        if let Ok((s, _, _)) = accept(l) {
                                let mut buf = [0u8; 16];
                        dual_ok = send(c, b"dual") == Ok(4)
                            && matches!(recv(s, &mut buf), Ok(4) if &buf[..4] == b"dual");
                        close(s);
                    }
                } else {
                    }
            }
        }
        close(l);
        close(c);
    }
    results.push(("dual-stack v4-mapped accept on :: listener", dual_ok));

    // --- Family enforcement: AF_INET socket rejects an IPv6 address ---
    let family_ok = match create(AF_INET, SOCK_DGRAM) {
        Ok(s) => {
            let rejected = bind(s, v6_loop, 0) == Err(-22);
            close(s);
            rejected
        }
        Err(_) => false,
    };
    results.push(("AF_INET rejects IPv6 sockaddr (EINVAL)", family_ok));

    results
}

pub fn close(sid: usize) {
    if SOCKETS.lock().get(sid).map(|s| s.family == AF_UNIX as u16).unwrap_or(false) {
        unix_close(sid);
    }
    // Every queued SCM_RIGHTS descriptor must be released: the listener's
    // own queue plus the queues of not-yet-accepted children (which are
    // discarded here). Collect first, release outside the socket lock.
    let passed: alloc::vec::Vec<usize> = {
        let mut socks = SOCKETS.lock();
        if sid >= MAX_SOCKETS {
            alloc::vec::Vec::new()
        } else {
            if let Some(peer) = socks[sid].peer_sid {
                if peer < MAX_SOCKETS && socks[peer].state != SocketState::Unused {
                    socks[peer].closed_by_peer = true;
                    if socks[peer].peer_sid == Some(sid) {
                        socks[peer].peer_sid = None;
                    }
                }
            }
            let pending = socks[sid].pending_accept;
            let mut queued = alloc::vec::Vec::new();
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
                        queued.extend(socks[child].pending_fds.iter().flatten().copied());
                        socks[child] = KernelSocket::EMPTY;
                    }
                }
            }
            queued.extend(socks[sid].pending_fds.iter().flatten().copied());
            socks[sid] = KernelSocket::EMPTY;
            queued
        }
    };
    // Release in batches of MAX_FD_PER_TASK (release_fd_indices works on
    // one fixed-size array at a time).
    let mut at = 0usize;
    while at < passed.len() {
        let mut indices = [None; crate::kernel::posix::MAX_FD_PER_TASK];
        let mut n = 0usize;
        while at < passed.len() && n < indices.len() {
            indices[n] = Some(passed[at]);
            n += 1;
            at += 1;
        }
        crate::kernel::posix::release_fd_indices(&indices);
    }
}


// ============================================================================
// AF_UNIX Local Domain Socket Helpers (in-kernel stream/dgram ring transport)
// ============================================================================

const MAX_UNIX_CHANNELS: usize = 16;
const UNIX_RING_CAP: usize = 2048;

struct UnixChannel {
    in_use: bool,
    path: [u8; 64],
    path_len: usize,
    owner_sid: usize,
    peer_sid: Option<usize>,
    rx_buf: [u8; UNIX_RING_CAP],
    rx_head: usize,
    rx_tail: usize,
    rx_len: usize,
}

impl UnixChannel {
    const fn empty() -> Self {
        Self {
            in_use: false,
            path: [0; 64],
            path_len: 0,
            owner_sid: 0,
            peer_sid: None,
            rx_buf: [0; UNIX_RING_CAP],
            rx_head: 0,
            rx_tail: 0,
            rx_len: 0,
        }
    }

    fn push(&mut self, data: &[u8]) -> usize {
        let mut n = 0;
        for &b in data {
            if self.rx_len >= UNIX_RING_CAP {
                break;
            }
            self.rx_buf[self.rx_tail] = b;
            self.rx_tail = (self.rx_tail + 1) % UNIX_RING_CAP;
            self.rx_len += 1;
            n += 1;
        }
        n
    }

    fn pop(&mut self, out: &mut [u8]) -> usize {
        let mut n = 0;
        while n < out.len() && self.rx_len > 0 {
            out[n] = self.rx_buf[self.rx_head];
            self.rx_head = (self.rx_head + 1) % UNIX_RING_CAP;
            self.rx_len -= 1;
            n += 1;
        }
        n
    }
}

static UNIX_CHANNELS: crate::sync::Spinlock<[UnixChannel; MAX_UNIX_CHANNELS]> =
    crate::sync::Spinlock::new([const { UnixChannel::empty() }; MAX_UNIX_CHANNELS]);

pub fn unix_bind(sid: usize, path: &[u8]) -> Result<(), i64> {
    let mut chans = UNIX_CHANNELS.lock();
    let n = path.len().min(63);
    if chans.iter().any(|c| c.in_use && c.path_len == n && &c.path[..n] == &path[..n]) {
        return Err(-98); // EADDRINUSE
    }
    let Some(slot) = chans.iter_mut().find(|c| !c.in_use) else {
        return Err(-24); // EMFILE
    };
    *slot = UnixChannel::empty();
    slot.in_use = true;
    slot.owner_sid = sid;
    slot.path[..n].copy_from_slice(&path[..n]);
    slot.path_len = n;
    Ok(())
}

pub fn unix_connect(client_sid: usize, path: &[u8]) -> Result<(), i64> {
    let mut chans = UNIX_CHANNELS.lock();
    let n = path.len().min(63);
    let server_sid = chans
        .iter()
        .find(|c| c.in_use && c.path_len == n && &c.path[..n] == &path[..n])
        .map(|c| c.owner_sid)
        .ok_or(-111i64)?; // ECONNREFUSED

    // Link server channel -> client_sid and allocate client channel -> server_sid
    if let Some(srv) = chans.iter_mut().find(|c| c.in_use && c.owner_sid == server_sid) {
        srv.peer_sid = Some(client_sid);
    }
    let Some(cli) = chans.iter_mut().find(|c| !c.in_use) else {
        return Err(-24);
    };
    *cli = UnixChannel::empty();
    cli.in_use = true;
    cli.owner_sid = client_sid;
    cli.peer_sid = Some(server_sid);
    Ok(())
}

pub fn unix_send(sid: usize, data: &[u8]) -> Result<usize, i64> {
    let mut chans = UNIX_CHANNELS.lock();
    let peer = chans
        .iter()
        .find(|c| c.in_use && c.owner_sid == sid)
        .and_then(|c| c.peer_sid)
        .ok_or(-107i64)?; // ENOTCONN
    let target = chans
        .iter_mut()
        .find(|c| c.in_use && c.owner_sid == peer)
        .ok_or(-32i64)?; // EPIPE
    Ok(target.push(data))
}

pub fn unix_recv(sid: usize, out: &mut [u8]) -> Result<usize, i64> {
    let mut chans = UNIX_CHANNELS.lock();
    let me = chans
        .iter_mut()
        .find(|c| c.in_use && c.owner_sid == sid)
        .ok_or(-107i64)?;
    Ok(me.pop(out))
}

pub fn unix_close(sid: usize) {
    let mut chans = UNIX_CHANNELS.lock();
    for c in chans.iter_mut() {
        if c.in_use && c.owner_sid == sid {
            c.in_use = false;
            c.peer_sid = None;
        } else if c.in_use && c.peer_sid == Some(sid) {
            c.peer_sid = None;
        }
    }
}


/// Connect two newly created AF_UNIX sockets directly as a bidirectional socketpair.
pub fn unix_pair(sid0: usize, sid1: usize) -> Result<(), i64> {
    let mut chans = UNIX_CHANNELS.lock();
    let idx0 = chans.iter().position(|c| !c.in_use).ok_or(-24i64)?;
    chans[idx0] = UnixChannel::empty();
    chans[idx0].in_use = true;
    chans[idx0].owner_sid = sid0;
    chans[idx0].peer_sid = Some(sid1);

    let idx1 = match chans.iter().position(|c| !c.in_use) {
        Some(i) => i,
        None => {
            chans[idx0].in_use = false;
            return Err(-24);
        }
    };
    chans[idx1] = UnixChannel::empty();
    chans[idx1].in_use = true;
    chans[idx1].owner_sid = sid1;
    chans[idx1].peer_sid = Some(sid0);
    Ok(())
}
