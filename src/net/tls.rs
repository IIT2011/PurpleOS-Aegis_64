//! TLS 1.3 client (kernel-internal) over the TCP stream API.
//!
//! V1 profile, fail-closed:
//! - X25519 key exchange, TLS_CHACHA20_POLY1305_SHA256 only.
//! - RSA-2048/4096 certificates signed with SHA-256 (PKCS#1 v1.5 chain
//!   signatures; CertificateVerify in PKCS#1 v1.5 or PSS-SHA-256).
//!   ECDSA chains are supported; other key sizes are rejected, not
//!   fallen back.
//! - Chain validation to the AegisDetect-authenticated roots bundle,
//!   SAN hostname verification, SNI, validity window vs kernel RTC.
//! - No plaintext HTTP path exists in this module; any failure aborts.
//!
//! TLS authenticates only the endpoint. Package trust remains
//! AegisDetect `verify_application` in the ZYRIX coordinator.


#[inline(never)]
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

use super::tcp::{self, TcpStream};
use super::tls_prim::{self, CertInfo};
use crate::crypto::rsa::{self, BigUint2048};
use crate::crypto::sha256 as ksha;
use crate::zyrix::sha256::{sha256 as zy_sha256, Sha256 as ZySha256};

const MAX_RECORD: usize = 18432 + 2048;
const IO_TIMEOUT_MS: u64 = 500;
/// Upper bound on a single buffered handshake message (the wire length
/// field is 24-bit, so without a cap a peer could force ~16 MiB).
const MAX_HANDSHAKE_MSG: usize = 256 * 1024;
/// Overall deadline for skipping ChangeCipherSpec records.
const CCS_SKIP_DEADLINE_MS: u64 = 15_000;

fn sha256(data: &[u8]) -> [u8; 32] {
    ksha::hash(data)
}

fn wall_unix() -> i64 {
    // Accurate time: RTC disciplined by SNTP internet sync when available
    // (falls back to raw RTC before first sync).
    crate::net::sntp::unix_now()
}

fn ticks_ms(t0: u64) -> u64 {
    crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks().saturating_sub(t0))
}

// ---------- RSA helpers (2048/4096-bit, generic exponent) ----------

/// Normalized big-endian modulus (256 or 512 bytes) + public exponent.
fn modulus_any(cert: &CertInfo) -> Option<(Vec<u8>, u32)> {
    let (modulus, exp) = cert.rsa.as_ref()?;
    let mut m = modulus.as_slice();
    while m.len() > 1 && m[0] == 0 {
        m = &m[1..];
    }
    if m.is_empty() {
        return None;
    }
    let key_len = if m.len() <= 256 {
        256
    } else if m.len() <= 512 {
        512
    } else {
        return None;
    };
    let mut out = Vec::with_capacity(key_len);
    out.resize(key_len, 0u8);
    out[key_len - m.len()..].copy_from_slice(m);
    Some((out, *exp))
}

fn be_words_512(bytes: &[u8]) -> [u64; 64] {
    let mut words = [0u64; 64];
    for i in 0..64 {
        let offset = (63 - i) * 8;
        words[i] = u64::from_be_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]);
    }
    words
}

/// Raw RSA public operation: EM = sig^exp mod n, sized like the modulus.
fn rsa_pub_raw_any(modulus: &[u8], exp: u32, sig: &[u8]) -> Option<Vec<u8>> {
    if sig.len() != modulus.len() || modulus.is_empty() {
        return None;
    }
    if modulus.len() == 256 {
        let m_arr: [u8; 256] = modulus.try_into().ok()?;
        let s_arr: [u8; 256] = sig.try_into().ok()?;
        let n = BigUint2048::from_be_bytes(&m_arr);
        let s = BigUint2048::from_be_bytes(&s_arr);
        if !s.is_less_than(&n) {
            return None;
        }
        let recovered_words = if exp == 65537 {
            rsa::mod_pow_65537(&s.words, &n.words)
        } else {
            let mut result = [0u64; 32];
            result[0] = 1;
            for bit in (0..31).rev() {
                result = rsa::mul_mod(&result, &result, &n.words);
                if (exp >> bit) & 1 == 1 {
                    result = rsa::mul_mod(&result, &s.words, &n.words);
                }
            }
            result
        };
        let mut out = [0u8; 256];
        BigUint2048 {
            words: recovered_words,
        }
        .to_be_bytes(&mut out);
        return Some(Vec::from(&out[..]));
    }
    if modulus.len() == 512 {
        let n = be_words_512(modulus);
        let s = be_words_512(sig);
        // Numeric compare: words are little-endian, so compare from the
        // most significant word down (array Ord would start at word 0).
        let mut ord = core::cmp::Ordering::Equal;
        for i in (0..64).rev() {
            if s[i] != n[i] {
                ord = s[i].cmp(&n[i]);
                break;
            }
        }
        if ord != core::cmp::Ordering::Less {
            return None;
        }
        let recovered = rsa::mod_pow_4096(&s, &n, exp);
        let mut out = Vec::with_capacity(512);
        out.resize(512, 0u8);
        for i in 0..64 {
            let offset = (63 - i) * 8;
            out[offset..offset + 8].copy_from_slice(&recovered[i].to_be_bytes());
        }
        return Some(out);
    }
    None
}

fn pkcs1_em_valid(em: &[u8], msg_hash: &[u8; 32]) -> bool {
    if em.len() < 2 || em[0] != 0x00 || em[1] != 0x01 {
        return false;
    }
    let mut i = 2usize;
    while i < em.len() && em[i] == 0xFF {
        i += 1;
    }
    if i >= em.len() || em[i] != 0x00 {
        return false;
    }
    let digest_info = &em[i + 1..];
    if digest_info.len() != rsa::SHA256_ASN1_PREFIX.len() + 32 {
        return false;
    }
    ct_eq(&digest_info[..19], &rsa::SHA256_ASN1_PREFIX) && ct_eq(&digest_info[19..], &msg_hash[..])
}

fn mgf1_sha256(seed: &[u8], len: usize) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut counter: u32 = 0;
    while out.len() < len {
        let mut data: Vec<u8> = Vec::new();
        data.extend_from_slice(seed);
        data.extend_from_slice(&counter.to_be_bytes());
        out.extend_from_slice(&sha256(&data));
        counter = counter.wrapping_add(1);
    }
    out.truncate(len);
    out
}

fn verify_pkcs1(modulus: &[u8], exp: u32, msg: &[u8], sig: &[u8]) -> bool {
    let Some(em) = rsa_pub_raw_any(modulus, exp, sig) else {
        return false;
    };
    pkcs1_em_valid(&em, &sha256(msg))
}

fn verify_pss(modulus: &[u8], exp: u32, msg_hash: &[u8; 32], sig: &[u8]) -> bool {
    let Some(em) = rsa_pub_raw_any(modulus, exp, sig) else {
        return false;
    };
    // emLen = modulus length; DB = emLen - 32 (hash) - 1 (0xBC trailer).
    if em.len() < 34 || em[em.len() - 1] != 0xBC || em[0] & 0x80 != 0 {
        return false;
    }
    let db_len = em.len() - 33;
    let (masked_db, rest) = em.split_at(db_len);
    // rest = H (32 bytes) || 0xBC trailer; MGF seed and the final
    // comparison use H only (using all 33 bytes here previously made
    // every PSS verification fail).
    let h = &rest[..32];
    let mask = mgf1_sha256(h, db_len);
    let mut db: Vec<u8> = masked_db
        .iter()
        .zip(mask.iter())
        .map(|(a, b)| a ^ b)
        .collect();
    db[0] &= 0x7F;
    let mut i = 0usize;
    while i < db.len() && db[i] == 0 {
        i += 1;
    }
    if i >= db.len() || db[i] != 0x01 {
        return false;
    }
    let salt = &db[i + 1..];
    let mut mprime: Vec<u8> = Vec::new();
    mprime.extend_from_slice(&[0u8; 8]);
    mprime.extend_from_slice(msg_hash);
    mprime.extend_from_slice(salt);
    sha256(&mprime).as_slice() == h
}

fn verify_pkcs1_sha384(modulus: &[u8], exp: u32, msg: &[u8], sig: &[u8]) -> bool {
    let Some(em) = rsa_pub_raw_any(modulus, exp, sig) else {
        return false;
    };
    if em.len() < 2 || em[0] != 0x00 || em[1] != 0x01 {
        return false;
    }
    let mut i = 2usize;
    while i < em.len() && em[i] == 0xFF {
        i += 1;
    }
    if i >= em.len() || em[i] != 0x00 {
        return false;
    }
    const PREFIX384: [u8; 19] = [
        0x30, 0x41, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02,
        0x05, 0x00, 0x04, 0x30,
    ];
    let digest_info = &em[i + 1..];
    if digest_info.len() != PREFIX384.len() + 48 {
        return false;
    }
    ct_eq(&digest_info[..19], &PREFIX384)
        && ct_eq(&digest_info[19..], &crate::net::sha512::sha384(msg)[..])
}

fn verify_signed_by(child: &CertInfo, issuer: &CertInfo) -> bool {
    if child.sig_alg_oid.as_slice() == tls_prim::OID_SHA256_WITH_RSA {
        let Some((modulus, exp)) = modulus_any(issuer) else {
            return false;
        };
        verify_pkcs1(&modulus, exp, &child.tbs_full, &child.signature)
    } else if child.sig_alg_oid.as_slice() == tls_prim::OID_SHA384_WITH_RSA {
        let Some((modulus, exp)) = modulus_any(issuer) else {
            return false;
        };
        verify_pkcs1_sha384(&modulus, exp, &child.tbs_full, &child.signature)
    } else if child.sig_alg_oid.as_slice() == tls_prim::OID_ECDSA_SHA256 {
        match issuer.ec_point.as_ref() {
            Some(point) if point.len() == 65 => {
                tls_prim::ecdsa_p256_verify(point, &sha256(&child.tbs_full), &child.signature)
            }
            _ => false,
        }
    } else if child.sig_alg_oid.as_slice() == tls_prim::OID_ECDSA_SHA384 {
        // ECDSA-with-SHA384 over either a P-384 key (full 384-bit hash)
        // or a P-256 key (hash truncated to the leftmost 256 bits).
        match issuer.ec_point.as_ref() {
            Some(point) if point.len() == 97 => tls_prim::ecdsa_p384_verify(
                point,
                &crate::net::sha512::sha384(&child.tbs_full),
                &child.signature,
            ),
            Some(point) if point.len() == 65 => {
                let h = crate::net::sha512::sha384(&child.tbs_full);
                let mut h32 = [0u8; 32];
                h32.copy_from_slice(&h[..32]);
                tls_prim::ecdsa_p256_verify(point, &h32, &child.signature)
            }
            _ => false,
        }
    } else {
        false
    }
}

fn verify_chain(certs: &[CertInfo], hostname: &str, now: i64) -> Result<(), &'static str> {
    let Some(leaf) = certs.first() else {
        return Err("empty certificate chain");
    };
    if !tls_prim::cert_matches_hostname(leaf, hostname) {
        return Err("certificate hostname mismatch");
    }
    let bundle = super::https_roots::bundle_bytes().ok_or("CA bundle unavailable")?;
    let roots: Vec<CertInfo> = tls_prim::pem_certificates(&bundle)
        .iter()
        .filter_map(|der| tls_prim::parse_certificate(der))
        .collect();
    if roots.is_empty() {
        return Err("no authenticated CA roots");
    }

    // Build the path leaf -> intermediates -> trust anchor.
    let mut path: Vec<CertInfo> = alloc::vec![leaf.clone()];
    let mut current = leaf.clone();
    let mut anchored = false;
    for _ in 0..10 {
        let mut anchor: Option<&CertInfo> = None;
        for root in &roots {
            if current.issuer_der == root.subject_der
                && verify_signed_by(&current, root)
                && verify_signed_by(root, root)
            {
                anchor = Some(root);
                break;
            }
        }
        if let Some(root) = anchor {
            path.push(root.clone());
            anchored = true;
            break;
        }
        let Some(issuer) = certs[1..]
            .iter()
            .find(|c| c.subject_der == current.issuer_der)
            .cloned()
        else {
            return Err("untrusted certificate chain");
        };
        if !issuer.is_ca {
            return Err("intermediate is not a CA");
        }
        if !verify_signed_by(&current, &issuer) {
            return Err("certificate signature invalid");
        }
        if path.iter().any(|c| c.tbs_full == issuer.tbs_full) {
            return Err("certificate chain loop");
        }
        path.push(issuer.clone());
        current = issuer;
    }
    if !anchored {
        return Err("certificate chain too long");
    }

    // Every certificate in the path must be within its validity window,
    // and any ExtendedKeyUsage must permit TLS server authentication.
    for cert in &path {
        if now < cert.not_before || now > cert.not_after {
            return Err("certificate expired or not yet valid");
        }
        if !cert.eku.is_empty()
            && !cert
                .eku
                .iter()
                .any(|o| o.as_slice() == tls_prim::OID_SERVER_AUTH || o.as_slice() == tls_prim::OID_ANY_EKU)
        {
            return Err("certificate not valid for server authentication");
        }
    }
    // The leaf must be allowed to produce signatures (TLS 1.3
    // CertificateVerify is always a signature).
    if let Some(ku) = leaf.key_usage {
        if ku & (1 << 0) == 0 {
            return Err("leaf key usage does not permit digital signature");
        }
    }
    // Every issuer (intermediates and the anchor) must be a CA with a
    // path length that covers the intermediates below it.
    for (i, cert) in path.iter().enumerate().skip(1) {
        if !cert.is_ca {
            return Err("CA certificate lacks basicConstraints CA");
        }
        if let Some(ku) = cert.key_usage {
            if ku & (1 << 5) == 0 {
                return Err("CA key usage does not permit certificate signing");
            }
        }
        if let Some(max_len) = cert.path_len {
            if (i - 1) as u32 > max_len {
                return Err("certificate path length constraint exceeded");
            }
        }
    }
    Ok(())
}

// ---------- TLS client ----------

struct Client {
    stream: TcpStream,
    transcript: ZySha256,
    hs_buf: Vec<u8>,
    plain_buf: Vec<u8>,
    peer_eof: bool,
    close_notify: bool,
    hs_tx_key: [u8; 32],
    hs_tx_iv: [u8; 12],
    hs_tx_seq: u64,
    hs_rx_key: [u8; 32],
    hs_rx_iv: [u8; 12],
    hs_rx_seq: u64,
    app_tx_key: [u8; 32],
    app_tx_iv: [u8; 12],
    app_tx_seq: u64,
    app_rx_key: [u8; 32],
    app_rx_iv: [u8; 12],
    app_rx_seq: u64,
}

fn nonce_for(iv: &[u8; 12], seq: u64) -> [u8; 12] {
    let mut nonce = *iv;
    let seq_bytes = seq.to_be_bytes();
    for i in 0..8 {
        nonce[4 + i] ^= seq_bytes[i];
    }
    nonce
}

impl Client {
    fn read_exact(
        &mut self,
        out: &mut [u8],
        deadline_ms: u64,
        t0: u64,
    ) -> Result<(), &'static str> {
        let mut filled = 0usize;
        while filled < out.len() {
            if self.peer_eof {
                return Err("TLS peer closed connection");
            }
            let n = tcp::stream_recv(self.stream, &mut out[filled..], IO_TIMEOUT_MS)?;
            if n == 0 {
                if tcp::stream_is_eof(self.stream) {
                    self.peer_eof = true;
                    return Err("TLS peer closed connection");
                }
                if ticks_ms(t0) >= deadline_ms {
                    return Err("TLS I/O timed out");
                }
            }
            filled += n;
        }
        Ok(())
    }

    fn read_record(&mut self) -> Result<(u8, Vec<u8>, [u8; 5]), &'static str> {
        let t0 = crate::drivers::pit::get_ticks();
        let mut header = [0u8; 5];
        self.read_exact(&mut header, 15_000, t0)?;
        let len = u16::from_be_bytes([header[3], header[4]]) as usize;
        if len > MAX_RECORD {
            return Err("TLS record too large");
        }
        let mut payload = alloc::vec![0u8; len];
        self.read_exact(&mut payload, 15_000, t0)?;
        Ok((header[0], payload, header))
    }

    fn send_record_plain(&mut self, content_type: u8, data: &[u8]) -> Result<(), &'static str> {
        let mut rec: Vec<u8> = Vec::new();
        rec.push(content_type);
        rec.extend_from_slice(&[0x03, 0x03]);
        rec.extend_from_slice(&(data.len() as u16).to_be_bytes());
        rec.extend_from_slice(data);
        tcp::stream_send(self.stream, &rec)?;
        Ok(())
    }

    fn send_encrypted(
        &mut self,
        key: &[u8; 32],
        iv: &[u8; 12],
        seq: &mut u64,
        inner_type: u8,
        data: &[u8],
    ) -> Result<(), &'static str> {
        let mut plain: Vec<u8> = Vec::new();
        plain.extend_from_slice(data);
        plain.push(inner_type);
        let ct_len = plain.len() + 16;
        let mut header = [0u8; 5];
        header[0] = 23;
        header[1] = 0x03;
        header[2] = 0x03;
        header[3..5].copy_from_slice(&(ct_len as u16).to_be_bytes());
        let nonce = nonce_for(iv, *seq);
        *seq += 1;
        let sealed = tls_prim::chacha_poly_seal(key, &nonce, &header, &plain);
        let mut rec: Vec<u8> = Vec::new();
        rec.extend_from_slice(&header);
        rec.extend_from_slice(&sealed);
        tcp::stream_send(self.stream, &rec)?;
        Ok(())
    }

    /// Returns (content without padding, inner content type).
    fn read_encrypted_record(
        &mut self,
        key: &[u8; 32],
        iv: &[u8; 12],
        seq: &mut u64,
    ) -> Result<(Vec<u8>, u8), &'static str> {
        let t0 = crate::drivers::pit::get_ticks();
        let (ctype, payload, header) = loop {
            if ticks_ms(t0) >= CCS_SKIP_DEADLINE_MS {
                return Err("TLS handshake timed out");
            }
            let rec = self.read_record()?;
            if rec.0 == 20 {
                continue; // ChangeCipherSpec (middlebox compat): skip
            }
            break rec;
        };
        if ctype != 23 {
            return Err("expected encrypted TLS record");
        }
        let nonce = nonce_for(iv, *seq);
        *seq += 1;
        let plain = tls_prim::chacha_poly_open(key, &nonce, &header, &payload)
            .ok_or("TLS record authentication failed")?;
        let mut end = plain.len();
        while end > 0 && plain[end - 1] == 0 {
            end -= 1;
        }
        if end == 0 {
            return Err("empty TLS record");
        }
        let inner = plain[end - 1];
        Ok((plain[..end - 1].to_vec(), inner))
    }

    fn pop_handshake(&mut self) -> Result<Option<(u8, Vec<u8>, Vec<u8>)>, &'static str> {
        if self.hs_buf.len() < 4 {
            return Ok(None);
        }
        let len = ((self.hs_buf[1] as usize) << 16)
            | ((self.hs_buf[2] as usize) << 8)
            | self.hs_buf[3] as usize;
        if len > MAX_HANDSHAKE_MSG {
            return Err("TLS handshake message too large");
        }
        if self.hs_buf.len() < 4 + len {
            return Ok(None);
        }
        let full: Vec<u8> = self.hs_buf.drain(..4 + len).collect();
        let mtype = full[0];
        let body = full[4..].to_vec();
        Ok(Some((mtype, full, body)))
    }

    fn read_handshake(
        &mut self,
        encrypted: bool,
        deadline_ms: u64,
    ) -> Result<(u8, Vec<u8>, Vec<u8>), &'static str> {
        let t0 = crate::drivers::pit::get_ticks();
        loop {
            if let Some(msg) = self.pop_handshake()? {
                let _ = deadline_ms;
                return Ok(msg);
            }
            if ticks_ms(t0) >= deadline_ms {
                return Err("TLS handshake timed out");
            }
            if encrypted {
                let key = self.hs_rx_key;
                let iv = self.hs_rx_iv;
                let mut seq = self.hs_rx_seq;
                let (content, inner) = self.read_encrypted_record(&key, &iv, &mut seq)?;
                self.hs_rx_seq = seq;
                if inner != 22 {
                    if inner == 21 {
                        return Err("TLS alert during handshake");
                    }
                    return Err("unexpected TLS record content type");
                }
                self.hs_buf.extend_from_slice(&content);
            } else {
                let (ctype, payload, _header) = self.read_record()?;
                if ctype == 21 {
                    return Err(match payload.first() {
                        Some(10) => "TLS alert: unexpected_message",
                        Some(40) => "TLS alert: handshake_failure",
                        Some(42) => "TLS alert: bad_certificate",
                        Some(43) => "TLS alert: unsupported_certificate",
                        Some(47) => "TLS alert: illegal_parameter",
                        Some(70) => "TLS alert: protocol_version",
                        Some(80) => "TLS alert: internal_error",
                        Some(109) => "TLS alert: missing_extension",
                        Some(112) => "TLS alert: unrecognised_name",
                        _ => "TLS alert during handshake",
                    });
                }
                if ctype != 22 {
                    return Err("expected plaintext handshake record");
                }
                self.hs_buf.extend_from_slice(&payload);
            }
        }
    }

    fn send_app(&mut self, data: &[u8]) -> Result<(), &'static str> {
        // Split into TLS records of at most 16 KiB plaintext.
        let mut off = 0usize;
        while off < data.len() || (data.is_empty() && off == 0) {
            let take = (data.len() - off).min(16 * 1024);
            let key = self.app_tx_key;
            let iv = self.app_tx_iv;
            let mut seq = self.app_tx_seq;
            self.send_encrypted(&key, &iv, &mut seq, 23, &data[off..off + take])?;
            self.app_tx_seq = seq;
            off += take;
            if take == 0 {
                break;
            }
        }
        Ok(())
    }

    /// Read decrypted application bytes into `out`; Ok(0) = orderly EOF.
    fn recv_app(&mut self, out: &mut [u8]) -> Result<usize, &'static str> {
        loop {
            if !self.plain_buf.is_empty() {
                let n = self.plain_buf.len().min(out.len());
                out[..n].copy_from_slice(&self.plain_buf[..n]);
                self.plain_buf.drain(..n);
                return Ok(n);
            }
            if self.close_notify {
                return Ok(0);
            }
            if self.peer_eof {
                return Err("TLS connection truncated without close_notify");
            }
            let key = self.app_rx_key;
            let iv = self.app_rx_iv;
            let mut seq = self.app_rx_seq;
            let (content, inner) = self.read_encrypted_record(&key, &iv, &mut seq)?;
            self.app_rx_seq = seq;
            match inner {
                23 => self.plain_buf.extend_from_slice(&content),
                21 => {
                    // RFC 8446 §6.1: alert payload is [level, description];
                    // close_notify is description 0 (normally [1, 0]), so
                    // check the description byte, not the level. A TCP EOF
                    // without close_notify is truncation and must not be
                    // reported as orderly EOF.
                    if content.len() == 2 && content[1] == 0 {
                        self.close_notify = true;
                        return Ok(0);
                    }
                    return Err("TLS alert from peer");
                }
                22 => {
                    // Post-handshake handshake messages (e.g. session
                    // tickets) are ignored in V1.
                }
                _ => return Err("unknown TLS inner content type"),
            }
        }
    }
}

fn parse_u16(data: &[u8], off: usize) -> Result<u16, &'static str> {
    data.get(off..off + 2)
        .map(|s| u16::from_be_bytes([s[0], s[1]]))
        .ok_or("truncated TLS message")
}

fn parse_u24(data: &[u8], off: usize) -> Result<usize, &'static str> {
    data.get(off..off + 3)
        .map(|s| ((s[0] as usize) << 16) | ((s[1] as usize) << 8) | s[2] as usize)
        .ok_or("truncated TLS message")
}

fn connect(host: &str, port: u16, timeout_ms: u64) -> Result<Client, &'static str> {
    if host.is_empty() || host.bytes().any(|b| b <= 0x20 || b == 0x7F) {
        return Err("invalid TLS hostname");
    }
    if crate::net::voidgate_builtin::sni_should_block(host) {
        return Err("Blocked by VoidGate TLS SNI filter");
    }
    let host_ip = match super::parse_ipv4(host) {
        Some(ip) => ip,
        None => super::dns::resolve_auto(host)?,
    };
    let stream = tcp::stream_connect(host_ip, port, timeout_ms)?;
    // TcpStream is Copy: on handshake failure the caller still holds a
    // handle and must free the session slot (previously leaked, and
    // with only 4 slots a few failures bricked all later connects).
    let result = handshake(stream, host, timeout_ms);
    if result.is_err() {
        tcp::stream_close(stream);
    }
    result
}

fn handshake(stream: TcpStream, host: &str, timeout_ms: u64) -> Result<Client, &'static str> {
    let mut client = Client {
        stream,
        transcript: ZySha256::new(),
        hs_buf: Vec::new(),
        plain_buf: Vec::new(),
        peer_eof: false,
        close_notify: false,
        hs_tx_key: [0; 32],
        hs_tx_iv: [0; 12],
        hs_tx_seq: 0,
        hs_rx_key: [0; 32],
        hs_rx_iv: [0; 12],
        hs_rx_seq: 0,
        app_tx_key: [0; 32],
        app_tx_iv: [0; 12],
        app_tx_seq: 0,
        app_rx_key: [0; 32],
        app_rx_iv: [0; 12],
        app_rx_seq: 0,
    };

    // ---- ClientHello ----
    let mut ephemeral = [0u8; 32];
    crate::crypto::fill_random(&mut ephemeral);
    let eph_pub = tls_prim::x25519_base(&ephemeral);
    let mut random = [0u8; 32];
    crate::crypto::fill_random(&mut random);
    let mut session_id = [0u8; 32];
    crate::crypto::fill_random(&mut session_id);

    let mut exts: Vec<u8> = Vec::new();
    let is_ip = super::parse_ipv4(host).is_some();
    if !is_ip {
        let mut body: Vec<u8> = Vec::new();
        body.extend_from_slice(&(host.len() as u16 + 3).to_be_bytes());
        body.push(0);
        body.extend_from_slice(&(host.len() as u16).to_be_bytes());
        body.extend_from_slice(host.as_bytes());
        exts.extend_from_slice(&0u16.to_be_bytes());
        exts.extend_from_slice(&(body.len() as u16).to_be_bytes());
        exts.extend_from_slice(&body);
    }
    // supported_groups
    exts.extend_from_slice(&10u16.to_be_bytes());
    exts.extend_from_slice(&4u16.to_be_bytes());
    exts.extend_from_slice(&2u16.to_be_bytes());
    exts.extend_from_slice(&0x001Du16.to_be_bytes());
    // signature_algorithms: rsa_pkcs1_sha256, rsa_pss_rsae_sha256,
    // ecdsa_secp256r1_sha256, ecdsa_secp384r1_sha384
    // (value = list-len u16 + 4 algorithms = 10 bytes)
    exts.extend_from_slice(&13u16.to_be_bytes());
    exts.extend_from_slice(&10u16.to_be_bytes());
    exts.extend_from_slice(&8u16.to_be_bytes());
    exts.extend_from_slice(&0x0401u16.to_be_bytes());
    exts.extend_from_slice(&0x0804u16.to_be_bytes());
    exts.extend_from_slice(&0x0403u16.to_be_bytes());
    exts.extend_from_slice(&0x0503u16.to_be_bytes());
    // supported_versions: TLS 1.3 (list length is a single byte here)
    exts.extend_from_slice(&43u16.to_be_bytes());
    exts.extend_from_slice(&3u16.to_be_bytes());
    exts.push(2);
    exts.extend_from_slice(&0x0304u16.to_be_bytes());
    // (no psk_key_exchange_modes: strict servers reject it without a
    // pre_shared_key extension, and we offer no PSK in V1)
    // key_share (value = list-len u16 + group u16 + len u16 + 32 = 38)
    exts.extend_from_slice(&51u16.to_be_bytes());
    exts.extend_from_slice(&38u16.to_be_bytes());
    exts.extend_from_slice(&36u16.to_be_bytes());
    exts.extend_from_slice(&0x001Du16.to_be_bytes());
    exts.extend_from_slice(&32u16.to_be_bytes());
    exts.extend_from_slice(&eph_pub);
    // alpn: http/1.1 (value = list-len u16 + entry-len u8 + 8 bytes = 11)
    exts.extend_from_slice(&16u16.to_be_bytes());
    exts.extend_from_slice(&11u16.to_be_bytes());
    exts.extend_from_slice(&9u16.to_be_bytes());
    exts.push(8);
    exts.extend_from_slice(b"http/1.1");

    let mut hello_body: Vec<u8> = Vec::new();
    hello_body.extend_from_slice(&[0x03, 0x03]);
    hello_body.extend_from_slice(&random);
    hello_body.push(32);
    hello_body.extend_from_slice(&session_id);
    hello_body.extend_from_slice(&2u16.to_be_bytes());
    hello_body.extend_from_slice(&0x1303u16.to_be_bytes());
    hello_body.push(1);
    hello_body.push(0);
    hello_body.extend_from_slice(&(exts.len() as u16).to_be_bytes());
    hello_body.extend_from_slice(&exts);
    let mut hello: Vec<u8> = Vec::new();
    hello.push(1);
    hello.extend_from_slice(&[
        ((hello_body.len() >> 16) & 0xFF) as u8,
        ((hello_body.len() >> 8) & 0xFF) as u8,
        (hello_body.len() & 0xFF) as u8,
    ]);
    hello.extend_from_slice(&hello_body);
    client.transcript.update(&hello);
    client.send_record_plain(22, &hello)?;

    // ---- ServerHello ----
    let (mtype, sh_full, sh_body) = client.read_handshake(false, timeout_ms)?;
    if mtype != 2 {
        return Err("expected ServerHello");
    }
    // Downgrade sentinels (RFC 8446 §4.1.3): last 8 bytes of the
    // server random. Presence means a <TLS 1.3 server is involved.
    if sh_body.len() >= 34 {
        let tail = &sh_body[26..34];
        if tail == b"DOWNGRD1" || tail == b"DOWNGRD0" {
            return Err("TLS downgrade detected");
        }
    }
    let mut off = 2usize + 32; // legacy version + random
    let sid_len = *sh_body.get(off).ok_or("truncated ServerHello")? as usize;
    off += 1 + sid_len;
    let cipher = parse_u16(&sh_body, off)?;
    off += 2;
    if cipher != 0x1303 {
        return Err("unsupported TLS cipher suite");
    }
    if sh_body.get(off) != Some(&0) {
        return Err("bad ServerHello compression");
    }
    off += 1;
    let ext_total = parse_u16(&sh_body, off)? as usize;
    off += 2;
    let ext_end = off.checked_add(ext_total).ok_or("overflow")?;
    if ext_end > sh_body.len() {
        return Err("truncated ServerHello extensions");
    }
    let mut server_share: Option<[u8; 32]> = None;
    let mut saw_tls13 = false;
    while off + 4 <= ext_end {
        let etype = parse_u16(&sh_body, off)?;
        let elen = parse_u16(&sh_body, off + 2)? as usize;
        let vstart = off + 4;
        let vend = vstart.checked_add(elen).ok_or("overflow")?;
        if vend > ext_end {
            return Err("truncated ServerHello extension");
        }
        let value = &sh_body[vstart..vend];
        match etype {
            43 => {
                if value == [0x03, 0x04] {
                    saw_tls13 = true;
                }
            }
            51 => {
                // ServerHello key_share: group u16, pubkey len u16, key
                // (single entry, no list-length prefix).
                if value.len() >= 36 {
                    let group = parse_u16(value, 0)?;
                    let klen = parse_u16(value, 2)? as usize;
                    if group == 0x001D && klen == 32 {
                        let mut share = [0u8; 32];
                        share.copy_from_slice(&value[4..36]);
                        server_share = Some(share);
                    }
                }
            }
            _ => {}
        }
        off = vend;
    }
    if !saw_tls13 {
        return Err("server did not negotiate TLS 1.3");
    }
    let Some(server_share) = server_share else {
        return Err("no X25519 key share from server");
    };
    client.transcript.update(&sh_full);

    // ---- Key schedule ----
    let shared = tls_prim::x25519(&ephemeral, &server_share);
    if shared == [0u8; 32] {
        return Err("bad key share (zero shared secret)");
    }
    let zeros = [0u8; 32];
    let empty_hash = zy_sha256(b"");
    let early_secret = tls_prim::hkdf_extract(None, &zeros);
    // RFC 8446 §7.2: each stage first derives a "derived" secret from
    // the previous stage secret, then HKDF-Extract(salt=derived, IKM=new).
    let derived1 = tls_prim::derive_secret(&early_secret, b"derived", &empty_hash);
    let handshake_secret = tls_prim::hkdf_extract(Some(&derived1), &shared);
    let derived2 = tls_prim::derive_secret(&handshake_secret, b"derived", &empty_hash);
    let master_secret = tls_prim::hkdf_extract(Some(&derived2), &zeros);
    let sh_hash = client.transcript.clone().finalize();
    let c_hs = tls_prim::derive_secret(&handshake_secret, b"c hs traffic", &sh_hash);
    let s_hs = tls_prim::derive_secret(&handshake_secret, b"s hs traffic", &sh_hash);
    tls_prim::hkdf_expand_label(&c_hs, b"key", b"", &mut client.hs_tx_key);
    tls_prim::hkdf_expand_label(&c_hs, b"iv", b"", &mut client.hs_tx_iv);
    tls_prim::hkdf_expand_label(&s_hs, b"key", b"", &mut client.hs_rx_key);
    tls_prim::hkdf_expand_label(&s_hs, b"iv", b"", &mut client.hs_rx_iv);
    // ---- Encrypted handshake messages ----
    let mut certs: Vec<CertInfo> = Vec::new();
    let mut cv_alg: u16 = 0;
    let mut cv_sig: Vec<u8> = Vec::new();
    let mut cv_hash = [0u8; 32];
    loop {
        let (mtype, full, body) = client.read_handshake(true, timeout_ms)?;
        match mtype {
            8 => {
                // EncryptedExtensions: ignored beyond transcript.
            }
            11 => {
                let mut p = 1usize; // request_context (must be empty)
                if body.first() != Some(&0) {
                    return Err("unexpected certificate context");
                }
                let list_len = parse_u24(&body, p)?;
                p += 3;
                let list_end = p.checked_add(list_len).ok_or("overflow")?;
                if list_end > body.len() {
                    return Err("truncated certificate list");
                }
                while p + 3 <= list_end {
                    let clen = parse_u24(&body, p)?;
                    p += 3;
                    let cstart = p;
                    let cend = cstart.checked_add(clen).ok_or("overflow")?;
                    if cend > list_end {
                        return Err("truncated certificate");
                    }
                    let cert = tls_prim::parse_certificate(&body[cstart..cend])
                        .ok_or("malformed certificate")?;
                    certs.push(cert);
                    p = cend + 2; // certificate extensions u16
                }
            }
            15 => {
                cv_alg = parse_u16(&body, 0)?;
                let slen = parse_u16(&body, 2)? as usize;
                if 4 + slen > body.len() {
                    return Err("truncated CertificateVerify");
                }
                cv_sig = body[4..4 + slen].to_vec();
                cv_hash = client.transcript.clone().finalize();
            }
            20 => {
                let hash_before = client.transcript.clone().finalize();
                let mut fin_key = [0u8; 32];
                tls_prim::hkdf_expand_label(&s_hs, b"finished", b"", &mut fin_key);
                let expected = crate::crypto::sha256::hmac(&fin_key, &hash_before);
                if body.len() != 32 || body[..] != expected[..] {
                    return Err("server Finished verification failed");
                }
                client.transcript.update(&full);
                break;
            }
            13 => {
                // CertificateRequest: no client certificate in V1.
            }
            _ => return Err("unexpected handshake message"),
        }
        client.transcript.update(&full);
    }

    verify_chain(&certs, host, wall_unix())?;
    let leaf = certs.first().ok_or("no server certificate")?;
    let leaf_rsa = modulus_any(leaf);
    let mut cv_content: Vec<u8> = Vec::new();
    cv_content.extend_from_slice(&[0x20u8; 64]);
    cv_content.extend_from_slice(b"TLS 1.3, server CertificateVerify");
    cv_content.push(0);
    cv_content.extend_from_slice(&cv_hash);
    let cv_ok = match cv_alg {
        // RFC 8446 §4.4.3: rsa_pkcs1_* is not allowed in CertificateVerify
        // for TLS 1.3; only PSS (and ECDSA) are accepted here.
        0x0804 => match leaf_rsa {
            Some((m, e)) => verify_pss(&m, e, &sha256(&cv_content), &cv_sig),
            None => false,
        },
        0x0403 => match leaf.ec_point.as_ref() {
            Some(point) if point.len() == 65 => {
                tls_prim::ecdsa_p256_verify(point, &sha256(&cv_content), &cv_sig)
            }
            _ => false,
        },
        0x0503 => match leaf.ec_point.as_ref() {
            Some(point) if point.len() == 97 => tls_prim::ecdsa_p384_verify(
                point,
                &crate::net::sha512::sha384(&cv_content),
                &cv_sig,
            ),
            _ => false,
        },
        _ => false,
    };
    if !cv_ok {
        return Err("CertificateVerify failed");
    }

    // ---- Application secrets + client Finished ----
    let transcript_hash = client.transcript.clone().finalize();
    let c_ap = tls_prim::derive_secret(&master_secret, b"c ap traffic", &transcript_hash);
    let s_ap = tls_prim::derive_secret(&master_secret, b"s ap traffic", &transcript_hash);
    tls_prim::hkdf_expand_label(&c_ap, b"key", b"", &mut client.app_tx_key);
    tls_prim::hkdf_expand_label(&c_ap, b"iv", b"", &mut client.app_tx_iv);
    tls_prim::hkdf_expand_label(&s_ap, b"key", b"", &mut client.app_rx_key);
    tls_prim::hkdf_expand_label(&s_ap, b"iv", b"", &mut client.app_rx_iv);

    let empty_hash = zy_sha256(b"");
    let mut c_fin_key = [0u8; 32];
    let _ = empty_hash;
    tls_prim::hkdf_expand_label(&c_hs, b"finished", b"", &mut c_fin_key);
    let fin_data = crate::crypto::sha256::hmac(&c_fin_key, &transcript_hash);
    let mut fin_msg: Vec<u8> = Vec::new();
    fin_msg.push(20);
    fin_msg.extend_from_slice(&[0, 0, 32]);
    fin_msg.extend_from_slice(&fin_data);
    client.transcript.update(&fin_msg);
    let hs_tx_key = client.hs_tx_key;
    let hs_tx_iv = client.hs_tx_iv;
    let mut hs_tx_seq = client.hs_tx_seq;
    client.send_encrypted(&hs_tx_key, &hs_tx_iv, &mut hs_tx_seq, 22, &fin_msg)?;
    client.hs_tx_seq = hs_tx_seq;
    Ok(client)
}

enum GetOutcome {
    Done(usize),
    Redirect(String),
}

fn parse_absolute_https(url: &str) -> Result<(String, u16, String), &'static str> {
    let rest = url
        .strip_prefix("https://")
        .ok_or("refusing non-HTTPS redirect")?;
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if hostport.is_empty() || hostport.bytes().any(|b| b <= 0x20) {
        return Err("bad redirect host");
    }
    let (host, port) = match hostport.split_once(':') {
        Some((h, p)) => (h.to_owned(), p.parse::<u16>().map_err(|_| "bad redirect port")?),
        None => (hostport.to_owned(), 443u16),
    };
    Ok((host, port, path.to_owned()))
}

/// HTTPS GET over validated TLS. `sink` returning false aborts.
/// Follows up to 3 HTTPS redirects (e.g. GitHub release asset
/// downloads). Fails closed: there is no plaintext fallback.
pub fn https_get(
    host: &str,
    port: u16,
    path: &str,
    sink: &mut dyn FnMut(&[u8]) -> bool,
    max_bytes: usize,
    timeout_ms: u64,
) -> Result<usize, &'static str> {
    https_get_accept(host, port, path, "*/*", sink, max_bytes, timeout_ms)
}

pub fn https_get_accept(
    host: &str,
    port: u16,
    path: &str,
    accept: &str,
    sink: &mut dyn FnMut(&[u8]) -> bool,
    max_bytes: usize,
    timeout_ms: u64,
) -> Result<usize, &'static str> {
    let mut cur_host = host.to_owned();
    let mut cur_port = port;
    let mut cur_path = path.to_owned();
    let mut redirects = 0usize;
    let mut resume_from = 0usize;
    let mut expected_total: Option<usize> = None;
    let mut resumes = 0usize;
    loop {
        if !cur_path.starts_with('/')
            || cur_path.len() > 2048
            || cur_path.bytes().any(|b| b <= 0x20 || b == 0x7F)
        {
            return Err("invalid HTTPS path");
        }
        let mut client = connect(&cur_host, cur_port, timeout_ms).map_err(|e| {
            crate::kprintln!("[tls] connect failed host={cur_host}:{cur_port} err={e}");
            e
        })?;
        let mut got_this_conn = 0usize;
        let outcome = https_get_inner(
            &mut client,
            &cur_host,
            cur_port,
            &cur_path,
            accept,
            sink,
            max_bytes,
            timeout_ms,
            resume_from,
            &mut got_this_conn,
            &mut expected_total,
        );
        tcp::stream_close(client.stream);
        match outcome {
            Ok(GetOutcome::Done(n)) => return Ok(resume_from + n),
            Ok(GetOutcome::Redirect(location)) => {
                if redirects >= 3 {
                    return Err("too many HTTPS redirects");
                }
                redirects += 1;
                if let Some(rest) = location.strip_prefix('/') {
                    let _ = rest;
                    cur_path = location;
                } else {
                    let (h, p, pa) = parse_absolute_https(&location)?;
                    cur_host = h;
                    cur_port = p;
                    cur_path = pa;
                }
            }
            Err(e)
                if matches!(
                    e,
                    "TLS peer closed connection"
                        | "TLS I/O timed out"
                        | "TCP connection reset"
                        | "HTTPS body truncated"
                ) && resumes < 16
                    && expected_total.is_some()
                    && (resume_from + got_this_conn) > 0
                    && (resume_from + got_this_conn) < expected_total.unwrap_or(0) =>
            {
                resume_from += got_this_conn;
                resumes += 1;
                crate::kprintln!(
                    "[tls] resuming {cur_host} at {resume_from}/{} bytes (attempt {resumes}/16)",
                    expected_total.unwrap_or(0)
                );
            }
            Err(e) => return Err(e),
        }
    }
}

fn https_get_inner(
    client: &mut Client,
    host: &str,
    port: u16,
    path: &str,
    accept: &str,
    sink: &mut dyn FnMut(&[u8]) -> bool,
    max_bytes: usize,
    timeout_ms: u64,
    resume_from: usize,
    got_out: &mut usize,
    expected_total: &mut Option<usize>,
) -> Result<GetOutcome, &'static str> {
    let _ = timeout_ms;
    let mut request = String::new();
    request.push_str("GET ");
    request.push_str(path);
    request.push_str(" HTTP/1.1\r\nHost: ");
    request.push_str(host);
    if port != 443 {
        request.push(':');
        request.push_str(&alloc::format!("{port}"));
    }
    request.push_str("\r\nUser-Agent: PurpleOS-Aegis64/0.5 ZYRIX\r\nAccept: ");
    request.push_str(accept);
    if resume_from > 0 {
        request.push_str("\r\nRange: bytes=");
        request.push_str(&alloc::format!("{resume_from}-"));
    }
    request.push_str("\r\nConnection: close\r\n\r\n");
    client.send_app(request.as_bytes())?;

    // Read headers (cap 64 KiB) up to CRLFCRLF. Modern edge sites
    // (e.g. Wikimedia) send >8 KiB of headers (cookies, CSP, hints).
    let mut raw: Vec<u8> = Vec::new();
    let mut byte = [0u8; 1];
    while !raw.ends_with(b"\r\n\r\n") {
        if raw.len() > 65536 {
            return Err("HTTPS response headers too large");
        }
        let n = client.recv_app(&mut byte).map_err(|e| {
            crate::kprintln!("[tls] header recv err host={host} got={} err={e}", raw.len());
            e
        })?;
        if n == 0 {
            return Err("HTTPS peer closed during headers");
        }
        raw.push(byte[0]);
    }
    let header_end = raw.len();
    let headers = core::str::from_utf8(&raw).map_err(|_| "bad HTTP headers")?;
    let mut lines = headers.lines();
    let status_line = lines.next().ok_or("bad HTTP status line")?;
    let code: u32 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or("bad HTTP status code")?;
    let mut content_length: Option<usize> = None;
    let mut content_range: Option<String> = None;
    let mut chunked = false;
    let mut location: Option<String> = None;
    for line in lines {
        let lower = line.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            let parsed: usize = v.trim().parse().map_err(|_| "bad Content-Length")?;
            if let Some(prev) = content_length {
                if prev != parsed {
                    return Err("conflicting Content-Length headers");
                }
            }
            content_length = Some(parsed);
        }
        if lower.starts_with("transfer-encoding:") && lower.contains("chunked") {
            chunked = true;
        }
        if let Some(v) = lower.strip_prefix("content-range:") {
            content_range = Some(v.trim().to_owned());
        }
        if let Some(v) = lower.strip_prefix("location:") {
            // Preserve original case of the URL value after the header name.
            let colon = line.find(':').unwrap_or(0);
            location = Some(line[colon + 1..].trim().to_owned());
            let _ = v;
        }
    }
    if matches!(code, 301 | 302 | 303 | 307 | 308) {
        return match location {
            Some(loc) => Ok(GetOutcome::Redirect(loc)),
            None => Err("HTTPS redirect without Location"),
        };
    }
    if resume_from > 0 {
        if code != 206 {
            return Err("HTTPS server rejected Range resume");
        }
        let expected_prefix = alloc::format!("bytes {resume_from}-");
        let Some(cr) = content_range.as_deref() else {
            return Err("HTTPS 206 missing Content-Range");
        };
        if !cr.starts_with(&expected_prefix) {
            return Err("HTTPS 206 Content-Range mismatch");
        }
    } else if code != 200 {
        return Err("HTTPS request failed (non-200)");
    }
    if let Some(cl) = content_length {
        let full_len = resume_from.checked_add(cl).ok_or("HTTPS body exceeds limit")?;
        if full_len > max_bytes {
            return Err("HTTPS body exceeds limit");
        }
        if resume_from == 0 {
            *expected_total = Some(cl);
        }
    }
    let _ = header_end;
    let mut total = 0usize;
    let mut buf = [0u8; 4096];
    if chunked {
        // Chunked transfer decoding: hex size line, data, CRLF; 0-chunk
        // then trailers until an empty line.
        fn read_line(client: &mut Client) -> Result<Vec<u8>, &'static str> {
            let mut line: Vec<u8> = Vec::new();
            let mut b = [0u8; 1];
            loop {
                let n = client.recv_app(&mut b)?;
                if n == 0 {
                    return Err("HTTPS body truncated");
                }
                if b[0] == b'\n' {
                    break;
                }
                line.push(b[0]);
                if line.len() > 8192 {
                    return Err("HTTPS chunk header too large");
                }
            }
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            Ok(line)
        }
        loop {
            let size_line = read_line(client)?;
            let size_text = core::str::from_utf8(&size_line).map_err(|_| "bad chunk size")?;
            let size_hex = size_text.split(';').next().unwrap_or("").trim();
            let mut size = usize::from_str_radix(size_hex, 16).map_err(|_| "bad chunk size")?;
            if size == 0 {
                loop {
                    let trailer = read_line(client)?;
                    if trailer.is_empty() {
                        break;
                    }
                }
                break;
            }
            while size > 0 {
                let want = size.min(buf.len());
                let n = client.recv_app(&mut buf[..want])?;
                if n == 0 {
                    return Err("HTTPS body truncated");
                }
                total += n;
                if total > max_bytes {
                    return Err("HTTPS body exceeds limit");
                }
                if !sink(&buf[..n]) {
                    return Err("HTTPS sink aborted");
                }
                size -= n;
            }
            // Consume the CRLF after chunk data.
            let _ = read_line(client)?;
        }
        return Ok(GetOutcome::Done(total));
    }
    loop {
        let want = match content_length {
            Some(cl) => {
                if total >= cl {
                    break;
                }
                buf.len().min(cl - total)
            }
            None => buf.len(),
        };
        let n = client.recv_app(&mut buf[..want]).map_err(|e| {
            crate::kprintln!("[tls] body recv err host={host} total={total} cl={:?} err={e}", content_length);
            e
        })?;
        if n == 0 {
            break;
        }
        total += n;
        *got_out = total;
        if resume_from + total > max_bytes {
            return Err("HTTPS body exceeds limit");
        }
        if !sink(&buf[..n]) {
            return Err("HTTPS sink aborted");
        }
    }
    if let Some(cl) = content_length {
        if total != cl {
            return Err("HTTPS body truncated");
        }
    }
    Ok(GetOutcome::Done(total))
}

pub fn https_get_vec(
    host: &str,
    port: u16,
    path: &str,
    max_bytes: usize,
    timeout_ms: u64,
) -> Result<Vec<u8>, &'static str> {
    let mut out: Vec<u8> = Vec::new();
    https_get(
        host,
        port,
        path,
        &mut |chunk| {
            if out.len() + chunk.len() > max_bytes {
                return false;
            }
            out.extend_from_slice(chunk);
            true
        },
        max_bytes,
        timeout_ms,
    )?;
    Ok(out)
}

impl Drop for Client {
    fn drop(&mut self) {
        tls_prim::zeroize_bytes(&mut self.hs_tx_key);
        tls_prim::zeroize_bytes(&mut self.hs_tx_iv);
        tls_prim::zeroize_bytes(&mut self.hs_rx_key);
        tls_prim::zeroize_bytes(&mut self.hs_rx_iv);
        tls_prim::zeroize_bytes(&mut self.app_tx_key);
        tls_prim::zeroize_bytes(&mut self.app_tx_iv);
        tls_prim::zeroize_bytes(&mut self.app_rx_key);
        tls_prim::zeroize_bytes(&mut self.app_rx_iv);
    }
}
