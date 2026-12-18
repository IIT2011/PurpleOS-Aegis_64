//! TLS 1.3 handshake for QUIC (RFC 9001), no record layer.
//!
//! The handshake messages travel inside QUIC CRYPTO frames, so this is
//! a byte-stream state machine: the QUIC layer feeds reassembled
//! handshake bytes in and sends whatever comes out at the level named
//! by [`CryptoLevel`]. Everything else follows RFC 8446 exactly like
//! `net::tls`: x25519 key share, certificate chain validation through
//! the same `verify_chain`, CertificateVerify in PKCS#1 v1.5 / PSS /
//! ECDSA, and Finished verification.
//!
//! Differences from TLS-over-TCP, all mandated by RFC 9001:
//! - legacy_session_id is empty (middlebox compatibility is forbidden);
//! - the `quic_transport_parameters` extension (0x39) is sent and
//!   required in EncryptedExtensions;
//! - ALPN is `h3`; only TLS_AES_128_GCM_SHA256 is offered so QUIC packet
//!   protection and header protection are both AES-based;
//! - no EndOfEarlyData; no records, CCS, or padding.

use alloc::string::String;
use alloc::vec::Vec;

use crate::crypto::sha256::{self, Sha256};
use crate::net::tls;
use crate::net::tls_prim;
use crate::platform::Platform;

pub const CS_AES_128_GCM_SHA256: u16 = 0x1301;
const GROUP_X25519: u16 = 0x001D;
const GROUP_SECP256R1: u16 = 0x0017;
const EXT_QUIC_TRANSPORT_PARAMETERS: u16 = 0x0039;

/// Which encryption level a handshake fragment belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CryptoLevel {
    Initial,
    Handshake,
}

/// Result of feeding CRYPTO bytes into the handshake.
#[derive(Default)]
pub struct TlsOutput {
    /// Handshake bytes to send (client Finished, or a second
    /// ClientHello after HelloRetryRequest).
    pub data: Vec<u8>,
    /// Level at which `data` must be sent.
    pub level: Option<CryptoLevel>,
    /// Handshake traffic secrets are now available (ServerHello seen).
    pub secrets_ready: bool,
    /// Server Finished verified: application secrets are available and
    /// the client Finished (if any) has been produced.
    pub complete: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Start,
    WaitServerHello,
    WaitEncryptedExtensions,
    WaitCertificate,
    WaitCertificateVerify,
    WaitFinished,
    Done,
}

pub struct Tls13Quic {
    host: String,
    transport_params: Vec<u8>,
    transcript: Sha256,
    ephemeral: [u8; 32],
    eph_pub: [u8; 32],
    client_random: [u8; 32],
    session_id: [u8; 32],
    state: State,
    pending: Vec<u8>,
    /// Handshake secrets (RFC 8446 §7.2).
    pub handshake_secret: [u8; 32],
    pub master_secret: [u8; 32],
    pub c_hs: [u8; 32],
    pub s_hs: [u8; 32],
    pub c_ap: [u8; 32],
    pub s_ap: [u8; 32],
    /// Transport parameters from the server's EncryptedExtensions.
    pub server_transport_params: Vec<u8>,
    /// Validated server certificate chain (leaf first).
    certs: Vec<tls_prim::CertInfo>,
    /// Set when a HelloRetryRequest was received and a second
    /// ClientHello has been produced.
    hrr_seen: bool,
    cookie: Vec<u8>,
}

fn push_u24(out: &mut Vec<u8>, value: usize) {
    out.push(((value >> 16) & 0xFF) as u8);
    out.push(((value >> 8) & 0xFF) as u8);
    out.push((value & 0xFF) as u8);
}

fn parse_u16(data: &[u8], off: usize) -> Result<u16, &'static str> {
    data.get(off..off + 2)
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
        .ok_or("truncated QUIC TLS message")
}

fn parse_u24(data: &[u8], off: usize) -> Result<usize, &'static str> {
    data.get(off..off + 3)
        .map(|b| ((b[0] as usize) << 16) | ((b[1] as usize) << 8) | b[2] as usize)
        .ok_or("truncated QUIC TLS message")
}

/// Constant-time byte-slice equality (length is not secret).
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

/// HKDF-Expand-Label from a raw traffic secret (not the [u8;32] TLS
/// helper: QUIC derives AES-128 keys and 16-byte HP keys from it).
pub fn expand_label(secret: &[u8; 32], label: &[u8], out: &mut [u8]) {
    let mut info: Vec<u8> = Vec::new();
    info.extend_from_slice(&(out.len() as u16).to_be_bytes());
    info.push((6 + label.len()) as u8);
    info.extend_from_slice(b"tls13 ");
    info.extend_from_slice(label);
    info.push(0);
    tls_prim::hkdf_expand(secret, &info, out);
}

fn parse_ipv4(host: &str) -> bool {
    host.parse::<core::net::Ipv4Addr>().is_ok()
}

impl Tls13Quic {
    pub fn new(host: &str, transport_params: Vec<u8>) -> Self {
        Self {
            host: String::from(host),
            transport_params,
            transcript: Sha256::new(),
            ephemeral: [0u8; 32],
            eph_pub: [0u8; 32],
            client_random: [0u8; 32],
            session_id: [0u8; 32],
            state: State::Start,
            pending: Vec::new(),
            handshake_secret: [0u8; 32],
            master_secret: [0u8; 32],
            c_hs: [0u8; 32],
            s_hs: [0u8; 32],
            c_ap: [0u8; 32],
            s_ap: [0u8; 32],
            server_transport_params: Vec::new(),
            certs: Vec::new(),
            hrr_seen: false,
            cookie: Vec::new(),
        }
    }

    fn build_client_hello(&mut self, plat: &mut dyn Platform, retry: bool) -> Vec<u8> {
        if !retry {
            plat.random(&mut self.ephemeral);
            self.eph_pub = tls_prim::x25519_base(&self.ephemeral);
            plat.random(&mut self.client_random);
            plat.random(&mut self.session_id);
        }
        let mut exts: Vec<u8> = Vec::new();
        if !parse_ipv4(&self.host) {
            let mut sn: Vec<u8> = Vec::new();
            sn.extend_from_slice(&((self.host.len() + 3) as u16).to_be_bytes());
            sn.push(0);
            sn.extend_from_slice(&(self.host.len() as u16).to_be_bytes());
            sn.extend_from_slice(self.host.as_bytes());
            exts.extend_from_slice(&0u16.to_be_bytes());
            exts.extend_from_slice(&(sn.len() as u16).to_be_bytes());
            exts.extend_from_slice(&sn);
        }
        // supported_groups: x25519, secp256r1 (the P-256 entry lets
        // servers present ECDSA P-256 certificates without complaint).
        exts.extend_from_slice(&10u16.to_be_bytes());
        exts.extend_from_slice(&6u16.to_be_bytes());
        exts.extend_from_slice(&4u16.to_be_bytes());
        exts.extend_from_slice(&GROUP_X25519.to_be_bytes());
        exts.extend_from_slice(&GROUP_SECP256R1.to_be_bytes());
        // signature_algorithms
        exts.extend_from_slice(&13u16.to_be_bytes());
        exts.extend_from_slice(&8u16.to_be_bytes());
        exts.extend_from_slice(&6u16.to_be_bytes());
        exts.extend_from_slice(&0x0403u16.to_be_bytes());
        exts.extend_from_slice(&0x0804u16.to_be_bytes());
        exts.extend_from_slice(&0x0401u16.to_be_bytes());
        // supported_versions: TLS 1.3
        exts.extend_from_slice(&43u16.to_be_bytes());
        exts.extend_from_slice(&3u16.to_be_bytes());
        exts.push(2);
        exts.extend_from_slice(&0x0304u16.to_be_bytes());
        // key_share: x25519
        exts.extend_from_slice(&51u16.to_be_bytes());
        exts.extend_from_slice(&38u16.to_be_bytes());
        exts.extend_from_slice(&36u16.to_be_bytes());
        exts.extend_from_slice(&GROUP_X25519.to_be_bytes());
        exts.extend_from_slice(&32u16.to_be_bytes());
        exts.extend_from_slice(&self.eph_pub);
        // ALPN: h3 (value = list-len u16 + entry-len u8 + 2 = 5 bytes)
        exts.extend_from_slice(&16u16.to_be_bytes());
        exts.extend_from_slice(&5u16.to_be_bytes());
        exts.extend_from_slice(&3u16.to_be_bytes());
        exts.push(2);
        exts.extend_from_slice(b"h3");
        // quic_transport_parameters
        exts.extend_from_slice(&EXT_QUIC_TRANSPORT_PARAMETERS.to_be_bytes());
        exts.extend_from_slice(&(self.transport_params.len() as u16).to_be_bytes());
        exts.extend_from_slice(&self.transport_params);
        // cookie (only in the second ClientHello after HRR)
        if !self.cookie.is_empty() {
            exts.extend_from_slice(&44u16.to_be_bytes());
            exts.extend_from_slice(&((self.cookie.len() + 2) as u16).to_be_bytes());
            exts.extend_from_slice(&(self.cookie.len() as u16).to_be_bytes());
            exts.extend_from_slice(&self.cookie);
        }

        let mut body: Vec<u8> = Vec::new();
        body.extend_from_slice(&[0x03, 0x03]);
        body.extend_from_slice(&self.client_random);
        body.push(0); // empty legacy_session_id (RFC 9001 §8.4)
        body.extend_from_slice(&2u16.to_be_bytes());
        body.extend_from_slice(&CS_AES_128_GCM_SHA256.to_be_bytes());
        body.push(1);
        body.push(0);
        body.extend_from_slice(&(exts.len() as u16).to_be_bytes());
        body.extend_from_slice(&exts);
        let mut hello = Vec::new();
        hello.push(1);
        push_u24(&mut hello, body.len());
        hello.extend_from_slice(&body);
        hello
    }

    /// Produce the first ClientHello.
    pub fn start(&mut self, plat: &mut dyn Platform) -> Vec<u8> {
        let hello = self.build_client_hello(plat, false);
        self.transcript.update(&hello);
        self.state = State::WaitServerHello;
        hello
    }

    fn derive_handshake_secrets(&mut self, server_share: &[u8; 32]) -> Result<(), &'static str> {
        let shared = tls_prim::x25519(&self.ephemeral, server_share);
        // RFC 8446 §7.4.2: reject low-order points producing all-zero.
        if shared == [0u8; 32] {
            return Err("QUIC TLS bad key share (zero shared secret)");
        }
        let zeros = [0u8; 32];
        let empty_hash = sha256::hash(b"");
        let early_secret = tls_prim::hkdf_extract(None, &zeros);
        let derived1 = tls_prim::derive_secret(&early_secret, b"derived", &empty_hash);
        self.handshake_secret = tls_prim::hkdf_extract(Some(&derived1), &shared);
        let derived2 = tls_prim::derive_secret(&self.handshake_secret, b"derived", &empty_hash);
        self.master_secret = tls_prim::hkdf_extract(Some(&derived2), &zeros);
        let sh_hash = self.transcript.clone().finalize();
        self.c_hs = tls_prim::derive_secret(&self.handshake_secret, b"c hs traffic", &sh_hash);
        self.s_hs = tls_prim::derive_secret(&self.handshake_secret, b"s hs traffic", &sh_hash);
        Ok(())
    }

    fn expect_message(&self) -> Result<(), &'static str> {
        Ok(())
    }

    /// Feed reassembled handshake bytes. Returns what to send next.
    pub fn receive(
        &mut self,
        data: &[u8],
        plat: &mut dyn Platform,
    ) -> Result<TlsOutput, &'static str> {
        self.pending.extend_from_slice(data);
        let mut out = TlsOutput::default();
        loop {
            if self.pending.len() < 4 {
                break;
            }
            let len = parse_u24(&self.pending, 1)?;
            if self.pending.len() < 4 + len {
                break;
            }
            let msg: Vec<u8> = self.pending.drain(..4 + len).collect();
            let mtype = msg[0];
            let body = &msg[4..];
            self.handle_message(mtype, body, &msg, &mut out, plat)?;
        }
        Ok(out)
    }

    fn handle_message(
        &mut self,
        mtype: u8,
        body: &[u8],
        msg: &[u8],
        out: &mut TlsOutput,
        plat: &mut dyn Platform,
    ) -> Result<(), &'static str> {
        match self.state {
            State::WaitServerHello => {
                if mtype != 2 {
                    return Err("QUIC TLS expected ServerHello");
                }
                // HelloRetryRequest detection (RFC 8446 §4.1.3): special
                // random value.
                let is_hrr = body.len() >= 34
                    && body[2..34]
                        == [
                            0xCF, 0x21, 0xAD, 0x74, 0xE5, 0x9A, 0x61, 0x11, 0xBE, 0x1D, 0x8C, 0x02,
                            0x1E, 0x65, 0xB8, 0x91, 0xC2, 0xA2, 0x11, 0x16, 0x7A, 0xBB, 0x8C, 0x5E,
                            0x07, 0x9E, 0x09, 0xE2, 0xC8, 0xA8, 0x33, 0x9C,
                        ];
                if is_hrr {
                    if self.hrr_seen {
                        return Err("QUIC TLS second HelloRetryRequest");
                    }
                    self.hrr_seen = true;
                    // Parse extensions for cookie and key_share.
                    let sid_len = *body.get(34).ok_or("truncated HRR")? as usize;
                    let mut off = 35 + sid_len + 2 + 1;
                    let ext_total = parse_u16(body, off)? as usize;
                    off += 2;
                    let mut selected_group: Option<u16> = None;
                    let mut cookie: Vec<u8> = Vec::new();
                    let end = off + ext_total;
                    while off + 4 <= end {
                        let etype = parse_u16(body, off)?;
                        let elen = parse_u16(body, off + 2)? as usize;
                        let val = body.get(off + 4..off + 4 + elen).ok_or("truncated HRR ext")?;
                        match etype {
                            44 => {
                                let clen = parse_u16(val, 0)? as usize;
                                cookie = val.get(2..2 + clen).ok_or("truncated HRR cookie")?.to_vec();
                            }
                            51 => selected_group = Some(parse_u16(val, 0)?),
                            _ => {}
                        }
                        off += 4 + elen;
                    }
                    if selected_group.is_some() && selected_group != Some(GROUP_X25519) {
                        return Err("QUIC TLS server requires an unsupported key group");
                    }
                    // RFC 8446 §4.4.1: transcript = message_hash(CH1) || HRR.
                    let ch1_hash = self.transcript.clone().finalize();
                    let mut h = Sha256::new();
                    let mut mh: Vec<u8> = Vec::new();
                    mh.push(0xFE);
                    push_u24(&mut mh, ch1_hash.len());
                    mh.extend_from_slice(&ch1_hash);
                    h.update(&mh);
                    h.update(msg);
                    self.transcript = h;
                    self.cookie = cookie;
                    let hello = self.build_client_hello(plat, true);
                    self.transcript.update(&hello);
                    out.data = hello;
                    out.level = Some(CryptoLevel::Initial);
                    return Ok(());
                }
                let mut off = 2usize + 32;
                let sid_len = *body.get(off).ok_or("truncated ServerHello")? as usize;
                // QUIC forbids echoing a non-empty session id.
                if sid_len != 0 {
                    return Err("QUIC TLS ServerHello echoed a session id");
                }
                off += 1 + sid_len;
                let cipher = parse_u16(body, off)?;
                off += 2;
                if cipher != CS_AES_128_GCM_SHA256 {
                    return Err("QUIC TLS unsupported cipher suite");
                }
                if body.get(off) != Some(&0) {
                    return Err("QUIC TLS bad ServerHello compression");
                }
                off += 1;
                let ext_total = parse_u16(body, off)? as usize;
                off += 2;
                let ext_end = off.checked_add(ext_total).ok_or("overflow")?;
                if ext_end > body.len() {
                    return Err("truncated ServerHello extensions");
                }
                let mut server_share: Option<[u8; 32]> = None;
                let mut saw_version = false;
                while off + 4 <= ext_end {
                    let etype = parse_u16(body, off)?;
                    let elen = parse_u16(body, off + 2)? as usize;
                    let val = body.get(off + 4..off + 4 + elen).ok_or("truncated SH ext")?;
                    match etype {
                        43 => {
                            if val == [0x03, 0x04] {
                                saw_version = true;
                            }
                        }
                        51 => {
                            if val.len() >= 36
                                && parse_u16(val, 0)? == GROUP_X25519
                                && parse_u16(val, 2)? == 32
                            {
                                let mut s = [0u8; 32];
                                s.copy_from_slice(&val[4..36]);
                                server_share = Some(s);
                            }
                        }
                        _ => {}
                    }
                    off += 4 + elen;
                }
                if !saw_version {
                    return Err("QUIC TLS server did not negotiate TLS 1.3");
                }
                let Some(share) = server_share else {
                    return Err("QUIC TLS no X25519 key share from server");
                };
                self.transcript.update(msg);
                self.derive_handshake_secrets(&share)?;
                self.state = State::WaitEncryptedExtensions;
                out.secrets_ready = true;
            }
            State::WaitEncryptedExtensions => {
                if mtype != 8 {
                    return Err("QUIC TLS expected EncryptedExtensions");
                }
                let ext_total = parse_u16(body, 0)? as usize;
                let mut off = 2;
                let end = off + ext_total;
                if end > body.len() {
                    return Err("truncated EncryptedExtensions");
                }
                let mut tp: Option<Vec<u8>> = None;
                while off + 4 <= end {
                    let etype = parse_u16(body, off)?;
                    let elen = parse_u16(body, off + 2)? as usize;
                    let val = body.get(off + 4..off + 4 + elen).ok_or("truncated EE ext")?;
                    if etype == EXT_QUIC_TRANSPORT_PARAMETERS {
                        tp = Some(val.to_vec());
                    }
                    off += 4 + elen;
                }
                self.server_transport_params =
                    tp.ok_or("QUIC TLS server omitted transport parameters")?;
                self.transcript.update(msg);
                self.state = State::WaitCertificate;
            }
            State::WaitCertificate => {
                match mtype {
                    11 => {
                        let mut p = 1usize;
                        if body.first() != Some(&0) {
                            return Err("unexpected certificate context");
                        }
                        let list_len = parse_u24(body, p)?;
                        p += 3;
                        let list_end = p.checked_add(list_len).ok_or("overflow")?;
                        if list_end > body.len() {
                            return Err("truncated certificate list");
                        }
                        let mut certs: Vec<tls_prim::CertInfo> = Vec::new();
                        while p + 3 <= list_end {
                            let clen = parse_u24(body, p)?;
                            p += 3;
                            let cend = p.checked_add(clen).ok_or("overflow")?;
                            if cend > list_end {
                                return Err("truncated certificate");
                            }
                            let cert = tls_prim::parse_certificate(&body[p..cend])
                                .ok_or("malformed certificate")?;
                            certs.push(cert);
                            p = cend + 2;
                        }
                        let now = plat.unix_now();
                        let roots = plat.roots_pem();
                        tls::verify_chain(&certs, &self.host, now, roots)?;
                        self.certs = certs;
                        self.transcript.update(msg);
                        self.state = State::WaitCertificateVerify;
                    }
                    13 => {
                        // CertificateRequest: no client certificate.
                        self.transcript.update(msg);
                    }
                    _ => return Err("QUIC TLS expected Certificate"),
                }
            }
            State::WaitCertificateVerify => {
                if mtype != 15 {
                    return Err("QUIC TLS expected CertificateVerify");
                }
                let alg = parse_u16(body, 0)?;
                let slen = parse_u16(body, 2)? as usize;
                let sig = body.get(4..4 + slen).ok_or("truncated CertificateVerify")?;
                let cv_hash = self.transcript.clone().finalize();
                let mut content: Vec<u8> = Vec::new();
                content.extend_from_slice(&[0x20u8; 64]);
                content.extend_from_slice(b"TLS 1.3, server CertificateVerify");
                content.push(0);
                content.extend_from_slice(&cv_hash);
                let ok = tls::verify_certificate_verify(
                    alg,
                    self.certs.first().ok_or("no certificate before CertificateVerify")?,
                    sig,
                    &content,
                );
                if !ok {
                    return Err("QUIC TLS CertificateVerify failed");
                }
                self.transcript.update(msg);
                self.state = State::WaitFinished;
            }
            State::WaitFinished => {
                if mtype != 20 {
                    return Err("QUIC TLS expected Finished");
                }
                let hash_before = self.transcript.clone().finalize();
                let mut fin_key = [0u8; 32];
                tls_prim::hkdf_expand_label(&self.s_hs, b"finished", b"", &mut fin_key);
                let expected = sha256::hmac(&fin_key, &hash_before);
                if !ct_eq(body, &expected) {
                    return Err("QUIC TLS server Finished verification failed");
                }
                self.transcript.update(msg);
                let transcript_hash = self.transcript.clone().finalize();
                self.c_ap =
                    tls_prim::derive_secret(&self.master_secret, b"c ap traffic", &transcript_hash);
                self.s_ap =
                    tls_prim::derive_secret(&self.master_secret, b"s ap traffic", &transcript_hash);
                // Client Finished.
                let mut c_fin_key = [0u8; 32];
                tls_prim::hkdf_expand_label(&self.c_hs, b"finished", b"", &mut c_fin_key);
                let fin = sha256::hmac(&c_fin_key, &transcript_hash);
                let mut fin_msg: Vec<u8> = Vec::new();
                fin_msg.push(20);
                push_u24(&mut fin_msg, fin.len());
                fin_msg.extend_from_slice(&fin);
                self.transcript.update(&fin_msg);
                out.data = fin_msg;
                out.level = Some(CryptoLevel::Handshake);
                out.complete = true;
                self.state = State::Done;
            }
            State::Done => {
                // NewSessionTicket and friends: ignore.
            }
            State::Start => return Err("QUIC TLS message before ClientHello"),
        }
        let _ = self.expect_message();
        Ok(())
    }
}
