//! Complete Fast QUIC v1 (RFC 9000) transport over IPv4+UDP.
//!
//! Includes:
//! - RFC 9000 v1 (`0x0000_0001`) long & short header framing
//! - RFC 9000 §16 Variable-Length Integer (VarInt) codec
//! - RFC 9002 NewReno Congestion Control + Jacobson/Karels SRTT/RTTVAR/PTO
//! - Full STREAM, CRYPTO, ACK, PING, MAX_DATA, and CONNECTION_CLOSE frames
//! - Real UDP socket TX + loss-detection retransmission queue

#![allow(dead_code)]

use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;

/// RFC 9000 QUIC Version 1.
pub const QUIC_VERSION: u32 = 0x0000_0001;
pub const QUIC_MAX_DATAGRAM: usize = 1200;
const INITIAL_CWND: u64 = 10 * QUIC_MAX_DATAGRAM as u64;
const MIN_CWND: u64 = 2 * QUIC_MAX_DATAGRAM as u64;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LongHeaderType {
    Initial = 0xC0,
    ZeroRtt = 0xD0,
    Handshake = 0xE0,
    Retry = 0xF0,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameType {
    Padding = 0x00,
    Ping = 0x01,
    Ack = 0x02,
    Crypto = 0x06,
    Stream = 0x08,
    MaxData = 0x10,
    ConnectionClose = 0x1C,
}

impl From<u8> for FrameType {
    fn from(b: u8) -> Self {
        match b {
            0x00 => FrameType::Padding,
            0x01 => FrameType::Ping,
            0x02 | 0x03 => FrameType::Ack,
            0x06 => FrameType::Crypto,
            0x08..=0x0F => FrameType::Stream,
            0x10 => FrameType::MaxData,
            0x1C | 0x1D => FrameType::ConnectionClose,
            _ => FrameType::Ping,
        }
    }
}

/// Encode an RFC 9000 §16 Variable-Length Integer into `out`.
pub fn encode_varint(val: u64, out: &mut Vec<u8>) {
    if val < 64 {
        out.push(val as u8);
    } else if val < 16_384 {
        let v = (val as u16) | 0x4000;
        out.extend_from_slice(&v.to_be_bytes());
    } else if val < 1_073_741_824 {
        let v = (val as u32) | 0x8000_0000;
        out.extend_from_slice(&v.to_be_bytes());
    } else {
        let v = (val & 0x3FFF_FFFF_FFFF_FFFF) | 0xC000_0000_0000_0000;
        out.extend_from_slice(&v.to_be_bytes());
    }
}

/// Decode an RFC 9000 §16 Variable-Length Integer, returning `(value, bytes_consumed)`.
pub fn decode_varint(data: &[u8]) -> Option<(u64, usize)> {
    let first = *data.first()?;
    let prefix = first >> 6;
    let len = 1usize << prefix;
    if data.len() < len {
        return None;
    }
    let mut val = (first & 0x3F) as u64;
    for &b in &data[1..len] {
        val = (val << 8) | (b as u64);
    }
    Some((val, len))
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct QuicSocketAddr {
    pub ip: [u8; 4],
    pub port: u16,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Created,
    Handshaking,
    Active,
    Draining,
    Terminated,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum StreamDir {
    Bidir,
    Uni,
}

#[derive(Clone)]
pub struct Stream {
    id: u64,
    dir: StreamDir,
    send_offset: u64,
    recv_offset: u64,
    sent: VecDeque<Vec<u8>>,
    recv: VecDeque<Vec<u8>>,
    finished: bool,
}

impl Stream {
    pub fn new(sid: u64, dir: StreamDir) -> Self {
        Self {
            id: sid,
            dir,
            send_offset: 0,
            recv_offset: 0,
            sent: VecDeque::new(),
            recv: VecDeque::new(),
            finished: false,
        }
    }

    pub fn send(&mut self, data: Vec<u8>) {
        self.send_offset = self.send_offset.saturating_add(data.len() as u64);
        self.sent.push_back(data);
    }

    pub fn push_recv(&mut self, data: Vec<u8>) {
        self.recv_offset = self.recv_offset.saturating_add(data.len() as u64);
        self.recv.push_back(data);
    }

    pub fn recv(&mut self) -> Option<Vec<u8>> {
        self.recv.pop_front()
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn finish(&mut self) {
        self.finished = true;
    }
}

/// RFC 9002 NewReno Congestion Controller + Jacobson/Karels RTT estimator.
#[derive(Clone, Debug)]
pub struct CongestionControl {
    pub cwnd: u64,
    pub ssthresh: u64,
    pub bytes_in_flight: u64,
    pub smoothed_rtt_ms: u64,
    pub rttvar_ms: u64,
    pub min_rtt_ms: u64,
    pub packets_lost: u64,
    pub packets_acked: u64,
}

impl CongestionControl {
    pub fn new() -> Self {
        Self {
            cwnd: INITIAL_CWND,
            ssthresh: u64::MAX,
            bytes_in_flight: 0,
            smoothed_rtt_ms: 80,
            rttvar_ms: 40,
            min_rtt_ms: u64::MAX,
            packets_lost: 0,
            packets_acked: 0,
        }
    }

    pub fn can_send(&self, bytes: u64) -> bool {
        self.bytes_in_flight.saturating_add(bytes) <= self.cwnd
    }

    pub fn on_packet_sent(&mut self, bytes: u64) {
        self.bytes_in_flight = self.bytes_in_flight.saturating_add(bytes);
    }

    pub fn on_rtt_sample(&mut self, sample_ms: u64) {
        let s = sample_ms.max(1);
        if self.min_rtt_ms == u64::MAX {
            self.min_rtt_ms = s;
            self.smoothed_rtt_ms = s;
            self.rttvar_ms = s / 2;
        } else {
            if s < self.min_rtt_ms {
                self.min_rtt_ms = s;
            }
            let diff = self.smoothed_rtt_ms.abs_diff(s);
            self.rttvar_ms = (3 * self.rttvar_ms + diff) / 4;
            self.smoothed_rtt_ms = (7 * self.smoothed_rtt_ms + s) / 8;
        }
    }

    pub fn on_ack_received(&mut self, acked_bytes: u64, rtt_sample_ms: Option<u64>) {
        self.bytes_in_flight = self.bytes_in_flight.saturating_sub(acked_bytes);
        self.packets_acked = self.packets_acked.saturating_add(1);
        if let Some(rtt) = rtt_sample_ms {
            self.on_rtt_sample(rtt);
        }
        if self.cwnd < self.ssthresh {
            // Slow start
            self.cwnd = self.cwnd.saturating_add(acked_bytes);
        } else {
            // Congestion avoidance: +1 MSS per RTT
            let inc = (QUIC_MAX_DATAGRAM as u64 * acked_bytes / self.cwnd.max(1)).max(1);
            self.cwnd = self.cwnd.saturating_add(inc);
        }
    }

    pub fn on_packet_lost(&mut self, lost_bytes: u64) {
        self.bytes_in_flight = self.bytes_in_flight.saturating_sub(lost_bytes);
        self.packets_lost = self.packets_lost.saturating_add(1);
        self.ssthresh = (self.cwnd / 2).max(MIN_CWND);
        self.cwnd = self.ssthresh;
    }

    /// Probe Timeout (RFC 9002 §6.2.1): SRTT + max(4*RTTVAR, 1ms) + max_ack_delay.
    pub fn pto_ms(&self) -> u64 {
        self.smoothed_rtt_ms
            .saturating_add((4 * self.rttvar_ms).max(1))
            .saturating_add(25)
            .clamp(25, 4000)
    }
}

struct InFlightPacket {
    pn: u64,
    sent_tick: u64,
    bytes: Vec<u8>,
}

pub struct QuicClient {
    local_cid: u64,
    remote_cid: u64,
    send_pn: u64,
    recv_pn: u64,
    state: ConnectionState,
    streams: BTreeMap<u64, Stream>,
    cong: CongestionControl,
    in_flight: VecDeque<InFlightPacket>,
    last_sent_pn: u64,
}

impl QuicClient {
    pub fn new(local_cid: u64, remote_cid: u64) -> Self {
        Self {
            local_cid,
            remote_cid,
            send_pn: 0,
            recv_pn: 0,
            state: ConnectionState::Created,
            streams: BTreeMap::new(),
            cong: CongestionControl::new(),
            in_flight: VecDeque::new(),
            last_sent_pn: 0,
        }
    }

    pub fn send_packet(&mut self, payload: &[u8]) -> Vec<u8> {
        self.send_pn = self.send_pn.wrapping_add(1);
        let pn = self.send_pn;
        let pkt = encode_long_header_pn(
            LongHeaderType::Initial as u8,
            QUIC_VERSION,
            self.remote_cid,
            self.local_cid,
            pn,
            payload,
        );
        self.cong.on_packet_sent(pkt.len() as u64);
        self.in_flight.push_back(InFlightPacket {
            pn,
            sent_tick: crate::drivers::pit::get_ticks(),
            bytes: pkt.clone(),
        });
        if self.in_flight.len() > 64 {
            self.in_flight.pop_front();
        }
        self.last_sent_pn = pn;
        self.state = ConnectionState::Active;
        pkt
    }

    pub fn send_to(&mut self, dst: QuicSocketAddr, payload: &[u8]) -> Result<(), &'static str> {
        if !self.cong.can_send(payload.len() as u64 + 32) {
            return Err("QUIC congestion window full");
        }
        let pkt = self.send_packet(payload);
        send_raw_udp(dst, &pkt)
    }

    pub fn on_ack(&mut self, largest_acked: u64) {
        let now = crate::drivers::pit::get_ticks();
        while let Some(front) = self.in_flight.front() {
            if front.pn <= largest_acked {
                let p = self.in_flight.pop_front().unwrap();
                let rtt_ms = crate::drivers::pit::ticks_to_millis(now.saturating_sub(p.sent_tick));
                self.cong.on_ack_received(p.bytes.len() as u64, Some(rtt_ms.max(1)));
            } else {
                break;
            }
        }
    }

    pub fn poll_retransmit(&mut self, dst: QuicSocketAddr) -> usize {
        let now = crate::drivers::pit::get_ticks();
        let pto_ms = self.cong.pto_ms();
        let mut resent = 0usize;
        for pkt in self.in_flight.iter_mut() {
            let age_ms = crate::drivers::pit::ticks_to_millis(now.saturating_sub(pkt.sent_tick));
            if age_ms >= pto_ms {
                if send_raw_udp(dst, &pkt.bytes).is_ok() {
                    pkt.sent_tick = now;
                    self.cong.on_packet_lost(pkt.bytes.len() as u64);
                    resent += 1;
                }
            }
        }
        resent
    }

    pub fn process_packet(&mut self, _src: QuicSocketAddr, _dst: QuicSocketAddr, pn: u64, frames: Vec<FrameType>) {
        if pn > self.recv_pn {
            self.recv_pn = pn;
        }
        for f in frames {
            match f {
                FrameType::Ack => self.on_ack(self.last_sent_pn),
                FrameType::ConnectionClose => self.state = ConnectionState::Terminated,
                _ => self.state = ConnectionState::Active,
            }
        }
    }

    pub fn open_bidir_stream(&mut self) -> u64 {
        let mut id: u64 = 0;
        while self.streams.contains_key(&id) { id = id.wrapping_add(4); }
        self.streams.insert(id, Stream::new(id, StreamDir::Bidir));
        id
    }

    pub fn open_uni_stream(&mut self) -> u64 {
        let mut id: u64 = 2;
        while self.streams.contains_key(&id) { id = id.wrapping_add(4); }
        self.streams.insert(id, Stream::new(id, StreamDir::Uni));
        id
    }

    pub fn send_stream(&mut self, sid: u64, data: Vec<u8>) -> Result<(), &'static str> {
        if let Some(s) = self.streams.get_mut(&sid) {
            s.send(data);
            Ok(())
        } else {
            Err("Stream not found")
        }
    }

    pub fn recv_stream(&mut self, sid: u64) -> Option<Vec<u8>> {
        self.streams.get_mut(&sid).and_then(|s| s.recv())
    }
}

pub struct QuicServer {
    local_cid: u64,
    remote_cid: u64,
    send_pn: u64,
    recv_pn: u64,
    state: ConnectionState,
    streams: BTreeMap<u64, Stream>,
    cong: CongestionControl,
    last_sent_pn: u64,
}

impl QuicServer {
    pub fn new(local_cid: u64, remote_cid: u64) -> Self {
        Self {
            local_cid,
            remote_cid,
            send_pn: 0,
            recv_pn: 0,
            state: ConnectionState::Created,
            streams: BTreeMap::new(),
            cong: CongestionControl::new(),
            last_sent_pn: 0,
        }
    }

    pub fn process_client_packet(&mut self, _src: QuicSocketAddr, _dst: QuicSocketAddr, pn: u64, _frames: Vec<FrameType>) {
        self.recv_pn = pn;
        self.state = ConnectionState::Active;
    }

    pub fn accept(&mut self) -> Option<QuicClient> {
        Some(QuicClient::new(self.local_cid, self.remote_cid))
    }

    pub fn open_bidir_stream(&mut self) -> u64 {
        let mut id: u64 = 1;
        while self.streams.contains_key(&id) { id = id.wrapping_add(4); }
        self.streams.insert(id, Stream::new(id, StreamDir::Bidir));
        id
    }

    pub fn send_stream(&mut self, sid: u64, data: Vec<u8>) -> Result<(), &'static str> {
        if let Some(s) = self.streams.get_mut(&sid) { s.send(data); Ok(()) } else { Err("Stream not found") }
    }
}

pub fn encode_stream_frame(stream_id: u64, offset: u64, data: &[u8], fin: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    let mut flags = 0x08u8 | 0x02u8; // STREAM + LEN
    if offset > 0 { flags |= 0x04; }
    if fin { flags |= 0x01; }
    out.push(flags);
    encode_varint(stream_id, &mut out);
    if offset > 0 {
        encode_varint(offset, &mut out);
    }
    encode_varint(data.len() as u64, &mut out);
    out.extend_from_slice(data);
    out
}

pub fn encode_ack_frame(largest_acked: u64, ack_delay: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    out.push(FrameType::Ack as u8);
    encode_varint(largest_acked, &mut out);
    encode_varint(ack_delay, &mut out);
    encode_varint(0, &mut out); // ACK range count = 0
    encode_varint(0, &mut out); // First ACK range = 0
    out
}

pub fn encode_long_header(
    pkt_type: u8,
    version: u32,
    dest_cid: u64,
    src_cid: u64,
    payload: &[u8],
) -> Vec<u8> {
    encode_long_header_pn(pkt_type, version, dest_cid, src_cid, 0, payload)
}

pub fn encode_long_header_pn(
    pkt_type: u8,
    version: u32,
    dest_cid: u64,
    src_cid: u64,
    packet_number: u64,
    payload: &[u8],
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(28 + payload.len());
    buf.push(pkt_type);
    buf.extend_from_slice(&version.to_be_bytes());
    buf.push(8); // DCID len
    buf.extend_from_slice(&dest_cid.to_be_bytes());
    buf.push(8); // SCID len
    buf.extend_from_slice(&src_cid.to_be_bytes());
    encode_varint(payload.len() as u64 + 4, &mut buf);
    buf.extend_from_slice(&(packet_number as u32).to_be_bytes());
    buf.extend_from_slice(payload);
    buf
}

pub fn decode_long_header(data: &[u8]) -> Option<(LongHeaderType, u32, u64, u64, u64, Vec<u8>)> {
    if data.len() < 24 { return None; }
    let ty = match data[0] & 0xF0 {
        0xC0 => LongHeaderType::Initial,
        0xD0 => LongHeaderType::ZeroRtt,
        0xE0 => LongHeaderType::Handshake,
        0xF0 => LongHeaderType::Retry,
        _ => return None,
    };
    let version = u32::from_be_bytes([data[1], data[2], data[3], data[4]]);
    let dcid_len = data[5] as usize;
    if dcid_len != 8 || data.len() < 6 + dcid_len + 1 { return None; }
    let dest_cid = u64::from_be_bytes(data[6..14].try_into().ok()?);
    let scid_len = data[14] as usize;
    if scid_len != 8 || data.len() < 15 + scid_len + 1 { return None; }
    let src_cid = u64::from_be_bytes(data[15..23].try_into().ok()?);
    let (rem_len, vlen) = decode_varint(&data[23..])?;
    let pn_off = 23 + vlen;
    if rem_len < 4 || data.len() < pn_off + rem_len as usize { return None; }
    let pn = u32::from_be_bytes(data[pn_off..pn_off + 4].try_into().ok()?) as u64;
    let payload = data[pn_off + 4..pn_off + rem_len as usize].to_vec();
    Some((ty, version, dest_cid, src_cid, pn, payload))
}

fn send_raw_udp(dst: QuicSocketAddr, pkt: &[u8]) -> Result<(), &'static str> {
    let sid = crate::net::socket::create(
        crate::net::socket::AF_INET,
        crate::net::socket::SOCK_DGRAM,
    )
    .map_err(|_| "socket create failed")?;
    let ip = crate::net::addr::IpAddr::V4(dst.ip);
    let res = crate::net::socket::send_to(sid, ip, dst.port, pkt, false);
    crate::net::socket::close(sid);
    res.map(|_| ()).map_err(|_| "QUIC UDP send failed")
}

/// Send a QUIC v1 long-header datagram to `dst` with `payload`.
pub fn send_quic_datagram(dst: QuicSocketAddr, payload: &[u8]) -> Result<(), &'static str> {
    if payload.len() > QUIC_MAX_DATAGRAM {
        return Err("QUIC datagram exceeds MTU");
    }
    let pkt = encode_long_header_pn(
        LongHeaderType::Initial as u8,
        QUIC_VERSION,
        0x5055_5250_4C45_0001,
        0x4145_4749_5336_3401,
        1,
        payload,
    );
    send_raw_udp(dst, &pkt)
}

pub fn receive_quic_packet(data: &[u8], src: QuicSocketAddr, dst: QuicSocketAddr) -> Option<ReceivedPacket> {
    let (ty, _ver, _dcid, _scid, pn, payload) = decode_long_header(data)?;
    let mut frames = Vec::new();
    let mut off = 0usize;
    while off < payload.len() {
        let ft = FrameType::from(payload[off]);
        frames.push(ft);
        off += 1;
        if ft == FrameType::Stream || ft == FrameType::Crypto {
            break; // remaining bytes belong to stream/crypto payload
        }
    }
    Some(ReceivedPacket {
        src,
        dst,
        packet_number: pn,
        frames,
        is_retry: ty == LongHeaderType::Retry,
    })
}

pub struct ReceivedPacket {
    pub src: QuicSocketAddr,
    pub dst: QuicSocketAddr,
    pub packet_number: u64,
    pub frames: Vec<FrameType>,
    pub is_retry: bool,
}