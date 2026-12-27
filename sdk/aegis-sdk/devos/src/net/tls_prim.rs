//! TLS 1.3 primitives and X.509 parsing (pure, host-testable).
//!
//! Scope (V1, fail-closed): X25519 key exchange, ChaCha20-Poly1305
//! record protection, HKDF-SHA-256. Certificate *signature*
//! verification lives in `tls.rs` (kernel RSA); this module parses
//! certificates and matches hostnames only.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

use crate::zyrix::sha256::Sha256;

// ---------- SHA-256 HMAC / HKDF ----------

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = crate::zyrix::sha256::sha256(key);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner_pad = [0u8; 64];
    let mut outer_pad = [0u8; 64];
    for i in 0..64 {
        inner_pad[i] = key_block[i] ^ 0x36;
        outer_pad[i] = key_block[i] ^ 0x5c;
    }
    let mut inner = Sha256::new();
    inner.update(&inner_pad);
    inner.update(data);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(&outer_pad);
    outer.update(&inner_hash);
    outer.finalize()
}

pub fn hkdf_extract(salt: Option<&[u8]>, ikm: &[u8]) -> [u8; 32] {
    match salt {
        Some(s) => hmac_sha256(s, ikm),
        None => hmac_sha256(&[0u8; 32], ikm),
    }
}

pub fn hkdf_expand(prk: &[u8; 32], info: &[u8], out: &mut [u8]) {
    let mut t: Vec<u8> = Vec::new();
    let mut counter: u8 = 1;
    let mut written = 0usize;
    while written < out.len() {
        let mut data: Vec<u8> = Vec::new();
        data.extend_from_slice(&t);
        data.extend_from_slice(info);
        data.push(counter);
        t = hmac_sha256(prk, &data).to_vec();
        let take = (out.len() - written).min(32);
        out[written..written + take].copy_from_slice(&t[..take]);
        written += take;
        counter = counter.wrapping_add(1);
    }
}

pub fn hkdf_expand_label(secret: &[u8; 32], label: &[u8], context: &[u8], out: &mut [u8]) {
    // TLS 1.3 HKDF-Expand-Label structure (RFC 8446 §7.1).
    let mut info: Vec<u8> = Vec::new();
    info.extend_from_slice(&(out.len() as u16).to_be_bytes());
    let full_label_len = 6 + label.len();
    info.push(full_label_len as u8);
    info.extend_from_slice(b"tls13 ");
    info.extend_from_slice(label);
    info.push(context.len() as u8);
    info.extend_from_slice(context);
    hkdf_expand(secret, &info, out);
}

pub fn derive_secret(secret: &[u8; 32], label: &[u8], transcript_hash: &[u8; 32]) -> [u8; 32] {
    let mut out = [0u8; 32];
    hkdf_expand_label(secret, label, transcript_hash, &mut out);
    out
}

// ---------- X25519 (radix-51, RFC 7748) ----------

const FE_MASK: u64 = (1u64 << 51) - 1;
const P_LIMBS: [u64; 5] = [
    (1u64 << 51) - 19,
    (1u64 << 51) - 1,
    (1u64 << 51) - 1,
    (1u64 << 51) - 1,
    (1u64 << 51) - 1,
];

type Fe = [u64; 5];

fn fe_carry(mut f: Fe) -> Fe {
    for _ in 0..3 {
        let carry0 = f[0] >> 51;
        f[0] &= FE_MASK;
        f[1] = f[1].wrapping_add(carry0);
        for i in 1..5 {
            let carry = f[i] >> 51;
            f[i] &= FE_MASK;
            let add = if i == 4 {
                carry.wrapping_mul(19)
            } else {
                carry
            };
            f[(i + 1) % 5] = f[(i + 1) % 5].wrapping_add(add);
        }
    }
    f
}

fn fe_add(a: &Fe, b: &Fe) -> Fe {
    let mut out = [0u64; 5];
    for i in 0..5 {
        out[i] = a[i].wrapping_add(b[i]);
    }
    fe_carry(out)
}

fn fe_sub(a: &Fe, b: &Fe) -> Fe {
    // a + 2p - b
    let mut out = [0u64; 5];
    for i in 0..5 {
        out[i] = a[i]
            .wrapping_add(P_LIMBS[i].wrapping_mul(2))
            .wrapping_sub(b[i]);
    }
    fe_carry(out)
}

fn fe_mul(a: &Fe, b: &Fe) -> Fe {
    let x: [u128; 5] = [
        a[0] as u128,
        a[1] as u128,
        a[2] as u128,
        a[3] as u128,
        a[4] as u128,
    ];
    let y: [u128; 5] = [
        b[0] as u128,
        b[1] as u128,
        b[2] as u128,
        b[3] as u128,
        b[4] as u128,
    ];
    let mut c = [0u128; 5];
    c[0] = x[0] * y[0] + 19 * (x[1] * y[4] + x[2] * y[3] + x[3] * y[2] + x[4] * y[1]);
    c[1] = x[0] * y[1] + x[1] * y[0] + 19 * (x[2] * y[4] + x[3] * y[3] + x[4] * y[2]);
    c[2] = x[0] * y[2] + x[1] * y[1] + x[2] * y[0] + 19 * (x[3] * y[4] + x[4] * y[3]);
    c[3] = x[0] * y[3] + x[1] * y[2] + x[2] * y[1] + x[3] * y[0] + 19 * (x[4] * y[4]);
    c[4] = x[0] * y[4] + x[1] * y[3] + x[2] * y[2] + x[3] * y[1] + x[4] * y[0];
    // Coefficients are already folded mod p (terms at 2^255 multiples
    // carry the factor 19 above); c[3]/c[4] sit at 2^153/2^204 and
    // need no further folding — only carry normalization.
    let mut v = c;
    for _ in 0..4 {
        let carry0 = v[0] >> 51;
        v[0] &= FE_MASK as u128;
        v[1] += carry0;
        for i in 1..5 {
            let carry = v[i] >> 51;
            v[i] &= FE_MASK as u128;
            let add = if i == 4 { carry * 19 } else { carry };
            v[(i + 1) % 5] += add;
        }
    }
    let mut out = [0u64; 5];
    for i in 0..5 {
        out[i] = v[i] as u64;
    }
    let reduced = fe_carry(out);
    // Conditional subtract p.
    let mut t = [0u64; 5];
    let mut borrow: i128 = 0;
    for i in 0..5 {
        let mut v = reduced[i] as i128 - P_LIMBS[i] as i128 - borrow;
        if v < 0 {
            v += 1i128 << 51;
            borrow = 1;
        } else {
            borrow = 0;
        }
        t[i] = v as u64;
    }
    if borrow == 0 {
        fe_carry(t)
    } else {
        reduced
    }
}

fn fe_sq(a: &Fe) -> Fe {
    fe_mul(a, a)
}

fn fe_invert(a: &Fe) -> Fe {
    // a^(p-2) with p-2 = 2^255 - 21.
    let mut result: Fe = [1, 0, 0, 0, 0];
    for i in (0..255).rev() {
        result = fe_sq(&result);
        let bit = if i < 5 {
            (11u32 >> i) & 1 == 1
        } else {
            i != 255
        };
        // Bits 5..=254 of 2^255-21 are all 1; bit 255 is 0 (loop stops at 254).
        let bit = if i < 5 { bit } else { true };
        if bit {
            result = fe_mul(&result, a);
        }
    }
    result
}

fn fe_cswap(a: &mut Fe, b: &mut Fe, bit: u64) {
    let mask = 0u64.wrapping_sub(bit);
    for i in 0..5 {
        let xor = mask & (a[i] ^ b[i]);
        a[i] ^= xor;
        b[i] ^= xor;
    }
}

fn fe_from_bytes(bytes: &[u8; 32]) -> Fe {
    let mut out = [0u64; 5];
    for i in 0..5 {
        let bitpos = i * 51;
        let bytepos = bitpos / 8;
        let shift = bitpos % 8;
        let mut v: u128 = 0;
        for k in 0..8 {
            if bytepos + k < 32 {
                v |= (bytes[bytepos + k] as u128) << (8 * k);
            }
        }
        out[i] = ((v >> shift) & FE_MASK as u128) as u64;
    }
    out
}

fn fe_to_bytes(f_in: &Fe) -> [u8; 32] {
    let f = fe_carry(*f_in);
    let mut words = [0u64; 4];
    for i in 0..5 {
        let bitpos = i * 51;
        let word = bitpos / 64;
        let off = bitpos % 64;
        let v = f[i] as u128;
        words[word] = words[word].wrapping_add((v << off) as u64);
        if word + 1 < 4 && off > 13 {
            words[word + 1] = words[word + 1].wrapping_add((v >> (64 - off)) as u64);
        }
    }
    let mut out = [0u8; 32];
    for (i, w) in words.iter().enumerate() {
        out[i * 8..i * 8 + 8].copy_from_slice(&w.to_le_bytes());
    }
    out
}

pub fn x25519(scalar: &[u8; 32], u_bytes: &[u8; 32]) -> [u8; 32] {
    let mut k = *scalar;
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;
    let mut u = *u_bytes;
    u[31] &= 127;
    let x1 = fe_from_bytes(&u);
    let mut x2: Fe = [1, 0, 0, 0, 0];
    let mut z2: Fe = [0; 5];
    let mut x3 = x1;
    let mut z3: Fe = [1, 0, 0, 0, 0];
    let mut swap: u64 = 0;
    for t in (0..255).rev() {
        let kt = ((k[t / 8] >> (t % 8)) & 1) as u64;
        swap ^= kt;
        fe_cswap(&mut x2, &mut x3, swap);
        fe_cswap(&mut z2, &mut z3, swap);
        swap = kt;
        let a = fe_add(&x2, &z2);
        let aa = fe_sq(&a);
        let b = fe_sub(&x2, &z2);
        let bb = fe_sq(&b);
        let e = fe_sub(&aa, &bb);
        let c = fe_add(&x3, &z3);
        let d = fe_sub(&x3, &z3);
        let da = fe_mul(&d, &a);
        let cb = fe_mul(&c, &b);
        let da_plus_cb = fe_add(&da, &cb);
        x3 = fe_sq(&da_plus_cb);
        let da_minus_cb = fe_sub(&da, &cb);
        z3 = fe_mul(&x1, &fe_sq(&da_minus_cb));
        x2 = fe_mul(&aa, &bb);
        // z2 = E * (AA + a24 * E), a24 = 121665 (field multiply: limbwise
        // u64 scaling would overflow)
        let a24e = fe_mul(&e, &[121665, 0, 0, 0, 0]);
        let aa_plus = fe_add(&aa, &a24e);
        z2 = fe_mul(&e, &aa_plus);
    }
    fe_cswap(&mut x2, &mut x3, swap);
    fe_cswap(&mut z2, &mut z3, swap);
    let inv = fe_invert(&z2);
    fe_to_bytes(&fe_mul(&x2, &inv))
}

pub fn x25519_base(scalar: &[u8; 32]) -> [u8; 32] {
    let mut u = [0u8; 32];
    u[0] = 9;
    x25519(scalar, &u)
}

// ---------- ChaCha20-Poly1305 (RFC 8439) ----------

fn chacha_block(key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> [u8; 64] {
    let mut state = [0u32; 16];
    state[0] = 0x6170_7865;
    state[1] = 0x3320_646e;
    state[2] = 0x7962_2d32;
    state[3] = 0x6b20_6574;
    for i in 0..8 {
        state[4 + i] = u32::from_le_bytes(key[i * 4..i * 4 + 4].try_into().unwrap());
    }
    state[12] = counter;
    for i in 0..3 {
        state[13 + i] = u32::from_le_bytes(nonce[i * 4..i * 4 + 4].try_into().unwrap());
    }
    let initial = state;
    fn qr(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
        s[a] = s[a].wrapping_add(s[b]);
        s[d] ^= s[a];
        s[d] = s[d].rotate_left(16);
        s[c] = s[c].wrapping_add(s[d]);
        s[b] ^= s[c];
        s[b] = s[b].rotate_left(12);
        s[a] = s[a].wrapping_add(s[b]);
        s[d] ^= s[a];
        s[d] = s[d].rotate_left(8);
        s[c] = s[c].wrapping_add(s[d]);
        s[b] ^= s[c];
        s[b] = s[b].rotate_left(7);
    }
    for _ in 0..10 {
        qr(&mut state, 0, 4, 8, 12);
        qr(&mut state, 1, 5, 9, 13);
        qr(&mut state, 2, 6, 10, 14);
        qr(&mut state, 3, 7, 11, 15);
        qr(&mut state, 0, 5, 10, 15);
        qr(&mut state, 1, 6, 11, 12);
        qr(&mut state, 2, 7, 8, 13);
        qr(&mut state, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        let v = state[i].wrapping_add(initial[i]);
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    out
}

fn chacha_xor(key: &[u8; 32], nonce: &[u8; 12], start_counter: u32, data: &mut [u8]) {
    let mut counter = start_counter;
    let mut offset = 0usize;
    while offset < data.len() {
        let block = chacha_block(key, nonce, counter);
        let take = (data.len() - offset).min(64);
        for i in 0..take {
            data[offset + i] ^= block[i];
        }
        offset += take;
        counter = counter.wrapping_add(1);
    }
}

// Poly1305 over GF(2^130-5), radix-2^44 limbs in u128.
type PolyLimbs = [u128; 3];
const POLY_MASK44: u128 = (1u128 << 44) - 1;

fn poly_from_block(block: &[u8], full: bool) -> PolyLimbs {
    let mut v: u128 = 0;
    for (i, &b) in block.iter().enumerate() {
        v |= (b as u128) << (8 * i);
    }
    let mut out = [
        v & POLY_MASK44,
        (v >> 44) & POLY_MASK44,
        (v >> 88) & POLY_MASK44,
    ];
    if full {
        out[2] += 1u128 << 40; // 2^128
    } else {
        let bit = block.len() * 8;
        add_bit(&mut out, bit);
    }
    out
}

fn add_bit(limbs: &mut PolyLimbs, bit: usize) {
    let idx = bit / 44;
    let off = bit % 44;
    limbs[idx] += 1u128 << off;
}

fn poly_add(a: &PolyLimbs, b: &PolyLimbs) -> PolyLimbs {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn poly_mul(a: &PolyLimbs, b: &PolyLimbs) -> PolyLimbs {
    let mut c = [0u128; 5];
    for i in 0..3 {
        for j in 0..3 {
            c[i + j] += a[i] * b[j];
        }
    }
    // Fold indices 3,4: 2^132 == 20, 2^176 == 20 * 2^44 (mod p).
    c[0] += 20 * c[3];
    c[1] += 20 * c[4];
    let mut out: PolyLimbs = [c[0], c[1], c[2]];
    for _ in 0..12 {
        let carry0 = out[0] >> 44;
        out[0] &= POLY_MASK44;
        out[1] += carry0;
        let carry1 = out[1] >> 44;
        out[1] &= POLY_MASK44;
        out[2] += carry1;
        let carry2 = out[2] >> 44;
        out[2] &= POLY_MASK44;
        out[0] += 20 * carry2;
        if out[0] <= POLY_MASK44 && out[1] <= POLY_MASK44 && out[2] <= POLY_MASK44 {
            // One more pass may still be needed for out[0] after the
            // fold above; loop continues unless fully stable: check by
            // verifying no limb exceeds the mask at pass start.
            if carry0 == 0 && carry1 == 0 && carry2 == 0 {
                break;
            }
        }
    }
    // Conditional subtract p = [2^44-5, 2^44-1, 2^42-1], repeated
    // until the representative is below p (the folded value can
    // exceed p by more than one multiple).
    let p: PolyLimbs = [POLY_MASK44 - 4, POLY_MASK44, (1u128 << 42) - 1];
    for _ in 0..8 {
        let ge = out[2] > p[2]
            || (out[2] == p[2] && out[1] > p[1])
            || (out[2] == p[2] && out[1] == p[1] && out[0] >= p[0]);
        if !ge {
            break;
        }
        let mut borrow: i128 = 0;
        for i in 0..3 {
            let mut v = out[i] as i128 - p[i] as i128 - borrow;
            if v < 0 {
                v += 1i128 << 44;
                borrow = 1;
            } else {
                borrow = 0;
            }
            out[i] = v as u128;
        }
    }
    out
}

fn poly_r_limbs(key: &[u8; 32]) -> PolyLimbs {
    let mut r = [0u8; 16];
    r.copy_from_slice(&key[..16]);
    r[3] &= 15;
    r[7] &= 15;
    r[11] &= 15;
    r[15] &= 15;
    r[4] &= 252;
    r[8] &= 252;
    r[12] &= 252;
    let mut v: u128 = 0;
    for (i, &b) in r.iter().enumerate() {
        v |= (b as u128) << (8 * i);
    }
    [
        v & POLY_MASK44,
        (v >> 44) & POLY_MASK44,
        (v >> 88) & POLY_MASK44,
    ]
}

pub fn poly1305_mac(msg: &[u8], key: &[u8; 32]) -> [u8; 16] {
    let r = poly_r_limbs(key);
    let mut s: u128 = 0;
    for (i, &b) in key[16..].iter().enumerate() {
        s |= (b as u128) << (8 * i);
    }
    let mut acc: PolyLimbs = [0, 0, 0];
    for chunk in msg.chunks(16) {
        let full = chunk.len() == 16;
        let block = poly_from_block(chunk, full);
        acc = poly_mul(&poly_add(&acc, &block), &r);
    }
    let acc128: u128 = acc[0].wrapping_add(acc[1] << 44).wrapping_add(acc[2] << 88);
    let tag = acc128.wrapping_add(s);
    tag.to_le_bytes()
}

fn pad16(data: &[u8]) -> usize {
    (16 - (data.len() % 16)) % 16
}

pub fn chacha_poly_seal(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let block0 = chacha_block(key, nonce, 0);
    let mut poly_key = [0u8; 32];
    poly_key.copy_from_slice(&block0[..32]);
    let mut ct = plaintext.to_vec();
    chacha_xor(key, nonce, 1, &mut ct);
    let mut mac_data: Vec<u8> = Vec::new();
    mac_data.extend_from_slice(aad);
    mac_data.resize(aad.len() + pad16(aad), 0);
    mac_data.extend_from_slice(&ct);
    mac_data.resize(mac_data.len() + pad16(&ct), 0);
    mac_data.extend_from_slice(&(aad.len() as u64).to_le_bytes());
    mac_data.extend_from_slice(&(ct.len() as u64).to_le_bytes());
    let tag = poly1305_mac(&mac_data, &poly_key);
    ct.extend_from_slice(&tag);
    ct
}

pub fn chacha_poly_open(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    ciphertext_and_tag: &[u8],
) -> Option<Vec<u8>> {
    if ciphertext_and_tag.len() < 16 {
        return None;
    }
    let (ct, tag) = ciphertext_and_tag.split_at(ciphertext_and_tag.len() - 16);
    let block0 = chacha_block(key, nonce, 0);
    let mut poly_key = [0u8; 32];
    poly_key.copy_from_slice(&block0[..32]);
    let mut mac_data: Vec<u8> = Vec::new();
    mac_data.extend_from_slice(aad);
    mac_data.resize(aad.len() + pad16(aad), 0);
    mac_data.extend_from_slice(ct);
    mac_data.resize(mac_data.len() + pad16(ct), 0);
    mac_data.extend_from_slice(&(aad.len() as u64).to_le_bytes());
    mac_data.extend_from_slice(&(ct.len() as u64).to_le_bytes());
    let expected = poly1305_mac(&mac_data, &poly_key);
    let mut diff = 0u8;
    for i in 0..16 {
        diff |= expected[i] ^ tag[i];
    }
    if diff != 0 {
        return None;
    }
    let mut pt = ct.to_vec();
    chacha_xor(key, nonce, 1, &mut pt);
    Some(pt)
}

// ---------- DER / X.509 parsing ----------

#[derive(Clone, Debug)]
pub struct Tlv<'a> {
    pub tag: u8,
    pub content: &'a [u8],
    pub full: &'a [u8],
}

pub struct DerReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> DerReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub fn is_done(&self) -> bool {
        self.pos == self.data.len()
    }

    pub fn next(&mut self) -> Option<Tlv<'a>> {
        let start = self.pos;
        let tag = *self.data.get(self.pos)?;
        if tag & 0x1F == 0x1F {
            return None; // multi-byte tags unsupported (fail closed)
        }
        self.pos += 1;
        let first_len = *self.data.get(self.pos)?;
        self.pos += 1;
        let len: usize = if first_len < 0x80 {
            first_len as usize
        } else {
            let n = (first_len & 0x7F) as usize;
            if n == 0 || n > 4 || self.pos + n > self.data.len() {
                return None;
            }
            let mut v = 0usize;
            for i in 0..n {
                v = (v << 8) | self.data[self.pos + i] as usize;
            }
            self.pos += n;
            v
        };
        if self.pos + len > self.data.len() {
            return None;
        }
        let content = &self.data[self.pos..self.pos + len];
        self.pos += len;
        Some(Tlv {
            tag,
            content,
            full: &self.data[start..self.pos],
        })
    }
}

pub fn der_children(content: &[u8]) -> Option<Vec<Tlv<'_>>> {
    let mut r = DerReader::new(content);
    let mut out = Vec::new();
    while !r.is_done() {
        out.push(r.next()?);
    }
    Some(out)
}

fn oid_is(content: &[u8], oid: &[u8]) -> bool {
    content == oid
}

pub const OID_SHA256_WITH_RSA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0B];
pub const OID_SHA384_WITH_RSA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0C];
pub const OID_SHA512_WITH_RSA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0D];
pub const OID_RSA_ENCRYPTION: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01];
pub const OID_RSA_PSS: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0A];
pub const OID_EC_PUBLIC_KEY: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01];
pub const OID_PRIME256V1: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07];
pub const OID_SECP384R1: &[u8] = &[0x2B, 0x81, 0x04, 0x00, 0x22];
pub const OID_ECDSA_SHA256: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02];
pub const OID_ECDSA_SHA384: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x03];
/// id-kp-serverAuth (1.3.6.1.5.5.7.3.1).
pub const OID_SERVER_AUTH: &[u8] = &[0x2B, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01];
/// anyExtendedKeyUsage (2.5.29.37.0).
pub const OID_ANY_EKU: &[u8] = &[0x55, 0x1D, 0x25, 0x00];

pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = y_adj - era * 400;
    let mp = ((m + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn der_time_to_unix(tag: u8, content: &[u8]) -> Option<i64> {
    let s = core::str::from_utf8(content).ok()?;
    let digits = |s: &str, a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (year, rest) = if tag == 0x17 {
        // UTCTime YYMMDDHHMMSSZ
        let yy = digits(s, 0, 2)?;
        (if yy < 50 { 2000 + yy } else { 1900 + yy }, &s[2..])
    } else if tag == 0x18 {
        (digits(s, 0, 4)?, &s[4..])
    } else {
        return None;
    };
    let month = digits(rest, 0, 2)? as u32;
    let day = digits(rest, 2, 4)? as u32;
    let hour = digits(rest, 4, 6)?;
    let min = digits(rest, 6, 8)?;
    let sec = digits(rest, 8, 10).unwrap_or(0);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86400 + hour * 3600 + min * 60 + sec)
}

#[derive(Clone, Debug)]
pub struct CertInfo {
    pub tbs_full: Vec<u8>,
    pub sig_alg_oid: Vec<u8>,
    pub signature: Vec<u8>,
    pub issuer_der: Vec<u8>,
    pub subject_der: Vec<u8>,
    pub not_before: i64,
    pub not_after: i64,
    pub san_dns: Vec<String>,
    /// iPAddress subjectAltName entries (4 bytes IPv4 or 16 bytes IPv6).
    pub san_ip: Vec<Vec<u8>>,
    pub is_ca: bool,
    /// basicConstraints pathLenConstraint, when present.
    pub path_len: Option<u32>,
    /// keyUsage bits, bit 0 = digitalSignature ... bit 5 = keyCertSign.
    pub key_usage: Option<u16>,
    /// extendedKeyUsage OID contents (raw OID body bytes).
    pub eku: Vec<Vec<u8>>,
    /// RSA public key: (modulus big-endian trimmed, exponent).
    pub rsa: Option<(Vec<u8>, u32)>,
    /// EC P-256 uncompressed point (65 bytes) when SPKI is EC.
    pub ec_point: Option<Vec<u8>>,
}

fn parse_spki(spki_content: &[u8], cert: &mut CertInfo) {
    let Some(children) = der_children(spki_content) else {
        return;
    };
    if children.len() != 2 {
        return;
    }
    let alg_children = der_children(children[0].content).unwrap_or_default();
    let oid = alg_children.first().map(|t| t.content).unwrap_or(&[]);
    let bitstring = children[1].content;
    if bitstring.first() != Some(&0) {
        return;
    }
    let pub_bytes = &bitstring[1..];
    if oid_is(oid, OID_RSA_ENCRYPTION) {
        // pub_bytes is the DER encoding of RSAPublicKey (a SEQUENCE TLV).
        let seq_tlv = DerReader::new(pub_bytes).next();
        let seq = seq_tlv.and_then(|t| der_children(t.content));
        if let Some(seq) = seq {
            if seq.len() == 2 {
                let mut modulus = seq[0].content.to_vec();
                while modulus.len() > 1 && modulus[0] == 0 {
                    modulus.remove(0);
                }
                let mut exp: u64 = 0;
                for &b in seq[1].content {
                    exp = (exp << 8) | b as u64;
                }
                if exp <= u32::MAX as u64 {
                    cert.rsa = Some((modulus, exp as u32));
                }
            }
        }
    } else if oid_is(oid, OID_EC_PUBLIC_KEY) {
        let params_oid = alg_children.get(1).map(|t| t.content).unwrap_or(&[]);
        if oid_is(params_oid, OID_PRIME256V1) || oid_is(params_oid, OID_SECP384R1) {
            cert.ec_point = Some(pub_bytes.to_vec());
        }
    }
}

pub fn parse_certificate(der: &[u8]) -> Option<CertInfo> {
    let mut top = DerReader::new(der);
    let cert = top.next()?;
    if cert.tag != 0x30 || !top.is_done() {
        return None;
    }
    let parts = der_children(cert.content)?;
    if parts.len() != 3 {
        return None;
    }
    let sig_alg_children = der_children(parts[1].content)?;
    let sig_alg_oid = sig_alg_children.first()?.content.to_vec();
    let sig_bits = parts[2].content;
    if sig_bits.first() != Some(&0) {
        return None;
    }
    let signature = sig_bits[1..].to_vec();
    let tbs = &parts[0];
    let fields = der_children(tbs.content)?;
    let mut idx = 0usize;
    if fields.first().map(|t| t.tag) == Some(0xA0) {
        idx = 1; // version [0] explicit
    }
    // serial, alg, issuer, validity, subject, spki, ...
    if fields.len() < idx + 6 {
        return None;
    }
    let issuer_der = fields[idx + 2].full.to_vec();
    let validity = der_children(fields[idx + 3].content)?;
    if validity.len() != 2 {
        return None;
    }
    let not_before = der_time_to_unix(validity[0].tag, validity[0].content)?;
    let not_after = der_time_to_unix(validity[1].tag, validity[1].content)?;
    let subject_der = fields[idx + 4].full.to_vec();
    let mut cert_info = CertInfo {
        tbs_full: tbs.full.to_vec(),
        sig_alg_oid,
        signature,
        issuer_der,
        subject_der,
        not_before,
        not_after,
        san_dns: Vec::new(),
        san_ip: Vec::new(),
        is_ca: false,
        path_len: None,
        key_usage: None,
        eku: Vec::new(),
        rsa: None,
        ec_point: None,
    };
    parse_spki(fields[idx + 5].content, &mut cert_info);
    for extra in &fields[idx + 6..] {
        if extra.tag != 0xA3 {
            continue;
        }
        let Some(ext_seqs) = der_children(extra.content) else {
            continue;
        };
        let Some(ext_seq) = ext_seqs.first() else {
            continue;
        };
        let Some(extensions) = der_children(ext_seq.content) else {
            continue;
        };
        for ext in &extensions {
            let Some(ext_fields) = der_children(ext.content) else {
                continue;
            };
            if ext_fields.len() < 2 {
                continue;
            }
            let oid = ext_fields[0].content;
            let value = &ext_fields[ext_fields.len() - 1];
            if value.tag != 0x04 {
                continue;
            }
            if oid == [0x55, 0x1D, 0x11] {
                if let Some(san_seq) = der_children(value.content) {
                    if let Some(names) = san_seq.first() {
                        if let Some(names) = der_children(names.content) {
                            for name in &names {
                                if name.tag == 0x82 {
                                    if let Ok(s) = core::str::from_utf8(name.content) {
                                        cert_info.san_dns.push(s.to_owned());
                                    }
                                } else if name.tag == 0x87 {
                                    // iPAddress: 4 bytes (IPv4) or 16 (IPv6).
                                    cert_info.san_ip.push(name.content.to_vec());
                                }
                            }
                        }
                    }
                }
            } else if oid == [0x55, 0x1D, 0x13] {
                if let Some(bc_seq) = der_children(value.content) {
                    if let Some(bc) = bc_seq.first() {
                        if let Some(items) = der_children(bc.content) {
                            for item in &items {
                                if item.tag == 0x01 && item.content.first() == Some(&0xFF) {
                                    cert_info.is_ca = true;
                                } else if item.tag == 0x02 && !item.content.is_empty() {
                                    let mut v: u64 = 0;
                                    for &b in item.content {
                                        v = (v << 8) | b as u64;
                                    }
                                    cert_info.path_len = Some(if v > u32::MAX as u64 {
                                        u32::MAX
                                    } else {
                                        v as u32
                                    });
                                }
                            }
                        }
                    }
                }
            } else if oid == [0x55, 0x1D, 0x0F] {
                // keyUsage BIT STRING.
                let mut r = DerReader::new(value.content);
                if let Some(bits) = r.next() {
                    if bits.tag == 0x03 && !bits.content.is_empty() {
                        let data = &bits.content[1..];
                        let mut mask: u16 = 0;
                        for i in 0..16usize {
                            let byte = i / 8;
                            if byte >= data.len() {
                                break;
                            }
                            if data[byte] & (0x80 >> (i % 8)) != 0 {
                                mask |= 1u16 << i;
                            }
                        }
                        cert_info.key_usage = Some(mask);
                    }
                }
            } else if oid == [0x55, 0x1D, 0x25] {
                // extKeyUsage SEQUENCE OF OID.
                let mut r = DerReader::new(value.content);
                if let Some(seq) = r.next() {
                    if seq.tag == 0x30 {
                        if let Some(oids) = der_children(seq.content) {
                            for o in &oids {
                                if o.tag == 0x06 {
                                    cert_info.eku.push(o.content.to_vec());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    Some(cert_info)
}

fn base64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

pub fn base64_decode(input: &[u8]) -> Option<Vec<u8>> {
    let mut out: Vec<u8> = Vec::new();
    let mut acc: u32 = 0;
    let mut nbits = 0u32;
    for &b in input {
        if b == b'=' {
            break;
        }
        if let Some(v) = base64_val(b) {
            acc = (acc << 6) | v as u32;
            nbits += 6;
            if nbits >= 8 {
                nbits -= 8;
                out.push((acc >> nbits) as u8);
            }
        }
    }
    Some(out)
}

pub fn pem_certificates(pem: &[u8]) -> Vec<Vec<u8>> {
    let text = match core::str::from_utf8(pem) {
        Ok(t) => t,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("-----BEGIN CERTIFICATE-----") {
        let after = &rest[start + 27..];
        let Some(end) = after.find("-----END CERTIFICATE-----") else {
            break;
        };
        let body = &after[..end];
        let mut bytes: Vec<u8> = Vec::new();
        let mut acc: u32 = 0;
        let mut nbits = 0u32;
        for &b in body.as_bytes() {
            if b == b'=' {
                break;
            }
            if let Some(v) = base64_val(b) {
                acc = (acc << 6) | v as u32;
                nbits += 6;
                if nbits >= 8 {
                    nbits -= 8;
                    bytes.push((acc >> nbits) as u8);
                }
            }
        }
        out.push(bytes);
        rest = &after[end..];
    }
    out
}

fn ascii_eq_icase(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .all(|(x, y)| x.eq_ignore_ascii_case(&y))
}

pub fn hostname_matches(pattern: &str, hostname: &str) -> bool {
    if let Some(suffix) = pattern.strip_prefix("*.") {
        // Exactly one left-most label.
        let Some((label, rest)) = hostname.split_once('.') else {
            return false;
        };
        !label.is_empty() && ascii_eq_icase(rest, suffix)
    } else {
        ascii_eq_icase(pattern, hostname)
    }
}

fn parse_ipv4_literal(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut count = 0usize;
    for octet in s.split('.') {
        if count >= 4 || octet.is_empty() || octet.len() > 3 {
            return None;
        }
        let mut v: u16 = 0;
        for b in octet.bytes() {
            if !b.is_ascii_digit() {
                return None;
            }
            v = v * 10 + (b - b'0') as u16;
        }
        if v > 255 {
            return None;
        }
        out[count] = v as u8;
        count += 1;
    }
    if count == 4 {
        Some(out)
    } else {
        None
    }
}

pub fn cert_matches_hostname(cert: &CertInfo, hostname: &str) -> bool {
    if let Some(ip) = parse_ipv4_literal(hostname) {
        return cert
            .san_ip
            .iter()
            .any(|raw| raw.len() == 4 && raw.as_slice() == &ip[..]);
    }
    cert.san_dns
        .iter()
        .any(|name| hostname_matches(name, hostname))
}

// ---------- ECDSA P-256 verification ----------

type U256 = [u64; 4];
const P256_P: U256 = [
    0xffffffffffffffff,
    0x00000000ffffffff,
    0x0000000000000000,
    0xffffffff00000001,
];
const P256_N: U256 = [
    0xf3b9cac2fc632551,
    0xbce6faada7179e84,
    0xffffffffffffffff,
    0xffffffff00000000,
];
const P256_GX: U256 = [
    0xf4a13945d898c296,
    0x77037d812deb33a0,
    0xf8bce6e563a440f2,
    0x6b17d1f2e12c4247,
];
const P256_GY: U256 = [
    0xcbb6406837bf51f5,
    0x2bce33576b315ece,
    0x8ee7eb4a7c0f9e16,
    0x4fe342e2fe1a7f9b,
];
const P256_B: U256 = [
    0x3bce3c3e27d2604b,
    0x651d06b0cc53b0f6,
    0xb3ebbd55769886bc,
    0x5ac635d8aa3a93e7,
];

fn u256_from_be(bytes: &[u8]) -> U256 {
    let mut out = [0u64; 4];
    if bytes.len() != 32 {
        return out;
    }
    for i in 0..4 {
        let off = 24 - i * 8;
        out[i] = u64::from_be_bytes(bytes[off..off + 8].try_into().unwrap());
    }
    out
}

#[allow(dead_code)]
fn u256_to_be(a: &U256) -> [u8; 32] {
    let mut out = [0u8; 32];
    for i in 0..4 {
        let off = 24 - i * 8;
        out[off..off + 8].copy_from_slice(&a[i].to_be_bytes());
    }
    out
}

fn u256_cmp(a: &U256, b: &U256) -> core::cmp::Ordering {
    for i in (0..4).rev() {
        if a[i] != b[i] {
            return a[i].cmp(&b[i]);
        }
    }
    core::cmp::Ordering::Equal
}

fn u256_add_raw(a: &U256, b: &U256) -> (U256, bool) {
    let mut out = [0u64; 4];
    let mut carry: u128 = 0;
    for i in 0..4 {
        let v = a[i] as u128 + b[i] as u128 + carry;
        out[i] = v as u64;
        carry = v >> 64;
    }
    (out, carry != 0)
}

fn u256_sub_raw(a: &U256, b: &U256) -> (U256, bool) {
    let mut out = [0u64; 4];
    let mut borrow: i128 = 0;
    for i in 0..4 {
        let mut v = a[i] as i128 - b[i] as i128 - borrow;
        if v < 0 {
            v += 1i128 << 64;
            borrow = 1;
        } else {
            borrow = 0;
        }
        out[i] = v as u64;
    }
    (out, borrow != 0)
}

fn u256_addmod(a: &U256, b: &U256, m: &U256) -> U256 {
    let (s, carry) = u256_add_raw(a, b);
    if carry || u256_cmp(&s, m) != core::cmp::Ordering::Less {
        u256_sub_raw(&s, m).0
    } else {
        s
    }
}

fn u256_submod(a: &U256, b: &U256, m: &U256) -> U256 {
    if u256_cmp(a, b) != core::cmp::Ordering::Less {
        u256_sub_raw(a, b).0
    } else {
        let p_minus_b = u256_sub_raw(m, b).0;
        u256_addmod(a, &p_minus_b, m)
    }
}

fn u256_mulmod(a: &U256, b: &U256, m: &U256) -> U256 {
    let mut result = [0u64; 4];
    for i in (0..256).rev() {
        result = u256_addmod(&result, &result, m);
        let bit = (b[i / 64] >> (i % 64)) & 1;
        if bit == 1 {
            result = u256_addmod(&result, a, m);
        }
    }
    result
}

fn u256_powmod(base: &U256, exp: &U256, m: &U256) -> U256 {
    let mut result = [1u64, 0, 0, 0];
    for i in (0..256).rev() {
        result = u256_mulmod(&result, &result, m);
        let bit = (exp[i / 64] >> (i % 64)) & 1;
        if bit == 1 {
            result = u256_mulmod(&result, base, m);
        }
    }
    result
}

fn u256_invmod(a: &U256, m: &U256) -> U256 {
    let exp = u256_sub_raw(m, &[2, 0, 0, 0]).0;
    u256_powmod(a, &exp, m)
}

fn u256_mul_small(a: &U256, k: u64, m: &U256) -> U256 {
    let mut result = [0u64; 4];
    for _ in 0..k {
        result = u256_addmod(&result, a, m);
    }
    result
}

#[derive(Clone, Copy)]
struct EcPoint {
    x: U256,
    y: U256,
    z: U256,
}

fn ec_double(p: &EcPoint) -> EcPoint {
    let zero = [0u64; 4];
    if p.z == zero || p.y == zero {
        return EcPoint {
            x: [1, 0, 0, 0],
            y: [1, 0, 0, 0],
            z: zero,
        };
    }
    let delta = u256_mulmod(&p.z, &p.z, &P256_P);
    let gamma = u256_mulmod(&p.y, &p.y, &P256_P);
    let beta = u256_mulmod(&p.x, &gamma, &P256_P);
    let x_minus = u256_submod(&p.x, &delta, &P256_P);
    let x_plus = u256_addmod(&p.x, &delta, &P256_P);
    let t = u256_mulmod(&x_minus, &x_plus, &P256_P);
    let alpha = u256_mul_small(&t, 3, &P256_P);
    let alpha2 = u256_mulmod(&alpha, &alpha, &P256_P);
    let beta8 = u256_mul_small(&beta, 8, &P256_P);
    let x3 = u256_submod(&alpha2, &beta8, &P256_P);
    let yz = u256_addmod(&p.y, &p.z, &P256_P);
    let yz2 = u256_mulmod(&yz, &yz, &P256_P);
    let z3 = u256_submod(&u256_submod(&yz2, &gamma, &P256_P), &delta, &P256_P);
    let beta4 = u256_mul_small(&beta, 4, &P256_P);
    let gamma2 = u256_mulmod(&gamma, &gamma, &P256_P);
    let gamma2_8 = u256_mul_small(&gamma2, 8, &P256_P);
    let y3 = u256_submod(
        &u256_mulmod(&alpha, &u256_submod(&beta4, &x3, &P256_P), &P256_P),
        &gamma2_8,
        &P256_P,
    );
    EcPoint { x: x3, y: y3, z: z3 }
}

fn ec_add(p: &EcPoint, q: &EcPoint) -> EcPoint {
    let zero = [0u64; 4];
    if p.z == zero {
        return *q;
    }
    if q.z == zero {
        return *p;
    }
    let z1z1 = u256_mulmod(&p.z, &p.z, &P256_P);
    let z2z2 = u256_mulmod(&q.z, &q.z, &P256_P);
    let u1 = u256_mulmod(&p.x, &z2z2, &P256_P);
    let u2 = u256_mulmod(&q.x, &z1z1, &P256_P);
    let s1 = u256_mulmod(&p.y, &u256_mulmod(&q.z, &z2z2, &P256_P), &P256_P);
    let s2 = u256_mulmod(&q.y, &u256_mulmod(&p.z, &z1z1, &P256_P), &P256_P);
    if u1 == u2 {
        if s1 != s2 {
            return EcPoint {
                x: [1, 0, 0, 0],
                y: [1, 0, 0, 0],
                z: zero,
            };
        }
        return ec_double(p);
    }
    let h = u256_submod(&u2, &u1, &P256_P);
    let two_h = u256_addmod(&h, &h, &P256_P);
    let i = u256_mulmod(&two_h, &two_h, &P256_P);
    let j = u256_mulmod(&h, &i, &P256_P);
    let r = u256_mul_small(&u256_submod(&s2, &s1, &P256_P), 2, &P256_P);
    let v = u256_mulmod(&u1, &i, &P256_P);
    let x3 = u256_submod(
        &u256_submod(&u256_mulmod(&r, &r, &P256_P), &j, &P256_P),
        &u256_mul_small(&v, 2, &P256_P),
        &P256_P,
    );
    let y3 = u256_submod(
        &u256_mulmod(&r, &u256_submod(&v, &x3, &P256_P), &P256_P),
        &u256_mul_small(&u256_mulmod(&s1, &j, &P256_P), 2, &P256_P),
        &P256_P,
    );
    let z_sum = u256_addmod(&p.z, &q.z, &P256_P);
    let z3 = u256_mulmod(
        &u256_submod(
            &u256_submod(
                &u256_mulmod(&z_sum, &z_sum, &P256_P),
                &z1z1,
                &P256_P,
            ),
            &z2z2,
            &P256_P,
        ),
        &h,
        &P256_P,
    );
    EcPoint { x: x3, y: y3, z: z3 }
}

fn ec_scalar_mul(k: &U256, px: &U256, py: &U256) -> EcPoint {
    let mut result = EcPoint {
        x: [1, 0, 0, 0],
        y: [1, 0, 0, 0],
        z: [0; 4],
    };
    let base = EcPoint {
        x: *px,
        y: *py,
        z: [1, 0, 0, 0],
    };
    for i in (0..256).rev() {
        result = ec_double(&result);
        let bit = (k[i / 64] >> (i % 64)) & 1;
        if bit == 1 {
            result = ec_add(&result, &base);
        }
    }
    result
}

fn ec_to_affine(p: &EcPoint) -> Option<(U256, U256)> {
    if p.z == [0u64; 4] {
        return None;
    }
    let zinv = u256_invmod(&p.z, &P256_P);
    let zinv2 = u256_mulmod(&zinv, &zinv, &P256_P);
    let zinv3 = u256_mulmod(&zinv2, &zinv, &P256_P);
    Some((
        u256_mulmod(&p.x, &zinv2, &P256_P),
        u256_mulmod(&p.y, &zinv3, &P256_P),
    ))
}

fn parse_der_uint(content: &[u8]) -> Option<U256> {
    let mut b = content;
    while b.len() > 1 && b[0] == 0 {
        b = &b[1..];
    }
    if b.len() > 32 || b.is_empty() {
        return None;
    }
    let mut padded = [0u8; 32];
    padded[32 - b.len()..].copy_from_slice(b);
    Some(u256_from_be(&padded))
}

/// ECDSA P-256/SHA-256 verification. `pub_point` is the 65-byte
/// uncompressed point from SPKI; `sig_der` is the DER signature.
pub fn ecdsa_p256_verify(pub_point: &[u8], hash: &[u8; 32], sig_der: &[u8]) -> bool {
    if pub_point.len() != 65 || pub_point[0] != 4 {
        return false;
    }
    let qx = u256_from_be(&pub_point[1..33]);
    let qy = u256_from_be(&pub_point[33..65]);
    // On-curve check: y^2 == x^3 - 3x + b (mod p)
    let lhs = u256_mulmod(&qy, &qy, &P256_P);
    let x3 = u256_mulmod(&u256_mulmod(&qx, &qx, &P256_P), &qx, &P256_P);
    let rhs = u256_addmod(
        &u256_submod(&x3, &u256_mul_small(&qx, 3, &P256_P), &P256_P),
        &P256_B,
        &P256_P,
    );
    if lhs != rhs {
        return false;
    }
    let mut top = DerReader::new(sig_der);
    let Some(seq) = top.next() else { return false };
    if seq.tag != 0x30 || !top.is_done() {
        return false;
    }
    let Some(parts) = der_children(seq.content) else {
        return false;
    };
    if parts.len() != 2 || parts[0].tag != 0x02 || parts[1].tag != 0x02 {
        return false;
    }
    let (Some(r), Some(s)) = (parse_der_uint(parts[0].content), parse_der_uint(parts[1].content)) else {
        return false;
    };
    let zero = [0u64; 4];
    if r == zero || s == zero {
        return false;
    }
    if u256_cmp(&r, &P256_N) != core::cmp::Ordering::Less
        || u256_cmp(&s, &P256_N) != core::cmp::Ordering::Less
    {
        return false;
    }
    let z = u256_from_be(hash);
    let w = u256_invmod(&s, &P256_N);
    let u1 = u256_mulmod(&z, &w, &P256_N);
    let u2 = u256_mulmod(&r, &w, &P256_N);
    let p1 = ec_scalar_mul(&u1, &P256_GX, &P256_GY);
    let p2 = ec_scalar_mul(&u2, &qx, &qy);
    let sum = ec_add(&p1, &p2);
    let Some((x, _y)) = ec_to_affine(&sum) else {
        return false;
    };
    let v = if u256_cmp(&x, &P256_N) != core::cmp::Ordering::Less {
        u256_sub_raw(&x, &P256_N).0
    } else {
        x
    };
    v == r
}

// ---------- ECDSA P-384 verification ----------

type U384 = [u64; 6];
const P384_P: U384 = [
    0x00000000ffffffff,
    0xffffffff00000000,
    0xfffffffffffffffe,
    0xffffffffffffffff,
    0xffffffffffffffff,
    0xffffffffffffffff,
];
const P384_N: U384 = [
    0xecec196accc52973,
    0x581a0db248b0a77a,
    0xc7634d81f4372ddf,
    0xffffffffffffffff,
    0xffffffffffffffff,
    0xffffffffffffffff,
];
const P384_GX: U384 = [
    0x3a545e3872760ab7,
    0x5502f25dbf55296c,
    0x59f741e082542a38,
    0x6e1d3b628ba79b98,
    0x8eb1c71ef320ad74,
    0xaa87ca22be8b0537,
];
const P384_GY: U384 = [
    0x7a431d7c90ea0e5f,
    0x0a60b1ce1d7e819d,
    0xe9da3113b5f0b8c0,
    0xf8f41dbd289a147c,
    0x5d9e98bf9292dc29,
    0x3617de4a96262c6f,
];
const P384_B: U384 = [
    0x2a85c8edd3ec2aef,
    0xc656398d8a2ed19d,
    0x0314088f5013875a,
    0x181d9c6efe814112,
    0x988e056be3f82d19,
    0xb3312fa7e23ee7e4,
];

fn u384_from_be(bytes: &[u8]) -> U384 {
    let mut out = [0u64; 6];
    if bytes.len() != 48 {
        return out;
    }
    for i in 0..6 {
        let off = 40 - i * 8;
        out[i] = u64::from_be_bytes(bytes[off..off + 8].try_into().unwrap());
    }
    out
}

fn u384_cmp(a: &U384, b: &U384) -> core::cmp::Ordering {
    for i in (0..6).rev() {
        if a[i] != b[i] {
            return a[i].cmp(&b[i]);
        }
    }
    core::cmp::Ordering::Equal
}

fn u384_add_raw(a: &U384, b: &U384) -> (U384, bool) {
    let mut out = [0u64; 6];
    let mut carry: u128 = 0;
    for i in 0..6 {
        let v = a[i] as u128 + b[i] as u128 + carry;
        out[i] = v as u64;
        carry = v >> 64;
    }
    (out, carry != 0)
}

fn u384_sub_raw(a: &U384, b: &U384) -> (U384, bool) {
    let mut out = [0u64; 6];
    let mut borrow: i128 = 0;
    for i in 0..6 {
        let mut v = a[i] as i128 - b[i] as i128 - borrow;
        if v < 0 {
            v += 1i128 << 64;
            borrow = 1;
        } else {
            borrow = 0;
        }
        out[i] = v as u64;
    }
    (out, borrow != 0)
}

fn u384_addmod(a: &U384, b: &U384, m: &U384) -> U384 {
    let (s, carry) = u384_add_raw(a, b);
    if carry || u384_cmp(&s, m) != core::cmp::Ordering::Less {
        u384_sub_raw(&s, m).0
    } else {
        s
    }
}

fn u384_submod(a: &U384, b: &U384, m: &U384) -> U384 {
    if u384_cmp(a, b) != core::cmp::Ordering::Less {
        u384_sub_raw(a, b).0
    } else {
        let p_minus_b = u384_sub_raw(m, b).0;
        u384_addmod(a, &p_minus_b, m)
    }
}

fn u384_mulmod(a: &U384, b: &U384, m: &U384) -> U384 {
    let mut result = [0u64; 6];
    for i in (0..384).rev() {
        result = u384_addmod(&result, &result, m);
        let bit = (b[i / 64] >> (i % 64)) & 1;
        if bit == 1 {
            result = u384_addmod(&result, a, m);
        }
    }
    result
}

fn u384_powmod(base: &U384, exp: &U384, m: &U384) -> U384 {
    let mut result = [1u64, 0, 0, 0, 0, 0];
    for i in (0..384).rev() {
        result = u384_mulmod(&result, &result, m);
        let bit = (exp[i / 64] >> (i % 64)) & 1;
        if bit == 1 {
            result = u384_mulmod(&result, base, m);
        }
    }
    result
}

fn u384_invmod(a: &U384, m: &U384) -> U384 {
    let exp = u384_sub_raw(m, &[2, 0, 0, 0, 0, 0]).0;
    u384_powmod(a, &exp, m)
}

fn u384_mul_small(a: &U384, k: u64, m: &U384) -> U384 {
    let mut result = [0u64; 6];
    for _ in 0..k {
        result = u384_addmod(&result, a, m);
    }
    result
}

#[derive(Clone, Copy)]
struct Ec384Point {
    x: U384,
    y: U384,
    z: U384,
}

fn ec384_double(p: &Ec384Point) -> Ec384Point {
    let zero = [0u64; 6];
    if p.z == zero || p.y == zero {
        return Ec384Point {
            x: [1, 0, 0, 0, 0, 0],
            y: [1, 0, 0, 0, 0, 0],
            z: zero,
        };
    }
    let delta = u384_mulmod(&p.z, &p.z, &P384_P);
    let gamma = u384_mulmod(&p.y, &p.y, &P384_P);
    let beta = u384_mulmod(&p.x, &gamma, &P384_P);
    let x_minus = u384_submod(&p.x, &delta, &P384_P);
    let x_plus = u384_addmod(&p.x, &delta, &P384_P);
    let t = u384_mulmod(&x_minus, &x_plus, &P384_P);
    let alpha = u384_mul_small(&t, 3, &P384_P);
    let alpha2 = u384_mulmod(&alpha, &alpha, &P384_P);
    let beta8 = u384_mul_small(&beta, 8, &P384_P);
    let x3 = u384_submod(&alpha2, &beta8, &P384_P);
    let yz = u384_addmod(&p.y, &p.z, &P384_P);
    let yz2 = u384_mulmod(&yz, &yz, &P384_P);
    let z3 = u384_submod(&u384_submod(&yz2, &gamma, &P384_P), &delta, &P384_P);
    let beta4 = u384_mul_small(&beta, 4, &P384_P);
    let gamma2 = u384_mulmod(&gamma, &gamma, &P384_P);
    let gamma2_8 = u384_mul_small(&gamma2, 8, &P384_P);
    let y3 = u384_submod(
        &u384_mulmod(&alpha, &u384_submod(&beta4, &x3, &P384_P), &P384_P),
        &gamma2_8,
        &P384_P,
    );
    Ec384Point { x: x3, y: y3, z: z3 }
}

fn ec384_add(p: &Ec384Point, q: &Ec384Point) -> Ec384Point {
    let zero = [0u64; 6];
    if p.z == zero {
        return *q;
    }
    if q.z == zero {
        return *p;
    }
    let z1z1 = u384_mulmod(&p.z, &p.z, &P384_P);
    let z2z2 = u384_mulmod(&q.z, &q.z, &P384_P);
    let u1 = u384_mulmod(&p.x, &z2z2, &P384_P);
    let u2 = u384_mulmod(&q.x, &z1z1, &P384_P);
    let s1 = u384_mulmod(&p.y, &u384_mulmod(&q.z, &z2z2, &P384_P), &P384_P);
    let s2 = u384_mulmod(&q.y, &u384_mulmod(&p.z, &z1z1, &P384_P), &P384_P);
    if u1 == u2 {
        if s1 != s2 {
            return Ec384Point {
                x: [1, 0, 0, 0, 0, 0],
                y: [1, 0, 0, 0, 0, 0],
                z: zero,
            };
        }
        return ec384_double(p);
    }
    let h = u384_submod(&u2, &u1, &P384_P);
    let two_h = u384_addmod(&h, &h, &P384_P);
    let i = u384_mulmod(&two_h, &two_h, &P384_P);
    let j = u384_mulmod(&h, &i, &P384_P);
    let r = u384_mul_small(&u384_submod(&s2, &s1, &P384_P), 2, &P384_P);
    let v = u384_mulmod(&u1, &i, &P384_P);
    let x3 = u384_submod(
        &u384_submod(&u384_mulmod(&r, &r, &P384_P), &j, &P384_P),
        &u384_mul_small(&v, 2, &P384_P),
        &P384_P,
    );
    let y3 = u384_submod(
        &u384_mulmod(&r, &u384_submod(&v, &x3, &P384_P), &P384_P),
        &u384_mul_small(&u384_mulmod(&s1, &j, &P384_P), 2, &P384_P),
        &P384_P,
    );
    let z_sum = u384_addmod(&p.z, &q.z, &P384_P);
    let z3 = u384_mulmod(
        &u384_submod(
            &u384_submod(&u384_mulmod(&z_sum, &z_sum, &P384_P), &z1z1, &P384_P),
            &z2z2,
            &P384_P,
        ),
        &h,
        &P384_P,
    );
    Ec384Point { x: x3, y: y3, z: z3 }
}

fn ec384_scalar_mul(k: &U384, px: &U384, py: &U384) -> Ec384Point {
    let mut result = Ec384Point {
        x: [1, 0, 0, 0, 0, 0],
        y: [1, 0, 0, 0, 0, 0],
        z: [0; 6],
    };
    let base = Ec384Point {
        x: *px,
        y: *py,
        z: [1, 0, 0, 0, 0, 0],
    };
    for i in (0..384).rev() {
        result = ec384_double(&result);
        let bit = (k[i / 64] >> (i % 64)) & 1;
        if bit == 1 {
            result = ec384_add(&result, &base);
        }
    }
    result
}

fn ec384_to_affine(p: &Ec384Point) -> Option<(U384, U384)> {
    if p.z == [0u64; 6] {
        return None;
    }
    let zinv = u384_invmod(&p.z, &P384_P);
    let zinv2 = u384_mulmod(&zinv, &zinv, &P384_P);
    let zinv3 = u384_mulmod(&zinv2, &zinv, &P384_P);
    Some((
        u384_mulmod(&p.x, &zinv2, &P384_P),
        u384_mulmod(&p.y, &zinv3, &P384_P),
    ))
}

fn parse_der_uint384(content: &[u8]) -> Option<U384> {
    let mut b = content;
    while b.len() > 1 && b[0] == 0 {
        b = &b[1..];
    }
    if b.len() > 48 || b.is_empty() {
        return None;
    }
    let mut padded = [0u8; 48];
    padded[48 - b.len()..].copy_from_slice(b);
    Some(u384_from_be(&padded))
}

pub fn ecdsa_p384_verify(pub_point: &[u8], hash: &[u8; 48], sig_der: &[u8]) -> bool {
    if pub_point.len() != 97 || pub_point[0] != 4 {
        return false;
    }
    let qx = u384_from_be(&pub_point[1..49]);
    let qy = u384_from_be(&pub_point[49..97]);
    let lhs = u384_mulmod(&qy, &qy, &P384_P);
    let x3 = u384_mulmod(&u384_mulmod(&qx, &qx, &P384_P), &qx, &P384_P);
    let rhs = u384_addmod(
        &u384_submod(&x3, &u384_mul_small(&qx, 3, &P384_P), &P384_P),
        &P384_B,
        &P384_P,
    );
    if lhs != rhs {
        return false;
    }
    let mut top = DerReader::new(sig_der);
    let Some(seq) = top.next() else { return false };
    if seq.tag != 0x30 || !top.is_done() {
        return false;
    }
    let Some(parts) = der_children(seq.content) else {
        return false;
    };
    if parts.len() != 2 || parts[0].tag != 0x02 || parts[1].tag != 0x02 {
        return false;
    }
    let (Some(r), Some(s)) = (
        parse_der_uint384(parts[0].content),
        parse_der_uint384(parts[1].content),
    ) else {
        return false;
    };
    let zero = [0u64; 6];
    if r == zero || s == zero {
        return false;
    }
    if u384_cmp(&r, &P384_N) != core::cmp::Ordering::Less
        || u384_cmp(&s, &P384_N) != core::cmp::Ordering::Less
    {
        return false;
    }
    let z = u384_from_be(hash);
    let w = u384_invmod(&s, &P384_N);
    let u1 = u384_mulmod(&z, &w, &P384_N);
    let u2 = u384_mulmod(&r, &w, &P384_N);
    let p1 = ec384_scalar_mul(&u1, &P384_GX, &P384_GY);
    let p2 = ec384_scalar_mul(&u2, &qx, &qy);
    let sum = ec384_add(&p1, &p2);
    let Some((x, _y)) = ec384_to_affine(&sum) else {
        return false;
    };
    let v = if u384_cmp(&x, &P384_N) != core::cmp::Ordering::Less {
        u384_sub_raw(&x, &P384_N).0
    } else {
        x
    };
    v == r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn x25519_rfc7748() {
        let scalar = unhex("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4");
        let mut sk = [0u8; 32];
        sk.copy_from_slice(&scalar);
        assert_eq!(
            x25519_base(&sk).to_vec(),
            unhex("1c9fd88f45606d932a80c71824ae151d15d73e77de38e8e000852e614fae7019")
        );
        let bob_pk: [u8; 32] =
            unhex("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c")
                .try_into()
                .unwrap();
        assert_eq!(
            x25519(&sk, &bob_pk).to_vec(),
            unhex("c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552")
        );
        let mut one = [0u8; 32];
        for i in 0..32 {
            one[i] = (i + 1) as u8;
        }
        let mut u9 = [0u8; 32];
        u9[0] = 9;
        assert_eq!(
            x25519(&one, &u9).to_vec(),
            unhex("07a37cbc142093c8b755dc1b10e86cb426374ad16aa853ed0bdfc0b2b86d1c7c")
        );
    }

    #[test]
    fn chacha_block_rfc8439() {
        let mut key = [0u8; 32];
        for i in 0..32 {
            key[i] = i as u8;
        }
        let mut nonce = [0u8; 12];
        nonce.copy_from_slice(&unhex("000000090000004a00000000"));
        let block = chacha_block(&key, &nonce, 1);
        assert_eq!(
            block.to_vec(),
            unhex("10f1e7e4d13b5915500fdd1fa32071c4c7d1f4c733c068030422aa9ac3d46c4ed2826446079faa0914c2d705d98b02a2b5129cd1de164eb9cbd083e8a2503c4e")
        );
    }

    #[test]
    fn aead_rfc8439_vector() {
        let mut key = [0u8; 32];
        for i in 0..32 {
            key[i] = i as u8;
        }
        let mut nonce = [0u8; 12];
        nonce.copy_from_slice(&unhex("000000000000004a00000000"));
        let aad = unhex("50515253c0c1c2c3c4c5c6c7");
        let pt = b"Ladies and Gentlemen of the class of 99: If I could offer you only one tip for the future, sunscreen would be it.";
        let sealed = chacha_poly_seal(&key, &nonce, &aad, pt);
        assert_eq!(
            sealed,
            unhex("6e2e359a2568f98041ba0728dd0d6981e97e7aec1d4360c20a27afccfd9fae0bf91b65c5525933a8953012eda40bf05b0c20de60a95852a898015523855d2ed905df54f051062f354bbade4e833fe40a4eb1140b05cdf90196c5e549b1622a264bee0bb43af443fcad03caaff53d175fdd3754f3b757e1aa03da194b6a58afcff9")
        );
        let opened = chacha_poly_open(&key, &nonce, &aad, &sealed).unwrap();
        assert_eq!(opened, pt.to_vec());
        let mut tampered = sealed.clone();
        tampered[0] ^= 1;
        assert!(chacha_poly_open(&key, &nonce, &aad, &tampered).is_none());
    }

    #[test]
    fn aead_captured_fastly_record() {
        let key: [u8; 32] = unhex("6e2dc9f3ecadc0347385043c69d0266628b58ada8f6a657e4c85401ff9ccbce1").try_into().unwrap();
        let nonce: [u8; 12] = unhex("896286e2546cb1e758cd5291").try_into().unwrap();
        let aad = unhex("170303002a");
        let payload = unhex("071caeba353f803741aa4441e56bf4002e85b5243a3c00a5da11f668a26d2ec746a3be7bd131551ab7a7");
        let pt = chacha_poly_open(&key, &nonce, &aad, &payload).expect("aead open failed");
        assert_eq!(pt[0], 8);
    }

    #[test]
    fn poly1305_length_vectors() {
        let mut key = [0u8; 32];
        for i in 0..32 {
            key[i] = i as u8;
        }
        let cases: &[(usize, &str)] = &[
            (0, "101112131415161718191a1b1c1d1e1f"),
            (1, "1f14191e23282d32373c41464b50555a"),
            (5, "dbc2d75b8dce257dd42b83da3189e037"),
            (15, "5d6ba854aef3623ab81aa0860c70efe4"),
            (16, "a438fd3012dfd5343a24319fac979eff"),
            (17, "c6ac9b188a8e6c83bbf68080665fc386"),
            (32, "22272d14815007432adde5a8d5d6424c"),
            (42, "d771d9385f3dde5c02aa11f407aac1e7"),
            (64, "55e564fff1b743fad219c5d22daede54"),
            (100, "2fbb1bfb43fb98ac14b78417b4216190"),
        ];
        for &(len, expect) in cases {
            let msg: alloc::vec::Vec<u8> = (0..len).map(|i| ((i * 7 + 3) % 256) as u8).collect();
            assert_eq!(
                poly1305_mac(&msg, &key).to_vec(),
                unhex(expect),
                "poly1305 len {len}"
            );
        }
    }

    #[test]
    fn hkdf_rfc5869_case1() {
        let salt = unhex("000102030405060708090a0b0c");
        let ikm = [0x0bu8; 22];
        let prk = hkdf_extract(Some(&salt), &ikm);
        assert_eq!(
            prk.to_vec(),
            unhex("077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5")
        );
        let info = unhex("f0f1f2f3f4f5f6f7f8f9");
        let mut okm = [0u8; 42];
        hkdf_expand(&prk, &info, &mut okm);
        assert_eq!(
            okm.to_vec(),
            unhex("3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865")
        );
    }

    #[test]
    fn hostname_rules() {
        assert!(hostname_matches("example.com", "EXAMPLE.com"));
        assert!(hostname_matches("*.example.com", "a.example.com"));
        assert!(!hostname_matches("*.example.com", "a.b.example.com"));
        assert!(!hostname_matches("*.example.com", "example.com"));
        assert!(!hostname_matches("example.com", "badexample.com"));
    }

    #[test]
    fn fe_small_arithmetic() {
        let a: Fe = [123456789, 0, 0, 0, 0];
        let b: Fe = [987654321, 0, 0, 0, 0];
        let prod = fe_mul(&a, &b);
        let expect: u128 = 123456789u128 * 987654321u128;
        let got = fe_to_bytes(&prod);
        let mut got128: u128 = 0;
        for i in 0..8 {
            got128 |= (got[i] as u128) << (8 * i);
        }
        assert_eq!(got128, expect);
        // high-limb multiplication: (2^204)^2 mod p == 19 * 2^153
        let hi: Fe = [0, 0, 0, 0, 1];
        assert_eq!(
            fe_to_bytes(&fe_mul(&hi, &hi)).to_vec(),
            unhex("0000000000000000000000000000000000000026000000000000000000000000")
        );
        // discriminating check: expected inv(2) times 2 == 1
        let inv2_expected = fe_from_bytes(
            &unhex("f7ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff3f")
                .try_into()
                .unwrap(),
        );
        assert_eq!(fe_mul(&inv2_expected, &[2, 0, 0, 0, 0]), [1, 0, 0, 0, 0]);
        assert_eq!(fe_to_bytes(&fe_mul(&inv2_expected, &[2, 0, 0, 0, 0])), {
            let mut o = [0u8; 32];
            o[0] = 1;
            o
        });
        // inv(2) == 2^254 - 9
        assert_eq!(
            fe_to_bytes(&fe_invert(&[2, 0, 0, 0, 0])).to_vec(),
            unhex("f7ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff3f")
        );
        // inverse: a * a^-1 == 1
        let inv = fe_invert(&a);
        let one = fe_mul(&a, &inv);
        assert_eq!(fe_to_bytes(&one), {
            let mut o = [0u8; 32];
            o[0] = 1;
            o
        });
        // encode/decode roundtrip
        let raw: [u8; 32] =
            unhex("00112233445566778899aabbccddeeff00112233445566778899aabbccddee7f")
                .try_into()
                .unwrap();
        assert_eq!(fe_to_bytes(&fe_from_bytes(&raw)), raw);
    }

    #[test]
    fn ecdsa_p256_vector() {
        let point = unhex("04471c3e758c4904285bba7e53118ed0f524adeb0757d25bd2f8e7b0d76dfa714cdd520f7aca8a8b917acc37f51de8f0c9bbe3ad858382e702dc25a12d09f7a858");
        let hash: [u8; 32] = unhex("897fbc69c56e3049ea130405ff2b1cbca5c3b16afac91673711a19b60a08b3d8").try_into().unwrap();
        let sig = unhex("304402206cb8aeb2f0b0e946d5e59f5973fa76126ee3fb327f1a75951ffbca890c8710d902203487b563378d245dd3cf00f20cd569dafdb6061093e20293f078aefefe8fcb39");
        assert!(ecdsa_p256_verify(&point, &hash, &sig));
        let mut bad = sig.clone();
        let n = bad.len() - 1;
        bad[n] ^= 1;
        assert!(!ecdsa_p256_verify(&point, &hash, &bad));
    }

    #[test]
    fn ecdsa_p384_vector() {
        let point = unhex("04aacd2057b4583a67354ecd94081fe303efec1918a1158b0ae07a2b63cdb9d9413cb1efd1edd7bbff4f6d6d13beeaa1b23f61f852d831009a9a4d67905a6d9075e369fa64fc786ffb6db85468ef6a5e509a9227ba8e5ef0e25e371d1feb74472f");
        let hash: [u8; 48] = unhex("3754591f9370d80539f58205b726f788f04dcacfc4cfd3883ee0dee6f928b6d2b9e2fd7f49b7776b661aa0c2c499793f").try_into().unwrap();
        let sig = unhex("3066023100a95bd735deba3b673801bc028ae6395b7878370db9dc65097bf92938916bb70a7490634d98d2a708a022cc5b1daaa03f023100aa058fce24fe8e0c25487e363d03b089b51a4b02088e8f26424b9ea79769af9ef72c20b9b181e4fe4d9e5765f2c026d2");
        assert!(ecdsa_p384_verify(&point, &hash, &sig));
        let mut bad = sig.clone();
        let n = bad.len() - 1;
        bad[n] ^= 1;
        assert!(!ecdsa_p384_verify(&point, &hash, &bad));
    }

    #[test]
    fn der_time_parse() {
        assert_eq!(der_time_to_unix(0x17, b"700101000000Z"), Some(0));
        assert_eq!(der_time_to_unix(0x18, b"20240101000000Z"), Some(1704067200));
    }
}

/// Volatile memory scrub + compiler fence to prevent dead-store elimination of secret keys.
#[inline(never)]
pub fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        unsafe { core::ptr::write_volatile(b, 0) };
    }
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

/// 32-byte cryptographic key wrapper that automatically scrubs itself on drop.
pub struct ZeroizingKey(pub [u8; 32]);

impl Drop for ZeroizingKey {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.0);
    }
}
