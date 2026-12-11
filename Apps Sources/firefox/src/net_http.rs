/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */
//! Userspace HTTP/1.1 client over `x86_64-aegis64` `std::net::TcpStream`, `url`, `flate2`, and `encoding_rs`.

use crate::nserror::{
    nsresult, NS_ERROR_CONNECTION_REFUSED, NS_ERROR_FAILURE, NS_ERROR_INVALID_ARG,
    NS_ERROR_UNKNOWN_HOST, NS_OK,
};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};

pub struct HttpResponse {
    pub status: nsresult,
    pub peer_ip: [u8; 4],
    pub http_status: u16,
    pub final_url: String,
    pub body_utf8: String,
    pub raw_bytes: usize,
    pub was_gzip: bool,
    pub headers: Vec<(String, String)>,
}

impl HttpResponse {
    pub fn err(status: nsresult, url: &str) -> Self {
        Self {
            status,
            peer_ip: [0; 4],
            http_status: 0,
            final_url: url.to_string(),
            body_utf8: String::new(),
            raw_bytes: 0,
            was_gzip: false,
            headers: Vec::new(),
        }
    }
}

enum Transport {
    Plain(TcpStream),
    Tls(crate::tls13::TlsStream),
}

impl Read for Transport {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Transport::Plain(s) => s.read(buf),
            Transport::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Transport {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Transport::Plain(s) => s.write(buf),
            Transport::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Transport::Plain(s) => s.flush(),
            Transport::Tls(s) => s.flush(),
        }
    }
}

pub fn http_get_url(initial_url: &str) -> HttpResponse {
    http_get_url_with_opts(initial_url, None, None)
}

pub fn http_get_url_with_opts(
    initial_url: &str,
    cookie_hdr: Option<&str>,
    if_none_match: Option<&str>,
) -> HttpResponse {
    let mut current_url = initial_url.to_string();
    for _ in 0..4 {
        let parsed = match url::Url::parse(&current_url) {
            Ok(u) => u,
            Err(_) => return HttpResponse::err(NS_ERROR_INVALID_ARG, &current_url),
        };
        let is_https = parsed.scheme() == "https";
        if parsed.scheme() != "http" && !is_https {
            return HttpResponse::err(NS_ERROR_INVALID_ARG, &current_url);
        }
        let Some(host) = parsed.host_str() else {
            return HttpResponse::err(NS_ERROR_INVALID_ARG, &current_url);
        };
        let port = parsed.port_or_known_default().unwrap_or(80);
        let mut path = parsed.path().to_string();
        if path.is_empty() {
            path.push('/');
        }
        if let Some(q) = parsed.query() {
            path.push('?');
            path.push_str(q);
        }

        let resolved = match (host, port).to_socket_addrs() {
            Ok(mut it) => match it.next() {
                Some(addr) => addr,
                None => return HttpResponse::err(NS_ERROR_UNKNOWN_HOST, &current_url),
            },
            Err(_) => return HttpResponse::err(NS_ERROR_UNKNOWN_HOST, &current_url),
        };
        let peer_ip = match resolved {
            SocketAddr::V4(v4) => v4.ip().octets(),
            SocketAddr::V6(_) => [0; 4],
        };

        let tcp = match TcpStream::connect(resolved) {
            Ok(s) => s,
            Err(_) => {
                let mut r = HttpResponse::err(NS_ERROR_CONNECTION_REFUSED, &current_url);
                r.peer_ip = peer_ip;
                return r;
            }
        };
        let host_header = if (is_https && port != 443) || (!is_https && port != 80) {
            format!("{}:{}", host, port)
        } else {
            host.to_string()
        };

        let mut stream = if is_https {
            match crate::tls13::TlsStream::connect(tcp, host) {
                Ok(mut ts) => {
                    if ts.alpn.as_deref() == Some("h2") {
                        match crate::necko_h2::fetch_h2(&mut ts, &host_header, &path) {
                            Ok(h2) => {
                                if matches!(h2.status, 301 | 302 | 307 | 308) {
                                    if let Some((_, loc)) = h2.headers.iter().find(|(k, _)| k == "location") {
                                        if let Ok(next) = parsed.join(loc.trim()) {
                                            if next.scheme() == "http" || next.scheme() == "https" {
                                                current_url = next.to_string();
                                                continue;
                                            }
                                        }
                                    }
                                }
                                let was_gzip = h2.headers.iter().any(|(k, v)| {
                                    k == "content-encoding" && v.to_ascii_lowercase().contains("gzip")
                                });
                                let gunzipped;
                                let final_bytes = if was_gzip {
                                    let mut dec = flate2::read::GzDecoder::new(&h2.body[..]);
                                    let mut out = Vec::new();
                                    let mut zbuf = [0u8; 4096];
                                    let mut gz_err = false;
                                    loop {
                                        match dec.read(&mut zbuf) {
                                            Ok(0) => break,
                                            Ok(n) => {
                                                if out.len() + n > 4 * 1024 * 1024 {
                                                    gz_err = true;
                                                    break;
                                                }
                                                out.extend_from_slice(&zbuf[..n]);
                                            }
                                            Err(_) => {
                                                gz_err = true;
                                                break;
                                            }
                                        }
                                    }
                                    if gz_err {
                                        let mut r = HttpResponse::err(NS_ERROR_FAILURE, &current_url);
                                        r.peer_ip = peer_ip;
                                        return r;
                                    }
                                    gunzipped = out;
                                    &gunzipped[..]
                                } else {
                                    &h2.body[..]
                                };
                                let ct = h2.headers.iter().find(|(k, _)| k == "content-type").map(|(_, v)| v.as_str()).unwrap_or("");
                                let charset = find_charset(ct);
                                let enc = encoding_rs::Encoding::for_label(charset.as_bytes()).unwrap_or(encoding_rs::UTF_8);
                                let (decoded, _, _) = enc.decode(final_bytes);
                                return HttpResponse {
                                    status: NS_OK,
                                    http_status: h2.status,
                                    final_url: current_url,
                                    peer_ip,
                                    body_utf8: decoded.into_owned(),
                                    raw_bytes: h2.body.len(),
                                    was_gzip,
                                    headers: h2.headers,
                                };
                            }
                            Err(_) => {
                                let mut r = HttpResponse::err(NS_ERROR_FAILURE, &current_url);
                                r.peer_ip = peer_ip;
                                return r;
                            }
                        }
                    }
                    Transport::Tls(ts)
                }
                Err(_) => {
                    let mut r = HttpResponse::err(NS_ERROR_FAILURE, &current_url);
                    r.peer_ip = peer_ip;
                    return r;
                }
            }
        } else {
            Transport::Plain(tcp)
        };
        let mut extra_hdrs = String::new();
        if let Some(c) = cookie_hdr {
            if !c.is_empty() {
                extra_hdrs.push_str(&format!("Cookie: {}\r\n", c));
            }
        }
        if let Some(etag) = if_none_match {
            if !etag.is_empty() {
                extra_hdrs.push_str(&format!("If-None-Match: {}\r\n", etag));
            }
        }
        let req = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Mozilla/5.0 (PurpleOS; Aegis64; rv:140.0) Gecko/20100101 Firefox/140.0\r\nAccept: text/html,application/xhtml+xml,*/*;q=0.8\r\nAccept-Encoding: gzip\r\n{}Connection: close\r\n\r\n",
            path, host_header, extra_hdrs
        );
        if stream.write_all(req.as_bytes()).is_err() {
            let mut r = HttpResponse::err(NS_ERROR_FAILURE, &current_url);
            r.peer_ip = peer_ip;
            return r;
        }

        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        let mut expected_total: Option<usize> = None;
        let mut read_failed = false;
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    raw.extend_from_slice(&buf[..n]);
                    if expected_total.is_none() {
                        if let Some(hdr_end) = find_header_end(&raw) {
                            let hdr_str = String::from_utf8_lossy(&raw[..hdr_end]);
                            let is_chunked = find_header_value(&hdr_str, "transfer-encoding")
                                .map(|v| v.to_ascii_lowercase().contains("chunked"))
                                .unwrap_or(false);
                            if !is_chunked {
                                if let Some(cl) = find_header_value(&hdr_str, "content-length")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                                {
                                    expected_total = hdr_end.checked_add(cl);
                                }
                            }
                        }
                    }
                    if let Some(target) = expected_total {
                        if raw.len() >= target {
                            break;
                        }
                    }
                    if raw.len() >= 2 * 1024 * 1024 {
                        break;
                    }
                }
                Err(_) => {
                    read_failed = true;
                    break;
                }
            }
        }
        if raw.is_empty() || (read_failed && find_header_end(&raw).is_none()) {
            let mut r = HttpResponse::err(NS_ERROR_FAILURE, &current_url);
            r.peer_ip = peer_ip;
            return r;
        }

        let Some(hdr_end) = find_header_end(&raw) else {
            let mut r = HttpResponse::err(NS_ERROR_FAILURE, &current_url);
            r.peer_ip = peer_ip;
            r.raw_bytes = raw.len();
            return r;
        };

        let headers_str = String::from_utf8_lossy(&raw[..hdr_end]);
        let http_status = parse_http_status(&headers_str);
        if matches!(http_status, 301 | 302 | 307 | 308) {
            if let Some(loc) = find_header_value(&headers_str, "location") {
                if let Ok(next) = parsed.join(loc.trim()) {
                    if next.scheme() == "http" || next.scheme() == "https" {
                        current_url = next.to_string();
                        continue;
                    }
                }
            }
        }

        let mut body = &raw[hdr_end..];
        let dechunked;
        if find_header_value(&headers_str, "transfer-encoding")
            .map(|v| v.to_ascii_lowercase().contains("chunked"))
            .unwrap_or(false)
        {
            dechunked = decode_chunked(body);
            body = &dechunked;
        }

        let was_gzip = find_header_value(&headers_str, "content-encoding")
            .map(|v| v.to_ascii_lowercase().contains("gzip"))
            .unwrap_or(false);
        let gunzipped;
        let final_bytes = if was_gzip {
            let mut dec = flate2::read::GzDecoder::new(body);
            let mut out = Vec::new();
            let mut zbuf = [0u8; 4096];
            loop {
                match dec.read(&mut zbuf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if out.len() + n > 4 * 1024 * 1024 {
                            let mut r = HttpResponse::err(NS_ERROR_FAILURE, &current_url);
                            r.peer_ip = peer_ip;
                            return r;
                        }
                        out.extend_from_slice(&zbuf[..n]);
                    }
                    Err(_) => {
                        let mut r = HttpResponse::err(NS_ERROR_FAILURE, &current_url);
                        r.peer_ip = peer_ip;
                        return r;
                    }
                }
            }
            gunzipped = out;
            &gunzipped[..]
        } else {
            body
        };

        let charset = find_charset(&headers_str);
        let enc = encoding_rs::Encoding::for_label(charset.as_bytes()).unwrap_or(encoding_rs::UTF_8);
        let (decoded, _, _) = enc.decode(final_bytes);

        let mut parsed_headers = Vec::new();
        for line in headers_str.lines().skip(1) {
            if let Some((k, v)) = line.split_once(':') {
                parsed_headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
            }
        }

        return HttpResponse {
            status: NS_OK,
            peer_ip,
            http_status,
            final_url: current_url,
            body_utf8: decoded.into_owned(),
            raw_bytes: raw.len(),
            was_gzip,
            headers: parsed_headers,
        };
    }

    HttpResponse::err(NS_ERROR_FAILURE, &current_url)
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
}

fn parse_http_status(headers: &str) -> u16 {
    let first = headers.lines().next().unwrap_or("");
    first
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0)
}

fn find_header_value<'a>(headers: &'a str, name: &str) -> Option<&'a str> {
    for line in headers.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case(name) {
                return Some(v.trim());
            }
        }
    }
    None
}

fn find_charset(headers: &str) -> &str {
    if let Some(ct) = find_header_value(headers, "content-type") {
        for part in ct.split(';') {
            let p = part.trim();
            if let Some(cs) = p.strip_prefix("charset=").or_else(|| p.strip_prefix("CHARSET=")) {
                return cs.trim().trim_matches('"');
            }
        }
    }
    "utf-8"
}

fn decode_chunked(mut src: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let Some(crlf) = src.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let len_str = core::str::from_utf8(&src[..crlf])
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let Ok(chunk_len) = usize::from_str_radix(len_str, 16) else {
            break;
        };
        src = &src[crlf + 2..];
        if chunk_len == 0 || src.len() < chunk_len {
            break;
        }
        out.extend_from_slice(&src[..chunk_len]);
        src = &src[chunk_len..];
        if src.starts_with(b"\r\n") {
            src = &src[2..];
        }
    }
    out
}
