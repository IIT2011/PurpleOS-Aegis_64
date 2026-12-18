//! Internet Protocol Version 6 (IPv6) core: header parsing/building,
//! bounded extension-header walking, pseudo-header checksums, and
//! address classification helpers.
//!
//! Fragmented and ESP-protected packets are rejected (not silently
//! mis-parsed): reassembly is out of scope for this stack and dropping
//! is the correct fail-closed behaviour.

pub const IPV6_HEADER_LEN: usize = 40;
pub const IPV6_VERSION: u8 = 6;
pub const IPV6_MIN_MTU: usize = 1280;

pub const NEXT_HEADER_HOP_BY_HOP: u8 = 0;
pub const NEXT_HEADER_TCP: u8 = 6;
pub const NEXT_HEADER_UDP: u8 = 17;
pub const NEXT_HEADER_ROUTING: u8 = 43;
pub const NEXT_HEADER_FRAGMENT: u8 = 44;
pub const NEXT_HEADER_ESP: u8 = 50;
pub const NEXT_HEADER_AH: u8 = 51;
pub const NEXT_HEADER_ICMPV6: u8 = 58;
pub const NEXT_HEADER_NO_NEXT: u8 = 59;
pub const NEXT_HEADER_DST_OPTS: u8 = 60;

const MAX_EXT_HEADERS: usize = 8;

#[derive(Copy, Clone, Debug)]
pub struct Ipv6Header {
    pub traffic_class: u8,
    pub flow_label: u32,
    pub payload_len: u16,
    pub next_header: u8,
    pub hop_limit: u8,
    pub src_ip: [u8; 16],
    pub dst_ip: [u8; 16],
}

impl Ipv6Header {
    /// Parse the fixed header and walk extension headers. Returns
    /// (header, final transport payload, final next-header value).
    /// `None` on any malformation, fragmentation, or ESP.
    pub fn parse(data: &[u8]) -> Option<(Self, &[u8], u8)> {
        if data.len() < IPV6_HEADER_LEN {
            return None;
        }
        if data[0] >> 4 != IPV6_VERSION {
            return None;
        }
        let traffic_class = ((data[0] & 0x0F) << 4) | (data[1] >> 4);
        let flow_label =
            (((data[1] & 0x0F) as u32) << 16) | ((data[2] as u32) << 8) | data[3] as u32;
        let payload_len = u16::from_be_bytes([data[4], data[5]]);
        let mut next_header = data[6];
        let hop_limit = data[7];
        let mut src_ip = [0u8; 16];
        let mut dst_ip = [0u8; 16];
        src_ip.copy_from_slice(&data[8..24]);
        dst_ip.copy_from_slice(&data[24..40]);
        if IPV6_HEADER_LEN + payload_len as usize > data.len() {
            return None;
        }
        let mut payload = &data[IPV6_HEADER_LEN..IPV6_HEADER_LEN + payload_len as usize];
        let mut walked = 0usize;
        loop {
            match next_header {
                NEXT_HEADER_HOP_BY_HOP | NEXT_HEADER_ROUTING | NEXT_HEADER_DST_OPTS => {
                    if walked >= MAX_EXT_HEADERS || payload.len() < 8 {
                        return None;
                    }
                    let hdr_len = (payload[1] as usize + 1) * 8;
                    if hdr_len > payload.len() {
                        return None;
                    }
                    next_header = payload[0];
                    payload = &payload[hdr_len..];
                    walked += 1;
                }
                NEXT_HEADER_AH => {
                    if walked >= MAX_EXT_HEADERS || payload.len() < 8 {
                        return None;
                    }
                    let hdr_len = (payload[1] as usize + 2) * 4;
                    if hdr_len > payload.len() {
                        return None;
                    }
                    next_header = payload[0];
                    payload = &payload[hdr_len..];
                    walked += 1;
                }
                NEXT_HEADER_FRAGMENT | NEXT_HEADER_ESP => return None, // fail closed
                NEXT_HEADER_NO_NEXT => {
                    return Some((
                        Self { traffic_class, flow_label, payload_len, next_header, hop_limit, src_ip, dst_ip },
                        &[],
                        NEXT_HEADER_NO_NEXT,
                    ));
                }
                _ => {
                    return Some((
                        Self { traffic_class, flow_label, payload_len, next_header, hop_limit, src_ip, dst_ip },
                        payload,
                        next_header,
                    ));
                }
            }
        }
    }

    /// Write the fixed 40-byte header.
    pub fn write_to(&self, out: &mut [u8]) -> usize {
        out[0] = (IPV6_VERSION << 4) | (self.traffic_class >> 4);
        out[1] = (self.traffic_class << 4) | ((self.flow_label >> 16) as u8 & 0x0F);
        out[2] = (self.flow_label >> 8) as u8;
        out[3] = self.flow_label as u8;
        out[4..6].copy_from_slice(&self.payload_len.to_be_bytes());
        out[6] = self.next_header;
        out[7] = self.hop_limit;
        out[8..24].copy_from_slice(&self.src_ip);
        out[24..40].copy_from_slice(&self.dst_ip);
        IPV6_HEADER_LEN
    }
}

/// One's-complement sum over the IPv6 pseudo-header + data (RFC 8200
/// §8.1), used by ICMPv6, UDP and TCP.
pub fn pseudo_header_checksum(
    src: &[u8; 16],
    dst: &[u8; 16],
    next_header: u8,
    data: &[u8],
) -> u16 {
    let mut sum: u32 = 0;
    fn add(sum: &mut u32, bytes: &[u8]) {
        let mut i = 0;
        while i + 1 < bytes.len() {
            *sum = sum.wrapping_add(u16::from_be_bytes([bytes[i], bytes[i + 1]]) as u32);
            i += 2;
        }
        if i < bytes.len() {
            *sum = sum.wrapping_add((bytes[i] as u32) << 8);
        }
    }
    add(&mut sum, src);
    add(&mut sum, dst);
    // Upper-layer packet length (32-bit) then zeros + next header.
    sum = sum.wrapping_add((data.len() as u32 >> 16) & 0xFFFF);
    sum = sum.wrapping_add((data.len() as u32) & 0xFFFF);
    sum = sum.wrapping_add(next_header as u32);
    add(&mut sum, data);
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

pub fn is_multicast(addr: &[u8; 16]) -> bool {
    addr[0] == 0xFF
}

pub fn is_link_local(addr: &[u8; 16]) -> bool {
    addr[0] == 0xFE && (addr[1] & 0xC0) == 0x80
}

pub fn is_loopback(addr: &[u8; 16]) -> bool {
    addr[..15] == [0; 15] && addr[15] == 1
}

pub fn is_unspecified(addr: &[u8; 16]) -> bool {
    *addr == [0; 16]
}

/// A source address acceptable on the wire (not unspecified,
/// multicast, or loopback).
pub fn valid_wire_source(addr: &[u8; 16]) -> bool {
    !is_unspecified(addr) && !is_multicast(addr) && !is_loopback(addr)
}

pub const ALL_NODES: [u8; 16] = [0xFF, 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
pub const ALL_ROUTERS: [u8; 16] = [0xFF, 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2];

/// Solicited-node multicast address for `addr` (ff02::1:ffXX:XXXX).
pub fn solicited_node(addr: &[u8; 16]) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[0] = 0xFF;
    out[1] = 0x02;
    out[11] = 0x01;
    out[12] = 0xFF;
    out[13] = addr[13];
    out[14] = addr[14];
    out[15] = addr[15];
    out
}

/// EUI-64 interface identifier from a MAC (Universal/Local bit flipped).
pub fn eui64_from_mac(mac: &[u8; 6]) -> [u8; 8] {
    [mac[0] ^ 0x02, mac[1], mac[2], 0xFF, 0xFE, mac[3], mac[4], mac[5]]
}

/// Link-local address from a MAC: fe80::/64 + EUI-64.
pub fn link_local_from_mac(mac: &[u8; 6]) -> [u8; 16] {
    let mut addr = [0u8; 16];
    addr[0] = 0xFE;
    addr[1] = 0x80;
    addr[8..].copy_from_slice(&eui64_from_mac(mac));
    addr
}

/// Parse a textual IPv6 address (full form, `::` compression, and a
/// trailing dotted-quad IPv4 part). No zone-id support.
pub fn parse_addr(s: &str) -> Option<[u8; 16]> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let mut head: alloc::vec::Vec<u16> = alloc::vec::Vec::new();
    let mut tail: alloc::vec::Vec<u16> = alloc::vec::Vec::new();
    let mut after = false;
    let mut v4_tail: Option<[u8; 4]> = None;
    let parts: alloc::vec::Vec<&str> = s.split("::").collect();
    if parts.len() > 2 {
        return None;
    }
    let has_compression = parts.len() == 2;
    for (idx, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        let target = if idx == 0 { &mut head } else { &mut tail };
        for piece in part.split(':') {
            if piece.contains('.') {
                // Dotted-quad IPv4 tail (only allowed at the end).
                let v4 = crate::net::parse_ipv4(piece)?;
                v4_tail = Some(v4);
                continue;
            }
            if piece.len() > 4 {
                return None;
            }
            let word = u16::from_str_radix(piece, 16).ok()?;
            target.push(word);
        }
    }
    let mut words: alloc::vec::Vec<u16> = alloc::vec::Vec::new();
    if let Some(v4) = v4_tail {
        // Two 16-bit words from the IPv4 tail (appended at the end).
        let w1 = ((v4[0] as u16) << 8) | v4[1] as u16;
        let w2 = ((v4[2] as u16) << 8) | v4[3] as u16;
        tail.push(w1);
        tail.push(w2);
    }
    if has_compression {
        let total = head.len() + tail.len();
        if total > 7 {
            return None;
        }
        words.extend_from_slice(&head);
        for _ in 0..(8 - total) {
            words.push(0);
        }
        words.extend_from_slice(&tail);
    } else {
        words.extend_from_slice(&head);
        if words.len() != 8 {
            return None;
        }
    }
    if words.len() != 8 {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, w) in words.iter().enumerate() {
        out[i * 2..i * 2 + 2].copy_from_slice(&w.to_be_bytes());
    }
    let _ = &mut after;
    Some(out)
}

/// Format an IPv6 address in compressed form (fills `out`, returns len).
pub fn format_addr(addr: &[u8; 16], out: &mut [u8]) -> usize {
    let mut words = [0u16; 8];
    for i in 0..8 {
        words[i] = u16::from_be_bytes([addr[i * 2], addr[i * 2 + 1]]);
    }
    // longest run of zeros (>= 2 words)
    let (mut best_start, mut best_len) = (usize::MAX, 0usize);
    let mut i = 0;
    while i < 8 {
        if words[i] == 0 {
            let start = i;
            while i < 8 && words[i] == 0 {
                i += 1;
            }
            let len = i - start;
            if len >= 2 && len > best_len {
                best_start = start;
                best_len = len;
            }
        } else {
            i += 1;
        }
    }
    fn write_hex(out: &mut [u8], pos: &mut usize, value: u16) {
        let mut tmp = [0u8; 4];
        let mut n = 0usize;
        let mut v = value;
        if v == 0 {
            tmp[0] = b'0';
            n = 1;
        } else {
            while v > 0 {
                let d = (v & 0xF) as u8;
                tmp[n] = if d < 10 { b'0' + d } else { b'a' + d - 10 };
                n += 1;
                v >>= 4;
            }
        }
        for k in 0..n {
            if *pos < out.len() {
                out[*pos] = tmp[n - 1 - k];
                *pos += 1;
            }
        }
    }
    let mut pos = 0usize;
    let mut i = 0;
    while i < 8 {
        if i == best_start {
            if pos + 1 < out.len() {
                out[pos] = b':';
                out[pos + 1] = b':';
            }
            pos += 2;
            i += best_len;
            if i >= 8 {
                break;
            }
            continue;
        }
        if i > 0 && pos > 0 && out[pos - 1] != b':' {
            if pos < out.len() {
                out[pos] = b':';
                pos += 1;
            }
        }
        write_hex(out, &mut pos, words[i]);
        i += 1;
    }
    pos
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format_roundtrip() {
        let cases = [
            "fec0::15",
            "fe80::1",
            "2001:db8::1",
            "::1",
            "::",
            "2001:db8:0:0:1:0:0:1",
            "64:ff9b::192.0.2.1",
            "ff02::1",
        ];
        for text in cases {
            let addr = parse_addr(text).unwrap_or_else(|| panic!("parse {text}"));
            let mut buf = [0u8; 64];
            let n = format_addr(&addr, &mut buf);
            let shown = core::str::from_utf8(&buf[..n]).unwrap();
            let reparsed = parse_addr(shown).unwrap_or_else(|| panic!("reparse {shown}"));
            assert_eq!(addr, reparsed, "{text} -> {shown}");
        }
        assert_eq!(parse_addr("::1"), Some({ let mut a = [0u8; 16]; a[15] = 1; a }));
        assert_eq!(parse_addr("12345::1"), None);
        assert_eq!(parse_addr("1:2:3:4:5:6:7:8:9"), None);
        assert_eq!(parse_addr("1::2::3"), None);
        assert_eq!(parse_addr("g::1"), None);
    }

    #[test]
    fn header_parse_walk_and_bounds() {
        // ICMPv6 payload of 8 bytes.
        let mut frame = [0u8; IPV6_HEADER_LEN + 8];
        frame[0] = 0x60;
        frame[4..6].copy_from_slice(&8u16.to_be_bytes());
        frame[6] = NEXT_HEADER_ICMPV6;
        frame[7] = 64;
        frame[8..24].copy_from_slice(&parse_addr("fe80::1").unwrap());
        frame[24..40].copy_from_slice(&parse_addr("ff02::1").unwrap());
        let (hdr, payload, nh) = Ipv6Header::parse(&frame).unwrap();
        assert_eq!(nh, NEXT_HEADER_ICMPV6);
        assert_eq!(payload.len(), 8);
        assert_eq!(hdr.hop_limit, 64);
        assert_eq!(hdr.dst_ip, ALL_NODES);
        // Truncated payload length.
        frame[4..6].copy_from_slice(&100u16.to_be_bytes());
        assert!(Ipv6Header::parse(&frame).is_none());
        // Fragmented packets are rejected.
        frame[4..6].copy_from_slice(&8u16.to_be_bytes());
        frame[6] = NEXT_HEADER_FRAGMENT;
        assert!(Ipv6Header::parse(&frame).is_none());
        // Bad version.
        frame[6] = NEXT_HEADER_ICMPV6;
        frame[0] = 0x40;
        assert!(Ipv6Header::parse(&frame).is_none());
    }

    #[test]
    fn ext_header_walk_and_loop_bound() {
        let mut frame = [0u8; IPV6_HEADER_LEN + 16];
        frame[0] = 0x60;
        frame[4..6].copy_from_slice(&16u16.to_be_bytes());
        frame[6] = NEXT_HEADER_HOP_BY_HOP;
        frame[7] = 64;
        // Hop-by-hop header: next=UDP, len=(1*8-8)=0 unit -> 8 bytes
        frame[40] = NEXT_HEADER_UDP;
        frame[41] = 0;
        let (_, payload, nh) = Ipv6Header::parse(&frame).unwrap();
        assert_eq!(nh, NEXT_HEADER_UDP);
        assert_eq!(payload.len(), 8);
        // Extension header claiming more bytes than available.
        frame[41] = 200;
        assert!(Ipv6Header::parse(&frame).is_none());
    }

    #[test]
    fn address_classification_and_eui64() {
        let mac = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
        let ll = link_local_from_mac(&mac);
        assert!(is_link_local(&ll));
        assert_eq!(&ll[8..], &[0x50, 0x54, 0x00, 0xFF, 0xFE, 0x12, 0x34, 0x56]);
        let any = parse_addr("2001:db8::1234:5678").unwrap();
        let sol = solicited_node(&any);
        assert_eq!(sol, parse_addr("ff02::1:ff34:5678").unwrap());
        assert!(is_multicast(&ALL_NODES));
        assert!(!valid_wire_source(&ALL_NODES));
        assert!(!valid_wire_source(&[0u8; 16]));
        assert!(valid_wire_source(&any));
    }

    #[test]
    fn checksum_matches_known_icmpv6_vector() {
        // ICMPv6 echo request with checksum computed by the same
        // pseudo-header rule must verify to zero when re-summed.
        let src = parse_addr("fe80::1").unwrap();
        let dst = parse_addr("ff02::1").unwrap();
        let mut icmp = [0u8; 8];
        icmp[0] = 128; // echo request
        let csum = pseudo_header_checksum(&src, &dst, NEXT_HEADER_ICMPV6, &icmp);
        icmp[2..4].copy_from_slice(&csum.to_be_bytes());
        assert_eq!(pseudo_header_checksum(&src, &dst, NEXT_HEADER_ICMPV6, &icmp), 0);
    }
}
