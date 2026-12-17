//! QPACK (RFC 9204) field compression for HTTP/3.
//!
//! The client advertises `SETTINGS_QPACK_MAX_TABLE_CAPACITY = 0` and
//! `SETTINGS_QPACK_BLOCKED_STREAMS = 0`, so:
//! - our encoder only emits static-table references and literals;
//! - the peer's encoder is forbidden from inserting into a dynamic
//!   table, so a field section that requires one (Required Insert
//!   Count != 0 or any dynamic/post-base reference) is rejected as a
//!   protocol error rather than mis-decoded.
//!
//! This keeps the decoder small and fail-closed while remaining fully
//! interoperable: any conforming encoder respects the advertised
//! capacity.

use alloc::string::String;
use alloc::vec::Vec;

use super::qpack_tables::QPACK_STATIC_TABLE;

/// One decoded field section.
#[derive(Default, Debug, PartialEq)]
pub struct FieldSection {
    pub fields: Vec<(String, String)>,
}

impl FieldSection {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

fn read_prefix_int(data: &[u8], p: usize, prefix_bits: u8) -> Result<(u64, usize), &'static str> {
    let first = *data.get(p).ok_or("QPACK truncated integer")?;
    let mask = (1u16 << prefix_bits) - 1;
    let mut value = (first as u64) & mask as u64;
    let mut used = 1;
    if value < mask as u64 {
        return Ok((value, used));
    }
    let mut shift = 0u32;
    loop {
        let b = *data.get(p + used).ok_or("QPACK truncated integer")?;
        used += 1;
        value = value
            .checked_add(((b & 0x7f) as u64) << shift)
            .ok_or("QPACK integer overflow")?;
        shift += 7;
        if b & 0x80 == 0 {
            break;
        }
        if shift > 56 {
            return Err("QPACK integer overflow");
        }
    }
    Ok((value, used))
}

fn put_prefix_int(out: &mut Vec<u8>, value: u64, prefix_bits: u8, first_bits: u8) {
    let mask = (1u16 << prefix_bits) - 1;
    if value < mask as u64 {
        out.push(first_bits | value as u8);
    } else {
        out.push(first_bits | mask as u8);
        let mut v = value - mask as u64;
        while v >= 0x80 {
            out.push((v & 0x7f) as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }
}

fn read_string(data: &[u8], p: &mut usize) -> Result<String, &'static str> {
    let first = *data.get(*p).ok_or("QPACK truncated string")?;
    let huffman = first & 0x80 != 0;
    let (len, used) = read_prefix_int(data, *p, 7)?;
    *p += used;
    let raw = data
        .get(*p..*p + len as usize)
        .ok_or("QPACK truncated string")?;
    *p += len as usize;
    let bytes = if huffman {
        crate::http2::hpack::huffman_decode(raw).map_err(|_| "QPACK bad Huffman string")?
    } else {
        raw.to_vec()
    };
    String::from_utf8(bytes).map_err(|_| "QPACK non-UTF-8 string")
}

fn put_string(out: &mut Vec<u8>, s: &str) {
    put_prefix_int(out, s.len() as u64, 7, 0);
    out.extend_from_slice(s.as_bytes());
}

/// Decode one field section. Fails closed on any dynamic-table use.
pub fn decode_field_section(block: &[u8]) -> Result<FieldSection, &'static str> {
    let mut p = 0usize;
    let (required_insert_count, n) = read_prefix_int(block, p, 8)?;
    p += n;
    if required_insert_count != 0 {
        return Err("QPACK dynamic table referenced but not negotiated");
    }
    let delta_signed = block.get(p).map(|b| b & 0x80 != 0).unwrap_or(false);
    let (_delta_base, n) = read_prefix_int(block, p, 7)?;
    p += n;
    if delta_signed {
        return Err("QPACK dynamic table referenced but not negotiated");
    }

    let mut section = FieldSection::default();
    while p < block.len() {
        let b = block[p];
        if b & 0x80 != 0 {
            // Indexed Field Line: 1 T Index(6+)
            let (index, n) = read_prefix_int(block, p, 6)?;
            p += n;
            if b & 0x40 == 0 {
                return Err("QPACK dynamic table referenced but not negotiated");
            }
            let (name, value) = *QPACK_STATIC_TABLE
                .get(index as usize)
                .ok_or("QPACK static index out of range")?;
            section.fields.push((String::from(name), String::from(value)));
        } else if b & 0x40 != 0 {
            // Literal Field Line With Name Reference: 01 N T NameIndex(4+)
            let (index, n) = read_prefix_int(block, p, 4)?;
            p += n;
            if b & 0x10 == 0 {
                return Err("QPACK dynamic table referenced but not negotiated");
            }
            let (name, _) = *QPACK_STATIC_TABLE
                .get(index as usize)
                .ok_or("QPACK static index out of range")?;
            let value = read_string(block, &mut p)?;
            section.fields.push((String::from(name), value));
        } else if b & 0x20 != 0 {
            // Literal Field Line With Literal Name: 001 N H NameLen(3+)
            let (name_len, n) = read_prefix_int(block, p, 3)?;
            p += n;
            let huffman = b & 0x08 != 0;
            let raw = block
                .get(p..p + name_len as usize)
                .ok_or("QPACK truncated name")?;
            p += name_len as usize;
            let name_bytes = if huffman {
                crate::http2::hpack::huffman_decode(raw).map_err(|_| "QPACK bad Huffman name")?
            } else {
                raw.to_vec()
            };
            let name = String::from_utf8(name_bytes).map_err(|_| "QPACK non-UTF-8 name")?;
            let value = read_string(block, &mut p)?;
            section.fields.push((name, value));
        } else if b & 0x10 != 0 {
            // Indexed Field Line With Post-Base Index.
            return Err("QPACK dynamic table referenced but not negotiated");
        } else {
            // Literal Field Line With Post-Base Name Reference.
            return Err("QPACK dynamic table referenced but not negotiated");
        }
    }
    Ok(section)
}

/// Encode a request field section using only the static table.
pub fn encode_request(
    method: &str,
    scheme: &str,
    authority: &str,
    path: &str,
    extra: &[(&str, &str)],
) -> Vec<u8> {
    let mut out = Vec::new();
    // Required Insert Count = 0, Delta Base = 0 (sign 0).
    out.push(0);
    out.push(0);
    // :method
    match method {
        "GET" => put_prefix_int(&mut out, 17, 6, 0xC0),
        "POST" => put_prefix_int(&mut out, 20, 6, 0xC0),
        _ => {
            put_prefix_int(&mut out, 15, 4, 0x50);
            put_string(&mut out, method);
        }
    }
    // :scheme
    match scheme {
        "https" => put_prefix_int(&mut out, 23, 6, 0xC0),
        "http" => put_prefix_int(&mut out, 22, 6, 0xC0),
        _ => {
            put_prefix_int(&mut out, 22, 4, 0x50);
            put_string(&mut out, scheme);
        }
    }
    // :authority (static name at index 0)
    put_prefix_int(&mut out, 0, 4, 0x50);
    put_string(&mut out, authority);
    // :path
    if path == "/" {
        put_prefix_int(&mut out, 1, 6, 0xC0);
    } else {
        put_prefix_int(&mut out, 1, 4, 0x50);
        put_string(&mut out, path);
    }
    for (name, value) in extra {
        put_prefix_int(&mut out, name.len() as u64, 3, 0x20);
        out.extend_from_slice(name.as_bytes());
        put_string(&mut out, value);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_indexed_lines() {
        // :method GET (17), :scheme https (23), :path / (1) with a zero prefix.
        let block = [0x00, 0x00, 0xd1, 0xd7, 0xc1];
        let sec = decode_field_section(&block).unwrap();
        assert_eq!(
            sec.fields,
            alloc::vec![
                (String::from(":method"), String::from("GET")),
                (String::from(":scheme"), String::from("https")),
                (String::from(":path"), String::from("/")),
            ]
        );
    }

    #[test]
    fn request_roundtrip() {
        let block = encode_request("GET", "https", "example.com", "/index.html", &[("user-agent", "purple-net")]);
        let sec = decode_field_section(&block).unwrap();
        assert_eq!(sec.get(":method"), Some("GET"));
        assert_eq!(sec.get(":scheme"), Some("https"));
        assert_eq!(sec.get(":authority"), Some("example.com"));
        assert_eq!(sec.get(":path"), Some("/index.html"));
        assert_eq!(sec.get("user-agent"), Some("purple-net"));
    }

    #[test]
    fn literal_with_name_reference_and_huffman() {
        // Prefix 0/0, literal :authority (name index 0) with a
        // Huffman-encoded value "www.example.com" (RFC 7541 C.4.1:
        // f1e3 c2e5 f23a 6ba0 ab90 f4ff).
        let mut block = alloc::vec![0x00u8, 0x00, 0x50];
        block.push(0x80 | 12); // Huffman length: 12 bytes
        block.extend_from_slice(&[0xf1, 0xe3, 0xc2, 0xe5, 0xf2, 0x3a, 0x6b, 0xa0, 0xab, 0x90, 0xf4, 0xff]);
        let sec = decode_field_section(&block).unwrap();
        assert_eq!(sec.get(":authority"), Some("www.example.com"));
    }

    #[test]
    fn dynamic_references_fail_closed() {
        // Required Insert Count = 1.
        assert!(decode_field_section(&[0x01, 0x00]).is_err());
        // Static prefix but a dynamic indexed line (T = 0).
        assert!(decode_field_section(&[0x00, 0x00, 0x80]).is_err());
        // Post-base indexed line.
        assert!(decode_field_section(&[0x00, 0x00, 0x10]).is_err());
    }
}
