//! HTTP/1.1 client (bounded parsing, no hidden retries).

use alloc::string::String;
use alloc::vec::Vec;

use crate::transport::Transport;

pub const MAX_HEADERS: usize = 64 * 1024;

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn has_ctl(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7F)
}

/// Build a GET request (host + optional port, path).
///
/// Returns an empty vector when `host`, `path` or `accept` contains a
/// control character (CR/LF injection guard); callers must treat an
/// empty request as a rejected input.
pub fn build_get(host: &str, port: u16, path: &str, accept: &str) -> Vec<u8> {
    if has_ctl(host) || has_ctl(path) || has_ctl(accept) {
        return Vec::new();
    }
    let mut req = String::new();
    req.push_str("GET ");
    req.push_str(path);
    req.push_str(" HTTP/1.1\r\nHost: ");
    req.push_str(host);
    if port != 80 && port != 443 {
        req.push(':');
        req.push_str(&alloc::format!("{port}"));
    }
    req.push_str("\r\nUser-Agent: PurpleOS-purple-net/0.1\r\nAccept: ");
    req.push_str(accept);
    req.push_str("\r\nConnection: close\r\n\r\n");
    req.into_bytes()
}

/// Read a full HTTP/1.1 response from `stream` (bounded).
pub fn read_response(stream: &mut dyn Transport, max_body: usize) -> Result<Response, &'static str> {
    let mut raw: Vec<u8> = Vec::new();
    let mut byte = [0u8; 1];
    while !raw.ends_with(b"\r\n\r\n") {
        if raw.len() > MAX_HEADERS {
            return Err("HTTP response headers too large");
        }
        let n = stream.read(&mut byte)?;
        if n == 0 {
            return Err("HTTP peer closed during headers");
        }
        raw.push(byte[0]);
    }
    let headers_text = core::str::from_utf8(&raw).map_err(|_| "invalid HTTP headers encoding")?;
    let mut lines = headers_text.lines();
    let status_line = lines.next().ok_or("missing HTTP status line")?;
    let mut parts = status_line.split_whitespace();
    let _version = parts.next().ok_or("malformed status line")?;
    let status: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or("malformed HTTP status code")?;
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').ok_or("malformed HTTP header")?;
        headers.push((String::from(name.trim()), String::from(value.trim())));
    }
    let content_length: Option<usize> = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok());
    let chunked = headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked")
    });
    let mut body: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];
    if chunked {
        loop {
            let size = read_line(stream)?;
            let size_text = core::str::from_utf8(&size).map_err(|_| "bad chunk size")?;
            let hex = size_text.split(';').next().unwrap_or("").trim();
            let mut remaining = usize::from_str_radix(hex, 16).map_err(|_| "bad chunk size")?;
            if remaining == 0 {
                // trailers until blank line
                loop {
                    let trailer = read_line(stream)?;
                    if trailer.is_empty() {
                        break;
                    }
                }
                break;
            }
            while remaining > 0 {
                let want = remaining.min(buf.len());
                let n = stream.read(&mut buf[..want])?;
                if n == 0 {
                    return Err("HTTP chunked body truncated");
                }
                body.extend_from_slice(&buf[..n]);
                if body.len() > max_body {
                    return Err("HTTP body exceeds limit");
                }
                remaining -= n;
            }
            let _crlf = read_line(stream)?;
        }
    } else if let Some(cl) = content_length {
        if cl > max_body {
            return Err("HTTP body exceeds limit");
        }
        while body.len() < cl {
            // Never read past the declared body: an over-read would
            // consume the next response and bypass the max_body check
            // until after the bytes were already buffered.
            let want = (cl - body.len()).min(buf.len());
            let n = stream.read(&mut buf[..want])?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&buf[..n]);
        }
        if body.len() != cl {
            return Err("HTTP body truncated");
        }
    } else {
        loop {
            let n = stream.read(&mut buf)?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&buf[..n]);
            if body.len() > max_body {
                return Err("HTTP body exceeds limit");
            }
        }
    }
    Ok(Response { status, headers, body })
}

fn read_line(stream: &mut dyn Transport) -> Result<Vec<u8>, &'static str> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = stream.read(&mut byte)?;
        if n == 0 {
            return Err("HTTP peer closed mid-line");
        }
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        if line.len() > 8192 {
            return Err("HTTP line too long");
        }
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Ok(line)
}
