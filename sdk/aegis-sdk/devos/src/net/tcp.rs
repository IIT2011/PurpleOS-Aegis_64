//! Transmission Control Protocol (TCP)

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

impl TcpHeader {
    pub fn parse_ipv4(data: &[u8], source: [u8; 4], destination: [u8; 4]) -> Option<(Self, &[u8])> {
        let parsed = Self::parse(data)?;
        (super::ipv4::transport_checksum(source, destination, super::ipv4::IP_PROTO_TCP, data)?
            == 0)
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
            super::ipv4::transport_checksum(source, destination, super::ipv4::IP_PROTO_TCP, &out[..seg_len])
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
    pub remote_ip: [u8; 4],
    pub remote_port: u16,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub state: u8,
}

struct ActiveTcpSession {
    local_port: u16,
    remote_ip: [u8; 4],
    remote_port: u16,
    snd_nxt: u32,
    rcv_nxt: u32,
    state: TcpState,
    rst_received: bool,
    fin_received: bool,
    rx_buf: [u8; 4096],
    rx_len: usize,
}

static TCP_SESSION: crate::sync::Spinlock<Option<ActiveTcpSession>> =
    crate::sync::Spinlock::new(None);
static TCP_TOTAL_TX: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static TCP_TOTAL_RX: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn get_stats() -> TcpStats {
    let sess = TCP_SESSION.lock();
    let (active_port, remote_ip, remote_port, state) = match sess.as_ref() {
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
        None => (0, [0; 4], 0, 0),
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
    src_ip: [u8; 4],
    dst_ip: [u8; 4],
    dst_mac: [u8; 6],
    src_mac: [u8; 6],
    src_port: u16,
    dst_port: u16,
    seq_num: u32,
    ack_num: u32,
    flags: u16,
    payload: &[u8],
) -> Result<(), &'static str> {
    let mut frame = [0u8; super::eth::ETH_HEADER_LEN + super::ipv4::IPV4_DEFAULT_MTU_FRAME];
    let eth_len = super::eth::EthHeader {
        dst_mac,
        src_mac,
        ether_type: super::eth::ETHERTYPE_IPV4,
    }
    .write_to(&mut frame);

    let ip_hdr_len = super::ipv4::IPV4_HEADER_MIN_LEN;
    let tcp_len = TcpHeader {
        src_port,
        dst_port,
        seq_num,
        ack_num,
        data_offset_flags: (5u16 << 12) | (flags & 0x0FFF),
        window_size: 4096,
        checksum: 0,
        urgent_ptr: 0,
    }
    .write_ipv4(
        payload,
        src_ip,
        dst_ip,
        &mut frame[eth_len + ip_hdr_len..],
    );
    if tcp_len == 0 {
        return Err("TCP segment serialization failed");
    }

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

pub(super) fn receive(src_ip: [u8; 4], dst_ip: [u8; 4], segment: &[u8]) {
    let Some((hdr, payload)) = TcpHeader::parse_ipv4(segment, src_ip, dst_ip) else {
        return;
    };
    let mut guard = TCP_SESSION.lock();
    let Some(sess) = guard.as_mut() else {
        return;
    };
    if src_ip != sess.remote_ip || hdr.src_port != sess.remote_port || hdr.dst_port != sess.local_port {
        return;
    }

    let flags = hdr.data_offset_flags;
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
            if !payload.is_empty() && hdr.seq_num == sess.rcv_nxt {
                let space = sess.rx_buf.len().saturating_sub(sess.rx_len);
                let take = payload.len().min(space);
                sess.rx_buf[sess.rx_len..sess.rx_len + take].copy_from_slice(&payload[..take]);
                sess.rx_len += take;
                sess.rcv_nxt = sess.rcv_nxt.wrapping_add(take as u32);
                TCP_TOTAL_RX.fetch_add(take as u64, core::sync::atomic::Ordering::Relaxed);
            }
            if (flags & TCP_FLAG_FIN) != 0 && hdr.seq_num == sess.rcv_nxt {
                sess.fin_received = true;
                sess.rcv_nxt = sess.rcv_nxt.wrapping_add(1);
                sess.state = TcpState::Closed;
            }
        }
        TcpState::Closed => {}
    }
}

pub fn tcp_exchange(
    target_ip: [u8; 4],
    target_port: u16,
    tx_payload: &[u8],
    rx_out: &mut [u8],
    timeout_ms: u64,
) -> Result<usize, &'static str> {
    let config = *super::NET_CONFIG.lock();
    if config.ip == [0; 4] {
        return Err("Configure IPv4 before opening TCP connections");
    }
    let my_mac = super::get_my_mac().ok_or("No active Ethernet NIC online")?;
    let next_hop = super::resolve_next_hop(&config, target_ip)?;
    let dst_mac = super::resolve_mac_blocking(next_hop, 1500)?;

    let mut rand_bytes = [0u8; 6];
    crate::crypto::fill_random(&mut rand_bytes);
    let local_port = 49152 + (u16::from_be_bytes([rand_bytes[0], rand_bytes[1]]) & 0x3FFF);
    let isn = u32::from_be_bytes([rand_bytes[2], rand_bytes[3], rand_bytes[4], rand_bytes[5]]);

    {
        let mut guard = TCP_SESSION.lock();
        if guard.is_some() {
            return Err("Another TCP transfer is currently active");
        }
        *guard = Some(ActiveTcpSession {
            local_port,
            remote_ip: target_ip,
            remote_port: target_port,
            snd_nxt: isn.wrapping_add(1),
            rcv_nxt: 0,
            state: TcpState::SynSent,
            rst_received: false,
            fin_received: false,
            rx_buf: [0; 4096],
            rx_len: 0,
        });
    }

    struct TcpCleanup;
    impl Drop for TcpCleanup {
        fn drop(&mut self) {
            *TCP_SESSION.lock() = None;
        }
    }
    let _cleanup = TcpCleanup;

    // 1. Send SYN
    send_tcp_segment(
        config.ip,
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

    // 2. Wait for SYN+ACK
    let t0 = crate::drivers::pit::get_ticks();
    let rcv_nxt = loop {
        super::poll();
        {
            let guard = TCP_SESSION.lock();
            if let Some(s) = guard.as_ref() {
                if s.rst_received {
                    return Err("TCP connection refused (RST)");
                }
                if s.state == TcpState::Established {
                    break s.rcv_nxt;
                }
            }
        }
        if crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks().saturating_sub(t0))
            >= timeout_ms
        {
            return Err("TCP handshake timed out");
        }
        crate::drivers::pit::delay_ms(2);
    };

    // 3. Send ACK completing 3-way handshake
    let mut seq_now = isn.wrapping_add(1);
    send_tcp_segment(
        config.ip,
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

    // 4. Send request payload (PSH+ACK) in 1400-byte segments
    let mut sent = 0usize;
    while sent < tx_payload.len() {
        let send_len = (tx_payload.len() - sent).min(1400);
        send_tcp_segment(
            config.ip,
            target_ip,
            dst_mac,
            my_mac,
            local_port,
            target_port,
            seq_now,
            rcv_nxt,
            TCP_FLAG_PSH | TCP_FLAG_ACK,
            &tx_payload[sent..sent + send_len],
        )?;
        sent += send_len;
        seq_now = seq_now.wrapping_add(send_len as u32);
        TCP_TOTAL_TX.fetch_add(send_len as u64, core::sync::atomic::Ordering::Relaxed);
        if let Some(s) = TCP_SESSION.lock().as_mut() {
            s.snd_nxt = seq_now;
        }
    }

    // 5. Receive data and send ACKs until FIN or idle/full
    let t_rx = crate::drivers::pit::get_ticks();
    let mut last_ack = rcv_nxt;
    loop {
        super::poll();
        let (done, cur_rcv, rx_len) = {
            let guard = TCP_SESSION.lock();
            if let Some(s) = guard.as_ref() {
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
                config.ip,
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
        config.ip,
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
        let guard = TCP_SESSION.lock();
        if let Some(s) = guard.as_ref() {
            let n = s.rx_len.min(rx_out.len());
            rx_out[..n].copy_from_slice(&s.rx_buf[..n]);
            n
        } else {
            0
        }
    };
    Ok(copied)
}
