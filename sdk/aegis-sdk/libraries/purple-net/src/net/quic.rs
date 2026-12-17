//! QUIC v1 client (RFC 9000) with TLS 1.3 (RFC 9001).
//!
//! Scope: a single-path client over a connected datagram socket.
//! - Initial/Handshake/1-RTT packet protection with AES-128-GCM and
//!   AES-ECB header protection (TLS_AES_128_GCM_SHA256, the only suite
//!   offered by `quic_tls`);
//! - TLS handshake carried in CRYPTO frames with retransmission;
//! - ACK generation, RTT estimation, PTO-based loss detection, and a
//!   NewReno-style congestion controller;
//! - bidirectional and unidirectional streams with connection/stream
//!   flow control;
//! - Retry handling with integrity verification, transport parameter
//!   validation, and key discard per RFC 9001 §4.9.
//!
//! Out of scope (rejected or ignored explicitly, never silently
//! mis-handled): 0-RTT, connection migration (single path; the peer is
//! fixed by the connected socket), ECN, datagrams, and key update. A
//! server-initiated key update is answered with a clear error.
//!
//! Recovery is deliberately simple (one PTO timer, packet-threshold
//! loss, no PRR). It is correct for interactive request/response
//! traffic, not tuned for bulk transfer.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::crypto::aes::{gcm_open, gcm_seal, Aes};
use crate::net::quic_tls::{self, CryptoLevel, Tls13Quic};
use crate::net::tls_prim;
use crate::platform::Platform;
use crate::transport::Datagram;

pub const VERSION_1: u32 = 1;
const INITIAL_SALT: [u8; 20] = [
    0x38, 0x76, 0x2c, 0xf7, 0xf5, 0x59, 0x34, 0xb3, 0x4d, 0x17, 0x9a, 0xe6, 0xa4, 0xc8, 0x0c, 0xad,
    0xcc, 0xbb, 0x7f, 0x0a,
];
const RETRY_KEY: [u8; 16] = [
    0xbe, 0x0c, 0x69, 0x0b, 0x9f, 0x66, 0x57, 0x5a, 0x1d, 0x76, 0x6b, 0x54, 0xe3, 0x68, 0xc8, 0x4e,
];
const RETRY_NONCE: [u8; 12] = [
    0x46, 0x15, 0x99, 0xd3, 0x5d, 0x63, 0x2b, 0xf2, 0x23, 0x98, 0x25, 0xbb,
];

const SPACE_INITIAL: usize = 0;
const SPACE_HANDSHAKE: usize = 1;
const SPACE_APP: usize = 2;

const MAX_DATAGRAM: usize = 1200;
const MAX_PACKET: usize = 1100;
const RECV_BUF: usize = 2048;
const MAX_ACK_RANGES: usize = 32;
const LOCAL_CID_LEN: usize = 8;
const DEFAULT_IDLE_TIMEOUT_MS: u64 = 30_000;

// ---------- varint (RFC 9000 §16) ----------

pub fn put_varint(out: &mut Vec<u8>, v: u64) {
    if v < 0x40 {
        out.push(v as u8);
    } else if v < 0x4000 {
        out.extend_from_slice(&((v as u16) | 0x4000).to_be_bytes());
    } else if v < 0x4000_0000 {
        out.extend_from_slice(&((v as u32) | 0x8000_0000).to_be_bytes());
    } else {
        out.extend_from_slice(&(v | 0xC000_0000_0000_0000).to_be_bytes());
    }
}

pub fn get_varint(data: &[u8], off: usize) -> Result<(u64, usize), &'static str> {
    let b0 = *data.get(off).ok_or("QUIC truncated varint")?;
    let len = 1usize << (b0 >> 6);
    let bytes = data.get(off..off + len).ok_or("QUIC truncated varint")?;
    let mut v = (b0 & 0x3f) as u64;
    for b in &bytes[1..] {
        v = (v << 8) | *b as u64;
    }
    Ok((v, len))
}

// ---------- packet keys and protection (RFC 9001 §5) ----------

#[derive(Clone, Copy)]
pub struct PacketKeys {
    key: Aes,
    iv: [u8; 12],
    hp: Aes,
}

fn packet_keys(secret: &[u8; 32]) -> PacketKeys {
    let mut key = [0u8; 16];
    quic_tls::expand_label(secret, b"quic key", &mut key);
    let mut iv = [0u8; 12];
    quic_tls::expand_label(secret, b"quic iv", &mut iv);
    let mut hp = [0u8; 16];
    quic_tls::expand_label(secret, b"quic hp", &mut hp);
    PacketKeys {
        key: Aes::new_128(&key),
        iv,
        hp: Aes::new_128(&hp),
    }
}

/// Initial keys (RFC 9001 §5.2) for a given destination connection ID.
fn initial_keys(dcid: &[u8]) -> (PacketKeys, PacketKeys) {
    let initial_secret = tls_prim::hkdf_extract(Some(&INITIAL_SALT), dcid);
    let mut client = [0u8; 32];
    quic_tls::expand_label(&initial_secret, b"client in", &mut client);
    let mut server = [0u8; 32];
    quic_tls::expand_label(&initial_secret, b"server in", &mut server);
    (packet_keys(&client), packet_keys(&server))
}

fn nonce(iv: &[u8; 12], pn: u64) -> [u8; 12] {
    let mut n = *iv;
    let pn_bytes = pn.to_be_bytes();
    for i in 0..8 {
        n[4 + i] ^= pn_bytes[i];
    }
    n
}

/// Encrypt and header-protect one packet. `header` is the unprotected
/// header (first byte template, IDs, length, truncated PN); the
/// returned packet is header (protected) || ciphertext || tag.
fn protect(
    keys: &PacketKeys,
    header: &[u8],
    pn_offset: usize,
    pn: u64,
    payload: &[u8],
    is_long: bool,
) -> Vec<u8> {
    let sealed = gcm_seal(&keys.key, &nonce(&keys.iv, pn), header, payload);
    let mut packet = Vec::with_capacity(header.len() + sealed.len());
    packet.extend_from_slice(header);
    packet.extend_from_slice(&sealed);
    // Header protection: sample 16 bytes starting 4 bytes after the PN
    // offset (RFC 9001 §5.4.2).
    let sample_start = pn_offset + 4;
    let mut mask = [0u8; 16];
    mask.copy_from_slice(&packet[sample_start..sample_start + 16]);
    keys.hp.encrypt_block(&mut mask);
    let pn_len = header.len() - pn_offset;
    packet[0] ^= mask[0] & if is_long { 0x0f } else { 0x1f };
    for i in 0..pn_len {
        packet[pn_offset + i] ^= mask[1 + i];
    }
    packet
}

/// Remove header protection and decrypt. `packet` is the raw packet
/// (header + ciphertext + tag), `pn_offset` relative to its start.
/// Returns the full packet number and the plaintext payload.
fn unprotect(
    keys: &PacketKeys,
    packet: &mut [u8],
    pn_offset: usize,
    is_long: bool,
    largest_rx: Option<u64>,
) -> Result<(u64, Vec<u8>), &'static str> {
    if packet.len() < pn_offset + 4 + 16 {
        return Err("QUIC packet too short");
    }
    let mut mask = [0u8; 16];
    mask.copy_from_slice(&packet[pn_offset + 4..pn_offset + 20]);
    keys.hp.encrypt_block(&mut mask);
    packet[0] ^= mask[0] & if is_long { 0x0f } else { 0x1f };
    let pn_len = (packet[0] & 0x03) as usize + 1;
    let mut truncated = 0u64;
    for i in 0..pn_len {
        packet[pn_offset + i] ^= mask[1 + i];
        truncated = (truncated << 8) | packet[pn_offset + i] as u64;
    }
    // PN reconstruction (RFC 9000 §17.1).
    let pn = match largest_rx {
        None => truncated,
        Some(largest) => {
            let expected = largest + 1;
            let pn_win = 1u64 << (pn_len * 8);
            let pn_hwin = pn_win / 2;
            let pn_mask = pn_win - 1;
            let mut candidate = (expected & !pn_mask) | truncated;
            if candidate + pn_hwin <= expected && candidate < (1u64 << 62) - pn_win {
                candidate += pn_win;
            } else if candidate > expected + pn_hwin && candidate >= pn_win {
                candidate -= pn_win;
            }
            candidate
        }
    };
    let aad = &packet[..pn_offset + pn_len];
    let payload = gcm_open(&keys.key, &nonce(&keys.iv, pn), aad, &packet[pn_offset + pn_len..])
        .ok_or("QUIC packet decryption failed")?;
    Ok((pn, payload))
}

// ---------- ranges ----------

/// Sorted, merged set of half-open byte ranges.
#[derive(Clone, Default)]
struct RangeSet {
    ranges: Vec<(u64, u64)>,
}

impl RangeSet {
    fn insert(&mut self, start: u64, end: u64) {
        if start >= end {
            return;
        }
        let mut out: Vec<(u64, u64)> = Vec::new();
        let (mut s, mut e) = (start, end);
        let mut placed = false;
        for &(a, b) in self.ranges.iter() {
            if b < s {
                out.push((a, b));
            } else if a > e {
                if !placed {
                    out.push((s, e));
                    placed = true;
                }
                out.push((a, b));
            } else {
                s = s.min(a);
                e = e.max(b);
            }
        }
        if !placed {
            out.push((s, e));
        }
        self.ranges = out;
    }

    fn remove(&mut self, start: u64, end: u64) {
        let mut out = Vec::new();
        for &(a, b) in self.ranges.iter() {
            if b <= start || a >= end {
                out.push((a, b));
            } else {
                if a < start {
                    out.push((a, start));
                }
                if b > end {
                    out.push((end, b));
                }
            }
        }
        self.ranges = out;
    }

    fn contains(&self, start: u64, end: u64) -> bool {
        self.ranges.iter().any(|&(a, b)| a <= start && end <= b)
    }

    fn contains_one(&self, v: u64) -> bool {
        self.ranges.iter().any(|&(a, b)| a <= v && v < b)
    }

    /// First range `[s, e)` with `s >= from`, `e <= limit`, not covered.
    fn first_unset(&self, from: u64, limit: u64) -> Option<(u64, u64)> {
        let mut pos = from;
        for &(a, b) in self.ranges.iter() {
            if b <= pos {
                continue;
            }
            if a > pos {
                return Some((pos, a.min(limit)));
            }
            pos = pos.max(b);
            if pos >= limit {
                return None;
            }
        }
        if pos < limit {
            Some((pos, limit))
        } else {
            None
        }
    }

    fn clear(&mut self) {
        self.ranges.clear();
    }
}

// ---------- handshake/stream reassembly ----------

struct Reassembler {
    read_offset: u64,
    buffer: Vec<u8>,
    pending: Vec<(u64, Vec<u8>)>,
    fin: Option<u64>,
    received_end: u64,
    max_pending: usize,
}

impl Default for Reassembler {
    fn default() -> Self {
        Self {
            read_offset: 0,
            buffer: Vec::new(),
            pending: Vec::new(),
            fin: None,
            received_end: 0,
            max_pending: 1 << 20,
        }
    }
}

impl Reassembler {
    fn set_fin(&mut self, offset: u64) -> Result<(), &'static str> {
        match self.fin {
            Some(f) if f != offset => Err("QUIC FIN changed"),
            _ => {
                self.fin = Some(offset);
                Ok(())
            }
        }
    }

    fn insert(&mut self, offset: u64, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let mut off = offset;
        let mut data = data;
        let end = off + data.len() as u64;
        if end <= self.read_offset {
            return;
        }
        if off < self.read_offset {
            let skip = (self.read_offset - off) as usize;
            data = &data[skip..];
            off = self.read_offset;
        }
        self.received_end = self.received_end.max(end);
        let buffered_end = self.read_offset + self.buffer.len() as u64;
        if off <= buffered_end {
            let skip = (buffered_end - off) as usize;
            if skip < data.len() {
                self.buffer.extend_from_slice(&data[skip..]);
            }
            loop {
                let next = self.read_offset + self.buffer.len() as u64;
                let mut found: Option<usize> = None;
                for (i, (o, d)) in self.pending.iter().enumerate() {
                    if *o <= next && next < *o + d.len() as u64 {
                        found = Some(i);
                        break;
                    }
                }
                let Some(i) = found else { break };
                let (o, d) = self.pending.remove(i);
                let skip = (next - o) as usize;
                if skip < d.len() {
                    self.buffer.extend_from_slice(&d[skip..]);
                }
            }
        } else {
            if self.pending.iter().map(|(_, d)| d.len()).sum::<usize>() + data.len()
                > self.max_pending
            {
                // Bounded reassembly: drop out-of-order data beyond the cap
                // (a compliant peer retransmits it later).
                return;
            }
            self.pending.push((off, data.to_vec()));
        }
    }

    fn take_contiguous(&mut self) -> Vec<u8> {
        let out = core::mem::take(&mut self.buffer);
        self.read_offset += out.len() as u64;
        out
    }

    fn read(&mut self, out: &mut [u8]) -> usize {
        let n = self.buffer.len().min(out.len());
        out[..n].copy_from_slice(&self.buffer[..n]);
        self.buffer.drain(..n);
        self.read_offset += n as u64;
        n
    }

    fn is_finished(&self) -> bool {
        self.fin == Some(self.read_offset) && self.buffer.is_empty()
    }
}

// ---------- transport parameters (RFC 9000 §18) ----------

#[derive(Default, Clone)]
struct TransportParams {
    max_idle_timeout: u64,
    max_udp_payload_size: u64,
    initial_max_data: u64,
    initial_max_stream_data_bidi_local: u64,
    initial_max_stream_data_bidi_remote: u64,
    initial_max_stream_data_uni: u64,
    initial_max_streams_bidi: u64,
    initial_max_streams_uni: u64,
    ack_delay_exponent: u64,
    max_ack_delay: u64,
    active_connection_id_limit: u64,
    initial_source_connection_id: Vec<u8>,
    original_destination_connection_id: Vec<u8>,
    retry_source_connection_id: Vec<u8>,
    stateless_reset_token: Vec<u8>,
}

impl TransportParams {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut num = |id: u64, v: u64| {
            if v != 0 {
                // Values are varints and must be minimally encoded:
                // some stacks reject non-canonical lengths.
                let mut val = Vec::new();
                put_varint(&mut val, v);
                put_varint(&mut out, id);
                put_varint(&mut out, val.len() as u64);
                out.extend_from_slice(&val);
            }
        };
        num(0x01, self.max_idle_timeout);
        num(0x03, self.max_udp_payload_size);
        num(0x04, self.initial_max_data);
        num(0x05, self.initial_max_stream_data_bidi_local);
        num(0x06, self.initial_max_stream_data_bidi_remote);
        num(0x07, self.initial_max_stream_data_uni);
        num(0x08, self.initial_max_streams_bidi);
        num(0x09, self.initial_max_streams_uni);
        num(0x0a, self.ack_delay_exponent);
        num(0x0b, self.max_ack_delay);
        num(0x0e, self.active_connection_id_limit);
        let mut raw = |id: u64, v: &[u8]| {
            if !v.is_empty() {
                put_varint(&mut out, id);
                put_varint(&mut out, v.len() as u64);
                out.extend_from_slice(v);
            }
        };
        raw(0x0f, &self.initial_source_connection_id);
        raw(0x00, &self.original_destination_connection_id);
        raw(0x10, &self.retry_source_connection_id);
        raw(0x02, &self.stateless_reset_token);
        out
    }

    fn parse(data: &[u8]) -> Result<Self, &'static str> {
        // RFC 9000 §18.2 defaults for absent parameters.
        let mut tp = TransportParams {
            max_udp_payload_size: 1200,
            ack_delay_exponent: 3,
            max_ack_delay: 25,
            active_connection_id_limit: 2,
            ..Default::default()
        };
        let mut off = 0;
        while off < data.len() {
            let (id, n) = get_varint(data, off)?;
            off += n;
            let (len, n) = get_varint(data, off)?;
            off += n;
            let val = data
                .get(off..off + len as usize)
                .ok_or("QUIC truncated transport parameter")?;
            off += len as usize;
            let num = |v: &[u8]| -> Result<u64, &'static str> {
                // Parameter values are varints; decode and require the
                // value to fill its declared length exactly.
                let (value, used) = get_varint(v, 0)?;
                if used != v.len() {
                    return Err("QUIC transport parameter length mismatch");
                }
                Ok(value)
            };
            match id {
                0x01 => tp.max_idle_timeout = num(val)?,
                0x02 => tp.stateless_reset_token = val.to_vec(),
                0x03 => tp.max_udp_payload_size = num(val)?,
                0x04 => tp.initial_max_data = num(val)?,
                0x05 => tp.initial_max_stream_data_bidi_local = num(val)?,
                0x06 => tp.initial_max_stream_data_bidi_remote = num(val)?,
                0x07 => tp.initial_max_stream_data_uni = num(val)?,
                0x08 => tp.initial_max_streams_bidi = num(val)?,
                0x09 => tp.initial_max_streams_uni = num(val)?,
                0x0a => tp.ack_delay_exponent = num(val)?,
                0x0b => tp.max_ack_delay = num(val)?,
                0x0e => tp.active_connection_id_limit = num(val)?,
                0x0f => tp.initial_source_connection_id = val.to_vec(),
                0x00 => tp.original_destination_connection_id = val.to_vec(),
                0x10 => tp.retry_source_connection_id = val.to_vec(),
                _ => {} // unknown parameters are ignored (RFC 9000 §18)
            }
        }
        Ok(tp)
    }
}

// ---------- frames sent in packets ----------

enum SentFrame {
    Crypto { offset: u64, len: u64 },
    Stream { id: u64, offset: u64, len: u64, fin: bool },
}

struct SentPacket {
    pn: u64,
    time_ms: u64,
    ack_eliciting: bool,
    in_flight: bool,
    size: u64,
    frames: Vec<SentFrame>,
}

#[derive(Default)]
struct CryptoStream {
    data: Vec<u8>,
    /// Ranges transmitted at least once (or acknowledged). Loss removes
    /// the lost range so it becomes sendable again.
    sent: RangeSet,
}

impl CryptoStream {
    fn queued(&self) -> u64 {
        self.data.len() as u64
    }

    fn next_chunk(&self, max: usize) -> Option<(u64, usize)> {
        let (start, end) = self.sent.first_unset(0, self.queued())?;
        if start >= end {
            return None;
        }
        Some((start, ((end - start) as usize).min(max)))
    }
}

#[derive(Default)]
struct Space {
    next_pn: u64,
    largest_rx: Option<u64>,
    largest_acked: Option<u64>,
    ack_ranges: RangeSet,
    ack_pending: bool,
    crypto_send: CryptoStream,
    crypto_recv: Reassembler,
    tx: Option<PacketKeys>,
    rx: Option<PacketKeys>,
    sent: Vec<SentPacket>,
    discard: bool,
}

struct SendStream {
    data: Vec<u8>,
    sent: RangeSet,
    fin: bool,
    fin_sent: bool,
    max_data: u64,
    highest_sent: u64,
}

struct RecvStream {
    reassembler: Reassembler,
    max_data: u64,
    pending_max_data: Option<u64>,
    reset: bool,
}

#[derive(Default)]
struct Stream {
    send: Option<SendStream>,
    recv: Option<RecvStream>,
}

impl Stream {
    fn new_send(fin_window: u64) -> Self {
        Stream {
            send: Some(SendStream {
                data: Vec::new(),
                sent: RangeSet::default(),
                fin: false,
                fin_sent: false,
                max_data: fin_window,
                highest_sent: 0,
            }),
            recv: None,
        }
    }

    fn new_recv(window: u64) -> Self {
        Stream {
            send: None,
            recv: Some(RecvStream {
                reassembler: Reassembler {
                    max_pending: 1 << 20,
                    ..Default::default()
                },
                max_data: window,
                pending_max_data: None,
                reset: false,
            }),
        }
    }
}

// ---------- connection ----------

pub struct QuicConnection<'a> {
    dgram: &'a mut dyn Datagram,
    plat: &'a mut dyn Platform,
    tls: Tls13Quic,
    client_hello: Vec<u8>,
    local_cid: Vec<u8>,
    dcid: Vec<u8>,
    original_dcid: Vec<u8>,
    retry_scid: Option<Vec<u8>>,
    got_server_initial: bool,
    token: Vec<u8>,
    spaces: [Space; 3],
    pending_app_tx: Option<PacketKeys>,
    handshake_complete: bool,
    handshake_confirmed: bool,
    peer: TransportParams,
    peer_validated: bool,
    streams: BTreeMap<u64, Stream>,
    next_bidi_id: u64,
    next_uni_id: u64,
    opened_bidi: u64,
    opened_uni: u64,
    pending_uni_accept: Vec<u64>,
    peer_max_streams_bidi: u64,
    peer_max_streams_uni: u64,
    local_max_streams_bidi: u64,
    local_max_streams_uni: u64,
    peer_max_data: u64,
    peer_stream_data_bidi_remote: u64,
    peer_stream_data_uni: u64,
    local_max_data: u64,
    conn_bytes_sent: u64,
    conn_bytes_received: u64,
    conn_bytes_consumed: u64,
    pending_max_data: Option<u64>,
    cwnd: u64,
    ssthresh: u64,
    bytes_in_flight: u64,
    recovery_start: u64,
    smoothed_rtt: Option<u64>,
    rttvar: u64,
    min_rtt: u64,
    latest_rtt: u64,
    pto_count: u32,
    last_ack_eliciting_send: u64,
    last_recv: u64,
    idle_timeout_ms: u64,
    probe_pending: bool,
    path_responses: Vec<[u8; 8]>,
    close_sent: bool,
    peer_error: Option<String>,
    trace: bool,
    trace_log: Vec<String>,
}

impl<'a> QuicConnection<'a> {
    /// Establish a QUIC connection to `host` over `dgram` and complete
    /// the handshake (through HANDSHAKE_DONE).
    pub fn connect(
        dgram: &'a mut dyn Datagram,
        plat: &'a mut dyn Platform,
        host: &str,
        timeout_ms: u64,
    ) -> Result<Self, &'static str> {
        let now = plat.now_ms();
        let mut local_cid = [0u8; LOCAL_CID_LEN];
        plat.random(&mut local_cid);
        let mut dcid = [0u8; LOCAL_CID_LEN];
        plat.random(&mut dcid);
        let original_dcid = dcid.to_vec();
        let (tx, rx) = initial_keys(&dcid);
        let mut spaces: [Space; 3] = Default::default();
        spaces[SPACE_INITIAL].tx = Some(tx);
        spaces[SPACE_INITIAL].rx = Some(rx);
        let local = TransportParams {
            max_idle_timeout: DEFAULT_IDLE_TIMEOUT_MS,
            max_udp_payload_size: 1200,
            initial_max_data: 4 << 20,
            initial_max_stream_data_bidi_local: 1 << 20,
            initial_max_stream_data_bidi_remote: 1 << 20,
            initial_max_stream_data_uni: 1 << 20,
            initial_max_streams_bidi: 8,
            initial_max_streams_uni: 16,
            ack_delay_exponent: 3,
            max_ack_delay: 25,
            active_connection_id_limit: 2,
            initial_source_connection_id: local_cid.to_vec(),
            ..Default::default()
        };
        let tls = Tls13Quic::new(host, local.encode());
        let mut conn = QuicConnection {
            dgram,
            plat,
            tls,
            client_hello: Vec::new(),
            local_cid: local_cid.to_vec(),
            dcid: dcid.to_vec(),
            original_dcid,
            retry_scid: None,
            got_server_initial: false,
            token: Vec::new(),
            spaces,
            pending_app_tx: None,
            handshake_complete: false,
            handshake_confirmed: false,
            peer: TransportParams::default(),
            peer_validated: false,
            streams: BTreeMap::new(),
            next_bidi_id: 0,
            next_uni_id: 2,
            opened_bidi: 0,
            opened_uni: 0,
            pending_uni_accept: Vec::new(),
            peer_max_streams_bidi: 0,
            peer_max_streams_uni: 0,
            local_max_streams_bidi: local.initial_max_streams_bidi,
            local_max_streams_uni: local.initial_max_streams_uni,
            peer_max_data: 0,
            peer_stream_data_bidi_remote: 0,
            peer_stream_data_uni: 0,
            local_max_data: local.initial_max_data,
            conn_bytes_sent: 0,
            conn_bytes_received: 0,
            conn_bytes_consumed: 0,
            pending_max_data: None,
            cwnd: 10 * MAX_DATAGRAM as u64,
            ssthresh: u64::MAX / 2,
            bytes_in_flight: 0,
            recovery_start: 0,
            smoothed_rtt: None,
            rttvar: 0,
            min_rtt: u64::MAX,
            latest_rtt: 0,
            pto_count: 0,
            last_ack_eliciting_send: now,
            last_recv: now,
            idle_timeout_ms: DEFAULT_IDLE_TIMEOUT_MS,
            probe_pending: false,
            path_responses: Vec::new(),
            close_sent: false,
            peer_error: None,
            trace: false,
            trace_log: Vec::new(),
        };
        #[cfg(feature = "debug-keylog")]
        {
            conn.trace = true;
        }
        let ch = conn.tls.start(conn.plat);
        conn.client_hello = ch.clone();
        conn.spaces[SPACE_INITIAL].crypto_send.data.extend_from_slice(&ch);
        if let Err(e) = conn.drive(timeout_ms, |c| c.handshake_confirmed) {
            #[cfg(feature = "debug-keylog")]
            for line in conn.take_trace() {
                std::eprintln!("TRACE {line}");
            }
            return Err(e);
        }
        Ok(conn)
    }

    /// Enable the bounded internal event trace (debugging aid).
    pub fn enable_trace(&mut self) {
        self.trace = true;
    }

    /// Drain the event trace.
    pub fn take_trace(&mut self) -> Vec<String> {
        core::mem::take(&mut self.trace_log)
    }

    /// Append a line to the debug trace (no-op unless tracing is on).
    pub fn trace_line(&mut self, msg: alloc::string::String) {
        self.tr(msg);
    }

    fn tr(&mut self, msg: alloc::string::String) {
        if self.trace && self.trace_log.len() < 4000 {
            self.trace_log.push(msg);
        }
    }

    // ----- state helpers -----

    fn now(&mut self) -> u64 {
        self.plat.now_ms()
    }

    fn pto_duration(&self) -> u64 {
        let srtt = self.smoothed_rtt.unwrap_or(333);
        let var = if self.smoothed_rtt.is_none() { 166 } else { self.rttvar };
        let max_ack_delay = self.peer.max_ack_delay.min(1000);
        (srtt + 4 * var + max_ack_delay).max(10)
    }

    fn pto_deadline(&self) -> Option<u64> {
        if !self.has_ack_eliciting_in_flight() {
            return None;
        }
        let pto = self.pto_duration() << self.pto_count.min(4);
        Some(self.last_ack_eliciting_send + pto)
    }

    fn has_ack_eliciting_in_flight(&self) -> bool {
        self.spaces.iter().any(|s| s.sent.iter().any(|p| p.ack_eliciting))
    }

    // ----- packet I/O -----

    fn flush(&mut self) -> Result<(), &'static str> {
        loop {
            // Handshake/Initial coalesced datagram: Handshake built
            // first so the Initial can be padded to the 1200-byte floor.
            let hs = self.build_packet(SPACE_HANDSHAKE, 0)?;
            let hs_len = hs.as_ref().map(|p| p.len()).unwrap_or(0);
            let init_target = if hs_len > 0 { MAX_DATAGRAM.saturating_sub(hs_len) } else { MAX_DATAGRAM };
            let init = self.build_packet(SPACE_INITIAL, init_target)?;
            let mut datagram = Vec::new();
            if let Some(p) = init {
                datagram.extend_from_slice(&p);
            }
            if let Some(p) = hs {
                datagram.extend_from_slice(&p);
            }
            if !datagram.is_empty() {
                // Any datagram carrying an Initial packet must be at
                // least 1200 bytes (RFC 9000 §14.1); pad the trailing
                // packet is not possible once encrypted, so pad the
                // Initial itself: build_packet already did.
                self.dgram.send(&datagram)?;
                continue;
            }
            // 1-RTT datagram.
            if let Some(p) = self.build_packet(SPACE_APP, 0)? {
                self.dgram.send(&p)?;
                continue;
            }
            break;
        }
        // Switch client 1-RTT keys in once the Finished has left.
        if self.handshake_complete && self.spaces[SPACE_HANDSHAKE].crypto_send.sent.contains(0, self.spaces[SPACE_HANDSHAKE].crypto_send.queued()) {
            if let Some(keys) = self.pending_app_tx.take() {
                self.spaces[SPACE_APP].tx = Some(keys);
            }
        }
        Ok(())
    }

    fn can_send(&mut self, space: usize) -> bool {
        let s = &self.spaces[space];
        if s.discard || s.tx.is_none() {
            return false;
        }
        if s.ack_pending {
            return true;
        }
        if s.crypto_send.next_chunk(usize::MAX).is_some() {
            return true;
        }
        if space == SPACE_APP {
            if !self.path_responses.is_empty() {
                return true;
            }
            for st in self.streams.values() {
                if let Some(send) = &st.send {
                    if send.sent.first_unset(0, send.data.len() as u64).is_some() || (send.fin && !send.fin_sent) {
                        return true;
                    }
                }
            }
            if self.pending_max_data.is_some() {
                return true;
            }
            for st in self.streams.values() {
                if let Some(recv) = &st.recv {
                    if recv.pending_max_data.is_some() {
                        return true;
                    }
                }
            }
        }
        if self.probe_pending {
            return true;
        }
        false
    }

    fn pn_len_for(&self, space: usize) -> usize {
        let full = self.spaces[space].next_pn;
        let range = match self.spaces[space].largest_acked {
            Some(l) => full.saturating_sub(l),
            None => full + 1,
        };
        let mut len = 1;
        while len < 4 && (1u64 << (8 * len)) <= 2 * range {
            len += 1;
        }
        len
    }

    fn build_packet(&mut self, space: usize, min_len: usize) -> Result<Option<Vec<u8>>, &'static str> {
        let now = self.plat.now_ms();
        if !self.can_send(space) {
            return Ok(None);
        }
        let mut frames: Vec<u8> = Vec::new();
        let mut sent_frames: Vec<SentFrame> = Vec::new();
        let mut ack_eliciting = false;
        // ACK
        if self.spaces[space].ack_pending && self.spaces[space].rx.is_some() {
            frames.extend_from_slice(&self.ack_frame(space));
            self.spaces[space].ack_pending = false;
        }
        // CRYPTO
        if let Some((offset, max)) = self.spaces[space].crypto_send.next_chunk(MAX_PACKET / 2) {
            let max = max.min(MAX_PACKET / 2);
            let data = self.spaces[space].crypto_send.data
                [offset as usize..offset as usize + max]
                .to_vec();
            put_varint(&mut frames, 0x06);
            put_varint(&mut frames, offset);
            put_varint(&mut frames, data.len() as u64);
            frames.extend_from_slice(&data);
            self.spaces[space].crypto_send.sent.insert(offset, offset + data.len() as u64);
            sent_frames.push(SentFrame::Crypto {
                offset,
                len: data.len() as u64,
            });
            ack_eliciting = true;
        }
        if space == SPACE_APP {
            // PATH_RESPONSE
            if let Some(token) = self.path_responses.first().copied() {
                put_varint(&mut frames, 0x1b);
                frames.extend_from_slice(&token);
                self.path_responses.remove(0);
                ack_eliciting = true;
            }
            // MAX_DATA
            if let Some(v) = self.pending_max_data.take() {
                put_varint(&mut frames, 0x10);
                put_varint(&mut frames, v);
                ack_eliciting = true;
            }
            // MAX_STREAM_DATA
            let ids: Vec<u64> = self.streams.keys().copied().collect();
            for id in ids {
                if let Some(v) = self.streams.get_mut(&id).and_then(|s| s.recv.as_mut()).and_then(|r| r.pending_max_data.take()) {
                    put_varint(&mut frames, 0x11);
                    put_varint(&mut frames, id);
                    put_varint(&mut frames, v);
                    ack_eliciting = true;
                }
            }
            // STREAM data
            let ids: Vec<u64> = self.streams.keys().copied().collect();
            let peer_max_data = self.peer_max_data;
            let base_conn_sent = self.conn_bytes_sent;
            let mut conn_sent_delta = 0u64;
            for id in ids {
                let room = MAX_PACKET.saturating_sub(frames.len() + 64);
                if room < 16 {
                    break;
                }
                let mut chunk: Option<(u64, u64, bool, u64)> = None; // (start, len, fin, new bytes)
                if let Some(send) = self.streams.get_mut(&id).and_then(|s| s.send.as_mut()) {
                    let avail_stream = send.max_data.saturating_sub(send.highest_sent);
                    let avail_conn =
                        peer_max_data.saturating_sub(base_conn_sent + conn_sent_delta);
                    let allowed = avail_stream.min(avail_conn);
                    let search_end =
                        (send.highest_sent + allowed).min(send.data.len() as u64);
                    if let Some((start, gap_end)) = send.sent.first_unset(0, search_end) {
                        let len = ((gap_end - start) as usize).min(room - 32);
                        if len > 0 {
                            let fin =
                                send.fin && start + len as u64 == send.data.len() as u64;
                            let new_bytes =
                                (start + len as u64).saturating_sub(send.highest_sent);
                            send.highest_sent = send.highest_sent.max(start + len as u64);
                            send.sent.insert(start, start + len as u64);
                            if fin {
                                send.fin_sent = true;
                            }
                            chunk = Some((start, len as u64, fin, new_bytes));
                        }
                    } else if send.fin
                        && !send.fin_sent
                        && send.highest_sent == send.data.len() as u64
                    {
                        send.fin_sent = true;
                        chunk = Some((send.data.len() as u64, 0, true, 0));
                    }
                }
                if let Some((start, len, fin, new_bytes)) = chunk {
                    conn_sent_delta += new_bytes;
                    let data = self
                        .streams
                        .get(&id)
                        .and_then(|s| s.send.as_ref())
                        .map(|s| s.data[start as usize..(start + len) as usize].to_vec())
                        .unwrap_or_default();
                    put_varint(&mut frames, 0x08 | 0x04 | 0x02 | if fin { 0x01 } else { 0 });
                    put_varint(&mut frames, id);
                    put_varint(&mut frames, start);
                    put_varint(&mut frames, len);
                    frames.extend_from_slice(&data);
                    sent_frames.push(SentFrame::Stream {
                        id,
                        offset: start,
                        len,
                        fin,
                    });
                    ack_eliciting = true;
                }
            }
            self.conn_bytes_sent += conn_sent_delta;
        }
        if frames.is_empty() && self.probe_pending {
            put_varint(&mut frames, 0x01);
            ack_eliciting = true;
        }
        if frames.is_empty() {
            return Ok(None);
        }
        // Header. Padding comes first so the Length field matches the
        // final payload (a mismatch makes the peer's AEAD check fail).
        let pn = self.spaces[space].next_pn;
        let pn_len = self.pn_len_for(space);
        let pn_bytes = pn.to_be_bytes()[8 - pn_len..].to_vec();
        let is_long = space != SPACE_APP;
        // Fixed part of the header, without the Length varint or PN.
        let mut fixed: Vec<u8> = Vec::new();
        if is_long {
            let ptype: u8 = if space == SPACE_INITIAL { 0 } else { 2 };
            fixed.push(0xC0 | (ptype << 4) | (pn_len as u8 - 1));
            fixed.extend_from_slice(&VERSION_1.to_be_bytes());
            fixed.push(self.dcid.len() as u8);
            fixed.extend_from_slice(&self.dcid);
            fixed.push(self.local_cid.len() as u8);
            fixed.extend_from_slice(&self.local_cid);
            if space == SPACE_INITIAL {
                put_varint(&mut fixed, self.token.len() as u64);
                fixed.extend_from_slice(&self.token);
            }
        } else {
            fixed.push(0x40 | (pn_len as u8 - 1));
            fixed.extend_from_slice(&self.dcid);
        }
        // Length varint is 2 bytes for all packets this client builds
        // (< 16384).
        let header_len = fixed.len() + if is_long { 2 } else { 0 } + pn_len;
        if is_long && header_len + frames.len() + 16 < min_len {
            let pad = min_len - header_len - frames.len() - 16;
            frames.resize(frames.len() + pad, 0);
        }
        // RFC 9001 §5.4.2: ensure the header-protection sample exists.
        while frames.len() < 4 {
            frames.push(0);
        }
        let mut header = fixed;
        if is_long {
            let len_field = pn_len + frames.len() + 16;
            if len_field >= 16384 {
                return Err("QUIC packet too large for a 2-byte length");
            }
            put_varint(&mut header, len_field as u64);
        }
        let pn_offset = header.len();
        header.extend_from_slice(&pn_bytes);
        let keys = self.spaces[space].tx.ok_or("QUIC no tx keys")?;
        {
            let mut hx = alloc::string::String::new();
            for b in frames.iter().take(48) { hx.push_str(&alloc::format!("{b:02x}")); }
            self.tr(alloc::format!(
                "send space={space} pn={pn} len={} ack_eliciting={ack_eliciting} frames={hx}",
                frames.len()
            ));
        }
        let packet = protect(&keys, &header, pn_offset, pn, &frames, is_long);
        self.spaces[space].next_pn += 1;
        if ack_eliciting {
            self.probe_pending = false;
            self.spaces[space].sent.push(SentPacket {
                pn,
                time_ms: now,
                ack_eliciting,
                in_flight: true,
                size: packet.len() as u64,
                frames: sent_frames,
            });
            self.bytes_in_flight += packet.len() as u64;
            self.last_ack_eliciting_send = now;
        }
        Ok(Some(packet))
    }

    fn ack_frame(&self, space: usize) -> Vec<u8> {
        // Ranges are stored ascending; the ACK frame lists them
        // descending from the largest acknowledged (RFC 9000 §19.3).
        let ranges = &self.spaces[space].ack_ranges.ranges;
        let mut out = Vec::new();
        let Some(last) = ranges.last() else {
            return out;
        };
        put_varint(&mut out, 0x02);
        let largest = last.1 - 1;
        put_varint(&mut out, largest);
        put_varint(&mut out, 0); // ACK delay: packets are acknowledged immediately
        put_varint(&mut out, (ranges.len() - 1) as u64);
        put_varint(&mut out, largest - last.0);
        let mut prev_smallest = last.0;
        for &(a, b) in ranges.iter().rev().skip(1) {
            put_varint(&mut out, prev_smallest - b - 1);
            put_varint(&mut out, b - a - 1);
            prev_smallest = a;
        }
        out
    }

    fn process_datagram(&mut self, dgram: &[u8]) -> Result<(), &'static str> {
        let mut off = 0;
        while off < dgram.len() {
            let first = dgram[off];
            if first & 0x80 != 0 {
                let (hdr, end) = parse_long(dgram, off)?;
                if hdr.version == 0 {
                    return Err("QUIC version negotiation: server does not support v1");
                }
                if hdr.ptype == 3 {
                    self.handle_retry(dgram, off, &hdr)?;
                    return Ok(());
                }
                if hdr.dcid != self.local_cid {
                    off = end;
                    continue;
                }
                if hdr.ptype == 0 && !self.got_server_initial {
                    // RFC 9000 §7.2: adopt the server's Source Connection
                    // ID as our destination CID from now on.
                    self.got_server_initial = true;
                    self.dcid = hdr.scid.clone();
                }
                let space = match hdr.ptype {
                    0 => SPACE_INITIAL,
                    2 => SPACE_HANDSHAKE,
                    _ => {
                        off = end;
                        continue;
                    }
                };
                self.process_packet(space, dgram, off, hdr.pn_offset, end, true)?;
                off = end;
            } else {
                let start = off + 1;
                let cid_end = start + self.local_cid.len();
                if dgram.get(start..cid_end) != Some(&self.local_cid[..]) {
                    break;
                }
                self.process_packet(SPACE_APP, dgram, off, cid_end, dgram.len(), false)?;
                break;
            }
        }
        Ok(())
    }

    fn process_packet(
        &mut self,
        space: usize,
        dgram: &[u8],
        pkt_start: usize,
        pn_offset: usize,
        pkt_end: usize,
        is_long: bool,
    ) -> Result<(), &'static str> {
        if self.spaces[space].discard {
            return Ok(());
        }
        let Some(keys) = self.spaces[space].rx else {
            return Ok(());
        };
        let mut packet = dgram[pkt_start..pkt_end].to_vec();
        let rel = pn_offset - pkt_start;
        let (pn, payload) =
            unprotect(&keys, &mut packet, rel, is_long, self.spaces[space].largest_rx)?;
        {
            let mut hx = alloc::string::String::new();
            for b in payload.iter().take(64) { hx.push_str(&alloc::format!("{b:02x}")); }
            self.tr(alloc::format!("recv space={space} pn={pn} len={} data={hx}", payload.len()));
        }
        if self.spaces[space].ack_ranges.contains_one(pn) {
            return Ok(()); // duplicate
        }
        self.spaces[space].ack_ranges.insert(pn, pn + 1);
        while self.spaces[space].ack_ranges.ranges.len() > MAX_ACK_RANGES {
            self.spaces[space].ack_ranges.ranges.remove(0);
        }
        match self.spaces[space].largest_rx {
            Some(l) if l > pn => {}
            _ => self.spaces[space].largest_rx = Some(pn),
        }
        if is_long && space == SPACE_HANDSHAKE && !self.spaces[SPACE_INITIAL].discard {
            // RFC 9001 §4.9.1: discard Initial keys on processing a
            // Handshake packet.
            self.discard_space(SPACE_INITIAL);
        }
        let ack_eliciting = self.process_frames(space, &payload)?;
        if ack_eliciting {
            self.spaces[space].ack_pending = true;
        }
        Ok(())
    }

    fn process_frames(&mut self, space: usize, payload: &[u8]) -> Result<bool, &'static str> {
        let mut p = 0;
        let mut ack_eliciting = false;
        while p < payload.len() {
            let (ftype, n) = get_varint(payload, p)?;
            p += n;
            if ftype != 0 {
                self.tr(alloc::format!("  frame 0x{ftype:x} in space {space} at {p}"));
            }
            match ftype {
                0x00 => {}
                0x01 => ack_eliciting = true,
                0x02 | 0x03 => {
                    let (largest, n) = get_varint(payload, p)?;
                    p += n;
                    let (_delay, n) = get_varint(payload, p)?;
                    p += n;
                    let (range_count, n) = get_varint(payload, p)?;
                    p += n;
                    let (first_range, n) = get_varint(payload, p)?;
                    p += n;
                    let mut ranges: Vec<(u64, u64)> = Vec::new();
                    let mut end = largest;
                    let mut start = end.checked_sub(first_range).ok_or("QUIC bad ACK range")?;
                    ranges.push((start, end + 1));
                    for _ in 0..range_count {
                        let (gap, n) = get_varint(payload, p)?;
                        p += n;
                        let (len, n) = get_varint(payload, p)?;
                        p += n;
                        end = start.checked_sub(gap + 2).ok_or("QUIC bad ACK gap")?;
                        start = end.checked_sub(len).ok_or("QUIC bad ACK range")?;
                        ranges.push((start, end + 1));
                    }
                    self.on_ack(space, &ranges)?;
                }
                0x04 => {
                    let (_id, n) = get_varint(payload, p)?;
                    p += n;
                    let (_err, n) = get_varint(payload, p)?;
                    p += n;
                    let (_final, n) = get_varint(payload, p)?;
                    p += n;
                    ack_eliciting = true;
                }
                0x05 => {
                    let (_id, n) = get_varint(payload, p)?;
                    p += n;
                    let (_err, n) = get_varint(payload, p)?;
                    p += n;
                    ack_eliciting = true;
                }
                0x06 => {
                    let (offset, n) = get_varint(payload, p)?;
                    p += n;
                    let (len, n) = get_varint(payload, p)?;
                    p += n;
                    let data = payload
                        .get(p..p + len as usize)
                        .ok_or("QUIC truncated CRYPTO frame")?;
                    p += len as usize;
                    ack_eliciting = true;
                    self.on_crypto(space, offset, data)?;
                }
                0x07 => {
                    let (len, n) = get_varint(payload, p)?;
                    p += n + len as usize;
                    ack_eliciting = true;
                }
                0x08..=0x0f => {
                    let (id, n) = get_varint(payload, p)?;
                    p += n;
                    let offset = if ftype & 0x04 != 0 {
                        let (o, n) = get_varint(payload, p)?;
                        p += n;
                        o
                    } else {
                        0
                    };
                    let len = if ftype & 0x02 != 0 {
                        let (l, n) = get_varint(payload, p)?;
                        p += n;
                        l
                    } else {
                        (payload.len() - p) as u64
                    };
                    let data = payload
                        .get(p..p + len as usize)
                        .ok_or("QUIC truncated STREAM frame")?;
                    p += len as usize;
                    let fin = ftype & 0x01 != 0;
                    ack_eliciting = true;
                    self.tr(alloc::format!("  stream id={id} off={offset} len={} fin={fin}", data.len()));
                    self.on_stream(id, offset, data, fin)?;
                    self.tr(alloc::string::String::from("  stream handled"));
                }
                0x10 => {
                    let (v, n) = get_varint(payload, p)?;
                    p += n;
                    self.peer_max_data = self.peer_max_data.max(v);
                    ack_eliciting = true;
                }
                0x11 => {
                    let (id, n) = get_varint(payload, p)?;
                    p += n;
                    let (v, n) = get_varint(payload, p)?;
                    p += n;
                    if let Some(send) = self.streams.get_mut(&id).and_then(|s| s.send.as_mut()) {
                        send.max_data = send.max_data.max(v);
                    }
                    ack_eliciting = true;
                }
                0x12 | 0x13 => {
                    let (v, n) = get_varint(payload, p)?;
                    p += n;
                    if ftype == 0x12 {
                        self.peer_max_streams_bidi = self.peer_max_streams_bidi.max(v);
                    } else {
                        self.peer_max_streams_uni = self.peer_max_streams_uni.max(v);
                    }
                    ack_eliciting = true;
                }
                0x14..=0x17 => {
                    let (_v, n) = get_varint(payload, p)?;
                    p += n;
                    ack_eliciting = true;
                }
                0x18 => {
                    let (_seq, n) = get_varint(payload, p)?;
                    p += n;
                    let (_retire, n) = get_varint(payload, p)?;
                    p += n;
                    let clen = *payload.get(p).ok_or("QUIC truncated NEW_CONNECTION_ID")? as usize;
                    p += 1 + clen + 16;
                    ack_eliciting = true;
                }
                0x19 => {
                    let (_seq, n) = get_varint(payload, p)?;
                    p += n;
                    ack_eliciting = true;
                }
                0x1a => {
                    let token = payload.get(p..p + 8).ok_or("QUIC truncated PATH_CHALLENGE")?;
                    p += 8;
                    let mut t = [0u8; 8];
                    t.copy_from_slice(token);
                    self.path_responses.push(t);
                    ack_eliciting = true;
                }
                0x1b => {
                    p += 8;
                    ack_eliciting = true;
                }
                0x1c | 0x1d => {
                    let (code, n) = get_varint(payload, p)?;
                    p += n;
                    if ftype == 0x1c {
                        let (_frame, n) = get_varint(payload, p)?;
                        p += n;
                    }
                    let (rlen, n) = get_varint(payload, p)?;
                    p += n;
                    let reason = payload.get(p..p + rlen as usize).unwrap_or(&[]);
                    p += rlen as usize;
                    self.peer_error = Some(alloc::format!(
                        "peer closed QUIC connection: code 0x{code:x} {}",
                        String::from_utf8_lossy(reason)
                    ));
                    ack_eliciting = true;
                }
                0x1e => {
                    if !self.handshake_complete {
                        return Err("QUIC HANDSHAKE_DONE before handshake completion");
                    }
                    self.handshake_confirmed = true;
                    self.discard_space(SPACE_HANDSHAKE);
                    ack_eliciting = true;
                }
                _ => return Err("QUIC unknown frame type"),
            }
        }
        Ok(ack_eliciting)
    }

    fn on_crypto(&mut self, space: usize, offset: u64, data: &[u8]) -> Result<(), &'static str> {
        self.spaces[space].crypto_recv.insert(offset, data);
        let contiguous = self.spaces[space].crypto_recv.take_contiguous();
        if contiguous.is_empty() {
            return Ok(());
        }
        let out = self.tls.receive(&contiguous, self.plat)?;
        self.tr(alloc::format!(
            "tls: in={} secrets={} complete={} out={}",
            contiguous.len(), out.secrets_ready, out.complete, out.data.len()
        ));
        if out.secrets_ready {
            let c_hs = self.tls.c_hs;
            let s_hs = self.tls.s_hs;
            self.spaces[SPACE_HANDSHAKE].tx = Some(packet_keys(&c_hs));
            self.spaces[SPACE_HANDSHAKE].rx = Some(packet_keys(&s_hs));
        }
        if let Some(level) = out.level {
            let s = match level {
                CryptoLevel::Initial => SPACE_INITIAL,
                CryptoLevel::Handshake => SPACE_HANDSHAKE,
            };
            self.spaces[s].crypto_send.data.extend_from_slice(&out.data);
        }
        if out.complete {
            let c_ap = self.tls.c_ap;
            let s_ap = self.tls.s_ap;
            self.pending_app_tx = Some(packet_keys(&c_ap));
            self.spaces[SPACE_APP].rx = Some(packet_keys(&s_ap));
            self.handshake_complete = true;
            // Application transport parameters are now authenticated.
            let peer_raw = core::mem::take(&mut self.tls.server_transport_params);
            self.peer = TransportParams::parse(&peer_raw)?;
            self.apply_peer_params()?;
        }
        Ok(())
    }

    fn apply_peer_params(&mut self) -> Result<(), &'static str> {
        if self.peer.original_destination_connection_id != self.original_dcid {
            return Err("QUIC transport parameter mismatch: original_destination_connection_id");
        }
        if self.peer.initial_source_connection_id != self.dcid {
            return Err("QUIC transport parameter mismatch: initial_source_connection_id");
        }
        match &self.retry_scid {
            Some(scid) if &self.peer.retry_source_connection_id != scid => {
                return Err("QUIC transport parameter mismatch: retry_source_connection_id");
            }
            None if !self.peer.retry_source_connection_id.is_empty() => {
                return Err("QUIC unexpected retry_source_connection_id");
            }
            _ => {}
        }
        if !self.peer.stateless_reset_token.is_empty() && self.peer.stateless_reset_token.len() != 16 {
            return Err("QUIC bad stateless_reset_token length");
        }
        if self.peer.active_connection_id_limit < 2 {
            return Err("QUIC peer active_connection_id_limit < 2");
        }
        if self.peer.max_udp_payload_size < MAX_DATAGRAM as u64 {
            return Err("QUIC peer max_udp_payload_size too small");
        }
        if self.peer.ack_delay_exponent > 20 || self.peer.max_ack_delay >= 1 << 14 {
            return Err("QUIC invalid ACK delay parameters");
        }
        self.peer_max_data = self.peer.initial_max_data;
        self.peer_stream_data_bidi_remote = self.peer.initial_max_stream_data_bidi_remote;
        self.peer_stream_data_uni = self.peer.initial_max_stream_data_uni;
        self.peer_max_streams_bidi = self.peer.initial_max_streams_bidi;
        self.peer_max_streams_uni = self.peer.initial_max_streams_uni;
        if self.peer.max_idle_timeout != 0 {
            self.idle_timeout_ms = self.idle_timeout_ms.min(self.peer.max_idle_timeout);
        }
        self.idle_timeout_ms = self.idle_timeout_ms.max(1000) * 3 / 2; // allow some slack
        self.peer_validated = true;
        Ok(())
    }

    fn on_stream(&mut self, id: u64, offset: u64, data: &[u8], fin: bool) -> Result<(), &'static str> {
        let initiator_server = id & 0x1 != 0;
        let bidi = id & 0x2 == 0;
        if !self.streams.contains_key(&id) {
            if initiator_server {
                let index = id >> 2;
                if bidi {
                    if index >= self.local_max_streams_bidi {
                        return Err("QUIC stream limit exceeded");
                    }
                    let mut st = Stream::new_recv(1 << 20);
                    st.send = Some(SendStream {
                        data: Vec::new(),
                        sent: RangeSet::default(),
                        fin: false,
                        fin_sent: false,
                        max_data: 0,
                        highest_sent: 0,
                    });
                    self.streams.insert(id, st);
                } else {
                    if index >= self.local_max_streams_uni {
                        return Err("QUIC stream limit exceeded");
                    }
                    self.streams.insert(id, Stream::new_recv(1 << 20));
                    self.pending_uni_accept.push(id);
                }
            } else {
                return Err("QUIC data on unopened local stream");
            }
        }
        let end = offset + data.len() as u64;
        let st = self.streams.get_mut(&id).ok_or("QUIC missing stream")?;
        let recv = st.recv.as_mut().ok_or("QUIC stream is send-only")?;
        if end > recv.max_data {
            return Err("QUIC stream flow control exceeded");
        }
        if end > self.conn_bytes_received {
            self.conn_bytes_received = end.max(self.conn_bytes_received);
            // Connection-level flow control: highest offset across all
            // streams is a safe over-approximation when summed per stream,
            // so track the sum of per-stream maxima instead.
        }
        recv.reassembler.insert(offset, data);
        if fin {
            recv.reassembler.set_fin(offset + data.len() as u64)?;
        }
        self.recount_received()?;
        Ok(())
    }

    fn recount_received(&mut self) -> Result<(), &'static str> {
        let mut total = 0u64;
        for st in self.streams.values() {
            if let Some(r) = &st.recv {
                total += r.reassembler.received_end;
            }
        }
        if total > self.local_max_data {
            return Err("QUIC connection flow control exceeded");
        }
        self.conn_bytes_received = total;
        Ok(())
    }

    fn on_ack(&mut self, space: usize, ranges: &[(u64, u64)]) -> Result<(), &'static str> {
        let now = self.plat.now_ms();
        let mut largest_newly_acked: Option<(u64, u64)> = None; // (pn, sent time)
        let mut acked_bytes = 0u64;
        let mut lost: Vec<SentPacket> = Vec::new();
        let mut remaining: Vec<SentPacket> = Vec::new();
        for pkt in self.spaces[space].sent.drain(..) {
            let mut acked = false;
            for &(a, b) in ranges {
                if pkt.pn >= a && pkt.pn < b {
                    acked = true;
                    break;
                }
            }
            if acked {
                if pkt.in_flight {
                    acked_bytes += pkt.size;
                    self.bytes_in_flight = self.bytes_in_flight.saturating_sub(pkt.size);
                }
                if pkt.ack_eliciting {
                    match largest_newly_acked {
                        Some((pn, _)) if pn >= pkt.pn => {}
                        _ => largest_newly_acked = Some((pkt.pn, pkt.time_ms)),
                    }
                }
                for f in &pkt.frames {
                    match f {
                        SentFrame::Crypto { offset, len } => {
                            self.spaces[space].crypto_send.sent.insert(*offset, *offset + *len);
                        }
                        SentFrame::Stream { id, offset, len, fin } => {
                            if let Some(send) = self.streams.get_mut(id).and_then(|s| s.send.as_mut()) {
                                send.sent.insert(*offset, *offset + *len);
                                if *fin {
                                    send.fin_sent = true;
                                }
                            }
                        }
                    }
                }
            } else if let Some(largest) = ranges.first().map(|r| r.1 - 1) {
                if pkt.pn + 3 <= largest {
                    lost.push(pkt);
                } else {
                    remaining.push(pkt);
                }
            } else {
                remaining.push(pkt);
            }
        }
        self.spaces[space].sent = remaining;
        if let Some(largest) = ranges.first().map(|r| r.1 - 1) {
            self.spaces[space].largest_acked = match self.spaces[space].largest_acked {
                Some(l) => Some(l.max(largest)),
                None => Some(largest),
            };
        }
        // RTT sample from the largest newly acknowledged ack-eliciting packet.
        if let Some((_pn, sent_time)) = largest_newly_acked {
            self.latest_rtt = now.saturating_sub(sent_time);
            self.min_rtt = self.min_rtt.min(self.latest_rtt);
            match self.smoothed_rtt {
                None => {
                    self.smoothed_rtt = Some(self.latest_rtt);
                    self.rttvar = self.latest_rtt / 2;
                }
                Some(srtt) => {
                    let diff = srtt.abs_diff(self.latest_rtt);
                    self.rttvar = (3 * self.rttvar + diff) / 4;
                    self.smoothed_rtt = Some((7 * srtt + self.latest_rtt) / 8);
                }
            }
            self.pto_count = 0;
        }
        // Congestion control: NewReno-ish.
        if acked_bytes > 0 && now >= self.recovery_start {
            if self.cwnd < self.ssthresh {
                self.cwnd += acked_bytes;
            } else {
                self.cwnd += (acked_bytes * MAX_DATAGRAM as u64) / self.cwnd.max(1);
            }
        }
        // Loss handling.
        if !lost.is_empty() {
            if now >= self.recovery_start {
                self.recovery_start = now;
                self.ssthresh = (self.cwnd / 2).max(2 * MAX_DATAGRAM as u64);
                self.cwnd = self.ssthresh;
            }
            for pkt in lost {
                if pkt.in_flight {
                    self.bytes_in_flight = self.bytes_in_flight.saturating_sub(pkt.size);
                }
                for f in &pkt.frames {
                    match f {
                        SentFrame::Crypto { offset, len } => {
                            self.spaces[space].crypto_send.sent.remove(*offset, *offset + *len);
                        }
                        SentFrame::Stream { id, offset, len, fin } => {
                            if let Some(send) = self.streams.get_mut(id).and_then(|s| s.send.as_mut()) {
                                send.sent.remove(*offset, *offset + *len);
                                if *fin {
                                    send.fin_sent = false;
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn discard_space(&mut self, space: usize) {
        let s = &mut self.spaces[space];
        if s.discard {
            return;
        }
        s.discard = true;
        s.tx = None;
        s.rx = None;
        for pkt in s.sent.drain(..) {
            if pkt.in_flight {
                self.bytes_in_flight = self.bytes_in_flight.saturating_sub(pkt.size);
            }
        }
        s.crypto_recv = Reassembler::default();
        s.ack_pending = false;
    }

    fn handle_retry(&mut self, dgram: &[u8], off: usize, hdr: &LongHeader) -> Result<(), &'static str> {
        if hdr.dcid != self.local_cid {
            return Ok(());
        }
        if self.retry_scid.is_some() {
            return Err("QUIC second Retry received");
        }
        // Retry integrity tag (RFC 9001 §5.8).
        let pseudo_end = dgram.len() - 16;
        let mut pseudo = Vec::new();
        pseudo.push(self.original_dcid.len() as u8);
        pseudo.extend_from_slice(&self.original_dcid);
        pseudo.extend_from_slice(&dgram[off..pseudo_end]);
        let expected = gcm_seal(&Aes::new_128(&RETRY_KEY), &RETRY_NONCE, &pseudo, b"");
        let tag = &dgram[pseudo_end..];
        let mut diff = 0u8;
        for i in 0..16 {
            diff |= expected[i] ^ tag[i];
        }
        if diff != 0 {
            return Err("QUIC Retry integrity check failed");
        }
        self.retry_scid = Some(hdr.scid.clone());
        self.dcid = hdr.scid.clone();
        self.token = hdr.token.clone();
        let (tx, rx) = initial_keys(&self.dcid);
        let space = Space {
            tx: Some(tx),
            rx: Some(rx),
            ..Default::default()
        };
        self.spaces[SPACE_INITIAL] = space;
        self.spaces[SPACE_INITIAL]
            .crypto_send
            .data
            .extend_from_slice(&self.client_hello.clone());
        self.pto_count = 0;
        Ok(())
    }

    fn on_pto(&mut self, now: u64) {
        self.pto_count = self.pto_count.saturating_add(1);
        self.probe_pending = true;
        for space in 0..3 {
            if self.spaces[space].discard {
                continue;
            }
            for pkt in self.spaces[space].sent.drain(..) {
                if pkt.in_flight {
                    self.bytes_in_flight = self.bytes_in_flight.saturating_sub(pkt.size);
                }
                for f in &pkt.frames {
                    match f {
                        SentFrame::Crypto { offset, len } => {
                            self.spaces[space].crypto_send.sent.remove(*offset, *offset + *len);
                        }
                        SentFrame::Stream { id, offset, len, fin } => {
                            if let Some(send) = self.streams.get_mut(id).and_then(|s| s.send.as_mut()) {
                                send.sent.remove(*offset, *offset + *len);
                                if *fin {
                                    send.fin_sent = false;
                                }
                            }
                        }
                    }
                }
            }
        }
        // Give the probe a fresh deadline.
        self.last_ack_eliciting_send = now;
    }

    fn wait_event(&mut self, timeout_ms: u64) -> Result<(), &'static str> {
        let start = self.now();
        loop {
            self.flush()?;
            if let Some(e) = &self.peer_error {
                return Err(if e.is_empty() { "QUIC peer closed" } else { "QUIC peer closed connection" });
            }
            let now = self.now();
            if now.saturating_sub(start) >= timeout_ms {
                return Err("QUIC timeout");
            }
            if now.saturating_sub(self.last_recv) >= self.idle_timeout_ms {
                return Err("QUIC idle timeout");
            }
            let mut wait = timeout_ms - now.saturating_sub(start);
            if let Some(deadline) = self.pto_deadline() {
                if deadline <= now {
                    self.on_pto(now);
                    continue;
                }
                wait = wait.min(deadline - now);
            }
            let mut buf = [0u8; RECV_BUF];
            match self.dgram.recv(&mut buf, wait) {
                Ok(n) => {
                    self.last_recv = self.now();
                    self.process_datagram(&buf[..n])?;
                    // One event processed: let the caller re-check its
                    // condition before waiting again.
                    return Ok(());
                }
                Err("timeout") => {
                    let now = self.now();
                    if self.pto_deadline().map(|d| d <= now).unwrap_or(false) {
                        self.on_pto(now);
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn drive(
        &mut self,
        timeout_ms: u64,
        mut done: impl FnMut(&Self) -> bool,
    ) -> Result<(), &'static str> {
        let start = self.now();
        loop {
            if done(self) {
                return Ok(());
            }
            let now = self.now();
            if now.saturating_sub(start) >= timeout_ms {
                return Err("QUIC operation timed out");
            }
            self.wait_event(timeout_ms - now.saturating_sub(start))?;
        }
    }

    // ----- public stream API -----

    pub fn is_handshake_confirmed(&self) -> bool {
        self.handshake_confirmed
    }

    pub fn open_bi(&mut self) -> Result<u64, &'static str> {
        if self.opened_bidi >= self.peer_max_streams_bidi {
            return Err("QUIC stream limit reached");
        }
        let id = self.next_bidi_id;
        self.next_bidi_id += 4;
        self.opened_bidi += 1;
        let window = self.peer_stream_data_bidi_remote;
        let mut st = Stream::new_send(window);
        st.recv = Stream::new_recv(1 << 20).recv;
        self.streams.insert(id, st);
        Ok(id)
    }

    pub fn open_uni(&mut self) -> Result<u64, &'static str> {
        if self.opened_uni >= self.peer_max_streams_uni {
            return Err("QUIC stream limit reached");
        }
        let id = self.next_uni_id;
        self.next_uni_id += 4;
        self.opened_uni += 1;
        let window = self.peer_stream_data_uni;
        self.streams.insert(id, Stream::new_send(window));
        Ok(id)
    }

    /// Queue `data` on a send stream; `fin` closes the sending side.
    /// Drives the connection until everything queued has been sent.
    pub fn write_stream(
        &mut self,
        id: u64,
        data: &[u8],
        fin: bool,
        timeout_ms: u64,
    ) -> Result<(), &'static str> {
        {
            let st = self.streams.get_mut(&id).ok_or("QUIC unknown stream")?;
            let send = st.send.as_mut().ok_or("QUIC stream is receive-only")?;
            send.data.extend_from_slice(data);
            if fin {
                send.fin = true;
            }
        }
        self.drive(timeout_ms, |c| {
            c.streams.get(&id).and_then(|s| s.send.as_ref()).map(|s| {
                s.fin_sent == s.fin && s.sent.contains(0, s.data.len() as u64)
            }).unwrap_or(true)
        })
    }

    /// Read from a stream: returns 0 at end of stream.
    pub fn read_stream(
        &mut self,
        id: u64,
        out: &mut [u8],
        timeout_ms: u64,
    ) -> Result<usize, &'static str> {
        let start = self.now();
        loop {
            let (n, eof) = {
                let st = self.streams.get_mut(&id).ok_or("QUIC unknown stream")?;
                let recv = st.recv.as_mut().ok_or("QUIC stream is send-only")?;
                let n = recv.reassembler.read(out);
                (n, recv.reassembler.is_finished() || (recv.reset && n == 0))
            };
            if n > 0 {
                self.after_stream_read(id, n);
                return Ok(n);
            }
            if eof {
                return Ok(0);
            }
            let now = self.now();
            if now.saturating_sub(start) >= timeout_ms {
                return Err("QUIC read timeout");
            }
            self.wait_event(timeout_ms - now.saturating_sub(start))?;
        }
    }

    /// Accept a server-initiated unidirectional stream ID, or `None`
    /// when `timeout_ms` elapses first.
    pub fn accept_uni(&mut self, timeout_ms: u64) -> Result<Option<u64>, &'static str> {
        let start = self.now();
        loop {
            if let Some(id) = self.pending_uni_accept.first().copied() {
                self.pending_uni_accept.remove(0);
                return Ok(Some(id));
            }
            let now = self.now();
            if now.saturating_sub(start) >= timeout_ms {
                return Ok(None);
            }
            self.wait_event(timeout_ms - now.saturating_sub(start))?;
        }
    }

    fn after_stream_read(&mut self, id: u64, n: usize) {
        self.conn_bytes_consumed += n as u64;
        if self.conn_bytes_consumed * 2 >= self.local_max_data {
            self.local_max_data += 1 << 20;
            self.pending_max_data = Some(self.local_max_data);
        }
        if let Some(r) = self.streams.get_mut(&id).and_then(|s| s.recv.as_mut()) {
            if r.reassembler.read_offset * 2 >= r.max_data {
                r.max_data += 1 << 20;
                r.pending_max_data = Some(r.max_data);
            }
        }
    }

    /// Send CONNECTION_CLOSE (application error) and flush it.
    pub fn close(&mut self, error_code: u64) -> Result<(), &'static str> {
        if self.close_sent {
            return Ok(());
        }
        self.close_sent = true;
        if let Some(keys) = self.spaces[SPACE_APP].tx {
            let pn = self.spaces[SPACE_APP].next_pn;
            self.spaces[SPACE_APP].next_pn += 1;
            let pn_len = self.pn_len_for(SPACE_APP);
            let pn_bytes = &pn.to_be_bytes()[8 - pn_len..];
            let mut frames = Vec::new();
            put_varint(&mut frames, 0x1d);
            put_varint(&mut frames, error_code);
            put_varint(&mut frames, 0);
            let mut header = Vec::new();
            header.push(0x40 | (pn_len as u8 - 1));
            header.extend_from_slice(&self.dcid);
            let pn_offset = header.len();
            header.extend_from_slice(pn_bytes);
            let packet = protect(&keys, &header, pn_offset, pn, &frames, false);
            self.dgram.send(&packet)?;
        }
        Ok(())
    }
}

// ---------- long header parsing ----------

struct LongHeader {
    ptype: u8,
    version: u32,
    dcid: Vec<u8>,
    scid: Vec<u8>,
    token: Vec<u8>,
    pn_offset: usize,
}

fn parse_long(dgram: &[u8], off: usize) -> Result<(LongHeader, usize), &'static str> {
    let first = *dgram.get(off).ok_or("QUIC truncated long header")?;
    let version = dgram
        .get(off + 1..off + 5)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or("QUIC truncated long header")?;
    let mut p = off + 5;
    let dcid_len = *dgram.get(p).ok_or("QUIC truncated long header")? as usize;
    p += 1;
    let dcid = dgram.get(p..p + dcid_len).ok_or("QUIC truncated long header")?.to_vec();
    p += dcid_len;
    let scid_len = *dgram.get(p).ok_or("QUIC truncated long header")? as usize;
    p += 1;
    let scid = dgram.get(p..p + scid_len).ok_or("QUIC truncated long header")?.to_vec();
    p += scid_len;
    if version == 0 {
        return Ok((
            LongHeader {
                ptype: 0,
                version,
                dcid,
                scid,
                token: Vec::new(),
                pn_offset: dgram.len(),
            },
            dgram.len(),
        ));
    }
    let ptype = (first >> 4) & 0x03;
    let mut token = Vec::new();
    if ptype == 0 {
        let (tlen, n) = get_varint(dgram, p)?;
        p += n;
        token = dgram.get(p..p + tlen as usize).ok_or("QUIC truncated token")?.to_vec();
        p += tlen as usize;
    }
    if ptype == 3 {
        // Retry: the rest of the datagram is token || integrity tag.
        let tag_start = dgram.len().saturating_sub(16);
        if p > tag_start {
            return Err("QUIC truncated Retry");
        }
        token = dgram[p..tag_start].to_vec();
        return Ok((
            LongHeader {
                ptype,
                version,
                dcid,
                scid,
                token,
                pn_offset: tag_start,
            },
            dgram.len(),
        ));
    }
    let (length, n) = get_varint(dgram, p)?;
    p += n;
    let end = p
        .checked_add(length as usize)
        .ok_or("QUIC packet length overflow")?;
    if end > dgram.len() {
        return Err("QUIC truncated packet");
    }
    Ok((
        LongHeader {
            ptype,
            version,
            dcid,
            scid,
            token,
            pn_offset: p,
        },
        end,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varint_roundtrip() {
        for &(v, encoded) in &[
            (0u64, &[0x00][..]),
            (37, &[0x25]),
            (15293, &[0x7b, 0xbd]),
            (494878333, &[0x9d, 0x7f, 0x3e, 0x7d]),
            (151288809941952652, &[0xc2, 0x19, 0x7c, 0x5e, 0xff, 0x14, 0xe8, 0x8c]),
        ] {
            let mut out = Vec::new();
            put_varint(&mut out, v);
            assert_eq!(out, encoded, "encoding {v}");
            let (decoded, used) = get_varint(&out, 0).unwrap();
            assert_eq!((decoded, used), (v, out.len()));
        }
    }

    #[test]
    fn initial_keys_rfc9001_a1() {
        // RFC 9001 Appendix A.1: DCID 0x8394c8f03e515708.
        let dcid = [0x83, 0x94, 0xc8, 0xf0, 0x3e, 0x51, 0x57, 0x08];
        let (client, server) = initial_keys(&dcid);
        assert_eq!(
            client.iv,
            [0xfa, 0x04, 0x4b, 0x2f, 0x42, 0xa3, 0xfd, 0x3b, 0x46, 0xfb, 0x25, 0x5c]
        );
        assert_eq!(
            server.iv,
            [0x0a, 0xc1, 0x49, 0x3c, 0xa1, 0x90, 0x58, 0x53, 0xb0, 0xbb, 0xa0, 0x3e]
        );
        // The Aes type never exposes key bytes, so compare behaviour:
        // encrypting a fixed block with the derived cipher must match
        // encrypting with the RFC's key bytes.
        let check = |derived: &Aes, key: &[u8; 16]| {
            let mut got = *b"purple-quic-test";
            derived.encrypt_block(&mut got);
            let mut want = *b"purple-quic-test";
            Aes::new_128(key).encrypt_block(&mut want);
            assert_eq!(got, want);
        };
        check(&client.key, &[0x1f, 0x36, 0x96, 0x13, 0xdd, 0x76, 0xd5, 0x46, 0x77, 0x30, 0xef, 0xcb, 0xe3, 0xb1, 0xa2, 0x2d]);
        check(&client.hp, &[0x9f, 0x50, 0x44, 0x9e, 0x04, 0xa0, 0xe8, 0x10, 0x28, 0x3a, 0x1e, 0x99, 0x33, 0xad, 0xed, 0xd2]);
        check(&server.key, &[0xcf, 0x3a, 0x53, 0x31, 0x65, 0x3c, 0x36, 0x4c, 0x88, 0xf0, 0xf3, 0x79, 0xb6, 0x06, 0x7e, 0x37]);
        check(&server.hp, &[0xc2, 0x06, 0xb8, 0xd9, 0xb9, 0xf0, 0xf3, 0x76, 0x44, 0x43, 0x0b, 0x49, 0x0e, 0xea, 0xa3, 0x14]);
    }

    struct TestPlatform {
        seed: u8,
    }

    impl Platform for TestPlatform {
        fn random(&mut self, out: &mut [u8]) {
            for b in out.iter_mut() {
                self.seed = self.seed.wrapping_mul(37).wrapping_add(11);
                *b = self.seed;
            }
        }
        fn unix_now(&mut self) -> i64 {
            1_700_000_000
        }
        fn now_ms(&mut self) -> u64 {
            0
        }
        fn roots_pem(&mut self) -> Option<Vec<u8>> {
            None
        }
    }

    #[test]
    fn first_initial_roundtrip() {
        // Build the first Initial the way connect() does, then open it
        // with the *server* keys and check the CRYPTO frame carries the
        // complete ClientHello.
        let mut dgram = crate::transport::MemoryDatagram::new();
        let mut plat = TestPlatform { seed: 1 };
        let mut local_cid = [0u8; 8];
        plat.random(&mut local_cid);
        let mut dcid = [0u8; 8];
        plat.random(&mut dcid);
        let (tx, rx) = initial_keys(&dcid);
        let mut spaces: [Space; 3] = Default::default();
        spaces[SPACE_INITIAL].tx = Some(tx);
        spaces[SPACE_INITIAL].rx = Some(rx);
        let local = TransportParams {
            initial_source_connection_id: local_cid.to_vec(),
            ..Default::default()
        };
        let tls = Tls13Quic::new("localhost", local.encode());
        let mut conn = QuicConnection {
            dgram: &mut dgram,
            plat: &mut plat,
            tls,
            client_hello: Vec::new(),
            local_cid: local_cid.to_vec(),
            dcid: dcid.to_vec(),
            original_dcid: dcid.to_vec(),
            retry_scid: None,
            got_server_initial: false,
            token: Vec::new(),
            spaces,
            pending_app_tx: None,
            handshake_complete: false,
            handshake_confirmed: false,
            peer: TransportParams::default(),
            peer_validated: false,
            streams: BTreeMap::new(),
            next_bidi_id: 0,
            next_uni_id: 2,
            opened_bidi: 0,
            opened_uni: 0,
            pending_uni_accept: Vec::new(),
            peer_max_streams_bidi: 0,
            peer_max_streams_uni: 0,
            local_max_streams_bidi: 8,
            local_max_streams_uni: 16,
            peer_max_data: 0,
            peer_stream_data_bidi_remote: 0,
            peer_stream_data_uni: 0,
            local_max_data: 1 << 20,
            conn_bytes_sent: 0,
            conn_bytes_received: 0,
            conn_bytes_consumed: 0,
            pending_max_data: None,
            cwnd: 10 * MAX_DATAGRAM as u64,
            ssthresh: u64::MAX / 2,
            bytes_in_flight: 0,
            recovery_start: 0,
            smoothed_rtt: None,
            rttvar: 0,
            min_rtt: u64::MAX,
            latest_rtt: 0,
            pto_count: 0,
            last_ack_eliciting_send: 0,
            last_recv: 0,
            idle_timeout_ms: DEFAULT_IDLE_TIMEOUT_MS,
            probe_pending: false,
            path_responses: Vec::new(),
            close_sent: false,
            peer_error: None,
            trace: false,
            trace_log: Vec::new(),
        };
        conn.trace = false;
        let ch = conn.tls.start(conn.plat);
        conn.client_hello = ch.clone();
        conn.spaces[SPACE_INITIAL].crypto_send.data.extend_from_slice(&ch);
        conn.flush().unwrap();
        let sent = dgram.written()[0].clone();
        assert_eq!(sent.len(), MAX_DATAGRAM);
        // Open with the client initial keys (what the server uses
        // to read our Initial).
        let (server_keys, _) = initial_keys(&dcid);
        let mut packet = sent.clone();
        let (pn, payload) = unprotect(&server_keys, &mut packet, 26, true, None).unwrap();
        assert_eq!(pn, 0);
        let mut p = 0;
        let (ftype, n) = get_varint(&payload, p).unwrap();
        p += n;
        assert_eq!(ftype, 0x06);
        let (offset, n) = get_varint(&payload, p).unwrap();
        p += n;
        let (len, n) = get_varint(&payload, p).unwrap();
        p += n;
        assert_eq!(offset, 0);
        assert_eq!(&payload[p..p + len as usize], &ch[..]);
    }

    #[test]
    fn range_set_operations() {
        let mut r = RangeSet::default();
        r.insert(5, 10);
        r.insert(20, 30);
        r.insert(8, 22);
        assert_eq!(r.ranges, alloc::vec![(5, 30)]);
        assert!(r.contains(5, 30));
        assert!(!r.contains(4, 10));
        r.remove(7, 25);
        assert_eq!(r.ranges, alloc::vec![(5, 7), (25, 30)]);
        assert_eq!(r.first_unset(0, 40), Some((0, 5)));
        assert_eq!(r.first_unset(5, 40), Some((7, 25)));
        assert_eq!(r.first_unset(25, 30), None);
    }

    #[test]
    fn reassembler_out_of_order() {
        let mut r = Reassembler::default();
        r.insert(4, b"efgh");
        assert!(r.take_contiguous().is_empty());
        r.insert(0, b"abcd");
        assert_eq!(r.take_contiguous(), b"abcdefgh");
        r.insert(8, b"ij");
        let mut out = [0u8; 4];
        let n = r.read(&mut out);
        assert_eq!(&out[..n], b"ij");
        r.set_fin(10).unwrap();
        assert!(r.is_finished());
    }

    #[test]
    fn transport_params_roundtrip() {
        let tp = TransportParams {
            max_idle_timeout: 30_000,
            initial_max_data: 1 << 20,
            initial_max_streams_uni: 16,
            initial_source_connection_id: alloc::vec![1, 2, 3, 4, 5, 6, 7, 8],
            original_destination_connection_id: alloc::vec![9, 9, 9],
            ..Default::default()
        };
        let encoded = tp.encode();
        let parsed = TransportParams::parse(&encoded).unwrap();
        assert_eq!(parsed.max_idle_timeout, tp.max_idle_timeout);
        assert_eq!(parsed.initial_max_data, tp.initial_max_data);
        assert_eq!(parsed.initial_max_streams_uni, tp.initial_max_streams_uni);
        assert_eq!(parsed.initial_source_connection_id, tp.initial_source_connection_id);
        assert_eq!(parsed.original_destination_connection_id, tp.original_destination_connection_id);
    }
}
