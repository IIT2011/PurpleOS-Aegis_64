//! WebSocket (RFC 6455) client: `ws://` over any transport and
//! `wss://` by layering over the TLS client.
//!
//! Bounded by design: messages are capped by the caller, control
//! frames are handled internally (ping -> pong), and fragmentation is
//! rejected rather than buffered without limit.

use alloc::string::String;
use alloc::vec::Vec;

use crate::transport::Transport;

pub const OP_CONTINUATION: u8 = 0x0;
pub const OP_TEXT: u8 = 0x1;
pub const OP_BINARY: u8 = 0x2;
pub const OP_CLOSE: u8 = 0x8;
pub const OP_PING: u8 = 0x9;
pub const OP_PONG: u8 = 0xA;

pub const MAX_CONTROL_FRAME: usize = 125;

/// Build the HTTP/1.1 Upgrade request (RFC 6455 §4.1).
pub fn handshake_request(host: &str, port: u16, path: &str, key_b64: &str) -> Vec<u8> {
    let mut req = String::new();
    req.push_str("GET ");
    req.push_str(path);
    req.push_str(" HTTP/1.1\r\nHost: ");
    req.push_str(host);
    if port != 80 && port != 443 {
        req.push(':');
        req.push_str(&alloc::format!("{port}"));
    }
    req.push_str("\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: ");
    req.push_str(key_b64);
    req.push_str("\r\nSec-WebSocket-Version: 13\r\nUser-Agent: PurpleOS-purple-net/0.1\r\n\r\n");
    req.into_bytes()
}

/// Validate the 101 response: status, Upgrade/Connection headers, and
/// the Sec-WebSocket-Accept value derived from our key.
pub fn validate_handshake_response(
    response_headers: &str,
    expected_accept_b64: &str,
) -> Result<(), &'static str> {
    let mut lines = response_headers.lines();
    let status = lines.next().ok_or("empty handshake response")?;
    if !status.starts_with("HTTP/1.1 101") {
        return Err("websocket handshake was not 101 Switching Protocols");
    }
    let mut upgrade = false;
    let mut connection = false;
    let mut accept_ok = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("upgrade") && value.eq_ignore_ascii_case("websocket") {
            upgrade = true;
        }
        if name.eq_ignore_ascii_case("connection")
            && value.to_ascii_lowercase().contains("upgrade")
        {
            connection = true;
        }
        if name.eq_ignore_ascii_case("sec-websocket-accept") && value == expected_accept_b64 {
            accept_ok = true;
        }
    }
    if !upgrade || !connection {
        return Err("websocket handshake missing Upgrade/Connection");
    }
    if !accept_ok {
        return Err("websocket Sec-WebSocket-Accept mismatch");
    }
    Ok(())
}

/// Client-to-server frames must be masked (RFC 6455 §5.3).
pub fn encode_frame(opcode: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x80 | opcode); // FIN + opcode
    let len = payload.len();
    if len < 126 {
        out.push(0x80 | len as u8);
    } else if len <= 0xFFFF {
        out.push(0x80 | 126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(0x80 | 127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    out.extend_from_slice(&mask);
    for (i, b) in payload.iter().enumerate() {
        out.push(b ^ mask[i % 4]);
    }
    out
}

pub struct Frame {
    pub opcode: u8,
    pub fin: bool,
    pub payload: Vec<u8>,
}

/// Decode one server frame (server frames must be unmasked; a masked
/// server frame is a protocol error per RFC 6455).
pub fn decode_frame(stream: &mut dyn Transport, max_payload: usize) -> Result<Frame, &'static str> {
    let mut hdr = [0u8; 2];
    read_exact(stream, &mut hdr)?;
    let fin = hdr[0] & 0x80 != 0;
    let rsv = hdr[0] & 0x70;
    if rsv != 0 {
        return Err("websocket RSV bits set without extension");
    }
    let opcode = hdr[0] & 0x0F;
    let masked = hdr[1] & 0x80 != 0;
    if masked {
        return Err("server frame must not be masked");
    }
    let short_len = (hdr[1] & 0x7F) as usize;
    let len = match short_len {
        126 => {
            let mut b = [0u8; 2];
            read_exact(stream, &mut b)?;
            u16::from_be_bytes(b) as usize
        }
        127 => {
            let mut b = [0u8; 8];
            read_exact(stream, &mut b)?;
            let v = u64::from_be_bytes(b);
            if v > usize::MAX as u64 {
                return Err("websocket payload length overflow");
            }
            v as usize
        }
        n => n,
    };
    let is_control = opcode & 0x8 != 0;
    if is_control {
        if !fin {
            return Err("fragmented control frame");
        }
        if len > MAX_CONTROL_FRAME {
            return Err("control frame too large");
        }
    }
    if len > max_payload {
        return Err("websocket frame exceeds limit");
    }
    let mut payload = alloc::vec![0u8; len];
    if len > 0 {
        read_exact(stream, &mut payload)?;
    }
    Ok(Frame { opcode, fin, payload })
}

fn read_exact(stream: &mut dyn Transport, out: &mut [u8]) -> Result<(), &'static str> {
    let mut filled = 0;
    while filled < out.len() {
        let n = stream.read(&mut out[filled..])?;
        if n == 0 {
            return Err("websocket peer closed");
        }
        filled += n;
    }
    Ok(())
}

/// Send a text message and wait for the echo/text reply, transparently
/// answering pings. Bounded by `max_payload`.
pub fn text_roundtrip(
    stream: &mut dyn Transport,
    message: &[u8],
    mask: [u8; 4],
    max_payload: usize,
) -> Result<Vec<u8>, &'static str> {
    let frame = encode_frame(OP_TEXT, message, mask);
    stream.write_all(&frame)?;
    loop {
        let reply = decode_frame(stream, max_payload)?;
        match reply.opcode {
            OP_TEXT | OP_BINARY => return Ok(reply.payload),
            OP_PING => {
                let pong = encode_frame(OP_PONG, &reply.payload, mask);
                stream.write_all(&pong)?;
            }
            OP_PONG => continue,
            OP_CLOSE => return Err("websocket closed by peer"),
            OP_CONTINUATION => return Err("unexpected continuation frame"),
            _ => return Err("unknown websocket opcode"),
        }
    }
}
