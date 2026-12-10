// SPDX-License-Identifier: LGPL-2.1-or-later
//! Official VideoLAN VLC Logo Loader (directly embedded from `vlc/share/icons/`).

use alloc::{vec, vec::Vec};

const OFFICIAL_VLC_XPM: &str = include_str!("../../../../vlc/share/icons/32x32/vlc.xpm");
const OFFICIAL_VLC_PNG: &[u8] = include_bytes!("../../../../vlc/share/icons/128x128/vlc.png");

pub struct OfficialLogos {
    pub icon_32: [u32; 32 * 32],
    pub logo_128: Vec<u32>,
    pub logo_w: u32,
    pub logo_h: u32,
}

impl OfficialLogos {
    pub fn load() -> Self {
        let icon_32 = parse_xpm_32x32(OFFICIAL_VLC_XPM);
        let (logo_128, logo_w, logo_h) = decode_png_rgba(OFFICIAL_VLC_PNG).unwrap_or_else(|| {
            (Vec::new(), 0, 0)
        });
        Self {
            icon_32,
            logo_128,
            logo_w,
            logo_h,
        }
    }
}

fn hex_nibble(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => 10 + (b - b'a'),
        b'A'..=b'F' => 10 + (b - b'A'),
        _ => 0,
    }
}

fn hex_byte(a: u8, b: u8) -> u8 {
    (hex_nibble(a) << 4) | hex_nibble(b)
}

fn parse_xpm_32x32(xpm: &str) -> [u32; 32 * 32] {
    let mut pixels = [0u32; 32 * 32];
    let mut strings: Vec<&[u8]> = Vec::new();
    for line in xpm.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix('"') {
            if let Some(end) = rest.rfind('"') {
                strings.push(&rest.as_bytes()[..end]);
            }
        }
    }
    if strings.is_empty() {
        return pixels;
    }

    // Header: "32 32 144 2"
    let header_str = core::str::from_utf8(strings[0]).unwrap_or("");
    let mut nums = header_str.split_ascii_whitespace().filter_map(|s| s.parse::<usize>().ok());
    let w = nums.next().unwrap_or(32).min(32);
    let h = nums.next().unwrap_or(32).min(32);
    let ncolors = nums.next().unwrap_or(0);
    let cpp = nums.next().unwrap_or(2).max(1);

    let mut palette: Vec<([u8; 4], u32)> = Vec::with_capacity(ncolors);
    for idx in 1..=(ncolors.min(strings.len().saturating_sub(1))) {
        let row = strings[idx];
        if row.len() < cpp {
            continue;
        }
        let mut key = [0u8; 4];
        let klen = cpp.min(4);
        key[..klen].copy_from_slice(&row[..klen]);
        let rest = core::str::from_utf8(&row[cpp..]).unwrap_or("");
        let color = if rest.contains("None") {
            0x0000_0000
        } else if let Some(hash_pos) = rest.find('#') {
            let hex = rest[hash_pos + 1..].trim().as_bytes();
            if hex.len() >= 12 {
                let r = hex_byte(hex[0], hex[1]);
                let g = hex_byte(hex[4], hex[5]);
                let b = hex_byte(hex[8], hex[9]);
                0xFF00_0000 | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
            } else if hex.len() >= 6 {
                let r = hex_byte(hex[0], hex[1]);
                let g = hex_byte(hex[2], hex[3]);
                let b = hex_byte(hex[4], hex[5]);
                0xFF00_0000 | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
            } else {
                0x0000_0000
            }
        } else {
            0x0000_0000
        };
        palette.push((key, color));
    }

    let pix_start = 1 + ncolors;
    for y in 0..h {
        let Some(row) = strings.get(pix_start + y) else { break };
        for x in 0..w {
            let off = x * cpp;
            if off + cpp > row.len() {
                break;
            }
            let mut key = [0u8; 4];
            let klen = cpp.min(4);
            key[..klen].copy_from_slice(&row[off..off + klen]);
            if let Some((_, col)) = palette.iter().find(|(k, _)| *k == key) {
                pixels[y * 32 + x] = *col;
            }
        }
    }
    pixels
}

/* ================= Minimal Pure-Rust PNG + RFC 1951 Inflate ================= */

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_buf: u32,
    bit_cnt: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_buf: 0,
            bit_cnt: 0,
        }
    }

    fn ensure(&mut self, n: u8) -> bool {
        while self.bit_cnt < n {
            if self.byte_pos >= self.data.len() {
                return false;
            }
            self.bit_buf |= (self.data[self.byte_pos] as u32) << self.bit_cnt;
            self.byte_pos += 1;
            self.bit_cnt += 8;
        }
        true
    }

    fn read_bits(&mut self, n: u8) -> Option<u32> {
        if n == 0 {
            return Some(0);
        }
        if !self.ensure(n) {
            return None;
        }
        let val = self.bit_buf & ((1u32 << n) - 1);
        self.bit_buf >>= n;
        self.bit_cnt -= n;
        Some(val)
    }

    fn align_byte(&mut self) {
        let drop = self.bit_cnt % 8;
        self.bit_buf >>= drop;
        self.bit_cnt -= drop;
    }

    fn read_u16_le_aligned(&mut self) -> Option<u16> {
        self.align_byte();
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Some(lo | (hi << 8))
    }
}

struct HuffTable {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffTable {
    fn from_lengths(lengths: &[u8]) -> Option<Self> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            if l > 0 && (l as usize) < 16 {
                counts[l as usize] += 1;
            }
        }
        let mut offsets = [0u16; 16];
        let mut total = 0u16;
        for bits in 1..16 {
            offsets[bits] = total;
            total += counts[bits];
        }
        let mut symbols = vec![0u16; total as usize];
        for (sym, &l) in lengths.iter().enumerate() {
            if l > 0 && (l as usize) < 16 {
                let idx = offsets[l as usize] as usize;
                offsets[l as usize] += 1;
                if idx < symbols.len() {
                    symbols[idx] = sym as u16;
                }
            }
        }
        Some(Self { counts, symbols })
    }

    fn decode(&self, br: &mut BitReader) -> Option<u16> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for len in 1..=15 {
            code |= br.read_bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return self.symbols.get((index + (code - first)) as usize).copied();
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        None
    }
}

fn inflate_zlib(zlib: &[u8]) -> Option<Vec<u8>> {
    if zlib.len() < 6 || (zlib[0] & 0x0F) != 8 {
        return None;
    }
    let start = if (zlib[1] & 0x20) != 0 { 6 } else { 2 };
    let mut br = BitReader::new(&zlib[start..]);
    let mut out = Vec::new();

    const LEN_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    const CL_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];

    loop {
        let bfinal = br.read_bits(1)?;
        let btype = br.read_bits(2)?;
        if btype == 0 {
            let len = br.read_u16_le_aligned()? as usize;
            let _nlen = br.read_u16_le_aligned()?;
            for _ in 0..len {
                out.push(br.read_bits(8)? as u8);
            }
        } else if btype == 1 || btype == 2 {
            let (lit_table, dist_table) = if btype == 1 {
                let mut lit_lens = [0u8; 288];
                lit_lens[0..144].fill(8);
                lit_lens[144..256].fill(9);
                lit_lens[256..280].fill(7);
                lit_lens[280..288].fill(8);
                let dist_lens = [5u8; 32];
                (HuffTable::from_lengths(&lit_lens)?, HuffTable::from_lengths(&dist_lens)?)
            } else {
                let hlit = br.read_bits(5)? as usize + 257;
                let hdist = br.read_bits(5)? as usize + 1;
                let hclen = br.read_bits(4)? as usize + 4;
                let mut cl_lens = [0u8; 19];
                for i in 0..hclen {
                    cl_lens[CL_ORDER[i]] = br.read_bits(3)? as u8;
                }
                let cl_table = HuffTable::from_lengths(&cl_lens)?;
                let total = hlit + hdist;
                let mut lens = Vec::with_capacity(total);
                while lens.len() < total {
                    let sym = cl_table.decode(&mut br)?;
                    match sym {
                        0..=15 => lens.push(sym as u8),
                        16 => {
                            let rep = br.read_bits(2)? as usize + 3;
                            let prev = *lens.last()?;
                            for _ in 0..rep {
                                lens.push(prev);
                            }
                        }
                        17 => {
                            let rep = br.read_bits(3)? as usize + 3;
                            for _ in 0..rep {
                                lens.push(0);
                            }
                        }
                        18 => {
                            let rep = br.read_bits(7)? as usize + 11;
                            for _ in 0..rep {
                                lens.push(0);
                            }
                        }
                        _ => return None,
                    }
                }
                (
                    HuffTable::from_lengths(&lens[..hlit])?,
                    HuffTable::from_lengths(&lens[hlit..hlit + hdist])?,
                )
            };

            loop {
                let sym = lit_table.decode(&mut br)?;
                if sym < 256 {
                    out.push(sym as u8);
                } else if sym == 256 {
                    break;
                } else {
                    let lidx = (sym as usize).checked_sub(257)?;
                    if lidx >= LEN_BASE.len() {
                        return None;
                    }
                    let length = LEN_BASE[lidx] as usize + br.read_bits(LEN_EXTRA[lidx])? as usize;
                    let dsym = dist_table.decode(&mut br)? as usize;
                    if dsym >= DIST_BASE.len() {
                        return None;
                    }
                    let dist = DIST_BASE[dsym] as usize + br.read_bits(DIST_EXTRA[dsym])? as usize;
                    if dist == 0 || dist > out.len() {
                        return None;
                    }
                    for _ in 0..length {
                        let b = out[out.len() - dist];
                        out.push(b);
                    }
                }
            }
        } else {
            return None;
        }
        if bfinal == 1 {
            break;
        }
    }
    Some(out)
}

#[inline]
fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i32 + b as i32 - c as i32;
    let pa = (p - a as i32).abs();
    let pb = (p - b as i32).abs();
    let pc = (p - c as i32).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn decode_png_rgba(png: &[u8]) -> Option<(Vec<u32>, u32, u32)> {
    const SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if png.len() < 33 || png[..8] != SIG {
        return None;
    }
    let mut pos = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut idat = Vec::new();

    while pos + 12 <= png.len() {
        let len = u32::from_be_bytes([png[pos], png[pos + 1], png[pos + 2], png[pos + 3]]) as usize;
        let kind = &png[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start.checked_add(len)?;
        if data_end + 4 > png.len() {
            break;
        }
        let chunk = &png[data_start..data_end];
        if kind == b"IHDR" && chunk.len() >= 13 {
            width = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            height = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            if chunk[8] != 8 || chunk[9] != 6 {
                return None;
            }
        } else if kind == b"IDAT" {
            idat.extend_from_slice(chunk);
        } else if kind == b"IEND" {
            break;
        }
        pos = data_end + 4;
    }

    if width == 0 || height == 0 || idat.is_empty() {
        return None;
    }

    let raw = inflate_zlib(&idat)?;
    let bpp = 4usize;
    let stride = (width as usize) * bpp;
    let expected = (height as usize) * (stride + 1);
    if raw.len() < expected {
        return None;
    }

    let mut recon = vec![0u8; (height as usize) * stride];
    for y in 0..height as usize {
        let ftype = raw[y * (stride + 1)];
        let src = &raw[y * (stride + 1) + 1..y * (stride + 1) + 1 + stride];
        let row_off = y * stride;
        for x in 0..stride {
            let a = if x >= bpp { recon[row_off + x - bpp] } else { 0 };
            let b = if y > 0 { recon[(y - 1) * stride + x] } else { 0 };
            let c = if x >= bpp && y > 0 { recon[(y - 1) * stride + x - bpp] } else { 0 };
            recon[row_off + x] = match ftype {
                0 => src[x],
                1 => src[x].wrapping_add(a),
                2 => src[x].wrapping_add(b),
                3 => src[x].wrapping_add(((a as u16 + b as u16) >> 1) as u8),
                4 => src[x].wrapping_add(paeth(a, b, c)),
                _ => return None,
            };
        }
    }

    let mut argb = Vec::with_capacity((width * height) as usize);
    for px in recon.chunks_exact(4) {
        let r = px[0] as u32;
        let g = px[1] as u32;
        let b = px[2] as u32;
        let a = px[3] as u32;
        argb.push((a << 24) | (r << 16) | (g << 8) | b);
    }
    Some((argb, width, height))
}
