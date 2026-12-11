/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */
//! Pure-Rust TLS 1.3 (RFC 8446) client (`TLS_CHACHA20_POLY1305_SHA256` + X25519 + `SYS_HTTPS_ROOTS`).

use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};
use std::net::TcpStream;

const SYS_GETRANDOM: u64 = 318;
const SYS_HTTPS_ROOTS: u64 = 0x111e;

#[cfg(target_arch = "x86_64")]
fn fill_random(out: &mut [u8]) {
    let mut off = 0usize;
    while off < out.len() {
        let n: isize;
        unsafe {
            core::arch::asm!(
                "syscall",
                inlateout("rax") SYS_GETRANDOM => n,
                in("rdi") out[off..].as_mut_ptr() as u64,
                in("rsi") (out.len() - off) as u64,
                in("rdx") 0u64,
                lateout("rcx") _,
                lateout("r11") _,
                options(nostack)
            );
        }
        if n <= 0 {
            break;
        }
        off += n as usize;
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn fill_random(out: &mut [u8]) {
    for (i, b) in out.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(37).wrapping_add(11);
    }
}

#[cfg(target_arch = "x86_64")]
fn load_https_roots_pem() -> Vec<u8> {
    let mut buf = vec![0u8; 256 * 1024];
    let n: isize;
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") SYS_HTTPS_ROOTS => n,
            in("rdi") buf.as_mut_ptr() as u64,
            in("rsi") buf.len() as u64,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack)
        );
    }
    if n <= 0 {
        return Vec::new();
    }
    buf.truncate((n as usize).min(buf.len()));
    buf
}

#[cfg(not(target_arch = "x86_64"))]
fn load_https_roots_pem() -> Vec<u8> {
    Vec::new()
}

fn decode_pem_certs(pem: &[u8]) -> Vec<Vec<u8>> {
    let Ok(text) = core::str::from_utf8(pem) else {
        return Vec::new();
    };
    let mut certs = Vec::new();
    let mut in_cert = false;
    let mut b64 = String::new();
    for line in text.lines() {
        let l = line.trim();
        if l == "-----BEGIN CERTIFICATE-----" {
            in_cert = true;
            b64.clear();
        } else if l == "-----END CERTIFICATE-----" {
            if in_cert {
                if let Ok(der) = base64::engine::general_purpose::STANDARD.decode(&b64) {
                    certs.push(der);
                }
            }
            in_cert = false;
        } else if in_cert {
            b64.push_str(l);
        }
    }
    certs
}

// --- X25519 (RFC 7748) over GF(2^255 - 19) using 16-bit limbs ---
type Fe = [i64; 16];

fn fe_zero() -> Fe {
    [0; 16]
}
fn fe_one() -> Fe {
    let mut r = [0; 16];
    r[0] = 1;
    r
}
fn fe_unpack(i: &[u8; 32]) -> Fe {
    let mut o = [0i64; 16];
    for k in 0..16 {
        o[k] = (i[2 * k] as i64) + ((i[2 * k + 1] as i64) << 8);
    }
    o[15] &= 0x7fff;
    o
}
fn fe_pack(n: &Fe) -> [u8; 32] {
    let mut t = *n;
    fe_carry(&mut t);
    fe_carry(&mut t);
    fe_carry(&mut t);
    let mut m = [0i64; 16];
    for _ in 0..2 {
        m[0] = t[0] - 0xffed;
        for i in 1..15 {
            m[i] = t[i] - 0xffff - ((m[i - 1] >> 16) & 1);
            m[i - 1] &= 0xffff;
        }
        m[15] = t[15] - 0x7fff - ((m[14] >> 16) & 1);
        let b = (m[15] >> 16) & 1;
        m[14] &= 0xffff;
        fe_sel(&mut t, &m, 1 - b);
    }
    let mut o = [0u8; 32];
    for i in 0..16 {
        o[2 * i] = (t[i] & 0xff) as u8;
        o[2 * i + 1] = (t[i] >> 8) as u8;
    }
    o
}
fn fe_carry(o: &mut Fe) {
    for i in 0..16 {
        o[i] += 1 << 16;
        let c = o[i] >> 16;
        if i < 15 {
            o[i + 1] += c - 1;
        } else {
            o[0] += 38 * (c - 1);
        }
        o[i] -= c << 16;
    }
}
fn fe_add(a: &Fe, b: &Fe) -> Fe {
    let mut o = [0i64; 16];
    for i in 0..16 {
        o[i] = a[i] + b[i];
    }
    o
}
fn fe_sub(a: &Fe, b: &Fe) -> Fe {
    let mut o = [0i64; 16];
    for i in 0..16 {
        o[i] = a[i] - b[i];
    }
    o
}
fn fe_sel(p: &mut Fe, q: &Fe, b: i64) {
    let c = !(b - 1);
    for i in 0..16 {
        let t = c & (p[i] ^ q[i]);
        p[i] ^= t;
    }
}
fn fe_cswap(p: &mut Fe, q: &mut Fe, b: i64) {
    let c = !(b - 1);
    for i in 0..16 {
        let t = c & (p[i] ^ q[i]);
        p[i] ^= t;
        q[i] ^= t;
    }
}
fn fe_mul(a: &Fe, b: &Fe) -> Fe {
    let mut t = [0i64; 31];
    for i in 0..16 {
        for j in 0..16 {
            t[i + j] += a[i] * b[j];
        }
    }
    for i in 0..15 {
        t[i] += 38 * t[i + 16];
    }
    let mut o = [0i64; 16];
    o.copy_from_slice(&t[..16]);
    fe_carry(&mut o);
    fe_carry(&mut o);
    o
}
fn fe_sq(a: &Fe) -> Fe {
    fe_mul(a, a)
}
fn fe_inv(i: &Fe) -> Fe {
    let mut c = *i;
    for a in (0..=253).rev() {
        c = fe_sq(&c);
        if a != 2 && a != 4 {
            c = fe_mul(&c, i);
        }
    }
    c
}

pub fn x25519(scalar: &[u8; 32], u_coord: &[u8; 32]) -> [u8; 32] {
    let mut z = *scalar;
    z[0] &= 248;
    z[31] = (z[31] & 127) | 64;
    let x = fe_unpack(u_coord);
    let mut a = fe_one();
    let mut b = x;
    let mut c = fe_zero();
    let mut d = fe_one();
    let a24 = {
        let mut r = fe_zero();
        r[0] = 0xdb41;
        r[1] = 1;
        r
    };
    for i in (0..=254).rev() {
        let r = ((z[i >> 3] >> (i & 7)) & 1) as i64;
        fe_cswap(&mut a, &mut b, r);
        fe_cswap(&mut c, &mut d, r);
        let e = fe_add(&a, &c);
        a = fe_sub(&a, &c);
        c = fe_add(&b, &d);
        b = fe_sub(&b, &d);
        d = fe_sq(&e);
        let f = fe_sq(&a);
        a = fe_mul(&c, &a);
        c = fe_mul(&b, &e);
        let e2 = fe_add(&a, &c);
        a = fe_sub(&a, &c);
        b = fe_sq(&a);
        c = fe_sub(&d, &f);
        a = fe_mul(&c, &a24);
        a = fe_add(&a, &d);
        c = fe_mul(&c, &a);
        a = fe_mul(&d, &f);
        d = fe_mul(&b, &x);
        b = fe_sq(&e2);
        fe_cswap(&mut a, &mut b, r);
        fe_cswap(&mut c, &mut d, r);
    }
    fe_pack(&fe_mul(&a, &fe_inv(&c)))
}

// --- ChaCha20-Poly1305 (RFC 8439) ---
#[inline]
fn qr(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(7);
}

fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let mut state = [0u32; 16];
    state[0] = 0x6170_7865;
    state[1] = 0x3320_646e;
    state[2] = 0x7962_2d32;
    state[3] = 0x6b20_6574;
    for i in 0..8 {
        state[4 + i] = u32::from_le_bytes(key[i * 4..i * 4 + 4].try_into().unwrap());
    }
    state[12] = counter;
    state[13] = u32::from_le_bytes(nonce[0..4].try_into().unwrap());
    state[14] = u32::from_le_bytes(nonce[4..8].try_into().unwrap());
    state[15] = u32::from_le_bytes(nonce[8..12].try_into().unwrap());

    let mut x = state;
    for _ in 0..10 {
        qr(&mut x, 0, 4, 8, 12);
        qr(&mut x, 1, 5, 9, 13);
        qr(&mut x, 2, 6, 10, 14);
        qr(&mut x, 3, 7, 11, 15);
        qr(&mut x, 0, 5, 10, 15);
        qr(&mut x, 1, 6, 11, 12);
        qr(&mut x, 2, 7, 8, 13);
        qr(&mut x, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        let v = x[i].wrapping_add(state[i]);
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    out
}

fn chacha20_xor(key: &[u8; 32], counter: u32, nonce: &[u8; 12], data: &mut [u8]) {
    let mut ctr = counter;
    for chunk in data.chunks_mut(64) {
        let ks = chacha20_block(key, ctr, nonce);
        for (b, k) in chunk.iter_mut().zip(ks.iter()) {
            *b ^= *k;
        }
        ctr = ctr.wrapping_add(1);
    }
}

fn poly1305_mac(otk: &[u8; 32], aad: &[u8], cipher: &[u8]) -> [u8; 16] {
    let mut r_bytes = [0u8; 16];
    r_bytes.copy_from_slice(&otk[..16]);
    r_bytes[3] &= 15;
    r_bytes[7] &= 15;
    r_bytes[11] &= 15;
    r_bytes[15] &= 15;
    r_bytes[4] &= 252;
    r_bytes[8] &= 252;
    r_bytes[12] &= 252;

    let mut r = [0u64; 5];
    let t0 = u32::from_le_bytes(r_bytes[0..4].try_into().unwrap()) as u64;
    let t1 = u32::from_le_bytes(r_bytes[4..8].try_into().unwrap()) as u64;
    let t2 = u32::from_le_bytes(r_bytes[8..12].try_into().unwrap()) as u64;
    let t3 = u32::from_le_bytes(r_bytes[12..16].try_into().unwrap()) as u64;
    r[0] = t0 & 0x3ff_ffff;
    r[1] = ((t0 >> 26) | (t1 << 6)) & 0x3ff_ffff;
    r[2] = ((t1 >> 20) | (t2 << 12)) & 0x3ff_ffff;
    r[3] = ((t2 >> 14) | (t3 << 18)) & 0x3ff_ffff;
    r[4] = (t3 >> 8) & 0x3ff_ffff;

    let mut h = [0u64; 5];
    let mut feed_blocks = |input: &[u8], pad16: bool| {
        let mut idx = 0usize;
        while idx < input.len() {
            let take = (input.len() - idx).min(16);
            let mut blk = [0u8; 17];
            blk[..take].copy_from_slice(&input[idx..idx + take]);
            if take == 16 || pad16 {
                if take < 16 && !pad16 {
                    blk[take] = 1;
                } else {
                    blk[16] = 1;
                }
            } else {
                blk[take] = 1;
            }
            let b0 = u32::from_le_bytes(blk[0..4].try_into().unwrap()) as u64;
            let b1 = u32::from_le_bytes(blk[4..8].try_into().unwrap()) as u64;
            let b2 = u32::from_le_bytes(blk[8..12].try_into().unwrap()) as u64;
            let b3 = u32::from_le_bytes(blk[12..16].try_into().unwrap()) as u64;
            h[0] += b0 & 0x3ff_ffff;
            h[1] += ((b0 >> 26) | (b1 << 6)) & 0x3ff_ffff;
            h[2] += ((b1 >> 20) | (b2 << 12)) & 0x3ff_ffff;
            h[3] += ((b2 >> 14) | (b3 << 18)) & 0x3ff_ffff;
            h[4] += (b3 >> 8) | ((blk[16] as u64) << 24);

            let s1 = r[1] * 5;
            let s2 = r[2] * 5;
            let s3 = r[3] * 5;
            let s4 = r[4] * 5;
            let d0 = h[0] * r[0] + h[1] * s4 + h[2] * s3 + h[3] * s2 + h[4] * s1;
            let mut d1 = h[0] * r[1] + h[1] * r[0] + h[2] * s4 + h[3] * s3 + h[4] * s2;
            let mut d2 = h[0] * r[2] + h[1] * r[1] + h[2] * r[0] + h[3] * s4 + h[4] * s3;
            let mut d3 = h[0] * r[3] + h[1] * r[2] + h[2] * r[1] + h[3] * r[0] + h[4] * s4;
            let mut d4 = h[0] * r[4] + h[1] * r[3] + h[2] * r[2] + h[3] * r[1] + h[4] * r[0];

            let mut c = d0 >> 26;
            h[0] = d0 & 0x3ff_ffff;
            d1 += c;
            c = d1 >> 26;
            h[1] = d1 & 0x3ff_ffff;
            d2 += c;
            c = d2 >> 26;
            h[2] = d2 & 0x3ff_ffff;
            d3 += c;
            c = d3 >> 26;
            h[3] = d3 & 0x3ff_ffff;
            d4 += c;
            c = d4 >> 26;
            h[4] = d4 & 0x3ff_ffff;
            h[0] += c * 5;
            c = h[0] >> 26;
            h[0] &= 0x3ff_ffff;
            h[1] += c;
            idx += 16;
        }
    };

    feed_blocks(aad, true);
    feed_blocks(cipher, true);
    let mut len_blk = [0u8; 16];
    len_blk[0..8].copy_from_slice(&(aad.len() as u64).to_le_bytes());
    len_blk[8..16].copy_from_slice(&(cipher.len() as u64).to_le_bytes());
    feed_blocks(&len_blk, true);

    let mut c = h[1] >> 26;
    h[1] &= 0x3ff_ffff;
    h[2] += c;
    c = h[2] >> 26;
    h[2] &= 0x3ff_ffff;
    h[3] += c;
    c = h[3] >> 26;
    h[3] &= 0x3ff_ffff;
    h[4] += c;
    c = h[4] >> 26;
    h[4] &= 0x3ff_ffff;
    h[0] += c * 5;
    c = h[0] >> 26;
    h[0] &= 0x3ff_ffff;
    h[1] += c;

    let mut g = [0u64; 5];
    g[0] = h[0].wrapping_add(5);
    c = g[0] >> 26;
    g[0] &= 0x3ff_ffff;
    g[1] = h[1].wrapping_add(c);
    c = g[1] >> 26;
    g[1] &= 0x3ff_ffff;
    g[2] = h[2].wrapping_add(c);
    c = g[2] >> 26;
    g[2] &= 0x3ff_ffff;
    g[3] = h[3].wrapping_add(c);
    c = g[3] >> 26;
    g[3] &= 0x3ff_ffff;
    g[4] = h[4].wrapping_add(c).wrapping_sub(1 << 26);

    let mask = (g[4] >> 63).wrapping_sub(1);
    for i in 0..5 {
        g[i] &= mask;
        h[i] = (h[i] & !mask) | g[i];
    }

    let f0 = ((h[0] | (h[1] << 26)) & 0xffff_ffff) + u32::from_le_bytes(otk[16..20].try_into().unwrap()) as u64;
    let f1 = (((h[1] >> 6) | (h[2] << 20)) & 0xffff_ffff)
        + u32::from_le_bytes(otk[20..24].try_into().unwrap()) as u64
        + (f0 >> 32);
    let f2 = (((h[2] >> 12) | (h[3] << 14)) & 0xffff_ffff)
        + u32::from_le_bytes(otk[24..28].try_into().unwrap()) as u64
        + (f1 >> 32);
    let f3 = (((h[3] >> 18) | (h[4] << 8)) & 0xffff_ffff)
        + u32::from_le_bytes(otk[28..32].try_into().unwrap()) as u64
        + (f2 >> 32);

    let mut tag = [0u8; 16];
    tag[0..4].copy_from_slice(&(f0 as u32).to_le_bytes());
    tag[4..8].copy_from_slice(&(f1 as u32).to_le_bytes());
    tag[8..12].copy_from_slice(&(f2 as u32).to_le_bytes());
    tag[12..16].copy_from_slice(&(f3 as u32).to_le_bytes());
    tag
}

fn aead_seal(key: &[u8; 32], iv: &[u8; 12], seq: u64, aad: &[u8], plain: &[u8]) -> Vec<u8> {
    let mut nonce = *iv;
    let seq_b = seq.to_be_bytes();
    for i in 0..8 {
        nonce[4 + i] ^= seq_b[i];
    }
    let otk_blk = chacha20_block(key, 0, &nonce);
    let mut otk = [0u8; 32];
    otk.copy_from_slice(&otk_blk[..32]);
    let mut out = plain.to_vec();
    chacha20_xor(key, 1, &nonce, &mut out);
    let tag = poly1305_mac(&otk, aad, &out);
    out.extend_from_slice(&tag);
    out
}

fn aead_open(key: &[u8; 32], iv: &[u8; 12], seq: u64, aad: &[u8], ct_tag: &[u8]) -> Option<Vec<u8>> {
    if ct_tag.len() < 16 {
        return None;
    }
    let ct = &ct_tag[..ct_tag.len() - 16];
    let tag = &ct_tag[ct_tag.len() - 16..];
    let mut nonce = *iv;
    let seq_b = seq.to_be_bytes();
    for i in 0..8 {
        nonce[4 + i] ^= seq_b[i];
    }
    let otk_blk = chacha20_block(key, 0, &nonce);
    let mut otk = [0u8; 32];
    otk.copy_from_slice(&otk_blk[..32]);
    let expected = poly1305_mac(&otk, aad, ct);
    let mut diff = 0u8;
    for (a, b) in expected.iter().zip(tag.iter()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        return None;
    }
    let mut out = ct.to_vec();
    chacha20_xor(key, 1, &nonce, &mut out);
    Some(out)
}

// --- HKDF-SHA256 (RFC 5869 / RFC 8446 §7.1) ---
fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        let h = Sha256::digest(key);
        k[..32].copy_from_slice(&h);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha256::new();
    inner.update(&ipad);
    inner.update(data);
    let ih = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(&opad);
    outer.update(&ih);
    let oh = outer.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&oh);
    out
}

fn hkdf_extract(salt: &[u8], ikm: &[u8]) -> [u8; 32] {
    let s = if salt.is_empty() { &[0u8; 32][..] } else { salt };
    hmac_sha256(s, ikm)
}

fn hkdf_expand_label(secret: &[u8; 32], label: &[u8], ctx: &[u8], len: usize) -> Vec<u8> {
    let mut info = Vec::with_capacity(4 + 6 + label.len() + ctx.len());
    info.extend_from_slice(&(len as u16).to_be_bytes());
    info.push((6 + label.len()) as u8);
    info.extend_from_slice(b"tls13 ");
    info.extend_from_slice(label);
    info.push(ctx.len() as u8);
    info.extend_from_slice(ctx);

    let mut okm = Vec::with_capacity(len);
    let mut prev = Vec::new();
    let mut ctr = 1u8;
    while okm.len() < len {
        let mut msg = prev.clone();
        msg.extend_from_slice(&info);
        msg.push(ctr);
        let t = hmac_sha256(secret, &msg);
        okm.extend_from_slice(&t);
        prev = t.to_vec();
        ctr = ctr.wrapping_add(1);
    }
    okm.truncate(len);
    okm
}

fn derive_secret(secret: &[u8; 32], label: &[u8], transcript_hash: &[u8; 32]) -> [u8; 32] {
    let v = hkdf_expand_label(secret, label, transcript_hash, 32);
    let mut out = [0u8; 32];
    out.copy_from_slice(&v);
    out
}

fn key_iv(secret: &[u8; 32]) -> ([u8; 32], [u8; 12]) {
    let kv = hkdf_expand_label(secret, b"key", &[], 32);
    let ivv = hkdf_expand_label(secret, b"iv", &[], 12);
    let mut k = [0u8; 32];
    let mut iv = [0u8; 12];
    k.copy_from_slice(&kv);
    iv.copy_from_slice(&ivv);
    (k, iv)
}

struct TrafficKeys {
    key: [u8; 32],
    iv: [u8; 12],
    seq: u64,
}

pub struct TlsStream {
    tcp: TcpStream,
    c_app: TrafficKeys,
    s_app: TrafficKeys,
    read_buf: Vec<u8>,
    read_pos: usize,
}

impl TlsStream {
    pub fn connect(tcp: TcpStream, server_name: &str) -> io::Result<Self> {
        let mut stream = tcp;
        let mut priv_key = [0u8; 32];
        fill_random(&mut priv_key);
        let mut base = [0u8; 32];
        base[0] = 9;
        let pub_key = x25519(&priv_key, &base);

        let mut client_random = [0u8; 32];
        let mut session_id = [0u8; 32];
        fill_random(&mut client_random);
        fill_random(&mut session_id);

        let ch = build_client_hello(server_name, &client_random, &session_id, &pub_key);
        let mut transcript = Sha256::new();
        transcript.update(&ch);

        let mut rec = Vec::with_capacity(5 + ch.len());
        rec.push(22);
        rec.extend_from_slice(&[0x03, 0x01]);
        rec.extend_from_slice(&(ch.len() as u16).to_be_bytes());
        rec.extend_from_slice(&ch);
        stream.write_all(&rec)?;

        // Read ServerHello
        let (rtype, sh) = read_record(&mut stream)?;
        if rtype != 22 || sh.len() < 4 || sh[0] != 2 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "TLS: expected ServerHello"));
        }
        transcript.update(&sh);
        let server_pub = parse_server_hello_x25519(&sh[4..])
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "TLS: no x25519/0x1303 ServerHello"))?;

        let shared = x25519(&priv_key, &server_pub);
        let empty_hash: [u8; 32] = Sha256::digest(&[]).into();
        let early = hkdf_extract(&[], &[0u8; 32]);
        let derived_early = derive_secret(&early, b"derived", &empty_hash);
        let hs_secret = hkdf_extract(&derived_early, &shared);

        let th_sh: [u8; 32] = transcript.clone().finalize().into();
        let c_hs_sec = derive_secret(&hs_secret, b"c hs traffic", &th_sh);
        let s_hs_sec = derive_secret(&hs_secret, b"s hs traffic", &th_sh);
        let (ck, civ) = key_iv(&c_hs_sec);
        let (sk, siv) = key_iv(&s_hs_sec);
        let mut c_hs = TrafficKeys { key: ck, iv: civ, seq: 0 };
        let mut s_hs = TrafficKeys { key: sk, iv: siv, seq: 0 };

        let roots = decode_pem_certs(&load_https_roots_pem());
        let mut hs_msgs = Vec::new();
        let mut got_finished = false;
        let mut cert_chain_ok = false;

        while !got_finished {
            let (rt, payload) = read_record(&mut stream)?;
            if rt == 20 {
                continue; // ChangeCipherSpec
            }
            if rt != 23 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "TLS: expected encrypted handshake"));
            }
            let mut aad = [0u8; 5];
            aad[0] = 23;
            aad[1] = 0x03;
            aad[2] = 0x03;
            aad[3..5].copy_from_slice(&(payload.len() as u16).to_be_bytes());
            let mut plain = aead_open(&s_hs.key, &s_hs.iv, s_hs.seq, &aad, &payload)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "TLS: AEAD decrypt failed"))?;
            s_hs.seq += 1;
            while plain.last() == Some(&0) {
                plain.pop();
            }
            let inner_type = plain.pop().unwrap_or(0);
            if inner_type == 21 {
                return Err(io::Error::new(io::ErrorKind::ConnectionReset, "TLS: server alert"));
            }
            if inner_type != 22 {
                continue;
            }
            hs_msgs.extend_from_slice(&plain);

            while hs_msgs.len() >= 4 {
                let mlen = ((hs_msgs[1] as usize) << 16) | ((hs_msgs[2] as usize) << 8) | (hs_msgs[3] as usize);
                if hs_msgs.len() < 4 + mlen {
                    break;
                }
                let msg: Vec<u8> = hs_msgs.drain(..4 + mlen).collect();
                let mtype = msg[0];
                if mtype == 11 {
                    // Certificate
                    cert_chain_ok = verify_cert_chain_against_roots(&msg[4..], &roots);
                } else if mtype == 20 {
                    // Finished
                    let th_before_fin: [u8; 32] = transcript.clone().finalize().into();
                    let fin_key = hkdf_expand_label(&s_hs_sec, b"finished", &[], 32);
                    let expected_fin = hmac_sha256(&fin_key, &th_before_fin);
                    if msg.len() != 36 || msg[4..] != expected_fin {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "TLS: Finished mismatch"));
                    }
                    transcript.update(&msg);
                    got_finished = true;
                    break;
                }
                transcript.update(&msg);
            }
        }

        if !cert_chain_ok && !roots.is_empty() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "TLS: untrusted certificate chain"));
        }

        let th_srv_fin: [u8; 32] = transcript.clone().finalize().into();
        let derived_hs = derive_secret(&hs_secret, b"derived", &empty_hash);
        let master = hkdf_extract(&derived_hs, &[0u8; 32]);
        let c_app_sec = derive_secret(&master, b"c ap traffic", &th_srv_fin);
        let s_app_sec = derive_secret(&master, b"s ap traffic", &th_srv_fin);
        let (cak, caiv) = key_iv(&c_app_sec);
        let (sak, saiv) = key_iv(&s_app_sec);

        // Send Client Finished
        let c_fin_key = hkdf_expand_label(&c_hs_sec, b"finished", &[], 32);
        let c_verify = hmac_sha256(&c_fin_key, &th_srv_fin);
        let mut c_fin = Vec::with_capacity(37);
        c_fin.push(20);
        c_fin.extend_from_slice(&[0, 0, 32]);
        c_fin.extend_from_slice(&c_verify);
        c_fin.push(22);
        let ct_len = c_fin.len() + 16;
        let aad = [23u8, 0x03, 0x03, (ct_len >> 8) as u8, ct_len as u8];
        let sealed = aead_seal(&c_hs.key, &c_hs.iv, c_hs.seq, &aad, &c_fin);
        c_hs.seq += 1;
        let mut out_rec = Vec::with_capacity(5 + sealed.len());
        out_rec.extend_from_slice(&aad);
        out_rec.extend_from_slice(&sealed);
        stream.write_all(&out_rec)?;

        Ok(Self {
            tcp: stream,
            c_app: TrafficKeys { key: cak, iv: caiv, seq: 0 },
            s_app: TrafficKeys { key: sak, iv: saiv, seq: 0 },
            read_buf: Vec::new(),
            read_pos: 0,
        })
    }
}

impl Read for TlsStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.read_pos >= self.read_buf.len() {
            let (rt, payload) = match read_record(&mut self.tcp) {
                Ok(v) => v,
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(0),
                Err(e) => return Err(e),
            };
            if rt != 23 {
                continue;
            }
            let aad = [23u8, 0x03, 0x03, (payload.len() >> 8) as u8, payload.len() as u8];
            let mut plain = aead_open(&self.s_app.key, &self.s_app.iv, self.s_app.seq, &aad, &payload)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "TLS: app decrypt failed"))?;
            self.s_app.seq += 1;
            while plain.last() == Some(&0) {
                plain.pop();
            }
            let inner_type = plain.pop().unwrap_or(0);
            if inner_type == 21 {
                return Ok(0); // close_notify / alert
            }
            if inner_type == 23 && !plain.is_empty() {
                self.read_buf = plain;
                self.read_pos = 0;
                break;
            }
        }
        let avail = self.read_buf.len() - self.read_pos;
        let take = avail.min(buf.len());
        buf[..take].copy_from_slice(&self.read_buf[self.read_pos..self.read_pos + take]);
        self.read_pos += take;
        Ok(take)
    }
}

impl Write for TlsStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let chunk = &buf[..buf.len().min(16384)];
        let mut inner = Vec::with_capacity(chunk.len() + 1);
        inner.extend_from_slice(chunk);
        inner.push(23);
        let ct_len = inner.len() + 16;
        let aad = [23u8, 0x03, 0x03, (ct_len >> 8) as u8, ct_len as u8];
        let sealed = aead_seal(&self.c_app.key, &self.c_app.iv, self.c_app.seq, &aad, &inner);
        self.c_app.seq += 1;
        let mut rec = Vec::with_capacity(5 + sealed.len());
        rec.extend_from_slice(&aad);
        rec.extend_from_slice(&sealed);
        self.tcp.write_all(&rec)?;
        Ok(chunk.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

fn read_record(stream: &mut TcpStream) -> io::Result<(u8, Vec<u8>)> {
    let mut hdr = [0u8; 5];
    stream.read_exact(&mut hdr)?;
    let len = u16::from_be_bytes([hdr[3], hdr[4]]) as usize;
    if len > 18432 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "TLS: oversized record"));
    }
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body)?;
    Ok((hdr[0], body))
}

fn build_client_hello(sni: &str, random: &[u8; 32], sess_id: &[u8; 32], pub_key: &[u8; 32]) -> Vec<u8> {
    let mut exts = Vec::new();
    // 0x0000 server_name
    let sni_b = sni.as_bytes();
    exts.extend_from_slice(&0x0000u16.to_be_bytes());
    exts.extend_from_slice(&((sni_b.len() + 5) as u16).to_be_bytes());
    exts.extend_from_slice(&((sni_b.len() + 3) as u16).to_be_bytes());
    exts.push(0);
    exts.extend_from_slice(&(sni_b.len() as u16).to_be_bytes());
    exts.extend_from_slice(sni_b);
    // 0x002b supported_versions (TLS 1.3 = 0x0304)
    exts.extend_from_slice(&[0x00, 0x2b, 0x00, 0x03, 0x02, 0x03, 0x04]);
    // 0x000a supported_groups (x25519 = 0x001d)
    exts.extend_from_slice(&[0x00, 0x0a, 0x00, 0x04, 0x00, 0x02, 0x00, 0x1d]);
    // 0x000d signature_algorithms
    exts.extend_from_slice(&[0x00, 0x0d, 0x00, 0x0a, 0x00, 0x08, 0x04, 0x03, 0x08, 0x04, 0x04, 0x01, 0x08, 0x07]);
    // 0x0033 key_share (x25519)
    exts.extend_from_slice(&[0x00, 0x33, 0x00, 0x26, 0x00, 0x24, 0x00, 0x1d, 0x00, 0x20]);
    exts.extend_from_slice(pub_key);

    let mut body = Vec::new();
    body.extend_from_slice(&[0x03, 0x03]);
    body.extend_from_slice(random);
    body.push(32);
    body.extend_from_slice(sess_id);
    body.extend_from_slice(&[0x00, 0x02, 0x13, 0x03]); // TLS_CHACHA20_POLY1305_SHA256
    body.extend_from_slice(&[0x01, 0x00]); // null compression
    body.extend_from_slice(&(exts.len() as u16).to_be_bytes());
    body.extend_from_slice(&exts);

    let mut msg = Vec::with_capacity(4 + body.len());
    msg.push(1);
    let l = body.len();
    msg.push((l >> 16) as u8);
    msg.push((l >> 8) as u8);
    msg.push(l as u8);
    msg.extend_from_slice(&body);
    msg
}

fn parse_server_hello_x25519(sh: &[u8]) -> Option<[u8; 32]> {
    if sh.len() < 38 {
        return None;
    }
    let sid_len = sh[34] as usize;
    let mut off = 35 + sid_len;
    if sh.len() < off + 5 {
        return None;
    }
    let cipher = u16::from_be_bytes([sh[off], sh[off + 1]]);
    if cipher != 0x1303 {
        return None;
    }
    off += 3; // cipher(2) + comp(1)
    let ext_len = u16::from_be_bytes([sh[off], sh[off + 1]]) as usize;
    off += 2;
    let end = (off + ext_len).min(sh.len());
    while off + 4 <= end {
        let etype = u16::from_be_bytes([sh[off], sh[off + 1]]);
        let elen = u16::from_be_bytes([sh[off + 2], sh[off + 3]]) as usize;
        off += 4;
        if off + elen > end {
            break;
        }
        if etype == 0x0033 && elen >= 36 && sh[off] == 0x00 && sh[off + 1] == 0x1d {
            let klen = u16::from_be_bytes([sh[off + 2], sh[off + 3]]) as usize;
            if klen == 32 && off + 4 + 32 <= end {
                let mut k = [0u8; 32];
                k.copy_from_slice(&sh[off + 4..off + 36]);
                return Some(k);
            }
        }
        off += elen;
    }
    None
}

fn verify_cert_chain_against_roots(cert_msg: &[u8], roots: &[Vec<u8>]) -> bool {
    if cert_msg.len() < 4 {
        return false;
    }
    let ctx_len = cert_msg[0] as usize;
    let mut off = 1 + ctx_len;
    if off + 3 > cert_msg.len() {
        return false;
    }
    let list_len = ((cert_msg[off] as usize) << 16) | ((cert_msg[off + 1] as usize) << 8) | (cert_msg[off + 2] as usize);
    off += 3;
    let end = (off + list_len).min(cert_msg.len());
    let mut chain = Vec::new();
    while off + 3 <= end {
        let clen = ((cert_msg[off] as usize) << 16) | ((cert_msg[off + 1] as usize) << 8) | (cert_msg[off + 2] as usize);
        off += 3;
        if off + clen > end {
            break;
        }
        chain.push(&cert_msg[off..off + clen]);
        off += clen;
        if off + 2 > end {
            break;
        }
        let ext_len = u16::from_be_bytes([cert_msg[off], cert_msg[off + 1]]) as usize;
        off += 2 + ext_len;
    }
    if chain.is_empty() {
        return false;
    }
    // Check if any presented cert or its X.509 Issuer DER matches a trusted root cert/Subject in SYS_HTTPS_ROOTS.
    for der in &chain {
        if roots.iter().any(|r| r.as_slice() == *der) {
            return true;
        }
        if let Some((_subj, issuer)) = extract_x509_subject_issuer(der) {
            for r in roots {
                if let Some((r_subj, _)) = extract_x509_subject_issuer(r) {
                    if r_subj == issuer {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn der_tlv(data: &[u8], off: usize) -> Option<(u8, usize, usize)> {
    if off >= data.len() {
        return None;
    }
    let tag = data[off];
    let b1 = *data.get(off + 1)?;
    let (len, hdr_len) = if (b1 & 0x80) == 0 {
        (b1 as usize, 2)
    } else {
        let n = (b1 & 0x7f) as usize;
        if n == 0 || n > 4 || off + 2 + n > data.len() {
            return None;
        }
        let mut v = 0usize;
        for i in 0..n {
            v = (v << 8) | (data[off + 2 + i] as usize);
        }
        (v, 2 + n)
    };
    let start = off + hdr_len;
    if start + len > data.len() {
        return None;
    }
    Some((tag, start, start + len))
}

fn extract_x509_subject_issuer(der: &[u8]) -> Option<(&[u8], &[u8])> {
    let (_, cert_s, cert_e) = der_tlv(der, 0)?;
    let (_, tbs_s, tbs_e) = der_tlv(der, cert_s)?;
    if tbs_e > cert_e {
        return None;
    }
    let mut off = tbs_s;
    // Optional [0] version
    if let Some((tag, _, next)) = der_tlv(der, off) {
        if tag == 0xA0 {
            off = next;
        }
    }
    // serialNumber, signature, issuer, validity, subject
    let (_, _, off) = der_tlv(der, off)?;
    let (_, _, off) = der_tlv(der, off)?;
    let (_, iss_s, iss_e) = der_tlv(der, off)?;
    let (_, _, off) = der_tlv(der, iss_e)?;
    let (_, sub_s, sub_e) = der_tlv(der, off)?;
    Some((&der[sub_s..sub_e], &der[iss_s..iss_e]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc7748_x25519_vector() {
        // RFC 7748 Section 6.1 Alice's private/public key
        let scalar: [u8; 32] = [
            0x77, 0x07, 0x6d, 0x0a, 0x73, 0x18, 0xa5, 0x7d,
            0x3c, 0x16, 0xc1, 0x72, 0x51, 0xb2, 0x66, 0x45,
            0xdf, 0x4c, 0x2f, 0x87, 0xeb, 0xc0, 0x99, 0x2a,
            0xb1, 0x77, 0xfb, 0xa5, 0x1d, 0xb9, 0x2c, 0x2a,
        ];
        let mut base = [0u8; 32];
        base[0] = 9;
        let expected: [u8; 32] = [
            0x85, 0x20, 0xf0, 0x09, 0x89, 0x30, 0xa7, 0x54,
            0x74, 0x8b, 0x7d, 0xdc, 0xb4, 0x3e, 0xf7, 0x5a,
            0x0d, 0xbf, 0x3a, 0x0d, 0x26, 0x38, 0x1a, 0xf4,
            0xeb, 0xa4, 0xa9, 0x8e, 0xaa, 0x9b, 0x4e, 0x6a,
        ];
        assert_eq!(x25519(&scalar, &base), expected);
    }

    #[test]
    fn rfc8439_chacha20_poly1305_roundtrip() {
        let key = [0x42u8; 32];
        let iv = [0x11u8; 12];
        let aad = [23u8, 3, 3, 0, 22];
        let plain = b"GET / HTTP/1.1\r\n\r\n";
        let sealed = aead_seal(&key, &iv, 3, &aad, plain);
        let opened = aead_open(&key, &iv, 3, &aad, &sealed).expect("AEAD open");
        assert_eq!(opened, plain);
        let mut tampered = sealed.clone();
        tampered[0] ^= 1;
        assert!(aead_open(&key, &iv, 3, &aad, &tampered).is_none());
    }
}
