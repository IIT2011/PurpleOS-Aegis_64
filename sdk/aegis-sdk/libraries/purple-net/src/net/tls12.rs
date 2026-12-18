//! TLS 1.2 client (RFC 5246 + RFC 7905 ChaCha20-Poly1305).
//!
//! Suites: ECDHE_RSA / ECDHE_ECDSA with CHACHA20_POLY1305_SHA256
//! (RFC 7905, 0xCCA8 / 0xCCA9) and with AES_128_GCM_SHA256 /
//! AES_256_GCM_SHA384 (RFC 5288/5289, 0xC02F/0xC030/0xC02B/0xC02C),
//! x25519 key exchange, extended master secret (RFC 7627) when offered
//! by the server, ALPN http/1.1.
//!
//! The PRF/Finished hash follows the suite: SHA-256 except for the
//! AES_256_GCM_SHA384 suites, which use P_SHA384 (RFC 5246 §5).
//!
//! Reuses the crate's existing primitives: x25519, ChaCha20-Poly1305,
//! SHA-256/384 + HMAC, RSA PKCS#1 v1.5 and ECDSA P-256 verification,
//! and the same certificate parser + chain validator as TLS 1.3.
//!
//! Fail-closed: unknown cipher suites, bad signatures, expired or
//! untrusted certificates, and malformed records are all hard errors.
//! No renegotiation, no resumption, no compression, no CBC/AES suites.

use alloc::vec::Vec;

use crate::crypto::sha256;
use crate::net::sha512;
use crate::net::tls_prim;
use crate::platform::Platform;
use crate::transport::Transport;

pub const VERSION: [u8; 2] = [0x03, 0x03];
pub const CS_ECDHE_RSA_CHACHA: u16 = 0xCCA8;
pub const CS_ECDHE_ECDSA_CHACHA: u16 = 0xCCA9;
pub const CS_ECDHE_RSA_AES128: u16 = 0xC02F;
pub const CS_ECDHE_RSA_AES256: u16 = 0xC030;
pub const CS_ECDHE_ECDSA_AES128: u16 = 0xC02B;
pub const CS_ECDHE_ECDSA_AES256: u16 = 0xC02C;

/// Wire suites in preference order (AEAD only; no CBC, no static RSA).
pub const SUITES: [u16; 6] = [
    CS_ECDHE_RSA_AES128,
    CS_ECDHE_ECDSA_AES128,
    CS_ECDHE_RSA_CHACHA,
    CS_ECDHE_ECDSA_CHACHA,
    CS_ECDHE_RSA_AES256,
    CS_ECDHE_ECDSA_AES256,
];

fn suite_is_ecdsa(suite: u16) -> bool {
    matches!(suite, CS_ECDHE_ECDSA_CHACHA | CS_ECDHE_ECDSA_AES128 | CS_ECDHE_ECDSA_AES256)
}

fn suite_key_len(suite: u16) -> usize {
    match suite {
        CS_ECDHE_RSA_AES128 | CS_ECDHE_ECDSA_AES128 => 16,
        CS_ECDHE_RSA_AES256 | CS_ECDHE_ECDSA_AES256 => 32,
        _ => 32, // ChaCha20
    }
}

/// AES_256_GCM_SHA384 suites use the SHA-384 PRF (RFC 5289); every
/// other supported suite uses SHA-256.
fn suite_uses_sha384(suite: u16) -> bool {
    matches!(suite, CS_ECDHE_RSA_AES256 | CS_ECDHE_ECDSA_AES256)
}

fn suite_is_gcm(suite: u16) -> bool {
    matches!(
        suite,
        CS_ECDHE_RSA_AES128 | CS_ECDHE_RSA_AES256 | CS_ECDHE_ECDSA_AES128 | CS_ECDHE_ECDSA_AES256
    )
}
const GROUP_X25519: u16 = 0x001D;
const GROUP_SECP256R1: u16 = 0x0017;
const MAX_PLAINTEXT_RECORD: usize = 16384;
const MAX_RECORD: usize = MAX_PLAINTEXT_RECORD + 2048;
const CT_CCS: u8 = 20;
const CT_ALERT: u8 = 21;
const CT_HANDSHAKE: u8 = 22;
const CT_APP_DATA: u8 = 23;


// ---------- PRF (RFC 5246 §5, P_SHA256) ----------

fn p_hash(secret: &[u8], seed: &[u8], out: &mut [u8]) {
    let mut a = sha256::hmac(secret, seed);
    let mut pos = 0;
    while pos < out.len() {
        let mut input = Vec::with_capacity(32 + seed.len());
        input.extend_from_slice(&a);
        input.extend_from_slice(seed);
        let block = sha256::hmac(secret, &input);
        let n = block.len().min(out.len() - pos);
        out[pos..pos + n].copy_from_slice(&block[..n]);
        pos += n;
        a = sha256::hmac(secret, &a);
    }
}

fn p_hash384(secret: &[u8], seed: &[u8], out: &mut [u8]) {
    let mut a = sha512::hmac(secret, seed);
    let mut pos = 0;
    while pos < out.len() {
        let mut input = Vec::with_capacity(48 + seed.len());
        input.extend_from_slice(&a);
        input.extend_from_slice(seed);
        let block = sha512::hmac(secret, &input);
        let n = block.len().min(out.len() - pos);
        out[pos..pos + n].copy_from_slice(&block[..n]);
        pos += n;
        a = sha512::hmac(secret, &a);
    }
}

pub fn prf(secret: &[u8], label: &[u8], seed: &[u8], out: &mut [u8]) {
    let mut full = Vec::with_capacity(label.len() + seed.len());
    full.extend_from_slice(label);
    full.extend_from_slice(seed);
    p_hash(secret, &full, out);
}

/// Suite-selected PRF: P_SHA384 for the AES_256_GCM_SHA384 suites,
/// P_SHA256 otherwise.
fn prf_suite(suite: u16, secret: &[u8], label: &[u8], seed: &[u8], out: &mut [u8]) {
    if suite_uses_sha384(suite) {
        let mut full = Vec::with_capacity(label.len() + seed.len());
        full.extend_from_slice(label);
        full.extend_from_slice(seed);
        p_hash384(secret, &full, out);
    } else {
        prf(secret, label, seed, out);
    }
}

/// Handshake transcript hash for EMS/Finished, matching the suite PRF.
fn transcript_hash(suite: u16, transcript: &[u8]) -> Vec<u8> {
    if suite_uses_sha384(suite) {
        sha512::sha384(transcript).to_vec()
    } else {
        sha256::hash(transcript).to_vec()
    }
}

// ---------- records ----------

#[derive(Clone, Copy)]
enum Protection {
    Plain,
    ChaCha {
        key: [u8; 32],
        iv: [u8; 12],
        seq: u64,
    },
    /// AES-GCM (RFC 5288): 4-byte fixed IV from the key block plus an
    /// 8-byte explicit nonce carried in each record.
    AesGcm {
        key: crate::crypto::aes::Aes,
        fixed_iv: [u8; 4],
        seq: u64,
    },
}

pub struct Tls12Client<'a> {
    stream: &'a mut dyn Transport,
    plat: &'a mut dyn Platform,
    tx: Protection,
    rx: Protection,
    decrypted: Vec<u8>,
}

fn nonce_for(iv: &[u8; 12], seq: u64) -> [u8; 12] {
    let mut nonce = *iv;
    let seq_bytes = seq.to_be_bytes();
    for i in 0..8 {
        nonce[4 + i] ^= seq_bytes[i];
    }
    nonce
}

fn aad(seq: u64, ctype: u8, len: usize) -> [u8; 13] {
    let mut out = [0u8; 13];
    out[0..8].copy_from_slice(&seq.to_be_bytes());
    out[8] = ctype;
    out[9..11].copy_from_slice(&VERSION);
    out[11..13].copy_from_slice(&(len as u16).to_be_bytes());
    out
}

impl<'a> Tls12Client<'a> {
    fn send_record(&mut self, ctype: u8, payload: &[u8]) -> Result<(), &'static str> {
        let mut out = Vec::with_capacity(payload.len() + 5 + 16);
        out.push(ctype);
        out.extend_from_slice(&VERSION);
        match &mut self.tx {
            Protection::Plain => {
                out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
                out.extend_from_slice(payload);
            }
            Protection::ChaCha { key, iv, seq } => {
                let enc_len = payload.len() + 16;
                out.extend_from_slice(&(enc_len as u16).to_be_bytes());
                let nonce = nonce_for(iv, *seq);
                let header = aad(*seq, ctype, payload.len());
                let ciphertext = tls_prim::chacha_poly_seal(key, &nonce, &header, payload);
                out.extend_from_slice(&ciphertext);
                *seq += 1;
            }
            Protection::AesGcm { key, fixed_iv, seq } => {
                // explicit_nonce(8) || ciphertext || tag(16)
                let explicit = seq.to_be_bytes();
                let mut nonce = [0u8; 12];
                nonce[..4].copy_from_slice(fixed_iv);
                nonce[4..].copy_from_slice(&explicit);
                let enc_len = 8 + payload.len() + 16;
                out.extend_from_slice(&(enc_len as u16).to_be_bytes());
                out.extend_from_slice(&explicit);
                let header = aad(*seq, ctype, payload.len());
                let sealed = crate::crypto::aes::gcm_seal(key, &nonce, &header, payload);
                out.extend_from_slice(&sealed);
                *seq += 1;
            }
        }
        self.stream.write_all(&out)
    }

    fn read_exact(&mut self, out: &mut [u8], timeout_ms: u64) -> Result<(), &'static str> {
        let t0 = self.plat.now_ms();
        let mut filled = 0;
        while filled < out.len() {
            let n = self.stream.read(&mut out[filled..])?;
            if n == 0 {
                return Err("TLS 1.2 peer closed connection");
            }
            filled += n;
            if self.plat.now_ms().saturating_sub(t0) >= timeout_ms {
                return Err("TLS 1.2 I/O timed out");
            }
        }
        Ok(())
    }

    /// Read one record and return (content type, plaintext).
    fn read_record(&mut self, timeout_ms: u64) -> Result<(u8, Vec<u8>), &'static str> {
        let mut header = [0u8; 5];
        self.read_exact(&mut header, timeout_ms)?;
        if header[0] != CT_CCS
            && header[0] != CT_ALERT
            && header[0] != CT_HANDSHAKE
            && header[0] != CT_APP_DATA
        {
            return Err("TLS 1.2 unknown record type");
        }
        if header[1] != 0x03 {
            return Err("TLS 1.2 bad record version");
        }
        let len = u16::from_be_bytes([header[3], header[4]]) as usize;
        if len > MAX_RECORD {
            return Err("TLS 1.2 record too large");
        }
        let mut record = alloc::vec![0u8; len];
        self.read_exact(&mut record, timeout_ms)?;
        let ctype = header[0];
        if ctype == CT_CCS {
            if record != [1] {
                return Err("TLS 1.2 bad ChangeCipherSpec");
            }
            return Ok((CT_CCS, record));
        }
        match &mut self.rx {
            Protection::Plain => Ok((ctype, record)),
            Protection::ChaCha { key, iv, seq } => {
                if record.len() < 16 {
                    return Err("TLS 1.2 encrypted record too short");
                }
                let nonce = nonce_for(iv, *seq);
                let header = aad(*seq, ctype, len - 16);
                let plain = tls_prim::chacha_poly_open(key, &nonce, &header, &record)
                    .ok_or("TLS 1.2 record authentication failed")?;
                *seq += 1;
                Ok((ctype, plain))
            }
            Protection::AesGcm { key, fixed_iv, seq } => {
                if record.len() < 8 + 16 {
                    return Err("TLS 1.2 AES-GCM record too short");
                }
                let mut nonce = [0u8; 12];
                nonce[..4].copy_from_slice(fixed_iv);
                nonce[4..].copy_from_slice(&record[..8]);
                let plaintext_len = record.len() - 8 - 16;
                let header = aad(*seq, ctype, plaintext_len);
                let plain = crate::crypto::aes::gcm_open(key, &nonce, &header, &record[8..])
                    .ok_or("TLS 1.2 record authentication failed")?;
                *seq += 1;
                Ok((ctype, plain))
            }
        }
    }

    /// Accumulate handshake messages until one complete message is
    /// available: returns (type, full message bytes incl. 4-byte header).
    fn read_handshake(
        &mut self,
        pending: &mut Vec<u8>,
        timeout_ms: u64,
    ) -> Result<(u8, Vec<u8>), &'static str> {
        loop {
            if pending.len() >= 4 {
                let len = ((pending[1] as usize) << 16) | ((pending[2] as usize) << 8) | pending[3] as usize;
                if pending.len() >= 4 + len {
                    let msg: Vec<u8> = pending.drain(..4 + len).collect();
                    return Ok((msg[0], msg));
                }
            }
            let (ctype, data) = self.read_record(timeout_ms)?;
            match ctype {
                CT_HANDSHAKE => pending.extend_from_slice(&data),
                CT_ALERT => {
                    if data.len() >= 2 && data[1] == 0 {
                        return Err("TLS 1.2 peer closed during handshake");
                    }
                    if data.len() >= 2 && data[0] == 2 {
                        return Err(match data[1] {
                            20 => "TLS 1.2 alert: bad_record_mac",
                            40 => "TLS 1.2 alert: handshake_failure",
                            42 => "TLS 1.2 alert: bad_certificate",
                            47 => "TLS 1.2 alert: illegal_parameter",
                            48 => "TLS 1.2 alert: unknown_ca",
                            51 => "TLS 1.2 alert: decode_error",
                            70 => "TLS 1.2 alert: protocol_version",
                            80 => "TLS 1.2 alert: internal_error",
                            86 => "TLS 1.2 alert: inappropriate_fallback",
                            90 => "TLS 1.2 alert: user_canceled",
                            _ => "TLS 1.2 fatal alert",
                        });
                    }
                    return Err("TLS 1.2 warning alert");
                }
                _ => return Err("TLS 1.2 unexpected record during handshake"),
            }
        }
    }
}

fn u16_at(data: &[u8], off: usize) -> Result<u16, &'static str> {
    data.get(off..off + 2)
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
        .ok_or("TLS 1.2 truncated message")
}

fn u24_at(data: &[u8], off: usize) -> Result<usize, &'static str> {
    data.get(off..off + 3)
        .map(|b| ((b[0] as usize) << 16) | ((b[1] as usize) << 8) | b[2] as usize)
        .ok_or("TLS 1.2 truncated message")
}

fn push_u24(out: &mut Vec<u8>, value: usize) {
    out.push(((value >> 16) & 0xFF) as u8);
    out.push(((value >> 8) & 0xFF) as u8);
    out.push((value & 0xFF) as u8);
}

/// Perform the TLS 1.2 handshake over `stream` for `host`.
pub fn connect<'a>(
    stream: &'a mut dyn Transport,
    plat: &'a mut dyn Platform,
    host: &str,
    timeout_ms: u64,
) -> Result<Tls12Client<'a>, &'static str> {
    if host.is_empty() || host.bytes().any(|b| b <= 0x20 || b == 0x7F) {
        return Err("invalid TLS hostname");
    }
    let mut client = Tls12Client {
        stream,
        plat,
        tx: Protection::Plain,
        rx: Protection::Plain,
        decrypted: Vec::new(),
    };
    let mut transcript: Vec<u8> = Vec::new();
    let mut pending: Vec<u8> = Vec::new();

    // ---- ClientHello ----
    let mut client_random = [0u8; 32];
    client.plat.random(&mut client_random);
    let mut body: Vec<u8> = Vec::new();
    body.extend_from_slice(&VERSION);
    body.extend_from_slice(&client_random);
    body.push(0); // empty session id (no resumption)
    body.extend_from_slice(&((SUITES.len() * 2) as u16).to_be_bytes());
    for s in SUITES {
        body.extend_from_slice(&s.to_be_bytes());
    }
    body.push(1);
    body.push(0); // null compression
    let mut exts: Vec<u8> = Vec::new();
    if crate::net::tls::parse_ipv4_literal(host).is_none() {
        let mut sn = Vec::new();
        sn.extend_from_slice(&((host.len() + 3) as u16).to_be_bytes());
        sn.push(0);
        sn.extend_from_slice(&(host.len() as u16).to_be_bytes());
        sn.extend_from_slice(host.as_bytes());
        exts.extend_from_slice(&0u16.to_be_bytes());
        exts.extend_from_slice(&(sn.len() as u16).to_be_bytes());
        exts.extend_from_slice(&sn);
    }
    // supported_groups: x25519 (preferred) then secp256r1. Key exchange
    // stays x25519; P-256 is listed because OpenSSL 4.x refuses an
    // ECDSA server certificate whose curve is absent from this list.
    exts.extend_from_slice(&10u16.to_be_bytes());
    exts.extend_from_slice(&6u16.to_be_bytes());
    exts.extend_from_slice(&4u16.to_be_bytes());
    exts.extend_from_slice(&GROUP_X25519.to_be_bytes());
    exts.extend_from_slice(&GROUP_SECP256R1.to_be_bytes());
    // ec_point_formats: uncompressed
    exts.extend_from_slice(&11u16.to_be_bytes());
    exts.extend_from_slice(&2u16.to_be_bytes());
    exts.extend_from_slice(&1u8.to_be_bytes());
    exts.push(0);
    // signature_algorithms: rsa_pkcs1_sha256, ecdsa_secp256r1_sha256
    exts.extend_from_slice(&13u16.to_be_bytes());
    exts.extend_from_slice(&6u16.to_be_bytes());
    exts.extend_from_slice(&4u16.to_be_bytes());
    exts.extend_from_slice(&0x0401u16.to_be_bytes());
    exts.extend_from_slice(&0x0403u16.to_be_bytes());
    // extended_master_secret (RFC 7627)
    exts.extend_from_slice(&0x0017u16.to_be_bytes());
    exts.extend_from_slice(&0u16.to_be_bytes());
    // renegotiation_info (empty)
    exts.extend_from_slice(&0xFF01u16.to_be_bytes());
    exts.extend_from_slice(&1u16.to_be_bytes());
    exts.push(0);
    // ALPN http/1.1
    exts.extend_from_slice(&16u16.to_be_bytes());
    exts.extend_from_slice(&11u16.to_be_bytes());
    exts.extend_from_slice(&9u16.to_be_bytes());
    exts.push(8);
    exts.extend_from_slice(b"http/1.1");
    body.extend_from_slice(&(exts.len() as u16).to_be_bytes());
    body.extend_from_slice(&exts);
    let mut hello = Vec::new();
    hello.push(1);
    push_u24(&mut hello, body.len());
    hello.extend_from_slice(&body);
    transcript.extend_from_slice(&hello);
    client.send_record(CT_HANDSHAKE, &hello)?;

    // ---- ServerHello ----
    let (mt, msg) = client.read_handshake(&mut pending, timeout_ms)?;
    if mt != 2 {
        return Err("TLS 1.2 expected ServerHello");
    }
    transcript.extend_from_slice(&msg);
    let sh = &msg[4..];
    let server_version = u16_at(sh, 0)?;
    if server_version != 0x0303 {
        return Err("server does not speak TLS 1.2");
    }
    let mut server_random = [0u8; 32];
    server_random.copy_from_slice(sh.get(2..34).ok_or("TLS 1.2 truncated ServerHello")?);
    let sid_len = *sh.get(34).ok_or("TLS 1.2 truncated ServerHello")? as usize;
    let mut off = 35 + sid_len;
    let suite = u16_at(sh, off)?;
    if !SUITES.contains(&suite) {
        return Err("TLS 1.2 server selected an unsupported cipher suite");
    }
    off += 2;
    if sh.get(off) != Some(&0) {
        return Err("TLS 1.2 compression not supported");
    }
    off += 1;
    let mut extended_master_secret = false;
    if off + 2 <= sh.len() {
        let ext_len = u16_at(sh, off)? as usize;
        off += 2;
        let ext_end = off
            .checked_add(ext_len)
            .ok_or("TLS 1.2 truncated ServerHello extensions")?;
        let exts = sh
            .get(off..ext_end)
            .ok_or("TLS 1.2 truncated ServerHello extensions")?;
        let mut eo = 0;
        while eo + 4 <= ext_len {
            let etype = u16_at(exts, eo)?;
            let elen = u16_at(exts, eo + 2)? as usize;
            if etype == 0x0017 {
                extended_master_secret = true;
            }
            eo += 4 + elen;
        }
    }

    // ---- Certificate / ServerKeyExchange / ServerHelloDone ----
    let mut certs: Vec<tls_prim::CertInfo> = Vec::new();
    let mut server_pub: Option<[u8; 32]> = None;
    loop {
        let (mt, msg) = client.read_handshake(&mut pending, timeout_ms)?;
        match mt {
            11 => {
                let der_list = &msg[4..];
                let total = u24_at(der_list, 0)?;
                if total + 3 > der_list.len() {
                    return Err("TLS 1.2 truncated certificate list");
                }
                let mut pos = 3;
                while pos + 3 <= 3 + total {
                    let clen = u24_at(der_list, pos)?;
                    pos += 3;
                    let der = der_list.get(pos..pos + clen).ok_or("TLS 1.2 truncated certificate")?;
                    let info = tls_prim::parse_certificate(der).ok_or("TLS 1.2 bad certificate")?;
                    certs.push(info);
                    pos += clen;
                }
            }
            12 => {
                // ServerKeyExchange: ECDHE params + signature.
                let skx = &msg[4..];
                let curve_type = *skx.first().ok_or("TLS 1.2 truncated SKE")?;
                if curve_type != 3 {
                    return Err("TLS 1.2 SKE requires named_curve");
                }
                let named = u16_at(skx, 1)?;
                if named != GROUP_X25519 {
                    return Err("TLS 1.2 SKE requires x25519");
                }
                let key_len = *skx.get(3).ok_or("TLS 1.2 truncated SKE")? as usize;
                if key_len != 32 {
                    return Err("TLS 1.2 SKE x25519 key length invalid");
                }
                let mut pub_key = [0u8; 32];
                pub_key.copy_from_slice(skx.get(4..36).ok_or("TLS 1.2 truncated SKE")?);
                server_pub = Some(pub_key);
                let params_end = 4 + 32;
                let sig_alg = u16_at(skx, params_end)?;
                let sig_len = u16_at(skx, params_end + 2)? as usize;
                let sig = skx
                    .get(params_end + 4..params_end + 4 + sig_len)
                    .ok_or("TLS 1.2 truncated SKE signature")?;
                // Signed: client_random || server_random || params
                let mut signed = Vec::new();
                signed.extend_from_slice(&client_random);
                signed.extend_from_slice(&server_random);
                signed.extend_from_slice(&skx[..params_end]);
                let leaf = certs.first().ok_or("TLS 1.2 SKE before certificate")?;
                let sig_family_ok = match sig_alg {
                    0x0401 | 0x0501 => !suite_is_ecdsa(suite),
                    0x0403 | 0x0503 => suite_is_ecdsa(suite),
                    _ => false,
                };
                let ok = sig_family_ok && match sig_alg {
                    0x0401 => match leaf.rsa {
                        Some((ref modulus, exp)) if exp == 65537 && modulus.len() <= 256 => {
                            let mut n = [0u8; 256];
                            n[256 - modulus.len()..].copy_from_slice(modulus);
                            if sig.len() == 256 {
                                let mut s = [0u8; 256];
                                s.copy_from_slice(sig);
                                crate::crypto::rsa::verify_rsa_2048_pkcs1_v15(&n, &signed, &s)
                            } else {
                                false
                            }
                        }
                        _ => false,
                    },
                    0x0403 => match leaf.ec_point.as_ref() {
                        Some(point) if point.len() == 65 => {
                            tls_prim::ecdsa_p256_verify(point, &sha256::hash(&signed), sig)
                        }
                        _ => false,
                    },
                    _ => false,
                };
                if !ok {
                    return Err("TLS 1.2 ServerKeyExchange signature invalid");
                }
            }
            14 => {
                // ServerHelloDone: part of the transcript (must be
                // appended before breaking out of the read loop).
                transcript.extend_from_slice(&msg);
                break;
            }
            22 => {}
            _ => return Err("TLS 1.2 unexpected handshake message"),
        }
        transcript.extend_from_slice(&msg);
    }
    let server_pub = server_pub.ok_or("TLS 1.2 server did not send ECDHE params")?;

    // ---- Certificate chain validation (same trust path as TLS 1.3) ----
    let now = client.plat.unix_now();
    let roots = client.plat.roots_pem();
    crate::net::tls::verify_chain(&certs, host, now, roots)?;

    // ---- ClientKeyExchange ----
    let mut eph = [0u8; 32];
    client.plat.random(&mut eph);
    let eph_pub = tls_prim::x25519_base(&eph);
    let pre_master = tls_prim::x25519(&eph, &server_pub);
    if pre_master == [0u8; 32] {
        return Err("TLS 1.2 zero shared secret");
    }
    let mut ckx = Vec::new();
    ckx.push(16);
    push_u24(&mut ckx, 33);
    ckx.push(32);
    ckx.extend_from_slice(&eph_pub);
    transcript.extend_from_slice(&ckx);
    client.send_record(CT_HANDSHAKE, &ckx)?;

    // ---- Key schedule ----
    let mut master = [0u8; 48];
    if extended_master_secret {
        let session_hash = transcript_hash(suite, &transcript);
        prf_suite(suite, &pre_master, b"extended master secret", &session_hash, &mut master);
    } else {
        let mut seed = Vec::new();
        seed.extend_from_slice(&client_random);
        seed.extend_from_slice(&server_random);
        prf_suite(suite, &pre_master, b"master secret", &seed, &mut master);
    }
    #[cfg(feature = "debug-keylog")]
    {
        if let Ok(path) = std::env::var("PURPLE_NET_KEYLOG") {
            use std::io::Write;
            let mut line = alloc::string::String::from("CLIENT_RANDOM ");
            for b in client_random { line.push_str(&alloc::format!("{b:02x}")); }
            line.push(' ');
            for b in master { line.push_str(&alloc::format!("{b:02x}")); }
            line.push('\n');
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = f.write_all(line.as_bytes());
            }
            std::eprintln!("EMS negotiated: {extended_master_secret}");
            let mut p1 = alloc::string::String::new();
            for b in pre_master { p1.push_str(&alloc::format!("{b:02x}")); }
            std::eprintln!("premaster: {p1}");
            let mut p2 = alloc::string::String::new();
            for b in transcript_hash(suite, &transcript) { p2.push_str(&alloc::format!("{b:02x}")); }
            std::eprintln!("transcript_hash_at_finished: {p2} len={}", transcript.len());
            if let Ok(tp) = std::env::var("PURPLE_NET_TRANSCRIPT") {
                let mut dump = alloc::string::String::new();
                for b in &transcript { dump.push_str(&alloc::format!("{b:02x}")); }
                let _ = std::fs::write(tp, dump);
            }
        }
    }
    // TLS 1.2 key_block: client_key | server_key | client_IV | server_IV
    // (ChaCha20-Poly1305 uses 12-byte IVs, AES-GCM uses 4-byte fixed IVs).
    let key_len = suite_key_len(suite);
    let iv_len = if suite_is_gcm(suite) { 4 } else { 12 };
    let block_len = key_len * 2 + iv_len * 2;
    let mut key_block = Vec::new();
    key_block.resize(block_len, 0u8);
    {
        let mut seed = Vec::new();
        seed.extend_from_slice(&server_random);
        seed.extend_from_slice(&client_random);
        prf_suite(suite, &master, b"key expansion", &seed, &mut key_block);
    }
    let cw_key = &key_block[0..key_len];
    let sw_key = &key_block[key_len..key_len * 2];
    let cw_iv = &key_block[key_len * 2..key_len * 2 + iv_len];
    let sw_iv = &key_block[key_len * 2 + iv_len..block_len];

    let tx_protection = if suite_is_gcm(suite) {
        let mut fixed = [0u8; 4];
        fixed.copy_from_slice(cw_iv);
        let aes = if key_len == 16 {
            crate::crypto::aes::Aes::new_128(cw_key.try_into().unwrap())
        } else {
            crate::crypto::aes::Aes::new_256(cw_key.try_into().unwrap())
        };
        Protection::AesGcm { key: aes, fixed_iv: fixed, seq: 0 }
    } else {
        let mut key = [0u8; 32];
        key.copy_from_slice(cw_key);
        let mut iv = [0u8; 12];
        iv.copy_from_slice(cw_iv);
        Protection::ChaCha { key, iv, seq: 0 }
    };
    let rx_protection = if suite_is_gcm(suite) {
        let mut fixed = [0u8; 4];
        fixed.copy_from_slice(sw_iv);
        let aes = if key_len == 16 {
            crate::crypto::aes::Aes::new_128(sw_key.try_into().unwrap())
        } else {
            crate::crypto::aes::Aes::new_256(sw_key.try_into().unwrap())
        };
        Protection::AesGcm { key: aes, fixed_iv: fixed, seq: 0 }
    } else {
        let mut key = [0u8; 32];
        key.copy_from_slice(sw_key);
        let mut iv = [0u8; 12];
        iv.copy_from_slice(sw_iv);
        Protection::ChaCha { key, iv, seq: 0 }
    };

    // ---- Finished (client) ----
    client.send_record(CT_CCS, &[1])?;
    client.tx = tx_protection;
    let verify = |master: &[u8; 48], label: &[u8], transcript: &[u8]| -> [u8; 12] {
        let mut out = [0u8; 12];
        let th = transcript_hash(suite, transcript);
        prf_suite(suite, master, label, &th, &mut out);
        out
    };
    let client_finished = {
        let v = verify(&master, b"client finished", &transcript);
        let mut msg = Vec::new();
        msg.push(20);
        push_u24(&mut msg, 12);
        msg.extend_from_slice(&v);
        msg
    };
    transcript.extend_from_slice(&client_finished);
    client.send_record(CT_HANDSHAKE, &client_finished)?;

    // ---- Server CCS + Finished ----
    loop {
        let (ctype, data) = client.read_record(timeout_ms)?;
        if ctype == CT_CCS {
            break;
        }
        if ctype == CT_ALERT && data.len() >= 2 {
            return Err(match data[1] {
                20 => "TLS 1.2 server alert: bad_record_mac (client Finished record rejected)",
                40 => "TLS 1.2 server alert: handshake_failure",
                47 => "TLS 1.2 server alert: illegal_parameter",
                51 => "TLS 1.2 server alert: decode_error",
                80 => "TLS 1.2 server alert: internal_error",
                _ => "TLS 1.2 server alert after client Finished",
            });
        }
        if ctype == CT_HANDSHAKE {
            // server_hello_done/NewSessionTicket before CCS: ignore tickets.
            continue;
        }
        return Err(match ctype {
            CT_ALERT => "TLS 1.2 server sent an alert after client Finished",
            CT_APP_DATA => "TLS 1.2 unexpected application data before CCS",
            _ => "TLS 1.2 expected server ChangeCipherSpec",
        });
    }
    client.rx = rx_protection;
    let (mt, msg) = client.read_handshake(&mut pending, timeout_ms)?;
    if mt != 20 {
        return Err("TLS 1.2 expected server Finished");
    }
    let expected = verify(&master, b"server finished", &transcript);
    if msg.len() != 16 || msg[4..16] != expected {
        return Err("TLS 1.2 server Finished invalid");
    }
    Ok(client)
}

/// Read application data into `out`; returns bytes (0 only on EOF).
pub fn read_app(client: &mut Tls12Client<'_>, out: &mut [u8]) -> Result<usize, &'static str> {
    if !client.decrypted.is_empty() {
        let n = client.decrypted.len().min(out.len());
        out[..n].copy_from_slice(&client.decrypted[..n]);
        client.decrypted.drain(..n);
        return Ok(n);
    }
    loop {
        let (ctype, data) = client.read_record(30_000)?;
        match ctype {
            CT_APP_DATA => {
                let n = data.len().min(out.len());
                out[..n].copy_from_slice(&data[..n]);
                if n < data.len() {
                    client.decrypted.extend_from_slice(&data[n..]);
                }
                return Ok(n);
            }
            CT_ALERT => return Ok(0),
            CT_HANDSHAKE => continue, // NewSessionTicket etc.
            _ => continue,
        }
    }
}

/// Write application data (one record).
pub fn write_app(client: &mut Tls12Client<'_>, data: &[u8]) -> Result<(), &'static str> {
    for chunk in data.chunks(MAX_PLAINTEXT_RECORD) {
        client.send_record(CT_APP_DATA, chunk)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prf_matches_reference_python() {
        // Independent reference: HMAC-SHA256 P_hash computed with
        // Python's hmac/hashlib for secret=b"abc", label=b"test",
        // seed=b"xyz", 64 bytes.
        let expected: [u8; 64] = [
            0x46, 0xf2, 0x0e, 0x61, 0xe5, 0xe7, 0xd9, 0xce, 0x2f, 0x51, 0x44, 0x96, 0xa9, 0xf9, 0x8e, 0x14,
            0x18, 0x94, 0x28, 0x4f, 0xe5, 0xd1, 0x14, 0x00, 0x31, 0x9c, 0xe6, 0x90, 0x70, 0xf9, 0x7f, 0x79,
            0x5f, 0x53, 0xb8, 0x88, 0xb1, 0x8c, 0x82, 0x29, 0x2d, 0x30, 0x82, 0x62, 0xe7, 0xc2, 0x5e, 0x74,
            0xa6, 0x03, 0x64, 0x04, 0xea, 0xe0, 0x75, 0x84, 0xfc, 0x80, 0xfc, 0xe6, 0x21, 0x11, 0xb3, 0xfb,
        ];
        let mut out = [0u8; 64];
        prf(b"abc", b"test", b"xyz", &mut out);
        assert_eq!(out, expected);
    }
}
