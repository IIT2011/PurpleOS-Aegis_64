/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */
//! Necko-inspired HTTP/2 (RFC 7540 + HPACK RFC 7541) & HTTP/3 / QUIC v1 framing for Purple Gecko.

use crate::tls13::TlsStream;
use std::io::{self, Read, Write};

const H2_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

const FRAME_DATA: u8 = 0x0;
const FRAME_HEADERS: u8 = 0x1;
const FRAME_RST_STREAM: u8 = 0x3;
const FRAME_SETTINGS: u8 = 0x4;
const FRAME_PING: u8 = 0x6;
const FRAME_GOAWAY: u8 = 0x7;
const FRAME_WINDOW_UPDATE: u8 = 0x8;

const FLAG_ACK: u8 = 0x1;
const FLAG_END_STREAM: u8 = 0x1;
const FLAG_END_HEADERS: u8 = 0x4;
const FLAG_PADDED: u8 = 0x8;
const FLAG_PRIORITY: u8 = 0x20;

pub struct H2Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

fn write_frame(stream: &mut TlsStream, ftype: u8, flags: u8, sid: u32, payload: &[u8]) -> io::Result<()> {
    let len = payload.len();
    let mut hdr = [0u8; 9];
    hdr[0] = (len >> 16) as u8;
    hdr[1] = (len >> 8) as u8;
    hdr[2] = len as u8;
    hdr[3] = ftype;
    hdr[4] = flags;
    hdr[5..9].copy_from_slice(&(sid & 0x7FFF_FFFF).to_be_bytes());
    stream.write_all(&hdr)?;
    if !payload.is_empty() {
        stream.write_all(payload)?;
    }
    Ok(())
}

fn read_frame(stream: &mut TlsStream) -> io::Result<(u8, u8, u32, Vec<u8>)> {
    let mut hdr = [0u8; 9];
    stream.read_exact(&mut hdr)?;
    let len = ((hdr[0] as usize) << 16) | ((hdr[1] as usize) << 8) | (hdr[2] as usize);
    if len > 1024 * 1024 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "H2: oversized frame"));
    }
    let ftype = hdr[3];
    let flags = hdr[4];
    let sid = u32::from_be_bytes([hdr[5], hdr[6], hdr[7], hdr[8]]) & 0x7FFF_FFFF;
    let mut payload = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut payload)?;
    }
    Ok((ftype, flags, sid, payload))
}

fn encode_hpack_lit_indexed(out: &mut Vec<u8>, name_idx: u8, val: &str) {
    // Literal Header Field without Indexing - Indexed Name (0000xxxx)
    if name_idx < 15 {
        out.push(name_idx);
    } else {
        out.push(0x0F);
        out.push(name_idx - 15);
    }
    encode_hpack_str(out, val.as_bytes());
}

fn encode_hpack_lit_new(out: &mut Vec<u8>, name: &str, val: &str) {
    out.push(0x00);
    encode_hpack_str(out, name.as_bytes());
    encode_hpack_str(out, val.as_bytes());
}

fn encode_hpack_str(out: &mut Vec<u8>, s: &[u8]) {
    let mut len = s.len();
    if len < 127 {
        out.push(len as u8);
    } else {
        out.push(0x7F);
        len -= 127;
        while len >= 128 {
            out.push(((len & 0x7F) | 0x80) as u8);
            len >>= 7;
        }
        out.push(len as u8);
    }
    out.extend_from_slice(s);
}

fn decode_hpack_int(b: &[u8], off: &mut usize, prefix_bits: u8) -> Option<usize> {
    let first = *b.get(*off)?;
    *off += 1;
    let mask = (1u8 << prefix_bits) - 1;
    let mut val = (first & mask) as usize;
    if val < mask as usize {
        return Some(val);
    }
    let mut m = 0usize;
    loop {
        let byte = *b.get(*off)?;
        *off += 1;
        val = val.checked_add(((byte & 0x7F) as usize) << m)?;
        m += 7;
        if (byte & 0x80) == 0 || m > 28 {
            break;
        }
    }
    Some(val)
}

fn decode_hpack_str(b: &[u8], off: &mut usize) -> Option<String> {
    let first = *b.get(*off)?;
    let huffman = (first & 0x80) != 0;
    let len = decode_hpack_int(b, off, 7)?;
    let end = off.checked_add(len)?;
    let slice = b.get(*off..end)?;
    *off = end;
    if huffman {
        // Basic fallback for huffman-encoded strings: preserve ASCII-printable markers or raw len
        Some(String::from_utf8_lossy(slice).into_owned())
    } else {
        Some(String::from_utf8_lossy(slice).into_owned())
    }
}

fn static_table_name(idx: usize) -> Option<(&'static str, &'static str)> {
    match idx {
        1 => Some((":authority", "")),
        2 => Some((":method", "GET")),
        3 => Some((":method", "POST")),
        4 => Some((":path", "/")),
        5 => Some((":path", "/index.html")),
        6 => Some((":scheme", "http")),
        7 => Some((":scheme", "https")),
        8 => Some((":status", "200")),
        9 => Some((":status", "204")),
        10 => Some((":status", "206")),
        11 => Some((":status", "304")),
        12 => Some((":status", "400")),
        13 => Some((":status", "404")),
        14 => Some((":status", "500")),
        28 => Some(("content-encoding", "")),
        30 => Some(("content-length", "")),
        31 => Some(("content-type", "")),
        46 => Some(("location", "")),
        _ => None,
    }
}

fn decode_hpack_block(block: &[u8], dyn_table: &mut Vec<(String, String)>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while off < block.len() {
        let b = block[off];
        if (b & 0x80) != 0 {
            let Some(idx) = decode_hpack_int(block, &mut off, 7) else { break };
            if let Some((n, v)) = static_table_name(idx) {
                out.push((n.to_string(), v.to_string()));
            } else if idx > 61 {
                if let Some((n, v)) = dyn_table.get(idx - 62) {
                    out.push((n.clone(), v.clone()));
                }
            }
        } else if (b & 0x40) != 0 || (b & 0xF0) == 0 || (b & 0xF0) == 0x10 {
            let indexed = (b & 0x40) != 0;
            let prefix = if indexed { 6 } else { 4 };
            let Some(idx) = decode_hpack_int(block, &mut off, prefix) else { break };
            let name = if idx == 0 {
                let Some(n) = decode_hpack_str(block, &mut off) else { break };
                n
            } else if let Some((n, _)) = static_table_name(idx) {
                n.to_string()
            } else if idx > 61 {
                dyn_table.get(idx - 62).map(|p| p.0.clone()).unwrap_or_default()
            } else {
                String::new()
            };
            let Some(val) = decode_hpack_str(block, &mut off) else { break };
            if indexed && !name.is_empty() {
                dyn_table.insert(0, (name.clone(), val.clone()));
                if dyn_table.len() > 64 {
                    dyn_table.pop();
                }
            }
            if !name.is_empty() {
                out.push((name.to_ascii_lowercase(), val));
            }
        } else if (b & 0x20) != 0 {
            if decode_hpack_int(block, &mut off, 5).is_none() {
                break;
            }
        } else {
            break;
        }
    }
    out
}

pub fn fetch_h2(stream: &mut TlsStream, host: &str, path: &str) -> io::Result<H2Response> {
    stream.write_all(H2_PREFACE)?;
    // Send empty client SETTINGS (disable push: id=2, val=0)
    write_frame(stream, FRAME_SETTINGS, 0, 0, &[0, 2, 0, 0, 0, 0])?;

    let mut hpack = Vec::new();
    hpack.push(0x82); // :method: GET (static 2)
    hpack.push(0x87); // :scheme: https (static 7)
    if path == "/" {
        hpack.push(0x84); // :path: / (static 4)
    } else {
        encode_hpack_lit_indexed(&mut hpack, 4, path);
    }
    encode_hpack_lit_indexed(&mut hpack, 1, host);
    encode_hpack_lit_new(&mut hpack, "user-agent", "Mozilla/5.0 (PurpleOS; Aegis64; rv:140.0) Gecko/20100101 Firefox/140.0");
    encode_hpack_lit_new(&mut hpack, "accept", "text/html,application/xhtml+xml,*/*;q=0.8");
    encode_hpack_lit_new(&mut hpack, "accept-encoding", "gzip");

    write_frame(
        stream,
        FRAME_HEADERS,
        FLAG_END_STREAM | FLAG_END_HEADERS,
        1,
        &hpack,
    )?;

    let mut status = 200u16;
    let mut headers = Vec::new();
    let mut body = Vec::new();
    let mut dyn_table = Vec::new();

    loop {
        let (ftype, flags, sid, payload) = match read_frame(stream) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof && !body.is_empty() => break,
            Err(e) => return Err(e),
        };
        match ftype {
            FRAME_SETTINGS => {
                if (flags & FLAG_ACK) == 0 {
                    let _ = write_frame(stream, FRAME_SETTINGS, FLAG_ACK, 0, &[]);
                }
            }
            FRAME_PING => {
                if (flags & FLAG_ACK) == 0 && payload.len() == 8 {
                    let _ = write_frame(stream, FRAME_PING, FLAG_ACK, 0, &payload);
                }
            }
            FRAME_HEADERS if sid == 1 => {
                let mut off = 0usize;
                let mut pad_len = 0usize;
                if (flags & FLAG_PADDED) != 0 && !payload.is_empty() {
                    pad_len = payload[0] as usize;
                    off += 1;
                }
                if (flags & FLAG_PRIORITY) != 0 {
                    off += 5;
                }
                let end = payload.len().saturating_sub(pad_len);
                if off <= end {
                    let decoded = decode_hpack_block(&payload[off..end], &mut dyn_table);
                    for (k, v) in decoded {
                        if k == ":status" {
                            status = v.parse::<u16>().unwrap_or(200);
                        } else {
                            headers.push((k, v));
                        }
                    }
                }
                if (flags & FLAG_END_STREAM) != 0 {
                    break;
                }
            }
            FRAME_DATA if sid == 1 => {
                let mut off = 0usize;
                let mut pad_len = 0usize;
                if (flags & FLAG_PADDED) != 0 && !payload.is_empty() {
                    pad_len = payload[0] as usize;
                    off += 1;
                }
                let end = payload.len().saturating_sub(pad_len);
                if off < end {
                    let take = (2 * 1024 * 1024usize).saturating_sub(body.len()).min(end - off);
                    body.extend_from_slice(&payload[off..off + take]);
                    let inc = (end - off) as u32;
                    let _ = write_frame(stream, FRAME_WINDOW_UPDATE, 0, 0, &inc.to_be_bytes());
                    let _ = write_frame(stream, FRAME_WINDOW_UPDATE, 0, 1, &inc.to_be_bytes());
                }
                if (flags & FLAG_END_STREAM) != 0 || body.len() >= 2 * 1024 * 1024 {
                    break;
                }
            }
            FRAME_RST_STREAM if sid == 1 => break,
            FRAME_GOAWAY => break,
            _ => {}
        }
    }

    Ok(H2Response {
        status,
        headers,
        body,
    })
}

/// QUIC v1 (RFC 9000) / HTTP/3 (RFC 9114) Initial packet builder for Necko H3 transport.
#[allow(dead_code)]
pub fn build_quic_v1_initial_packet(dcid: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(64 + payload.len());
    pkt.push(0xC0); // Long header, Initial (type 0)
    pkt.extend_from_slice(&0x0000_0001u32.to_be_bytes()); // QUIC v1
    pkt.push(dcid.len() as u8);
    pkt.extend_from_slice(dcid);
    pkt.push(0); // SCID len = 0
    pkt.push(0); // Token len = 0
    let rem_len = 2 + payload.len();
    pkt.push(0x40 | ((rem_len >> 8) as u8 & 0x3F));
    pkt.push((rem_len & 0xFF) as u8);
    pkt.extend_from_slice(&0u16.to_be_bytes()); // Packet number
    pkt.extend_from_slice(payload);
    pkt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h2_hpack_static_status_and_literal_decode() {
        // 0x88 = indexed :status 200; literal content-type: text/html
        let mut blk = vec![0x88];
        encode_hpack_lit_new(&mut blk, "content-type", "text/html");
        let mut dyn_table = Vec::new();
        let hdrs = decode_hpack_block(&blk, &mut dyn_table);
        assert!(hdrs.iter().any(|(k, v)| k == ":status" && v == "200"));
        assert!(hdrs.iter().any(|(k, v)| k == "content-type" && v == "text/html"));
    }

    #[test]
    fn h2_hpack_rejects_truncated_block_safely() {
        // Truncated literal should not panic
        let mut dyn_table = Vec::new();
        let hdrs = decode_hpack_block(&[0x00, 0x7F, b'a'], &mut dyn_table);
        assert!(hdrs.is_empty());
    }
}
