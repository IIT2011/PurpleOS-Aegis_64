//! Pure Rust HTTP/1.1 Client (RFC 9112) over Aegis64 TCP/IP

use super::{dns, tcp};

pub struct HttpUrl<'a> {
    pub host: &'a str,
    pub port: u16,
    pub path: &'a str,
}

pub fn parse_http_url(url: &str) -> Result<HttpUrl<'_>, &'static str> {
    let rest = if let Some(r) = url.strip_prefix("http://") {
        r
    } else if url.contains("://") {
        return Err("Only plain http:// URLs supported natively");
    } else {
        url
    };

    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if host_port.is_empty() {
        return Err("Missing hostname in URL");
    }
    let (host, port) = if let Some((h, p_str)) = host_port.split_once(':') {
        let port = p_str.parse::<u16>().map_err(|_| "Invalid HTTP TCP port")?;
        (h, port)
    } else {
        (host_port, 80)
    };
    if host.is_empty() {
        return Err("Empty HTTP hostname");
    }
    Ok(HttpUrl { host, port, path })
}

pub fn http_get(url: &str, out: &mut [u8]) -> Result<usize, &'static str> {
    let parsed = parse_http_url(url)?;
    let target_ip = match super::parse_ipv4(parsed.host) {
        Some(ip) => ip,
        None => dns::resolve_auto(parsed.host)?,
    };

    let mut req = [0u8; 512];
    let mut pos = 0usize;
    let mut push = |bytes: &[u8]| -> bool {
        if pos + bytes.len() > req.len() {
            return false;
        }
        req[pos..pos + bytes.len()].copy_from_slice(bytes);
        pos += bytes.len();
        true
    };

    if !push(b"GET ")
        || !push(parsed.path.as_bytes())
        || !push(b" HTTP/1.1\r\nHost: ")
        || !push(parsed.host.as_bytes())
        || !push(b"\r\nUser-Agent: PurpleOS-Aegis64/0.5\r\nConnection: close\r\n\r\n")
    {
        return Err("HTTP request buffer overflow");
    }

    tcp::tcp_exchange(target_ip, parsed.port, &req[..pos], out, 4000)
}
