//! HTTP/3 client (RFC 9114) over the QUIC client, with QPACK
//! (RFC 9204) field compression.
//!
//! One control stream (client-initiated unidirectional) carries our
//! SETTINGS; the server's control stream is parsed for SETTINGS and
//! GOAWAY. QPACK streams are drained and ignored because we advertise a
//! zero-capacity dynamic table, so no insert instructions can legally
//! arrive. Requests use one bidirectional stream each (HEADERS, then
//! optional DATA, then FIN), responses are parsed frame by frame.

pub mod qpack;
pub mod qpack_tables;

use alloc::string::String;
use alloc::vec::Vec;

use crate::net::quic::{get_varint, put_varint, QuicConnection};
use crate::platform::Platform;
use crate::transport::Datagram;

/// A decoded HTTP/3 response.
#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

const MAX_RESPONSE: usize = 16 << 20;

struct UniStream {
    id: u64,
    kind: Option<u64>,
    buf: Vec<u8>,
    eof: bool,
}

pub struct H3Client<'a> {
    conn: QuicConnection<'a>,
    host: String,
    control_tx: u64,
    uni_streams: Vec<UniStream>,
    settings_received: bool,
    goaway: Option<u64>,
    max_field_section: u64,
}

fn put_frame(out: &mut Vec<u8>, ftype: u64, payload: &[u8]) {
    put_varint(out, ftype);
    put_varint(out, payload.len() as u64);
    out.extend_from_slice(payload);
}

impl<'a> H3Client<'a> {
    /// Open a QUIC connection, send SETTINGS, and return the client.
    pub fn connect(
        dgram: &'a mut dyn Datagram,
        plat: &'a mut dyn Platform,
        host: &str,
        timeout_ms: u64,
    ) -> Result<Self, &'static str> {
        let conn = QuicConnection::connect(dgram, plat, host, timeout_ms)?;
        let mut client = H3Client {
            conn,
            host: String::from(host),
            control_tx: 0,
            uni_streams: Vec::new(),
            settings_received: false,
            goaway: None,
            max_field_section: 1 << 20,
        };
        let id = client.conn.open_uni()?;
        let mut bytes = Vec::new();
        put_varint(&mut bytes, 0x00); // control stream
        let mut settings = Vec::new();
        // QPACK_MAX_TABLE_CAPACITY = 0, QPACK_BLOCKED_STREAMS = 0: the
        // peer's encoder must stay static-only.
        put_varint(&mut settings, 0x01);
        put_varint(&mut settings, 0);
        put_varint(&mut settings, 0x07);
        put_varint(&mut settings, 0);
        put_frame(&mut bytes, 0x04, &settings);
        client.conn.write_stream(id, &bytes, false, timeout_ms)?;
        client.control_tx = id;
        Ok(client)
    }

    pub fn quic(&mut self) -> &mut QuicConnection<'a> {
        &mut self.conn
    }

    /// Accept and service server-initiated unidirectional streams
    /// without blocking.
    pub fn service(&mut self) -> Result<(), &'static str> {
        loop {
            match self.conn.accept_uni(0)? {
                Some(id) => self.uni_streams.push(UniStream {
                    id,
                    kind: None,
                    buf: Vec::new(),
                    eof: false,
                }),
                None => break,
            }
        }
        let mut buf = [0u8; 4096];
        for idx in 0..self.uni_streams.len() {
            if self.uni_streams[idx].eof {
                continue;
            }
            loop {
                match self.conn.read_stream(self.uni_streams[idx].id, &mut buf, 0) {
                    Ok(0) => {
                        self.uni_streams[idx].eof = true;
                        if self.uni_streams[idx].kind == Some(0x00) {
                            return Err("H3 server closed the control stream");
                        }
                        break;
                    }
                    Ok(n) => {
                        let id = self.uni_streams[idx].id;
                        let _ = id;
                        let mut tmp = [0u8; 4096];
                        tmp[..n].copy_from_slice(&buf[..n]);
                        self.uni_streams[idx].buf.extend_from_slice(&tmp[..n]);
                    }
                    Err("QUIC read timeout") => break,
                    Err(e) => return Err(e),
                }
            }
            self.parse_uni(idx)?;
        }
        Ok(())
    }

    fn parse_uni(&mut self, idx: usize) -> Result<(), &'static str> {
        // Stream type first.
        if self.uni_streams[idx].kind.is_none() {
            let kind = match get_varint(&self.uni_streams[idx].buf, 0) {
                Ok((k, n)) => {
                    self.uni_streams[idx].buf.drain(..n);
                    Some(k)
                }
                Err(_) => None,
            };
            self.uni_streams[idx].kind = kind;
        }
        match self.uni_streams[idx].kind {
            Some(0x00) => self.parse_control(idx),
            // Push stream: push id then fields we never requested.
            Some(0x01) => Ok(()),
            // QPACK encoder/decoder: nothing can legally be sent with
            // a zero-capacity table; drain.
            Some(0x02) | Some(0x03) => Ok(()),
            Some(_) => Ok(()), // unknown stream types are ignored
            None => Ok(()),
        }
    }

    fn parse_control(&mut self, idx: usize) -> Result<(), &'static str> {
        loop {
            let parsed = {
                let buf = &self.uni_streams[idx].buf;
                let mut res = None;
                if let Ok((ftype, n)) = get_varint(buf, 0) {
                    if let Ok((len, m)) = get_varint(buf, n) {
                        let start = n + m;
                        if buf.len() >= start + len as usize {
                            res = Some((
                                ftype,
                                buf[start..start + len as usize].to_vec(),
                                start + len as usize,
                            ));
                        }
                    }
                }
                res
            };
            let Some((ftype, payload, consumed)) = parsed else {
                break;
            };
            self.uni_streams[idx].buf.drain(..consumed);
            {
                let mut hx = String::new();
                for b in payload.iter().take(48) { hx.push_str(&alloc::format!("{b:02x}")); }
                self.conn.trace_line(alloc::format!("h3 control frame 0x{ftype:x} len={} data={hx}", payload.len()));
            }
            match ftype {
                0x04 => {
                    if self.settings_received {
                        return Err("H3 duplicate SETTINGS frame");
                    }
                    self.settings_received = true;
                    let mut p = 0;
                    while p < payload.len() {
                        let (id, n) = get_varint(&payload, p)
                            .map_err(|_| "H3 settings id truncated")?;
                        p += n;
                        let (value, n) = get_varint(&payload, p)
                            .map_err(|_| "H3 settings value truncated")?;
                        p += n;
                        match id {
                            0x02..=0x05 => {
                                return Err("H3 reserved SETTINGS identifier")
                            }
                            0x06 => self.max_field_section = value,
                            _ => {}
                        }
                    }
                }
                0x07 => {
                    let (id, _) = get_varint(&payload, 0)?;
                    self.goaway = Some(id);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Issue a GET request and return the full response.
    pub fn get(&mut self, path: &str, timeout_ms: u64) -> Result<Response, &'static str> {
        self.request("GET", path, &[], timeout_ms)
    }

    /// Issue a request with an optional body.
    pub fn request(
        &mut self,
        method: &str,
        path: &str,
        body: &[u8],
        timeout_ms: u64,
    ) -> Result<Response, &'static str> {
        self.service()?;
        let id = self.conn.open_bi()?;
        if let Some(goaway) = self.goaway {
            if id >= goaway {
                return Err("H3 GOAWAY: request stream not accepted");
            }
        }
        let fields = qpack::encode_request(
            method,
            "https",
            &self.host,
            path,
            &[("user-agent", "purple-net/0.1")],
        );
        let mut bytes = Vec::new();
        put_frame(&mut bytes, 0x01, &fields);
        if !body.is_empty() {
            put_frame(&mut bytes, 0x00, body);
        }
        self.conn.write_stream(id, &bytes, true, timeout_ms)?;

        let mut response = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            match self.conn.read_stream(id, &mut buf, timeout_ms) {
                Ok(0) => break,
                Ok(n) => {
                    response.extend_from_slice(&buf[..n]);
                    if response.len() > MAX_RESPONSE {
                        return Err("H3 response too large");
                    }
                }
                Err(e) => return Err(e),
            }
        }
        self.service()?;
        parse_response(&response, self.max_field_section as usize)
    }

    /// Close the QUIC connection (application error 0).
    pub fn close(&mut self) -> Result<(), &'static str> {
        self.conn.close(0)
    }
}

fn parse_response(buf: &[u8], max_field_section: usize) -> Result<Response, &'static str> {
    let mut p = 0usize;
    let mut status: u16 = 0;
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut body: Vec<u8> = Vec::new();
    let mut saw_headers = false;
    while p < buf.len() {
        let (ftype, n) = get_varint(buf, p)?;
        p += n;
        let (len, n) = get_varint(buf, p)?;
        p += n;
        if len as usize > max_field_section && ftype == 0x01 {
            return Err("H3 field section exceeds SETTINGS limit");
        }
        let payload = buf
            .get(p..p + len as usize)
            .ok_or("H3 truncated frame")?;
        p += len as usize;
        match ftype {
            // DATA
            0x00 => body.extend_from_slice(payload),
            // HEADERS
            0x01 => {
                let sec = qpack::decode_field_section(payload)?;
                for (name, value) in sec.fields {
                    if name == ":status" {
                        status = value.parse().map_err(|_| "H3 bad :status")?;
                    } else if !name.starts_with(':') {
                        headers.push((name, value));
                    }
                }
                saw_headers = true;
            }
            // Unknown frames (including GREASE) are ignored (RFC 9114 §9).
            _ => {}
        }
    }
    if !saw_headers {
        return Err("H3 response without HEADERS");
    }
    Ok(Response {
        status,
        headers,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headers_and_data() {
        let mut buf = Vec::new();
        let fields = qpack::encode_request("GET", "https", "h", "/", &[]);
        put_frame(&mut buf, 0x01, &fields);
        put_frame(&mut buf, 0x00, b"hello");
        let r = parse_response(&buf, 1 << 20).unwrap();
        // encode_request has no :status; the response parser reports 0.
        assert_eq!(r.status, 0);
        assert_eq!(r.body, b"hello");
    }

    #[test]
    fn rejects_truncated_frame() {
        let mut buf = Vec::new();
        put_varint(&mut buf, 0x01);
        put_varint(&mut buf, 100); // declares 100 bytes, none follow
        assert!(parse_response(&buf, 1 << 20).is_err());
    }
}
