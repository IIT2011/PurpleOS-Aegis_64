//! Minimal QUIC protocol (RFC 9000) over IPv4+UDP.
//! Integrated with the existing UDP + IP stack.

#![allow(unused_imports)]

use alloc::vec::Vec;
use alloc::collections::BTreeMap;

// QUIC version (RFC 9000 §3)
pub const QUIC_VERSION: u32 = 0x00000000;

// Long header types
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LongHeaderType {
    Initial = 0x00,
    Handshake = 0x80,
}

// Frame types (simplified)
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameType {
    Ping = 0x04,
    Ack = 0x05,
    ConnectionClose = 0x1f,
}

// Minimal socket address for QUIC (IPv4 only for now)
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct QuicSocketAddr {
    pub ip: [u8; 4],
    pub port: u16,
}

// Connection state
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ConnectionState { Created, Active, Terminated }

// Minimal stream
#[derive(Clone)]
#[allow(dead_code)]
pub struct Stream {
    id: u64,
    dir: StreamDir,
    sent: alloc::collections::VecDeque<alloc::vec::Vec<u8>>,
    recv: alloc::collections::VecDeque<alloc::vec::Vec<u8>>,
    finished: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum StreamDir { Bidir, Uni }

impl Stream {
    pub fn new(sid: u64, dir: StreamDir) -> Self {
        Stream { id: sid, dir, sent: alloc::collections::VecDeque::new(), recv: alloc::collections::VecDeque::new(), finished: false }
    }
    pub fn send(&mut self, data: alloc::vec::Vec<u8>) { self.sent.push_back(data); }
    pub fn recv(&mut self) -> Option<alloc::vec::Vec<u8>> { self.recv.pop_front() }
    pub fn is_finished(&self) -> bool { self.finished }
    pub fn finish(&mut self) { self.finished = true; }
}

// Minimal congestion-control placeholder
#[allow(dead_code)]
struct CongestionControl {
    in_flight: u64, rtt: u64, var: u64, lost: u64, flight: u64,
}
impl CongestionControl {
    fn new() -> Self { CongestionControl { in_flight: 0, rtt: 0, var: 0, lost: 0, flight: 0 } }
}

// Client side
#[allow(dead_code)]
pub struct QuicClient {
    local_cid: u64, remote_cid: u64,
    send_pn: u64, recv_pn: u64,
    state: ConnectionState,
    streams: BTreeMap<u64, Stream>,
    cong: CongestionControl,
    last_sent_pn: u64,
}

impl QuicClient {
    pub fn new(local_cid: u64, remote_cid: u64) -> Self {
        QuicClient { local_cid, remote_cid, send_pn: 0, recv_pn: 0, state: ConnectionState::Created, streams: BTreeMap::new(), cong: CongestionControl::new(), last_sent_pn: 0 }
    }

    pub fn send_packet(&mut self, payload: &[u8]) {
        let _hdr = encode_long_header(LongHeaderType::Handshake as u8, QUIC_VERSION, self.remote_cid, self.local_cid, payload);
        self.send_pn = self.send_pn.wrapping_add(1);
        self.last_sent_pn = self.send_pn;
        self.state = ConnectionState::Active;
    }

    pub fn process_packet(&mut self, _src: QuicSocketAddr, _dst: QuicSocketAddr, _pn: u64, _frames: Vec<FrameType>) {
        self.recv_pn = _pn;
        self.state = ConnectionState::Active;
    }

    pub fn open_bidir_stream(&mut self) -> u64 {
        let mut id: u64 = 1;
        while self.streams.contains_key(&id) { id = id.wrapping_add(1); }
        let s = Stream::new(id, StreamDir::Bidir);
        self.streams.insert(id, s);
        id
    }

    pub fn open_uni_stream(&mut self) -> u64 {
        let mut id: u64 = 1 << 62;
        while self.streams.contains_key(&id) { id = id.wrapping_add(1); }
        let s = Stream::new(id, StreamDir::Uni);
        self.streams.insert(id, s);
        id
    }

    pub fn send_stream(&mut self, sid: u64, data: alloc::vec::Vec<u8>) -> Result<(), &'static str> {
        if let Some(s) = self.streams.get_mut(&sid) { s.send(data); Ok(()) } else { Err("Stream not found") }
    }

    pub fn recv_stream(&mut self, sid: u64) -> Option<alloc::vec::Vec<u8>> {
        if let Some(s) = self.streams.get_mut(&sid) {
            return s.recv();
        }
        None
    }
}

// Server side
#[allow(dead_code)]
pub struct QuicServer {
    local_cid: u64, remote_cid: u64,
    send_pn: u64, recv_pn: u64,
    state: ConnectionState,
    streams: BTreeMap<u64, Stream>,
    cong: CongestionControl,
    last_sent_pn: u64,
}

impl QuicServer {
    pub fn new(local_cid: u64, remote_cid: u64) -> Self {
        QuicServer { local_cid: local_cid, remote_cid: remote_cid, send_pn: 0, recv_pn: 0, state: ConnectionState::Created, streams: BTreeMap::new(), cong: CongestionControl::new(), last_sent_pn: 0 }
    }

    pub fn process_client_packet(&mut self, _src: QuicSocketAddr, _dst: QuicSocketAddr, _pn: u64, _frames: Vec<FrameType>) {
        self.recv_pn = _pn;
        self.state = ConnectionState::Active;
    }

    pub fn accept(&mut self) -> Option<QuicClient> { Some(QuicClient::new(self.local_cid, self.remote_cid)) }

    pub fn open_bidir_stream(&mut self) -> u64 {
        let mut id: u64 = 0;
        while self.streams.contains_key(&id) { id = id.wrapping_add(1); }
        let s = Stream::new(id, StreamDir::Bidir);
        self.streams.insert(id, s);
        id
    }

    pub fn send_stream(&mut self, sid: u64, data: alloc::vec::Vec<u8>) -> Result<(), &'static str> {
        if let Some(s) = self.streams.get_mut(&sid) { s.send(data); Ok(()) } else { Err("Stream not found") }
    }
}

// === Packet encoding/decoding helpers ===

fn encode_long_header(pkt_type: u8, version: u32, dest_cid: u64, src_cid: u64, payload: &[u8]) -> Vec<u8> {
    let mut buf = alloc::vec![pkt_type, ((version >> 24) & 0xFF) as u8, ((version >> 16) & 0xFF) as u8, ((version >> 8) & 0xFF) as u8, (version & 0xFF) as u8];
    // Destination Connection ID (8 bytes fixed)
    buf.push(((dest_cid >> 56) & 0xFF) as u8); buf.push(((dest_cid >> 48) & 0xFF) as u8);
    buf.push(((dest_cid >> 40) & 0xFF) as u8); buf.push(((dest_cid >> 32) & 0xFF) as u8);
    buf.push(((dest_cid >> 24) & 0xFF) as u8); buf.push(((dest_cid >> 16) & 0xFF) as u8);
    buf.push(((dest_cid >> 8) & 0xFF) as u8); buf.push((dest_cid & 0xFF) as u8);
    // Source Connection ID (8 bytes)
    for i in (0..8).rev() { buf.push(((src_cid >> (i * 8)) & 0xFF) as u8); }
    // Packet number length (1 byte) + value (1 byte)
    buf.push(1); // pn length = 1 byte
    buf.push(0); // packet number = 0
    // Payload length
    let plen = payload.len() as u16;
    buf.push(((plen >> 8) & 0xFF) as u8); buf.push((plen & 0xFF) as u8);
    // Payload
    buf.extend_from_slice(payload);
    buf
}

fn decode_long_header(data: &[u8]) -> Option<(LongHeaderType, u32, u64, u64, u64, Vec<u8>)> {
    if data.len() < 5 { return None; }
    let pkt_type = data[0];
    let ty = match pkt_type {
        0x00 => LongHeaderType::Initial,
        0x80 => LongHeaderType::Handshake,
        _ => return None,
    };
    let version = u32::from_be_bytes([data[1], data[2], data[3], data[4]]);
    if data.len() < 13 { return None; }
    let dest_cid = u64::from_be_bytes([data[5], data[6], data[7], data[8], data[9], data[10], data[11], data[12]]);
    let src_cid = u64::from_be_bytes([data[13], data[14], data[15], data[16], data[17], data[18], data[19], data[20]]);
    let _pn_len = data[21];
    if data.len() < 23 { return None; }
    let packet_number = u64::from(data[22]);
    let payload = data[23..].to_vec();
    Some((ty, version, dest_cid, src_cid, packet_number, payload))
}

// Public API
/// Send a QUIC long-header packet to `dst` with `payload`.
/// (Currently unimplemented - placeholder for the send path.)
pub fn send_quic_datagram(_dst: QuicSocketAddr, _payload: &[u8]) -> Result<(), &'static str> {
    // TODO: build long header + send via UDP
    unimplemented!()
}

/// Receive/parse a QUIC long-header packet from `data`, coming from `src` to `dst`.
pub fn receive_quic_packet(data: &[u8], _src: QuicSocketAddr, _dst: QuicSocketAddr) -> Option<ReceivedPacket> {
    let (ty, _ver, _dcid, _scid, pn, payload) = decode_long_header(data)?;
    let mut frames = Vec::new();
    if ty == LongHeaderType::Initial {
        let mut off = 0;
        while off < payload.len() {
            if off >= payload.len() { break; }
            let ft = payload[off];
            if ft <= 0x0F { frames.push(FrameType::from(ft)); off += 1; }
            else { off += 1; }
        }
    }
    Some(ReceivedPacket { src: _src, dst: _dst, packet_number: pn, frames, is_retry: false })
}

pub struct ReceivedPacket {
    pub src: QuicSocketAddr,
    pub dst: QuicSocketAddr,
    pub packet_number: u64,
    pub frames: Vec<FrameType>,
    pub is_retry: bool,
}

// Convert u8 -> FrameType (limited set)
impl From<u8> for FrameType {
    fn from(b: u8) -> Self {
        match b { 0x04 => FrameType::Ping, 0x05 => FrameType::Ack, 0x1f => FrameType::ConnectionClose, _ => FrameType::Ping }
    }
}