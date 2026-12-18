//! HPACK (RFC 7541): integer/string primitives, Huffman decoding,
//! static + dynamic table, header-list decoding and a minimal encoder.
//!
//! Bounded: dynamic table size is capped, strings are capped by the
//! caller, and malformed indices/lengths are hard errors.

use alloc::string::String;
use alloc::vec::Vec;

use super::hpack_tables::{HUFFMAN_CODES, HUFFMAN_DECODE, HUFFMAN_SYMBOLS, STATIC_TABLE};

pub const DEFAULT_TABLE_SIZE: usize = 4096;
pub const MAX_STRING: usize = 16 * 1024;

#[derive(Debug, PartialEq)]
pub enum HpackError {
    Truncated,
    BadInteger,
    BadIndex,
    BadHuffman,
    StringTooLong,
    TableOverflow,
}

fn static_entry(index: usize) -> Option<(&'static str, &'static str)> {
    if index == 0 {
        return None;
    }
    STATIC_TABLE.get(index - 1).copied()
}

/// Decode an HPACK integer (RFC 7541 §5.1).
pub fn decode_int(buf: &[u8], pos: &mut usize, prefix_bits: u8) -> Result<usize, HpackError> {
    let first = *buf.get(*pos).ok_or(HpackError::Truncated)?;
    *pos += 1;
    let mask = if prefix_bits >= 8 { 0xFF } else { (1u16 << prefix_bits) - 1 } as u8;
    let mut value = (first & mask) as usize;
    if value < (mask as usize) {
        return Ok(value);
    }
    let mut shift = 0u32;
    loop {
        let b = *buf.get(*pos).ok_or(HpackError::Truncated)?;
        *pos += 1;
        let part = (b & 0x7F) as usize;
        if shift >= usize::BITS as u32 {
            return Err(HpackError::BadInteger);
        }
        // `checked_shl` only validates the shift amount; the shift itself
        // can still drop high bits. Round-trip to prove nothing was lost
        // before adding it to the accumulated value.
        let shifted = part.checked_shl(shift).ok_or(HpackError::BadInteger)?;
        if shifted >> shift != part {
            return Err(HpackError::BadInteger);
        }
        value = value.checked_add(shifted).ok_or(HpackError::BadInteger)?;
        shift += 7;
        if b & 0x80 == 0 {
            return Ok(value);
        }
    }
}

/// Encode an HPACK integer with the given prefix.
pub fn encode_int(out: &mut Vec<u8>, value: usize, prefix_bits: u8, first_bits: u8) {
    let mask = if prefix_bits >= 8 { 0xFF } else { (1u16 << prefix_bits) - 1 } as u8;
    if value < mask as usize {
        out.push(first_bits | value as u8);
        return;
    }
    out.push(first_bits | mask);
    let mut v = value - mask as usize;
    while v >= 0x80 {
        out.push((v as u8 & 0x7F) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// Huffman-decode `data` (RFC 7541 §5.2). Fails on EOS, padding longer
/// than 7 bits, or non-zero padding bits.
pub fn huffman_decode(data: &[u8]) -> Result<Vec<u8>, HpackError> {
    let mut out = Vec::new();
    let mut code: u32 = 0;
    let mut len: u8 = 0;
    for &byte in data {
        for bit in (0..8).rev() {
            code = (code << 1) | ((byte >> bit) & 1) as u32;
            len += 1;
            if len > 30 {
                return Err(HpackError::BadHuffman);
            }
            let (_, first, count, offset) = HUFFMAN_DECODE[(len - 1) as usize];
            if count > 0 && code >= first as u32 && code < first as u32 + count as u32 {
                let sym = HUFFMAN_SYMBOLS[offset as usize + (code - first as u32) as usize];
                if sym == 256 {
                    return Err(HpackError::BadHuffman); // EOS in stream
                }
                out.push(sym as u8);
                code = 0;
                len = 0;
            }
        }
    }
    // Padding must be < 8 bits and all ones (prefix of EOS).
    if len > 7 {
        return Err(HpackError::BadHuffman);
    }
    if len > 0 {
        let eos_prefix = (1u32 << len) - 1; // EOS is 30 one-bits
        if code != eos_prefix {
            return Err(HpackError::BadHuffman);
        }
    }
    Ok(out)
}

/// Huffman-encode using the RFC table (used for test symmetry; the
/// client encoder emits plain literals).
pub fn huffman_encode(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut acc: u64 = 0;
    let mut bits: u8 = 0;
    for &b in data {
        let (code, len) = HUFFMAN_CODES[b as usize];
        acc = (acc << len) | code as u64;
        bits += len;
        while bits >= 8 {
            out.push((acc >> (bits - 8)) as u8);
            bits -= 8;
        }
    }
    if bits > 0 {
        let pad = 8 - bits;
        out.push(((acc << pad) | ((1u64 << pad) - 1)) as u8);
    }
    out
}

fn decode_string(buf: &[u8], pos: &mut usize) -> Result<Vec<u8>, HpackError> {
    let huffman = *buf.get(*pos).ok_or(HpackError::Truncated)? & 0x80 != 0;
    let len = decode_int(buf, pos, 7)?;
    if len > MAX_STRING {
        return Err(HpackError::StringTooLong); // reject before any slicing
    }
    let end = pos.checked_add(len).ok_or(HpackError::Truncated)?;
    let raw = buf.get(*pos..end).ok_or(HpackError::Truncated)?;
    *pos = end;
    if huffman {
        huffman_decode(raw)
    } else {
        Ok(raw.to_vec())
    }
}

fn encode_string(out: &mut Vec<u8>, s: &[u8]) {
    encode_int(out, s.len(), 7, 0x00);
    out.extend_from_slice(s);
}

#[derive(Clone, Debug, PartialEq)]
pub struct HeaderField {
    pub name: String,
    pub value: String,
}

/// Dynamic table (RFC 7541 §2.3.2) with bounded size.
pub struct DynamicTable {
    entries: Vec<HeaderField>,
    size: usize,
    max_size: usize,
}

impl DynamicTable {
    pub fn new(max_size: usize) -> Self {
        Self { entries: Vec::new(), size: 0, max_size }
    }

    pub fn set_max_size(&mut self, max: usize, protocol_limit: usize) -> Result<(), HpackError> {
        if max > protocol_limit {
            return Err(HpackError::TableOverflow);
        }
        self.max_size = max;
        self.evict();
        Ok(())
    }

    fn entry_size(f: &HeaderField) -> usize {
        f.name.len() + f.value.len() + 32
    }

    fn evict(&mut self) {
        while self.size > self.max_size {
            if self.entries.is_empty() {
                self.size = 0;
                return;
            }
            let e = self.entries.remove(0);
            self.size -= Self::entry_size(&e);
        }
    }

    fn insert(&mut self, f: HeaderField) {
        let esize = Self::entry_size(&f);
        if esize > self.max_size {
            self.entries.clear();
            self.size = 0;
            return;
        }
        self.entries.insert(0, f);
        self.size += esize;
        self.evict();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

pub struct Decoder {
    pub table: DynamicTable,
    protocol_limit: usize,
}

impl Decoder {
    pub fn new(max_size: usize) -> Self {
        Self { table: DynamicTable::new(max_size), protocol_limit: DEFAULT_TABLE_SIZE }
    }

    fn lookup(&self, index: usize) -> Result<HeaderField, HpackError> {
        if index == 0 {
            return Err(HpackError::BadIndex);
        }
        if let Some((n, v)) = static_entry(index) {
            return Ok(HeaderField { name: String::from(n), value: String::from(v) });
        }
        let dyn_idx = index - STATIC_TABLE.len() - 1;
        self.table
            .entries
            .get(dyn_idx)
            .cloned()
            .ok_or(HpackError::BadIndex)
    }

    /// Decode a complete header block. `max_headers` bounds the count.
    pub fn decode(&mut self, block: &[u8], max_headers: usize) -> Result<Vec<HeaderField>, HpackError> {
        let mut out = Vec::new();
        let mut pos = 0usize;
        while pos < block.len() {
            if out.len() >= max_headers {
                return Err(HpackError::TableOverflow);
            }
            let byte = block[pos];
            if byte & 0x80 != 0 {
                // Indexed header field.
                let idx = decode_int(block, &mut pos, 7)?;
                out.push(self.lookup(idx)?);
            } else if byte & 0xC0 == 0x40 {
                // Literal with incremental indexing.
                let idx = decode_int(block, &mut pos, 6)?;
                let name = if idx == 0 {
                    String::from_utf8_lossy(&decode_string(block, &mut pos)?).into_owned()
                } else {
                    self.lookup(idx)?.name
                };
                let value = String::from_utf8_lossy(&decode_string(block, &mut pos)?).into_owned();
                let field = HeaderField { name, value };
                self.table.insert(field.clone());
                out.push(field);
            } else if byte & 0xE0 == 0x20 {
                // Dynamic table size update.
                let size = decode_int(block, &mut pos, 5)?;
                self.table.set_max_size(size, self.protocol_limit)?;
            } else {
                // Literal without indexing (0000) or never indexed (0001).
                let idx = decode_int(block, &mut pos, 4)?;
                let name = if idx == 0 {
                    String::from_utf8_lossy(&decode_string(block, &mut pos)?).into_owned()
                } else {
                    self.lookup(idx)?.name
                };
                let value = String::from_utf8_lossy(&decode_string(block, &mut pos)?).into_owned();
                out.push(HeaderField { name, value });
            }
        }
        Ok(out)
    }
}

/// Minimal encoder: indexed for exact static matches, otherwise
/// literal-without-indexing using a static name when available.
pub fn encode_headers(headers: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, value) in headers {
        let exact = STATIC_TABLE
            .iter()
            .position(|(n, v)| n == name && v == value)
            .map(|i| i + 1);
        if let Some(idx) = exact {
            encode_int(&mut out, idx, 7, 0x80);
            continue;
        }
        let name_idx = STATIC_TABLE
            .iter()
            .position(|(n, _)| n == name)
            .map(|i| i + 1)
            .unwrap_or(0);
        encode_int(&mut out, name_idx, 4, 0x00);
        if name_idx == 0 {
            encode_string(&mut out, name.as_bytes());
        }
        encode_string(&mut out, value.as_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let cleaned: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
        (0..cleaned.len() / 2)
            .map(|i| u8::from_str_radix(&cleaned[i * 2..i * 2 + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn huffman_roundtrip_and_rfc_example() {
        // RFC 7541 C.4.1: "www.example.com" huffman = f1e3 c2e5 f23a 6ba0 ab90 f4ff
        let enc = huffman_encode(b"www.example.com");
        assert_eq!(enc, hex("f1e3c2e5f23a6ba0ab90f4ff"));
        assert_eq!(huffman_decode(&enc).unwrap(), b"www.example.com");
        // no padding > 7 bits / bad padding rejected
        assert!(huffman_decode(&[0xff]).is_err());
    }

    #[test]
    fn integer_rfc_examples() {
        // RFC 7541 C.1
        let mut pos = 0;
        assert_eq!(decode_int(&hex("0a"), &mut pos, 5).unwrap(), 10);
        let mut pos = 0;
        assert_eq!(decode_int(&hex("1f9a0a"), &mut pos, 5).unwrap(), 1337);
        let mut out = Vec::new();
        encode_int(&mut out, 1337, 5, 0);
        assert_eq!(out, hex("1f9a0a"));
        let mut out = Vec::new();
        encode_int(&mut out, 10, 5, 0);
        assert_eq!(out, hex("0a"));
    }

    #[test]
    fn request_examples_rfc_c3() {
        // First request: 8286 8441 0f77 7777 2e65 7861 6d70 6c65
        //                 2e63 6f6d   -> :method GET, :scheme http,
        //                 :path /, :authority www.example.com
        let mut d = Decoder::new(4096);
        let block = hex("828684410f7777772e6578616d706c652e636f6d");
        let fields = d.decode(&block, 64).unwrap();
        let pairs: Vec<(&str, &str)> = fields.iter().map(|f| (f.name.as_str(), f.value.as_str())).collect();
        assert_eq!(pairs, [
            (":method", "GET"),
            (":scheme", "http"),
            (":path", "/"),
            (":authority", "www.example.com"),
        ]);
        assert_eq!(d.table.len(), 1);
        // Second request (C.3.2): :path / via dynamic-table index.
        let block = hex("828684be58086e6f2d6361636865");
        let fields = d.decode(&block, 64).unwrap();
        let pairs: Vec<(&str, &str)> = fields.iter().map(|f| (f.name.as_str(), f.value.as_str())).collect();
        assert_eq!(pairs, [
            (":method", "GET"),
            (":scheme", "http"),
            (":path", "/"),
            (":authority", "www.example.com"),
            ("cache-control", "no-cache"),
        ]);
    }

    #[test]
    fn request_examples_rfc_c4_huffman() {
        // C.4.1 (verified against the RFC text): all-literal with the
        // authority value Huffman-encoded.
        let mut d = Decoder::new(4096);
        let block = hex("828684418cf1e3c2e5f23a6ba0ab90f4ff");
        let fields = d.decode(&block, 64).unwrap();
        let pairs: Vec<(&str, &str)> = fields.iter().map(|f| (f.name.as_str(), f.value.as_str())).collect();
        assert_eq!(pairs, [
            (":method", "GET"),
            (":scheme", "http"),
            (":path", "/"),
            (":authority", "www.example.com"),
        ]);
    }

    #[test]
    fn response_examples_rfc_c6_huffman() {
        // C.6.1 (verified against the RFC text): :status 302,
        // cache-control private, date, location https://www.example.com.
        let mut d = Decoder::new(4096);
        let block = hex("488264025885aec3771a4b6196d07abe941054d444a8200595040b8166e082a62d1bff6e919d29ad171863c78f0b97c8e9ae82ae43d3");
        let fields = d.decode(&block, 64).unwrap();
        assert_eq!(fields[0], HeaderField { name: ":status".into(), value: "302".into() });
        assert_eq!(fields[1], HeaderField { name: "cache-control".into(), value: "private".into() });
        assert_eq!(fields[2].name, "date");
        assert_eq!(fields[3].name, "location");
        assert_eq!(fields[3].value, "https://www.example.com");
    }

    #[test]
    fn bad_index_rejected() {
        let mut d = Decoder::new(4096);
        // Indexed field with index 99 (beyond static+dynamic).
        assert_eq!(d.decode(&[0x80 | 99], 64), Err(HpackError::BadIndex));
    }

    #[test]
    fn table_size_update_bounded() {
        let mut d = Decoder::new(4096);
        // Dynamic table size update to 8192 exceeds the protocol limit.
        let mut block = Vec::new();
        encode_int(&mut block, 8192, 5, 0x20);
        assert_eq!(d.decode(&block, 64), Err(HpackError::TableOverflow));
        let mut block = Vec::new();
        encode_int(&mut block, 512, 5, 0x20);
        assert!(d.decode(&block, 64).is_ok());
    }

    #[test]
    fn truncated_and_oversized_rejected() {
        let mut d = Decoder::new(4096);
        assert_eq!(d.decode(&[0x41, 0x05, b'a'], 64), Err(HpackError::Truncated));
        // Literal name length over MAX_STRING
        let mut block = vec![0x40];
        encode_int(&mut block, MAX_STRING + 1, 7, 0);
        assert_eq!(d.decode(&block, 64), Err(HpackError::StringTooLong));
    }

    #[test]
    fn encoder_decoder_roundtrip() {
        let headers = [(":method", "GET"), (":path", "/x"), ("x-custom", "v1")];
        let block = encode_headers(&headers);
        let mut d = Decoder::new(4096);
        let fields = d.decode(&block, 64).unwrap();
        let pairs: Vec<(&str, &str)> = fields.iter().map(|f| (f.name.as_str(), f.value.as_str())).collect();
        assert_eq!(pairs, headers.to_vec());
    }
}
