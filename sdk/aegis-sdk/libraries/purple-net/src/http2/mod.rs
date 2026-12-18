//! HTTP/2 client (RFC 9113): framing, HPACK, stream multiplexing, and
//! flow control over any `Transport` (TLS 1.3/1.2 ALPN `h2` in Aegis64).
//!
//! Bounded and fail-closed: frame sizes, header list sizes, concurrent
//! streams, and buffered body bytes are all capped.

pub mod hpack;
mod hpack_tables;

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::transport::Transport;

pub const PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
pub const MAX_FRAME: usize = 16384;
pub const MAX_HEADER_BLOCK: usize = 64 * 1024;
pub const MAX_BODY: usize = 1024 * 1024;
pub const MAX_STREAMS: usize = 16;

pub const FT_DATA: u8 = 0;
pub const FT_HEADERS: u8 = 1;
pub const FT_PRIORITY: u8 = 2;
pub const FT_RST_STREAM: u8 = 3;
pub const FT_SETTINGS: u8 = 4;
pub const FT_PUSH_PROMISE: u8 = 5;
pub const FT_PING: u8 = 6;
pub const FT_GOAWAY: u8 = 7;
pub const FT_WINDOW_UPDATE: u8 = 8;
pub const FT_CONTINUATION: u8 = 9;

pub const FLAG_END_STREAM: u8 = 0x1;
pub const FLAG_ACK: u8 = 0x1;
pub const FLAG_END_HEADERS: u8 = 0x4;

pub const SETTINGS_HEADER_TABLE_SIZE: u16 = 1;
pub const SETTINGS_ENABLE_PUSH: u16 = 2;
pub const SETTINGS_MAX_CONCURRENT_STREAMS: u16 = 3;
pub const SETTINGS_INITIAL_WINDOW_SIZE: u16 = 4;
pub const SETTINGS_MAX_FRAME_SIZE: u16 = 5;

#[derive(Debug, PartialEq)]
pub enum H2Error {
    Io(&'static str),
    Protocol(&'static str),
    Hpack(hpack::HpackError),
    Closed,
    StreamReset(u32),
    GoAway(u32),
}

impl From<&'static str> for H2Error {
    fn from(s: &'static str) -> Self {
        H2Error::Io(s)
    }
}
impl From<hpack::HpackError> for H2Error {
    fn from(e: hpack::HpackError) -> Self {
        H2Error::Hpack(e)
    }
}

#[derive(Debug)]
pub struct Frame {
    pub kind: u8,
    pub flags: u8,
    pub stream_id: u32,
    pub payload: Vec<u8>,
}

fn read_exact(t: &mut dyn Transport, out: &mut [u8]) -> Result<(), &'static str> {
    let mut filled = 0;
    while filled < out.len() {
        let n = t.read(&mut out[filled..])?;
        if n == 0 {
            return Err("http2 peer closed");
        }
        filled += n;
    }
    Ok(())
}

pub fn read_frame(t: &mut dyn Transport) -> Result<Frame, H2Error> {
    let mut hdr = [0u8; 9];
    read_exact(t, &mut hdr)?;
    let len = ((hdr[0] as usize) << 16) | ((hdr[1] as usize) << 8) | hdr[2] as usize;
    if len > MAX_FRAME {
        return Err(H2Error::Protocol("frame exceeds our MAX_FRAME_SIZE"));
    }
    let kind = hdr[3];
    let flags = hdr[4];
    let stream_id = u32::from_be_bytes([hdr[5] & 0x7F, hdr[6], hdr[7], hdr[8]]);
    let mut payload = alloc::vec![0u8; len];
    if len > 0 {
        read_exact(t, &mut payload)?;
    }
    Ok(Frame { kind, flags, stream_id, payload })
}

pub fn write_frame(
    t: &mut dyn Transport,
    kind: u8,
    flags: u8,
    stream_id: u32,
    payload: &[u8],
) -> Result<(), H2Error> {
    if payload.len() > MAX_FRAME {
        return Err(H2Error::Protocol("outgoing frame too large"));
    }
    let mut out = Vec::with_capacity(9 + payload.len());
    let len = payload.len() as u32;
    out.extend_from_slice(&len.to_be_bytes()[1..]);
    out.push(kind);
    out.push(flags);
    out.extend_from_slice(&(stream_id & 0x7FFF_FFFF).to_be_bytes());
    out.extend_from_slice(payload);
    t.write_all(&out).map_err(H2Error::Io)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StreamState {
    Open,
    HalfClosedRemote,
    Closed,
}

pub struct Stream {
    pub id: u32,
    pub state: StreamState,
    pub send_window: i64,
    pub recv_window: i64,
    pub header_block: Vec<u8>,
    pub headers: Vec<hpack::HeaderField>,
    pub body: Vec<u8>,
    pub status: u16,
}

pub struct H2Client<'a> {
    pub transport: &'a mut dyn Transport,
    pub decoder: hpack::Decoder,
    pub streams: BTreeMap<u32, Stream>,
    pub next_stream_id: u32,
    pub conn_send_window: i64,
    pub conn_recv_window: i64,
    pub peer_max_frame: usize,
    pub peer_initial_window: i64,
    pub goaway: Option<u32>,
}

impl<'a> H2Client<'a> {
    /// Open the connection: send preface + our SETTINGS, wait for the
    /// server SETTINGS, ACK it, and send our ACK-ready settings.
    pub fn connect(transport: &'a mut dyn Transport) -> Result<Self, H2Error> {
        let mut me = H2Client {
            transport,
            decoder: hpack::Decoder::new(hpack::DEFAULT_TABLE_SIZE),
            streams: BTreeMap::new(),
            next_stream_id: 1,
            conn_send_window: 65535,
            conn_recv_window: 65535,
            peer_max_frame: MAX_FRAME,
            peer_initial_window: 65535,
            goaway: None,
        };
        me.transport.write_all(PREFACE).map_err(H2Error::Io)?;
        // Our settings: no push, bounded table.
        let mut settings = Vec::new();
        settings.extend_from_slice(&SETTINGS_ENABLE_PUSH.to_be_bytes());
        settings.extend_from_slice(&0u32.to_be_bytes());
        settings.extend_from_slice(&SETTINGS_HEADER_TABLE_SIZE.to_be_bytes());
        settings.extend_from_slice(&(hpack::DEFAULT_TABLE_SIZE as u32).to_be_bytes());
        write_frame(me.transport, FT_SETTINGS, 0, 0, &settings)?;
        // Read frames until the server's SETTINGS arrive.
        loop {
            let frame = read_frame(me.transport)?;
            match frame.kind {
                FT_SETTINGS => {
                    me.apply_settings(&frame)?;
                    if frame.flags & FLAG_ACK == 0 {
                        write_frame(me.transport, FT_SETTINGS, FLAG_ACK, 0, &[])?;
                        break;
                    }
                }
                FT_WINDOW_UPDATE => me.apply_window_update(&frame)?,
                FT_PING => {
                    if frame.flags & FLAG_ACK == 0 {
                        write_frame(me.transport, FT_PING, FLAG_ACK, 0, &frame.payload)?;
                    }
                }
                FT_GOAWAY => return Err(H2Error::GoAway(goaway_code(&frame))),
                _ => {}
            }
        }
        Ok(me)
    }

    fn apply_settings(&mut self, frame: &Frame) -> Result<(), H2Error> {
        if frame.stream_id != 0 || frame.payload.len() % 6 != 0 {
            return Err(H2Error::Protocol("bad SETTINGS frame"));
        }
        for chunk in frame.payload.chunks_exact(6) {
            let id = u16::from_be_bytes([chunk[0], chunk[1]]);
            let value = u32::from_be_bytes([chunk[2], chunk[3], chunk[4], chunk[5]]);
            match id {
                SETTINGS_HEADER_TABLE_SIZE => {
                    self.decoder.table.set_max_size(
                        value as usize,
                        hpack::DEFAULT_TABLE_SIZE,
                    )?;
                }
                SETTINGS_ENABLE_PUSH => {
                    if value > 1 {
                        return Err(H2Error::Protocol("bad ENABLE_PUSH"));
                    }
                }
                SETTINGS_MAX_CONCURRENT_STREAMS => {
                    if value as usize > 1024 {
                        return Err(H2Error::Protocol("peer stream limit too large"));
                    }
                }
                SETTINGS_INITIAL_WINDOW_SIZE => {
                    if value > 0x7FFF_FFFF {
                        return Err(H2Error::Protocol("bad INITIAL_WINDOW_SIZE"));
                    }
                    let delta = value as i64 - self.peer_initial_window;
                    for s in self.streams.values_mut() {
                        s.send_window += delta;
                    }
                    self.peer_initial_window = value as i64;
                }
                SETTINGS_MAX_FRAME_SIZE => {
                    if !(16384..=16 * 1024 * 1024).contains(&value) {
                        return Err(H2Error::Protocol("bad MAX_FRAME_SIZE"));
                    }
                    self.peer_max_frame = (value as usize).min(MAX_FRAME);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn apply_window_update(&mut self, frame: &Frame) -> Result<(), H2Error> {
        if frame.payload.len() != 4 {
            return Err(H2Error::Protocol("bad WINDOW_UPDATE"));
        }
        let inc = u32::from_be_bytes([
            frame.payload[0] & 0x7F,
            frame.payload[1],
            frame.payload[2],
            frame.payload[3],
        ]) as i64;
        if inc == 0 {
            return Err(H2Error::Protocol("zero WINDOW_UPDATE"));
        }
        if frame.stream_id == 0 {
            self.conn_send_window = self.conn_send_window.saturating_add(inc);
        } else if let Some(s) = self.streams.get_mut(&frame.stream_id) {
            s.send_window = s.send_window.saturating_add(inc);
        }
        Ok(())
    }

    /// Start a GET request. Returns the stream id.
    pub fn get(&mut self, host: &str, path: &str) -> Result<u32, H2Error> {
        if self.streams.len() >= MAX_STREAMS {
            return Err(H2Error::Protocol("too many concurrent streams"));
        }
        let id = self.next_stream_id;
        self.next_stream_id += 2;
        let headers = [
            (":method", "GET"),
            (":scheme", "https"),
            (":path", path),
            (":authority", host),
        ];
        let block = hpack::encode_headers(&headers);
        self.streams.insert(
            id,
            Stream {
                id,
                state: StreamState::Open,
                send_window: self.peer_initial_window,
                recv_window: 65535,
                header_block: Vec::new(),
                headers: Vec::new(),
                body: Vec::new(),
                status: 0,
            },
        );
        let flags = if block.len() <= self.peer_max_frame {
            FLAG_END_HEADERS
        } else {
            0
        };
        let first_len = block.len().min(self.peer_max_frame);
        write_frame(self.transport, FT_HEADERS, flags | FLAG_END_STREAM, id, &block[..first_len])?;
        let mut pos = first_len;
        while pos < block.len() {
            let end = (pos + self.peer_max_frame).min(block.len());
            let f = if end == block.len() { FLAG_END_HEADERS } else { 0 };
            write_frame(self.transport, FT_CONTINUATION, f, id, &block[pos..end])?;
            pos = end;
        }
        Ok(id)
    }

    /// Process one incoming frame, updating stream state.
    pub fn poll(&mut self) -> Result<Option<u32>, H2Error> {
        let frame = read_frame(self.transport)?;
        self.handle(frame)
    }

    pub fn handle(&mut self, frame: Frame) -> Result<Option<u32>, H2Error> {
        match frame.kind {
            FT_SETTINGS => {
                self.apply_settings(&frame)?;
                if frame.flags & FLAG_ACK == 0 {
                    write_frame(self.transport, FT_SETTINGS, FLAG_ACK, 0, &[])?;
                }
            }
            FT_PING => {
                if frame.flags & FLAG_ACK == 0 {
                    write_frame(self.transport, FT_PING, FLAG_ACK, 0, &frame.payload)?;
                }
            }
            FT_WINDOW_UPDATE => self.apply_window_update(&frame)?,
            FT_HEADERS => {
                let s = self
                    .streams
                    .get_mut(&frame.stream_id)
                    .ok_or(H2Error::Protocol("HEADERS on unknown stream"))?;
                // Skip PADDED/PRIORITY prefixes.
                let mut start = 0usize;
                let mut end = frame.payload.len();
                if frame.flags & 0x8 != 0 {
                    let pad = *frame
                        .payload
                        .first()
                        .ok_or(H2Error::Protocol("bad padding"))? as usize;
                    start += 1;
                    end = end.checked_sub(pad).ok_or(H2Error::Protocol("bad padding"))?;
                }
                if frame.flags & 0x20 != 0 {
                    start += 5;
                }
                if start > end {
                    return Err(H2Error::Protocol("bad HEADERS frame"));
                }
                s.header_block.extend_from_slice(&frame.payload[start..end]);
                if s.header_block.len() > MAX_HEADER_BLOCK {
                    return Err(H2Error::Protocol("header block too large"));
                }
                if frame.flags & FLAG_END_HEADERS != 0 {
                    let block = core::mem::take(&mut s.header_block);
                    let fields = self.decoder.decode(&block, 128)?;
                    for f in &fields {
                        if f.name == ":status" {
                            s.status = f.value.parse().unwrap_or(0);
                        }
                    }
                    s.headers = fields;
                }
                if frame.flags & FLAG_END_STREAM != 0 {
                    s.state = StreamState::HalfClosedRemote;
                }
            }
            FT_CONTINUATION => {
                let s = self
                    .streams
                    .get_mut(&frame.stream_id)
                    .ok_or(H2Error::Protocol("CONTINUATION on unknown stream"))?;
                s.header_block.extend_from_slice(&frame.payload);
                if s.header_block.len() > MAX_HEADER_BLOCK {
                    return Err(H2Error::Protocol("header block too large"));
                }
                if frame.flags & FLAG_END_HEADERS != 0 {
                    let block = core::mem::take(&mut s.header_block);
                    let fields = self.decoder.decode(&block, 128)?;
                    for f in &fields {
                        if f.name == ":status" {
                            s.status = f.value.parse().unwrap_or(0);
                        }
                    }
                    s.headers = fields;
                }
            }
            FT_DATA => {
                let s = self
                    .streams
                    .get_mut(&frame.stream_id)
                    .ok_or(H2Error::Protocol("DATA on unknown stream"))?;
                let mut payload = &frame.payload[..];
                if frame.flags & 0x8 != 0 {
                    let pad = *payload.first().ok_or(H2Error::Protocol("bad padding"))? as usize;
                    payload = payload
                        .get(1..payload.len().checked_sub(pad).ok_or(H2Error::Protocol("bad padding"))?)
                        .ok_or(H2Error::Protocol("bad padding"))?;
                }
                s.body.extend_from_slice(payload);
                if s.body.len() > MAX_BODY {
                    return Err(H2Error::Protocol("response body too large"));
                }
                s.recv_window -= payload.len() as i64;
                self.conn_recv_window -= payload.len() as i64;
                // Replenish windows promptly (bounded memory strategy).
                if s.recv_window < 32768 {
                    let inc = (65535 - s.recv_window) as u32;
                    write_frame(self.transport, FT_WINDOW_UPDATE, 0, s.id, &inc.to_be_bytes())?;
                    s.recv_window += inc as i64;
                }
                if self.conn_recv_window < 32768 {
                    let inc = (65535 - self.conn_recv_window) as u32;
                    write_frame(self.transport, FT_WINDOW_UPDATE, 0, 0, &inc.to_be_bytes())?;
                    self.conn_recv_window += inc as i64;
                }
                if frame.flags & FLAG_END_STREAM != 0 {
                    s.state = StreamState::HalfClosedRemote;
                }
            }
            FT_RST_STREAM => {
                if let Some(s) = self.streams.get_mut(&frame.stream_id) {
                    s.state = StreamState::Closed;
                }
                return Err(H2Error::StreamReset(frame.stream_id));
            }
            FT_GOAWAY => {
                let code = goaway_code(&frame);
                self.goaway = Some(code);
                return Err(H2Error::GoAway(code));
            }
            FT_PUSH_PROMISE => return Err(H2Error::Protocol("server push not supported")),
            FT_PRIORITY => {}
            _ => return Err(H2Error::Protocol("unknown frame type")),
        }
        Ok(Some(frame.stream_id))
    }

    /// Drive until `id` has a complete response; returns the stream.
    pub fn wait_response(&mut self, id: u32) -> Result<&Stream, H2Error> {
        loop {
            let s = self.streams.get(&id).ok_or(H2Error::Protocol("stream vanished"))?;
            match s.state {
                StreamState::HalfClosedRemote => {
                    return self.streams.get(&id).ok_or(H2Error::Protocol("stream vanished"))
                }
                StreamState::Closed => return Err(H2Error::Closed),
                StreamState::Open => {}
            }
            self.poll()?;
        }
    }
}

fn goaway_code(frame: &Frame) -> u32 {
    if frame.payload.len() >= 8 {
        u32::from_be_bytes([frame.payload[4], frame.payload[5], frame.payload[6], frame.payload[7]])
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::MemoryTransport;

    fn settings_frame() -> Vec<u8> {
        let mut f = Vec::new();
        // SETTINGS with INITIAL_WINDOW_SIZE=65535, MAX_FRAME_SIZE=16384
        let mut payload = Vec::new();
        payload.extend_from_slice(&SETTINGS_INITIAL_WINDOW_SIZE.to_be_bytes());
        payload.extend_from_slice(&65535u32.to_be_bytes());
        payload.extend_from_slice(&SETTINGS_MAX_FRAME_SIZE.to_be_bytes());
        payload.extend_from_slice(&16384u32.to_be_bytes());
        f.extend_from_slice(&(payload.len() as u32).to_be_bytes()[1..]);
        f.push(FT_SETTINGS);
        f.push(0);
        f.extend_from_slice(&0u32.to_be_bytes());
        f.extend_from_slice(&payload);
        f
    }

    fn server_frame(kind: u8, flags: u8, sid: u32, payload: &[u8]) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend_from_slice(&(payload.len() as u32).to_be_bytes()[1..]);
        f.push(kind);
        f.push(flags);
        f.extend_from_slice(&sid.to_be_bytes());
        f.extend_from_slice(payload);
        f
    }

    fn response_frames(sid: u32, body: &[u8]) -> Vec<u8> {
        // HEADERS(:status 200) then DATA(END_STREAM)
        let block = hpack::encode_headers(&[(":status", "200"), ("content-type", "text/plain")]);
        let mut bytes = server_frame(FT_HEADERS, FLAG_END_HEADERS, sid, &block);
        bytes.extend_from_slice(&server_frame(FT_DATA, FLAG_END_STREAM, sid, body));
        bytes
    }

    #[test]
    fn connect_and_get_roundtrip() {
        let mut t = MemoryTransport::new();
        // Queue server bytes up front: SETTINGS, then the response for
        // stream 1 (the first client stream id).
        t.push_incoming(&settings_frame());
        t.push_incoming(&response_frames(1, b"hello"));
        let mut client = H2Client::connect(&mut t).unwrap();
        let sid = client.get("example.com", "/").unwrap();
        assert_eq!(sid, 1);
        let s = client.wait_response(sid).unwrap();
        assert_eq!(s.status, 200);
        assert_eq!(s.body, b"hello");
        assert!(s.headers.iter().any(|h| h.name == "content-type" && h.value == "text/plain"));
    }

    #[test]
    fn multiplexed_streams_are_independent() {
        let mut t = MemoryTransport::new();
        t.push_incoming(&settings_frame());
        // Interleave: b (stream 3) completes before a (stream 1).
        let mut bytes = response_frames(3, b"B-body");
        bytes.extend_from_slice(&response_frames(1, b"A-body"));
        t.push_incoming(&bytes);
        let mut client = H2Client::connect(&mut t).unwrap();
        let a = client.get("a.example", "/a").unwrap();
        let b = client.get("b.example", "/b").unwrap();
        assert_eq!((a, b), (1, 3));
        let sa = client.wait_response(a).unwrap();
        assert_eq!(sa.body, b"A-body");
        let sb = client.wait_response(b).unwrap();
        assert_eq!(sb.body, b"B-body");
    }

    #[test]
    fn ping_is_acked() {
        let mut t = MemoryTransport::new();
        t.push_incoming(&settings_frame());
        let mut client = H2Client::connect(&mut t).unwrap();
        client
            .handle(Frame { kind: FT_PING, flags: 0, stream_id: 0, payload: b"12345678".to_vec() })
            .unwrap();
        drop(client);
        let written = t.written();
        assert_eq!(&written[written.len() - 17..], &[
            0, 0, 8, FT_PING, FLAG_ACK, 0, 0, 0, 0, b'1', b'2', b'3', b'4', b'5', b'6', b'7', b'8'
        ]);
    }

    #[test]
    fn goaway_and_rst_fail_closed() {
        let mut t = MemoryTransport::new();
        t.push_incoming(&settings_frame());
        let mut client = H2Client::connect(&mut t).unwrap();
        let sid = client.get("x.example", "/").unwrap();
        let mut goaway = Vec::new();
        goaway.extend_from_slice(&0u32.to_be_bytes());
        goaway.extend_from_slice(&1u32.to_be_bytes()); // PROTOCOL_ERROR
        assert_eq!(
            client.handle(Frame { kind: FT_GOAWAY, flags: 0, stream_id: 0, payload: goaway }),
            Err(H2Error::GoAway(1))
        );
        let mut t2 = MemoryTransport::new();
        t2.push_incoming(&settings_frame());
        let mut c2 = H2Client::connect(&mut t2).unwrap();
        let s2 = c2.get("y.example", "/").unwrap();
        assert_eq!(
            c2.handle(Frame { kind: FT_RST_STREAM, flags: 0, stream_id: s2, payload: 8u32.to_be_bytes().to_vec() }),
            Err(H2Error::StreamReset(s2))
        );
        let _ = sid;
    }

    #[test]
    fn oversized_and_malformed_frames_rejected() {
        // read_frame rejects length > MAX_FRAME before allocating.
        let mut t = MemoryTransport::new();
        let mut bad = Vec::new();
        bad.extend_from_slice(&((MAX_FRAME as u32 + 1).to_be_bytes()[1..]));
        bad.push(FT_DATA);
        bad.push(0);
        bad.extend_from_slice(&1u32.to_be_bytes());
        t.push_incoming(&bad);
        assert_eq!(
            read_frame(&mut t).unwrap_err(),
            H2Error::Protocol("frame exceeds our MAX_FRAME_SIZE")
        );
        // SETTINGS with bad length fails connect.
        let mut t2 = MemoryTransport::new();
        t2.push_incoming(&server_frame(FT_SETTINGS, 0, 0, &[0u8; 5]));
        assert!(H2Client::connect(&mut t2).is_err());
        // PUSH_PROMISE is refused.
        let mut t3 = MemoryTransport::new();
        t3.push_incoming(&settings_frame());
        let mut c3 = H2Client::connect(&mut t3).unwrap();
        assert_eq!(
            c3.handle(Frame { kind: FT_PUSH_PROMISE, flags: 0, stream_id: 1, payload: vec![0, 0, 0, 0, 2] }),
            Err(H2Error::Protocol("server push not supported"))
        );
    }
}
