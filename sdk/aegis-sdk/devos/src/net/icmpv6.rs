//! ICMPv6 (RFC 4443) + Neighbor Discovery messages (RFC 4861):
//! echo request/reply, neighbor solicitation/advertisement, and
//! router advertisement parsing. Checksums use the IPv6 pseudo-header.

use super::ipv6;

pub const TYPE_DEST_UNREACHABLE: u8 = 1;
pub const TYPE_PACKET_TOO_BIG: u8 = 2;
pub const TYPE_TIME_EXCEEDED: u8 = 3;
pub const TYPE_PARAM_PROBLEM: u8 = 4;
pub const TYPE_ECHO_REQUEST: u8 = 128;
pub const TYPE_ECHO_REPLY: u8 = 129;
pub const TYPE_ROUTER_SOLICIT: u8 = 133;
pub const TYPE_ROUTER_ADVERT: u8 = 134;
pub const TYPE_NEIGHBOR_SOLICIT: u8 = 135;
pub const TYPE_NEIGHBOR_ADVERT: u8 = 136;

pub const OPT_SOURCE_LL: u8 = 1;
pub const OPT_TARGET_LL: u8 = 2;
pub const OPT_PREFIX_INFO: u8 = 3;

pub const NA_FLAG_ROUTER: u8 = 0x80;
pub const NA_FLAG_SOLICITED: u8 = 0x40;
pub const NA_FLAG_OVERRIDE: u8 = 0x20;

pub const PREFIX_FLAG_ON_LINK: u8 = 0x80;
pub const PREFIX_FLAG_AUTONOMOUS: u8 = 0x40;

/// Write an ICMPv6 message with checksum into `out`; returns total len.
fn write_icmpv6(
    src: &[u8; 16],
    dst: &[u8; 16],
    msg_type: u8,
    code: u8,
    body: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let total = 4 + body.len();
    if out.len() < total {
        return None;
    }
    out[0] = msg_type;
    out[1] = code;
    out[2] = 0;
    out[3] = 0;
    out[4..4 + body.len()].copy_from_slice(body);
    let csum = ipv6::pseudo_header_checksum(src, dst, ipv6::NEXT_HEADER_ICMPV6, &out[..total]);
    out[2..4].copy_from_slice(&csum.to_be_bytes());
    Some(total)
}

fn write_ll_option(out: &mut [u8], at: usize, opt_type: u8, mac: &[u8; 6]) -> usize {
    if out.len() < at + 8 {
        return at;
    }
    out[at] = opt_type;
    out[at + 1] = 1; // length in 8-byte units
    out[at + 2..at + 8].copy_from_slice(mac);
    at + 8
}

/// ICMPv6 echo (request or reply). Returns total message length.
pub fn write_echo(
    src: &[u8; 16],
    dst: &[u8; 16],
    request: bool,
    identifier: u16,
    seq: u16,
    payload: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let mut body = alloc::vec::Vec::new();
    body.extend_from_slice(&identifier.to_be_bytes());
    body.extend_from_slice(&seq.to_be_bytes());
    body.extend_from_slice(payload);
    write_icmpv6(
        src,
        dst,
        if request { TYPE_ECHO_REQUEST } else { TYPE_ECHO_REPLY },
        0,
        &body,
        out,
    )
}

/// Neighbor Solicitation for `target`, sent from `src`.
pub fn write_neighbor_solicit(
    src: &[u8; 16],
    target: &[u8; 16],
    source_mac: Option<&[u8; 6]>,
    out: &mut [u8],
) -> Option<usize> {
    let dst = ipv6::solicited_node(target);
    let mut body = alloc::vec::Vec::new();
    body.extend_from_slice(&[0u8; 4]); // reserved
    body.extend_from_slice(target);
    let mut msg = alloc::vec![0u8; 4 + body.len() + 8];
    let mut len = write_icmpv6(src, &dst, TYPE_NEIGHBOR_SOLICIT, 0, &body, &mut msg)?;
    if let Some(mac) = source_mac {
        len = write_ll_option(&mut msg, len, OPT_SOURCE_LL, mac);
    }
    out.get_mut(..len)?.copy_from_slice(&msg[..len]);
    Some(len)
}

/// Neighbor Advertisement (solicited, override) for `target`.
pub fn write_neighbor_advert(
    src: &[u8; 16],
    dst: &[u8; 16],
    target: &[u8; 16],
    target_mac: Option<&[u8; 6]>,
    out: &mut [u8],
) -> Option<usize> {
    let mut body = alloc::vec::Vec::new();
    body.extend_from_slice(&[NA_FLAG_SOLICITED | NA_FLAG_OVERRIDE, 0, 0, 0]);
    body.extend_from_slice(target);
    let mut msg = alloc::vec![0u8; 4 + body.len() + 8];
    let mut len = write_icmpv6(src, dst, TYPE_NEIGHBOR_ADVERT, 0, &body, &mut msg)?;
    if let Some(mac) = target_mac {
        len = write_ll_option(&mut msg, len, OPT_TARGET_LL, mac);
    }
    out.get_mut(..len)?.copy_from_slice(&msg[..len]);
    Some(len)
}

/// Parsed view of an inbound ICMPv6/ND message.
pub enum Parsed<'a> {
    EchoRequest { id: u16, seq: u16, payload: &'a [u8] },
    EchoReply { id: u16, seq: u16 },
    NeighborSolicit { target: [u8; 16], source_mac: Option<[u8; 6]> },
    NeighborAdvert { target: [u8; 16], target_mac: Option<[u8; 6]>, solicited: bool, override_: bool },
    RouterAdvert(RaInfo),
    Other { msg_type: u8 },
}

#[derive(Default, Debug, Clone, Copy)]
pub struct RaInfo {
    pub router_lifetime: u16,
    pub reachable_ms: u32,
    pub retrans_ms: u32,
    pub prefix: Option<([u8; 16], u8)>, // (prefix, prefix_len)
    pub prefix_autonomous: bool,
    pub source_mac: Option<[u8; 6]>,
}

/// Parse and checksum-verify an inbound ICMPv6 payload.
pub fn parse<'a>(src: &[u8; 16], dst: &[u8; 16], data: &'a [u8]) -> Option<Parsed<'a>> {
    if data.len() < 4 {
        return None;
    }
    if ipv6::pseudo_header_checksum(src, dst, ipv6::NEXT_HEADER_ICMPV6, data) != 0 {
        return None;
    }
    let msg_type = data[0];
    match msg_type {
        TYPE_ECHO_REQUEST | TYPE_ECHO_REPLY => {
            if data.len() < 8 {
                return None;
            }
            let id = u16::from_be_bytes([data[4], data[5]]);
            let seq = u16::from_be_bytes([data[6], data[7]]);
            if msg_type == TYPE_ECHO_REQUEST {
                Some(Parsed::EchoRequest { id, seq, payload: &data[8..] })
            } else {
                Some(Parsed::EchoReply { id, seq })
            }
        }
        TYPE_NEIGHBOR_SOLICIT => {
            if data.len() < 24 {
                return None;
            }
            let mut target = [0u8; 16];
            target.copy_from_slice(&data[8..24]);
            let source_mac = find_ll_option(&data[24..], OPT_SOURCE_LL);
            Some(Parsed::NeighborSolicit { target, source_mac })
        }
        TYPE_NEIGHBOR_ADVERT => {
            if data.len() < 24 {
                return None;
            }
            let flags = data[4];
            let mut target = [0u8; 16];
            target.copy_from_slice(&data[8..24]);
            let target_mac = find_ll_option(&data[24..], OPT_TARGET_LL);
            Some(Parsed::NeighborAdvert {
                target,
                target_mac,
                solicited: flags & NA_FLAG_SOLICITED != 0,
                override_: flags & NA_FLAG_OVERRIDE != 0,
            })
        }
        TYPE_ROUTER_ADVERT => {
            if data.len() < 16 {
                return None;
            }
            let mut ra = RaInfo {
                router_lifetime: u16::from_be_bytes([data[6], data[7]]),
                reachable_ms: u32::from_be_bytes([data[8], data[9], data[10], data[11]]),
                retrans_ms: u32::from_be_bytes([data[12], data[13], data[14], data[15]]),
                ..Default::default()
            };
            let mut at = 16usize;
            while at + 2 <= data.len() {
                let opt_type = data[at];
                let opt_len = data[at + 1] as usize * 8;
                if opt_len == 0 || at + opt_len > data.len() {
                    break;
                }
                match opt_type {
                    OPT_SOURCE_LL if opt_len >= 8 => {
                        let mut mac = [0u8; 6];
                        mac.copy_from_slice(&data[at + 2..at + 8]);
                        ra.source_mac = Some(mac);
                    }
                    OPT_PREFIX_INFO if opt_len >= 32 => {
                        let prefix_len = data[at + 2];
                        let flags = data[at + 3];
                        let mut prefix = [0u8; 16];
                        prefix.copy_from_slice(&data[at + 16..at + 32]);
                        if ra.prefix.is_none() {
                            ra.prefix = Some((prefix, prefix_len));
                            ra.prefix_autonomous = flags & PREFIX_FLAG_AUTONOMOUS != 0;
                        }
                    }
                    _ => {}
                }
                at += opt_len;
            }
            Some(Parsed::RouterAdvert(ra))
        }
        other => Some(Parsed::Other { msg_type: other }),
    }
}

fn find_ll_option(mut opts: &[u8], wanted: u8) -> Option<[u8; 6]> {
    while opts.len() >= 2 {
        let opt_type = opts[0];
        let opt_len = opts[1] as usize * 8;
        if opt_len == 0 || opt_len > opts.len() {
            return None;
        }
        if opt_type == wanted && opt_len >= 8 {
            let mut mac = [0u8; 6];
            mac.copy_from_slice(&opts[2..8]);
            return Some(mac);
        }
        opts = &opts[opt_len..];
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::ipv6::parse_addr;

    #[test]
    fn echo_request_roundtrip_and_checksum() {
        let src = parse_addr("fe80::1").unwrap();
        let dst = parse_addr("fe80::2").unwrap();
        let mut msg = [0u8; 64];
        let n = write_echo(&src, &dst, true, 0x1234, 7, b"hello", &mut msg).unwrap();
        match parse(&src, &dst, &msg[..n]) {
            Some(Parsed::EchoRequest { id, seq, payload }) => {
                assert_eq!((id, seq), (0x1234, 7));
                assert_eq!(payload, b"hello");
            }
            _ => panic!("expected echo request"),
        }
        // Corrupted checksum is rejected.
        msg[2] ^= 0xFF;
        assert!(parse(&src, &dst, &msg[..n]).is_none());
    }

    #[test]
    fn neighbor_solicit_and_advert() {
        let me = parse_addr("fe80::1").unwrap();
        let target = parse_addr("fe80::abcd").unwrap();
        let mac = [0x52, 0x54, 0, 1, 2, 3];
        let mut msg = [0u8; 64];
        let n = write_neighbor_solicit(&me, &target, Some(&mac), &mut msg).unwrap();
        match parse(&me, &ipv6::solicited_node(&target), &msg[..n]) {
            Some(Parsed::NeighborSolicit { target: t, source_mac }) => {
                assert_eq!(t, target);
                assert_eq!(source_mac, Some(mac));
            }
            _ => panic!("expected NS"),
        }
        let n = write_neighbor_advert(&me, &target, &me, Some(&mac), &mut msg).unwrap();
        match parse(&me, &target, &msg[..n]) {
            Some(Parsed::NeighborAdvert { target: t, target_mac, solicited, .. }) => {
                assert_eq!(t, me);
                assert_eq!(target_mac, Some(mac));
                assert!(solicited);
            }
            _ => panic!("expected NA"),
        }
    }

    #[test]
    fn router_advert_parsing() {
        // Build an RA with source-LL + prefix info.
        let src = parse_addr("fe80::2").unwrap();
        let dst = ipv6::ALL_NODES;
        let mut body = alloc::vec::Vec::new();
        body.push(64); // cur hop limit
        body.push(0); // flags
        body.extend_from_slice(&1800u16.to_be_bytes());
        body.extend_from_slice(&30000u32.to_be_bytes());
        body.extend_from_slice(&1000u32.to_be_bytes());
        // source LL option
        body.extend_from_slice(&[OPT_SOURCE_LL, 1, 0x52, 0x54, 0, 1, 2, 3]);
        // prefix info option: type 3, len 4 (32 bytes)
        body.push(OPT_PREFIX_INFO);
        body.push(4);
        body.push(64); // prefix length
        body.push(PREFIX_FLAG_ON_LINK | PREFIX_FLAG_AUTONOMOUS);
        body.extend_from_slice(&3600u32.to_be_bytes());
        body.extend_from_slice(&1800u32.to_be_bytes());
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&parse_addr("fec0::").unwrap());
        let mut msg = [0u8; 128];
        let n = write_icmpv6(&src, &dst, TYPE_ROUTER_ADVERT, 0, &body, &mut msg).unwrap();
        match parse(&src, &dst, &msg[..n]) {
            Some(Parsed::RouterAdvert(ra)) => {
                assert_eq!(ra.router_lifetime, 1800);
                assert_eq!(ra.source_mac, Some([0x52, 0x54, 0, 1, 2, 3]));
                let (prefix, plen) = ra.prefix.unwrap();
                assert_eq!((prefix, plen), (parse_addr("fec0::").unwrap(), 64));
                assert!(ra.prefix_autonomous);
            }
            _ => panic!("expected RA"),
        }
    }

    #[test]
    fn truncated_and_bad_options_rejected() {
        let src = parse_addr("fe80::1").unwrap();
        let dst = ipv6::ALL_NODES;
        // Too short for any ICMPv6 beyond type.
        assert!(parse(&src, &dst, &[135, 0]).is_none());
        // NS with bad option length: checksum must still be valid first.
        let mut data = alloc::vec![0u8; 24];
        data[0] = TYPE_NEIGHBOR_SOLICIT;
        let csum = ipv6::pseudo_header_checksum(&src, &dst, ipv6::NEXT_HEADER_ICMPV6, &data);
        data[2..4].copy_from_slice(&csum.to_be_bytes());
        match parse(&src, &dst, &data) {
            Some(Parsed::NeighborSolicit { source_mac, .. }) => assert!(source_mac.is_none()),
            _ => panic!("expected NS"),
        }
    }
}
