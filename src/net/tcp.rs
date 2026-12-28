//! Transmission Control Protocol (TCP), dual-stack (IPv4 and IPv6).

use super::addr::IpAddr;

pub const TCP_HEADER_MIN_LEN: usize = 20;
pub const TCP_FLAG_FIN: u16 = 0x01;
pub const TCP_FLAG_SYN: u16 = 0x02;
pub const TCP_FLAG_RST: u16 = 0x04;
pub const TCP_FLAG_PSH: u16 = 0x08;
pub const TCP_FLAG_ACK: u16 = 0x10;
pub const TCP_FLAG_URG: u16 = 0x20;

#[derive(Copy, Clone, Debug)]
pub struct TcpHeader {
    pub src_port: u16,
    pub dst_port: u16,
    pub seq_num: u32,
    pub ack_num: u32,
    pub data_offset_flags: u16,
    pub window_size: u16,
    pub checksum: u16,
    pub urgent_ptr: u16,
}

/// Upper-layer checksum over the IPv4 or IPv6 pseudo-header.
pub(crate) fn transport_checksum(
    src: IpAddr,
    dst: IpAddr,
    proto: u8,
    data: &[u8],
) -> Option<u16> {
    match (src, dst) {
        (IpAddr::V4(s), IpAddr::V4(d)) => super::ipv4::transport_checksum(s, d, proto, data),
        (IpAddr::V6(s), IpAddr::V6(d)) => {
            Some(super::ipv6::pseudo_header_checksum(&s, &d, proto, data))
        }
        _ => None,
    }
}

/// True when two addresses denote the same endpoint (a v4 address and
/// its v4-mapped v6 form are equal).
pub(crate) fn same_addr(a: IpAddr, b: IpAddr) -> bool {
    if a == b {
        return true;
    }
    match (a.as_v4(), b.as_v4()) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

impl TcpHeader {
    pub fn parse_ipv4(data: &[u8], source: [u8; 4], destination: [u8; 4]) -> Option<(Self, &[u8])> {
        Self::parse_ip(data, IpAddr::V4(source), IpAddr::V4(destination))
    }

    pub fn parse_ip(data: &[u8], source: IpAddr, destination: IpAddr) -> Option<(Self, &[u8])> {
        let parsed = Self::parse(data)?;
        (transport_checksum(source, destination, super::ipv4::IP_PROTO_TCP, data)? == 0)
            .then_some(parsed)
    }

    pub fn parse(data: &[u8]) -> Option<(Self, &[u8])> {
        if data.len() < TCP_HEADER_MIN_LEN {
            return None;
        }
        let src_port = u16::from_be_bytes([data[0], data[1]]);
        let dst_port = u16::from_be_bytes([data[2], data[3]]);
        let seq_num = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
        let ack_num = u32::from_be_bytes([data[8], data[9], data[10], data[11]]);
        let data_offset_flags = u16::from_be_bytes([data[12], data[13]]);
        let window_size = u16::from_be_bytes([data[14], data[15]]);
        let checksum = u16::from_be_bytes([data[16], data[17]]);
        let urgent_ptr = u16::from_be_bytes([data[18], data[19]]);

        let header_len = ((data_offset_flags >> 12) as usize) * 4;
        if header_len < TCP_HEADER_MIN_LEN || header_len > data.len() {
            return None;
        }

        Some((
            Self {
                src_port,
                dst_port,
                seq_num,
                ack_num,
                data_offset_flags,
                window_size,
                checksum,
                urgent_ptr,
            },
            &data[header_len..],
        ))
    }

    pub fn write_to(&self, out: &mut [u8]) -> usize {
        if out.len() < TCP_HEADER_MIN_LEN
            || (self.data_offset_flags >> 12) as usize != TCP_HEADER_MIN_LEN / 4
        {
            return 0;
        }
        out[0..2].copy_from_slice(&self.src_port.to_be_bytes());
        out[2..4].copy_from_slice(&self.dst_port.to_be_bytes());
        out[4..8].copy_from_slice(&self.seq_num.to_be_bytes());
        out[8..12].copy_from_slice(&self.ack_num.to_be_bytes());
        out[12..14].copy_from_slice(&self.data_offset_flags.to_be_bytes());
        out[14..16].copy_from_slice(&self.window_size.to_be_bytes());
        out[16..18].copy_from_slice(&self.checksum.to_be_bytes());
        out[18..20].copy_from_slice(&self.urgent_ptr.to_be_bytes());
        TCP_HEADER_MIN_LEN
    }

    pub fn write_ipv4(
        &self,
        payload: &[u8],
        source: [u8; 4],
        destination: [u8; 4],
        out: &mut [u8],
    ) -> usize {
        self.write_ip(payload, IpAddr::V4(source), IpAddr::V4(destination), out)
    }

    pub fn write_ip(
        &self,
        payload: &[u8],
        source: IpAddr,
        destination: IpAddr,
        out: &mut [u8],
    ) -> usize {
        if out.len() < TCP_HEADER_MIN_LEN + payload.len() {
            return 0;
        }
        let hlen = self.write_to(out);
        if hlen == 0 {
            return 0;
        }
        out[hlen..hlen + payload.len()].copy_from_slice(payload);
        let seg_len = hlen + payload.len();
        out[16..18].copy_from_slice(&[0, 0]);
        if let Some(csum) =
            transport_checksum(source, destination, super::ipv4::IP_PROTO_TCP, &out[..seg_len])
        {
            out[16..18].copy_from_slice(&csum.to_be_bytes());
        }
        seg_len
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TcpState {
    Closed,
    SynSent,
    Established,
    FinWait,
}

#[derive(Copy, Clone, Default, Debug)]
pub struct TcpStats {
    pub active_port: u16,
    pub remote_ip: IpAddr,
    pub remote_port: u16,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub state: u8,
}

struct ActiveTcpSession {
    id: u64,
    local_port: u16,
    remote_ip: IpAddr,
    remote_port: u16,
    src_ip: IpAddr,
    src_mac: [u8; 6],
    dst_mac: [u8; 6],
    snd_nxt: u32,
    /// Oldest sequence number the peer has not acknowledged yet (RTO
    /// retransmission and stop-and-wait sends rely on it).
    snd_una: u32,
    rcv_nxt: u32,
    state: TcpState,
    rst_received: bool,
    fin_received: bool,
    /// Non-zero while a locally closed session guards its tuple in
    /// TIME_WAIT (tick deadline). Such a session is not usable by its
    /// (already closed) handle.
    time_wait_until: u64,
    rx_buf: alloc::vec::Vec<u8>,
    rx_len: usize,
    ooo: alloc::vec::Vec<(u32, alloc::vec::Vec<u8>)>,
    srtt_ms: u64,
    rttvar_ms: u64,
    cwnd: u32,
    ssthresh: u32,
    dup_acks: u8,
}

impl ActiveTcpSession {
    #[allow(dead_code)]
    fn adaptive_rto_ms(&self) -> u64 {
        self.srtt_ms.saturating_add(4 * self.rttvar_ms).clamp(25, 2000)
    }

    fn drain_ooo(&mut self) {
        loop {
            let mut progressed = false;
            if let Some(pos) = self.ooo.iter().position(|(seq, _)| *seq == self.rcv_nxt) {
                let (_, data) = self.ooo.remove(pos);
                let space = self.rx_buf.len().saturating_sub(self.rx_len);
                if data.len() <= space {
                    self.rx_buf[self.rx_len..self.rx_len + data.len()].copy_from_slice(&data);
                    self.rx_len += data.len();
                    self.rcv_nxt = self.rcv_nxt.wrapping_add(data.len() as u32);
                    TCP_TOTAL_RX.fetch_add(data.len() as u64, core::sync::atomic::Ordering::Relaxed);
                    progressed = true;
                } else {
                    self.ooo.push((self.rcv_nxt, data));
                    break;
                }
            }
            if !progressed {
                break;
            }
        }
    }
}

pub const MAX_TCP_SESSIONS: usize = 16;
/// Initial retransmission timeout (ms) for SYN and outstanding data.
const TCP_RTO_MS: u64 = 180;
/// Retransmission attempts per segment before giving up (best effort).
const TCP_MAX_RETRIES: u32 = 3;
/// How long a closed stream keeps its 4-tuple reserved (2 s at 100 Hz).
const TCP_TIME_WAIT_TICKS: u64 = 200;
static TCP_SESSIONS: crate::sync::Spinlock<[Option<ActiveTcpSession>; MAX_TCP_SESSIONS]> =
    crate::sync::Spinlock::new([const { None }; MAX_TCP_SESSIONS]);
static TCP_SESSION_SEQ: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);

fn next_session_id() -> u64 {
    TCP_SESSION_SEQ.fetch_add(1, core::sync::atomic::Ordering::Relaxed)
}

/// Opaque handle to a stream session (slot index + generation id so a
/// reused slot can never alias a stale handle).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TcpStream {
    slot: usize,
    id: u64,
}

fn alloc_session(
    local_port: u16,
    remote_ip: IpAddr,
    remote_port: u16,
    src_ip: IpAddr,
    src_mac: [u8; 6],
    dst_mac: [u8; 6],
    isn: u32,
) -> Result<(usize, u64), &'static str> {
    let mut guard = TCP_SESSIONS.lock();
    // Reclaim expired TIME_WAIT slots first; under pressure a closed
    // session may be evicted so TIME_WAIT can never exhaust the table.
    let now = crate::drivers::pit::get_ticks();
    for slot in guard.iter_mut() {
        let expired = slot
            .as_ref()
            .is_some_and(|s| s.time_wait_until != 0 && now >= s.time_wait_until);
        if expired {
            *slot = None;
        }
    }
    let mut slot = guard.iter().position(|s| s.is_none());
    if slot.is_none() {
        // Reuse the oldest TIME_WAIT entry rather than failing. Sessions
        // with unread data are never evicted.
        let mut oldest = u64::MAX;
        for (i, s) in guard.iter().enumerate() {
            if let Some(sess) = s {
                if sess.time_wait_until != 0 && sess.time_wait_until < oldest {
                    oldest = sess.time_wait_until;
                    slot = Some(i);
                }
            }
        }
    }
    let slot = slot.ok_or("Too many concurrent TCP sessions")?;
    let id = next_session_id();
    guard[slot] = Some(ActiveTcpSession {
        id,
        local_port,
        remote_ip,
        remote_port,
        src_ip,
        src_mac,
        dst_mac,
        snd_nxt: isn.wrapping_add(1),
        snd_una: isn.wrapping_add(1),
        rcv_nxt: 0,
        state: TcpState::SynSent,
        rst_received: false,
        fin_received: false,
        time_wait_until: 0,
        rx_buf: alloc::vec![0u8; 32768],
        rx_len: 0,
        ooo: alloc::vec::Vec::new(),
        srtt_ms: 80,
        rttvar_ms: 40,
        cwnd: 14_600,
        ssthresh: 65_535,
        dup_acks: 0,
    });
    Ok((slot, id))
}

static TCP_TOTAL_TX: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static TCP_TOTAL_RX: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn get_stats() -> TcpStats {
    let guard = TCP_SESSIONS.lock();
    let first = guard
        .iter()
        .flatten()
        .find(|s| s.time_wait_until == 0);
    let (active_port, remote_ip, remote_port, state) = match first {
        Some(s) => (
            s.local_port,
            s.remote_ip,
            s.remote_port,
            match s.state {
                TcpState::Closed => 0,
                TcpState::SynSent => 1,
                TcpState::Established => 2,
                TcpState::FinWait => 3,
            },
        ),
        None => (0, IpAddr::V4([0; 4]), 0, 0),
    };
    TcpStats {
        active_port,
        remote_ip,
        remote_port,
        bytes_sent: TCP_TOTAL_TX.load(core::sync::atomic::Ordering::Relaxed),
        bytes_received: TCP_TOTAL_RX.load(core::sync::atomic::Ordering::Relaxed),
        state,
    }
}

fn send_tcp_segment(
    src_ip: IpAddr,
    dst_ip: IpAddr,
    dst_mac: [u8; 6],
    src_mac: [u8; 6],
    src_port: u16,
    dst_port: u16,
    seq_num: u32,
    ack_num: u32,
    flags: u16,
    payload: &[u8],
) -> Result<(), &'static str> {
    // Voidgate LOCAL_OUT with precise ports/flags. IPv6 uses the same
    // frozen 4-byte address fields (first 4 bytes) plus family = 6.
    {
        let mut ctx = crate::kernel::sys_services::PacketCtx::new(crate::kernel::sys_services::HOOK_LOCAL_OUT);
        ctx.family = if matches!(src_ip, IpAddr::V6(_)) { 6 } else { 4 };
        ctx.proto = 6;
        ctx.src_ip = src_ip.octets4();
        ctx.dst_ip = dst_ip.octets4();
        ctx.src_port = src_port;
        ctx.dst_port = dst_port;
        ctx.tcp_flags = (flags & 0xff) as u8;
        ctx.pkt_len = (payload.len() + 40) as u32;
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
    let mut segment = [0u8; 1500];
    let tcp_len = TcpHeader {
        src_port,
        dst_port,
        seq_num,
        ack_num,
        data_offset_flags: (5u16 << 12) | (flags & 0x0FFF),
        window_size: 32768,
        checksum: 0,
        urgent_ptr: 0,
    }
    .write_ip(payload, src_ip, dst_ip, &mut segment);
    if tcp_len == 0 {
        return Err("TCP segment serialization failed");
    }
    match (src_ip, dst_ip) {
        (IpAddr::V4(src_ip), IpAddr::V4(dst_ip)) => {
            let mut frame = [0u8; super::eth::ETH_HEADER_LEN + super::ipv4::IPV4_DEFAULT_MTU_FRAME];
            let eth_len = super::eth::EthHeader {
                dst_mac,
                src_mac,
                ether_type: super::eth::ETHERTYPE_IPV4,
            }
            .write_to(&mut frame);
            let ip_hdr_len = super::ipv4::IPV4_HEADER_MIN_LEN;
            frame[eth_len + ip_hdr_len..eth_len + ip_hdr_len + tcp_len]
                .copy_from_slice(&segment[..tcp_len]);
            super::ipv4::Ipv4Header {
                version_ihl: super::ipv4::IPV4_VERSION_IHL_MIN,
                dscp_ecn: 0,
                total_len: (ip_hdr_len + tcp_len) as u16,
                id: (seq_num & 0xFFFF) as u16,
                flags_frag: 0x4000,
                ttl: 64,
                protocol: super::ipv4::IP_PROTO_TCP,
                checksum: 0,
                src_ip,
                dst_ip,
            }
            .write_to(&mut frame[eth_len..eth_len + ip_hdr_len]);
            let total = (eth_len + ip_hdr_len + tcp_len).max(60);
            super::send_raw(&frame[..total])
        }
        (IpAddr::V6(_), IpAddr::V6(dst)) => super::send_ipv6_ports(
            &dst,
            super::ipv6::NEXT_HEADER_TCP,
            &segment[..tcp_len],
            crate::kernel::sys_services::SVC_SYSTEM,
            src_port,
            dst_port,
        ),
        _ => Err("TCP address family mismatch"),
    }
}

pub(super) fn receive(src_ip: IpAddr, dst_ip: IpAddr, segment: &[u8]) {
    let Some((hdr, payload)) = TcpHeader::parse_ip(segment, src_ip, dst_ip) else {
        return;
    };
    let mut guard = TCP_SESSIONS.lock();
    let idx = guard.iter().position(|s| {
        matches!(s, Some(sess)
            if same_addr(sess.remote_ip, src_ip)
                && sess.remote_port == hdr.src_port
                && sess.local_port == hdr.dst_port)
    });
    let Some(idx) = idx else {
        return;
    };
    let Some(sess) = guard[idx].as_mut() else {
        return;
    };

    let flags = hdr.data_offset_flags;
    // Track the peer's acknowledgment of our data (used by the bounded
    // RTO retransmission in the send paths).
    if (flags & TCP_FLAG_ACK) != 0
        && !matches!(sess.state, TcpState::SynSent)
        && !sess.rst_received
        && sess.time_wait_until == 0
        && hdr.ack_num.wrapping_sub(sess.snd_una) as i32 >= 0
        && hdr.ack_num.wrapping_sub(sess.snd_nxt) as i32 <= 0
    {
        let advance = hdr.ack_num.wrapping_sub(sess.snd_una);
        if advance > 0 {
            sess.snd_una = hdr.ack_num;
            sess.dup_acks = 0;
            if sess.cwnd < sess.ssthresh {
                sess.cwnd = sess.cwnd.saturating_add(advance).min(65_535);
            } else {
                let inc = (1460u32.saturating_mul(advance) / sess.cwnd.max(1)).max(1);
                sess.cwnd = sess.cwnd.saturating_add(inc).min(65_535);
            }
        } else if sess.snd_nxt != sess.snd_una {
            sess.dup_acks = sess.dup_acks.saturating_add(1);
            if sess.dup_acks == 3 {
                sess.ssthresh = (sess.cwnd / 2).max(2920);
                sess.cwnd = sess.ssthresh;
            }
        }
    }
    if (flags & TCP_FLAG_RST) != 0 {
        let valid_rst = match sess.state {
            TcpState::SynSent => (flags & TCP_FLAG_ACK) != 0 && hdr.ack_num == sess.snd_nxt,
            TcpState::Established | TcpState::FinWait => hdr.seq_num == sess.rcv_nxt,
            TcpState::Closed => false,
        };
        if valid_rst {
            sess.rst_received = true;
            sess.state = TcpState::Closed;
        }
        return;
    }

    match sess.state {
        TcpState::SynSent => {
            if (flags & (TCP_FLAG_SYN | TCP_FLAG_ACK)) == (TCP_FLAG_SYN | TCP_FLAG_ACK)
                && hdr.ack_num == sess.snd_nxt
            {
                sess.rcv_nxt = hdr.seq_num.wrapping_add(1);
                sess.state = TcpState::Established;
            }
        }
        TcpState::Established | TcpState::FinWait => {
            if hdr.seq_num != sess.rcv_nxt {
                let ahead = hdr.seq_num.wrapping_sub(sess.rcv_nxt);
                if !payload.is_empty() && ahead > 0 && (ahead as usize) < 32768 && sess.ooo.len() < 16 {
                    if !sess.ooo.iter().any(|(sq, _)| *sq == hdr.seq_num) {
                        sess.ooo.push((hdr.seq_num, payload.to_vec()));
                    }
                }
                return;
            }
            // Accept a segment only when it fits entirely. Copying just the
            // fitting part would advance rcv_nxt past the dropped tail while
            // the peer considers the whole segment delivered, leaving a
            // permanent sequence gap. The peer retransmits after we drain.
            let space = sess.rx_buf.len().saturating_sub(sess.rx_len);
            if payload.len() > space {
                return;
            }
            if !payload.is_empty() {
                sess.rx_buf[sess.rx_len..sess.rx_len + payload.len()].copy_from_slice(payload);
                sess.rx_len += payload.len();
                sess.rcv_nxt = sess.rcv_nxt.wrapping_add(payload.len() as u32);
                TCP_TOTAL_RX.fetch_add(payload.len() as u64, core::sync::atomic::Ordering::Relaxed);
                sess.drain_ooo();
            }
            // FIN occupies the sequence number after the payload, so it is
            // checked/consumed relative to the advanced rcv_nxt.
            if (flags & TCP_FLAG_FIN) != 0 {
                sess.fin_received = true;
                sess.rcv_nxt = sess.rcv_nxt.wrapping_add(1);
                sess.state = TcpState::Closed;
            }
        }
        TcpState::Closed => {}
    }
}

/// Send one data segment and wait (bounded) for its acknowledgment,
/// retransmitting on RTO. `Ok(false)` means the retry budget was exhausted
/// without an ACK (best effort, the caller decides whether to continue).
fn send_data_segment_reliable(
    slot: usize,
    id: u64,
    src_ip: IpAddr,
    dst_ip: IpAddr,
    dst_mac: [u8; 6],
    src_mac: [u8; 6],
    local_port: u16,
    remote_port: u16,
    seq: u32,
    rcv: u32,
    payload: &[u8],
) -> Result<bool, &'static str> {
    let end = seq.wrapping_add(payload.len() as u32);
    {
        // Publish the segment as outstanding before it can be acknowledged.
        let mut guard = TCP_SESSIONS.lock();
        let Some(s) = guard[slot].as_mut() else {
            return Err("TCP stream closed");
        };
        if s.id != id || s.time_wait_until != 0 {
            return Err("TCP stream closed");
        }
        s.snd_nxt = end;
    }
    send_tcp_segment(
        src_ip,
        dst_ip,
        dst_mac,
        src_mac,
        local_port,
        remote_port,
        seq,
        rcv,
        TCP_FLAG_PSH | TCP_FLAG_ACK,
        payload,
    )?;
    let mut retries = 0u32;
    let mut sent_at = crate::drivers::pit::get_ticks();
    loop {
        super::poll();
        let cur_rcv;
        {
            let guard = TCP_SESSIONS.lock();
            let Some(s) = guard[slot].as_ref() else {
                return Err("TCP stream closed");
            };
            if s.id != id || s.time_wait_until != 0 {
                return Err("TCP stream closed");
            }
            if s.rst_received {
                return Err("TCP connection reset");
            }
            if s.snd_una.wrapping_sub(end) as i32 >= 0 {
                return Ok(true);
            }
            cur_rcv = s.rcv_nxt;
        }
        if crate::drivers::pit::ticks_to_millis(
            crate::drivers::pit::get_ticks().saturating_sub(sent_at),
        ) >= TCP_RTO_MS
        {
            if retries >= TCP_MAX_RETRIES {
                return Ok(false);
            }
            retries += 1;
            sent_at = crate::drivers::pit::get_ticks();
            send_tcp_segment(
                src_ip,
                dst_ip,
                dst_mac,
                src_mac,
                local_port,
                remote_port,
                seq,
                cur_rcv,
                TCP_FLAG_PSH | TCP_FLAG_ACK,
                payload,
            )?;
        }
        crate::drivers::pit::delay_ms(2);
    }
}

/// Resolve the local source address and link-layer next hop for a TCP
/// destination. IPv4 uses the configured address and ARP; IPv6 uses the
/// NDP-configured source and lets the IPv6 transmit path resolve the
/// neighbor.
fn tcp_endpoint(
    target: IpAddr,
) -> Result<(IpAddr, [u8; 6], [u8; 6]), &'static str> {
    match target {
        IpAddr::V4(t) => {
            let config = *super::NET_CONFIG.lock();
            if config.ip == [0; 4] {
                return Err("Configure IPv4 before opening TCP connections");
            }
            let my_mac = super::get_my_mac().ok_or("No active Ethernet NIC online")?;
            let next_hop = super::resolve_next_hop(&config, t)?;
            let dst_mac = super::resolve_mac_blocking(next_hop, 1500)?;
            Ok((IpAddr::V4(config.ip), my_mac, dst_mac))
        }
        IpAddr::V6(t) => {
            let src = super::ipv6_source_for(&t).ok_or("IPv6 not configured")?;
            let my_mac = super::get_my_mac().ok_or("No active Ethernet NIC online")?;
            Ok((IpAddr::V6(src), my_mac, [0u8; 6]))
        }
    }
}

pub fn tcp_exchange(
    target_ip: [u8; 4],
    target_port: u16,
    tx_payload: &[u8],
    rx_out: &mut [u8],
    timeout_ms: u64,
) -> Result<usize, &'static str> {
    tcp_exchange_addr(
        IpAddr::V4(target_ip),
        target_port,
        tx_payload,
        rx_out,
        timeout_ms,
    )
}

pub fn tcp_exchange6(
    target_ip: [u8; 16],
    target_port: u16,
    tx_payload: &[u8],
    rx_out: &mut [u8],
    timeout_ms: u64,
) -> Result<usize, &'static str> {
    tcp_exchange_addr(
        IpAddr::V6(target_ip),
        target_port,
        tx_payload,
        rx_out,
        timeout_ms,
    )
}

pub fn tcp_exchange_addr(
    target_ip: IpAddr,
    target_port: u16,
    tx_payload: &[u8],
    rx_out: &mut [u8],
    timeout_ms: u64,
) -> Result<usize, &'static str> {
    let (src_ip, my_mac, dst_mac) = tcp_endpoint(target_ip)?;

    let mut rand_bytes = [0u8; 6];
    crate::crypto::fill_random(&mut rand_bytes);
    let local_port = 49152 + (u16::from_be_bytes([rand_bytes[0], rand_bytes[1]]) & 0x3FFF);
    let isn = u32::from_be_bytes([rand_bytes[2], rand_bytes[3], rand_bytes[4], rand_bytes[5]]);

    let (slot, session_id) = alloc_session(
        local_port,
        target_ip,
        target_port,
        src_ip,
        my_mac,
        dst_mac,
        isn,
    )?;

    struct TcpCleanup {
        slot: usize,
        id: u64,
    }
    impl Drop for TcpCleanup {
        fn drop(&mut self) {
            let mut guard = TCP_SESSIONS.lock();
            if matches!(guard.get(self.slot), Some(Some(s)) if s.id == self.id) {
                guard[self.slot] = None;
            }
        }
    }
    let _cleanup = TcpCleanup {
        slot,
        id: session_id,
    };

    // 1. Send SYN
    send_tcp_segment(
        src_ip,
        target_ip,
        dst_mac,
        my_mac,
        local_port,
        target_port,
        isn,
        0,
        TCP_FLAG_SYN,
        &[],
    )?;

    // 2. Wait for SYN+ACK, retransmitting the SYN on RTO until the
    // caller's timeout expires.
    let t0 = crate::drivers::pit::get_ticks();
    let mut syn_sent_at = t0;
    let mut syn_retries = 0u32;
    let rcv_nxt = loop {
        super::poll();
        {
            let guard = TCP_SESSIONS.lock();
            if let Some(s) = guard[slot].as_ref() {
                if s.rst_received {
                    return Err("TCP connection refused (RST)");
                }
                if s.state == TcpState::Established {
                    break s.rcv_nxt;
                }
            }
        }
        let now = crate::drivers::pit::get_ticks();
        if crate::drivers::pit::ticks_to_millis(now.saturating_sub(t0)) >= timeout_ms {
            return Err("TCP handshake timed out");
        }
        if crate::drivers::pit::ticks_to_millis(now.saturating_sub(syn_sent_at)) >= TCP_RTO_MS
            && syn_retries < TCP_MAX_RETRIES * 2
        {
            syn_retries += 1;
            syn_sent_at = now;
            let _ = send_tcp_segment(
                src_ip,
                target_ip,
                dst_mac,
                my_mac,
                local_port,
                target_port,
                isn,
                0,
                TCP_FLAG_SYN,
                &[],
            );
        }
        crate::drivers::pit::delay_ms(2);
    };

    // 3. Send ACK completing 3-way handshake
    let mut seq_now = isn.wrapping_add(1);
    send_tcp_segment(
        src_ip,
        target_ip,
        dst_mac,
        my_mac,
        local_port,
        target_port,
        seq_now,
        rcv_nxt,
        TCP_FLAG_ACK,
        &[],
    )?;

    // 4. Send request payload (PSH+ACK) in 1400-byte segments, each with
    // RTO retransmission until acknowledged (bounded).
    let mut sent = 0usize;
    while sent < tx_payload.len() {
        let send_len = (tx_payload.len() - sent).min(1400);
        let peer_rcv = {
            let guard = TCP_SESSIONS.lock();
            guard[slot].as_ref().map_or(rcv_nxt, |s| s.rcv_nxt)
        };
        send_data_segment_reliable(
            slot,
            session_id,
            src_ip,
            target_ip,
            dst_mac,
            my_mac,
            local_port,
            target_port,
            seq_now,
            peer_rcv,
            &tx_payload[sent..sent + send_len],
        )?;
        sent += send_len;
        seq_now = seq_now.wrapping_add(send_len as u32);
        TCP_TOTAL_TX.fetch_add(send_len as u64, core::sync::atomic::Ordering::Relaxed);
    }

    // 5. Receive data and send ACKs until FIN or idle/full
    let t_rx = crate::drivers::pit::get_ticks();
    let mut last_ack = rcv_nxt;
    loop {
        super::poll();
        let (done, cur_rcv, rx_len) = {
            let guard = TCP_SESSIONS.lock();
            if let Some(s) = guard[slot].as_ref() {
                (
                    s.fin_received || s.rst_received || s.rx_len >= s.rx_buf.len(),
                    s.rcv_nxt,
                    s.rx_len,
                )
            } else {
                (true, last_ack, 0)
            }
        };
        if cur_rcv != last_ack {
            last_ack = cur_rcv;
            let _ = send_tcp_segment(
                src_ip,
                target_ip,
                dst_mac,
                my_mac,
                local_port,
                target_port,
                seq_now,
                last_ack,
                TCP_FLAG_ACK,
                &[],
            );
        }
        if done || rx_len >= rx_out.len() {
            break;
        }
        if crate::drivers::pit::ticks_to_millis(
            crate::drivers::pit::get_ticks().saturating_sub(t_rx),
        ) >= timeout_ms
        {
            break;
        }
        crate::drivers::pit::delay_ms(2);
    }

    // 6. Close gracefully with FIN+ACK
    let _ = send_tcp_segment(
        src_ip,
        target_ip,
        dst_mac,
        my_mac,
        local_port,
        target_port,
        seq_now,
        last_ack,
        TCP_FLAG_FIN | TCP_FLAG_ACK,
        &[],
    );

    let copied = {
        let guard = TCP_SESSIONS.lock();
        if let Some(s) = guard[slot].as_ref() {
            let n = s.rx_len.min(rx_out.len());
            rx_out[..n].copy_from_slice(&s.rx_buf[..n]);
            n
        } else {
            0
        }
    };
    Ok(copied)
}

// ---- Stream API (used by the TLS client; up to MAX_TCP_SESSIONS
// concurrent sessions). `stream_recv` returns Ok(0) on timeout with
// no data; use `stream_is_eof` to distinguish orderly peer FIN.

pub fn stream_connect(
    target_ip: [u8; 4],
    target_port: u16,
    timeout_ms: u64,
) -> Result<TcpStream, &'static str> {
    stream_connect_addr(IpAddr::V4(target_ip), target_port, timeout_ms)
}

pub fn stream_connect6(
    target_ip: [u8; 16],
    target_port: u16,
    timeout_ms: u64,
) -> Result<TcpStream, &'static str> {
    stream_connect_addr(IpAddr::V6(target_ip), target_port, timeout_ms)
}

pub fn stream_connect_addr(
    target_ip: IpAddr,
    target_port: u16,
    timeout_ms: u64,
) -> Result<TcpStream, &'static str> {
    let (src_ip, my_mac, dst_mac) = tcp_endpoint(target_ip)?;
    // Retry with a fresh ephemeral port on timeout/RST: a just-closed
    // session's port can still be in TIME_WAIT at the peer/NAT, which
    // silently drops the new SYN.
    let mut last_err: &'static str = "TCP handshake timed out";
    for _attempt in 0..3 {
        let mut rand_bytes = [0u8; 6];
        crate::crypto::fill_random(&mut rand_bytes);
        let mut local_port = 49152 + (u16::from_be_bytes([rand_bytes[0], rand_bytes[1]]) & 0x3FFF);
        for _ in 0..16 {
            let taken = TCP_SESSIONS
                .lock()
                .iter()
                .any(|s| matches!(s, Some(sess) if sess.local_port == local_port));
            if !taken {
                break;
            }
            crate::crypto::fill_random(&mut rand_bytes);
            local_port = 49152 + (u16::from_be_bytes([rand_bytes[0], rand_bytes[1]]) & 0x3FFF);
        }
        let isn = u32::from_be_bytes([rand_bytes[2], rand_bytes[3], rand_bytes[4], rand_bytes[5]]);
        let (slot, id) = alloc_session(
            local_port,
            target_ip,
            target_port,
            src_ip,
            my_mac,
            dst_mac,
            isn,
        )?;
        let handle = TcpStream { slot, id };
        let cleanup = |h: TcpStream| {
            let mut guard = TCP_SESSIONS.lock();
            if matches!(guard.get(h.slot), Some(Some(s)) if s.id == h.id) {
                guard[h.slot] = None;
            }
        };
        if let Err(e) = send_tcp_segment(
            src_ip,
            target_ip,
            dst_mac,
            my_mac,
            local_port,
            target_port,
            isn,
            0,
            TCP_FLAG_SYN,
            &[],
        ) {
            cleanup(handle);
            last_err = e;
            continue;
        }
        let t0 = crate::drivers::pit::get_ticks();
        let mut syn_sent_at = t0;
        let mut syn_retries = 0u32;
        let mut rcv_nxt = 0u32;
        // Explicit success flag: rcv_nxt == 0 is a valid sequence number
        // after a wrap and must not be used as the failure sentinel.
        let mut established = false;
        let mut refused = false;
        loop {
            super::poll();
            {
                let guard = TCP_SESSIONS.lock();
                if let Some(s) = guard[slot].as_ref() {
                    if s.id != id || s.rst_received {
                        refused = true;
                        break;
                    }
                    if s.state == TcpState::Established {
                        rcv_nxt = s.rcv_nxt;
                        established = true;
                        break;
                    }
                } else {
                    refused = true;
                    break;
                }
            }
            let now = crate::drivers::pit::get_ticks();
            if crate::drivers::pit::ticks_to_millis(now.saturating_sub(t0)) >= timeout_ms {
                break;
            }
            if crate::drivers::pit::ticks_to_millis(now.saturating_sub(syn_sent_at)) >= TCP_RTO_MS
                && syn_retries < TCP_MAX_RETRIES * 2
            {
                syn_retries += 1;
                syn_sent_at = now;
                let _ = send_tcp_segment(
                    src_ip,
                    target_ip,
                    dst_mac,
                    my_mac,
                    local_port,
                    target_port,
                    isn,
                    0,
                    TCP_FLAG_SYN,
                    &[],
                );
            }
            crate::drivers::pit::delay_ms(2);
        }
        if !established {
            cleanup(handle);
            last_err = if refused {
                "TCP connection refused (RST)"
            } else {
                "TCP handshake timed out"
            };
            continue;
        }
        let _ = send_tcp_segment(
            src_ip,
            target_ip,
            dst_mac,
            my_mac,
            local_port,
            target_port,
            isn.wrapping_add(1),
            rcv_nxt,
            TCP_FLAG_ACK,
            &[],
        );
        return Ok(handle);
    }
    Err(last_err)
}

fn stream_tuple(
    h: TcpStream,
) -> Result<(IpAddr, [u8; 6], [u8; 6], u16, IpAddr, u16, u32, u32), &'static str> {
    let guard = TCP_SESSIONS.lock();
    let s = guard
        .get(h.slot)
        .and_then(|o| o.as_ref())
        .filter(|s| s.id == h.id && s.time_wait_until == 0)
        .ok_or("TCP stream closed")?;
    Ok((
        s.src_ip,
        s.src_mac,
        s.dst_mac,
        s.local_port,
        s.remote_ip,
        s.remote_port,
        s.snd_nxt,
        s.rcv_nxt,
    ))
}

pub fn stream_send(h: TcpStream, data: &[u8]) -> Result<usize, &'static str> {
    let (src_ip, src_mac, dst_mac, local_port, remote_ip, remote_port, mut seq_now, _) =
        stream_tuple(h)?;
    let mut sent = 0usize;
    while sent < data.len() {
        let send_len = (data.len() - sent).min(1400);
        let rcv = stream_tuple(h)?.7;
        // Stop-and-wait per segment with bounded RTO retransmission: a lost
        // request segment is retried instead of stalling until the app
        // timeout. Exhausting the budget stays best effort (fire and
        // forget), preserving the existing non-failing contract.
        send_data_segment_reliable(
            h.slot,
            h.id,
            src_ip,
            remote_ip,
            dst_mac,
            src_mac,
            local_port,
            remote_port,
            seq_now,
            rcv,
            &data[sent..sent + send_len],
        )?;
        sent += send_len;
        seq_now = seq_now.wrapping_add(send_len as u32);
        TCP_TOTAL_TX.fetch_add(send_len as u64, core::sync::atomic::Ordering::Relaxed);
    }
    Ok(sent)
}

pub fn stream_recv(h: TcpStream, out: &mut [u8], timeout_ms: u64) -> Result<usize, &'static str> {
    let t0 = crate::drivers::pit::get_ticks();
    let mut last_acked: Option<u32> = None;
    loop {
        super::poll();
        let (n, cur_rcv, fin) = {
            let mut guard = TCP_SESSIONS.lock();
            let Some(s) = guard.get_mut(h.slot).and_then(|o| o.as_mut()) else {
                return Err("TCP stream closed");
            };
            if s.id != h.id || s.time_wait_until != 0 {
                return Err("TCP stream closed");
            }
            if s.rst_received {
                return Err("TCP connection reset");
            }
            let n = s.rx_len.min(out.len());
            if n > 0 {
                out[..n].copy_from_slice(&s.rx_buf[..n]);
                let remain = s.rx_len - n;
                s.rx_buf.copy_within(n..n + remain, 0);
                s.rx_len = remain;
            }
            (n, s.rcv_nxt, s.fin_received)
        };
        if last_acked != Some(cur_rcv) {
            last_acked = Some(cur_rcv);
            if let Ok((src_ip, src_mac, dst_mac, local_port, remote_ip, remote_port, snd, _)) =
                stream_tuple(h)
            {
                let _ = send_tcp_segment(
                    src_ip,
                    remote_ip,
                    dst_mac,
                    src_mac,
                    local_port,
                    remote_port,
                    snd,
                    cur_rcv,
                    TCP_FLAG_ACK,
                    &[],
                );
            }
        }
        if n > 0 || fin {
            return Ok(n);
        }
        if crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks().saturating_sub(t0))
            >= timeout_ms
        {
            return Ok(0);
        }
        crate::drivers::pit::delay_ms(2);
    }
}

pub fn stream_is_eof(h: TcpStream) -> bool {
    let guard = TCP_SESSIONS.lock();
    matches!(guard.get(h.slot), Some(Some(s)) if s.id == h.id && s.fin_received && s.rx_len == 0)
}

pub fn stream_close(h: TcpStream) {
    if let Ok((src_ip, src_mac, dst_mac, local_port, remote_ip, remote_port, snd, rcv)) =
        stream_tuple(h)
    {
        let _ = send_tcp_segment(
            src_ip,
            remote_ip,
            dst_mac,
            src_mac,
            local_port,
            remote_port,
            snd,
            rcv,
            TCP_FLAG_FIN | TCP_FLAG_ACK,
            &[],
        );
    }
    let mut guard = TCP_SESSIONS.lock();
    if matches!(guard.get(h.slot), Some(Some(s)) if s.id == h.id) {
        // Keep the 4-tuple reserved for a short TIME_WAIT instead of
        // freeing the slot immediately: retransmitted segments from the
        // peer must not be delivered to a fresh session reusing the slot.
        // alloc_session reclaims the entry when it expires (or evicts a
        // closed session under pressure, trading protection for liveness).
        let now = crate::drivers::pit::get_ticks();
        if let Some(s) = guard[h.slot].as_mut() {
            s.state = TcpState::Closed;
            s.time_wait_until = now.saturating_add(TCP_TIME_WAIT_TICKS);
            s.rx_len = 0;
        }
    }
}
