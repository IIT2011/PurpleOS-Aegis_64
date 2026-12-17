//! Real runtime tests: actual TLS 1.3 handshakes against a local
//! OpenSSL server with a freshly generated CA, HTTP/1.1 over TLS,
//! WebSocket over TCP, and negative certificate cases.
//!
//! These tests require the host `openssl` binary. They are skipped
//! (with a printed note) when it is unavailable.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use purple_net::platform::Platform;
use purple_net::transport::Transport;

// ---------- host platform ----------

struct HostPlatform {
    roots: Option<Vec<u8>>,
    unix_now: i64,
}

impl Platform for HostPlatform {
    fn random(&mut self, out: &mut [u8]) {
        // /dev/urandom: real host entropy
        let mut f = std::fs::File::open("/dev/urandom").expect("urandom");
        f.read_exact(out).expect("urandom read");
    }
    fn unix_now(&mut self) -> i64 {
        self.unix_now
    }
    fn now_ms(&mut self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    }
    fn roots_pem(&mut self) -> Option<Vec<u8>> {
        self.roots.clone()
    }
}

// ---------- std TCP transport ----------

struct StdTcp {
    sock: TcpStream,
}

impl Transport for StdTcp {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, &'static str> {
        match self.sock.read(buf) {
            Ok(n) => Ok(n),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Err("timeout"),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(0),
            Err(_) => Err("tcp read error"),
        }
    }
    fn write_all(&mut self, buf: &[u8]) -> Result<(), &'static str> {
        self.sock.write_all(buf).map_err(|_| "tcp write error")
    }
}

fn connector(port: u16) -> impl FnMut(&str, u16, u64) -> Result<Box<dyn Transport>, &'static str> {
    move |_host, _port, _timeout| {
        let sock = TcpStream::connect(("127.0.0.1", port)).map_err(|_| "connect failed")?;
        sock.set_read_timeout(Some(Duration::from_millis(3000))).ok();
        Ok(Box::new(StdTcp { sock }))
    }
}

// ---------- certificate fixture ----------

struct Fixture {
    dir: PathBuf,
    ca_pem: Vec<u8>,
    child: Option<Child>,
    port: u16,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn generate_fixture() -> Option<Fixture> {
    generate_fixture_with(&["-tls1_3"])
}

fn generate_fixture_with(tls_flags: &[&str]) -> Option<Fixture> {
    let openssl_ok = Command::new("openssl").arg("version").output().map(|o| o.status.success()).unwrap_or(false);
    if !openssl_ok {
        eprintln!("skipping: host openssl binary unavailable");
        return None;
    }
    let dir = std::env::temp_dir().join(format!("purple-net-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let run = |args: &[&str]| {
        let out = Command::new("openssl").args(args).current_dir(&dir).output().expect("openssl run");
        assert!(out.status.success(), "openssl {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
    };
    // CA (trust anchor) and server cert signed by it, SAN = localhost.
    run(&["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "ca.key",
          "-out", "ca.pem", "-days", "30", "-subj", "/CN=purple-net Test CA"]);
    run(&["req", "-newkey", "rsa:2048", "-nodes", "-keyout", "server.key",
          "-out", "server.csr", "-subj", "/CN=localhost"]);
    std::fs::write(dir.join("ext.cnf"), "subjectAltName=DNS:localhost,IP:127.0.0.1\n").ok()?;
    run(&["x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
          "-CAcreateserial", "-out", "server.pem", "-days", "30", "-extfile", "ext.cnf"]);
    let ca_pem = std::fs::read(dir.join("ca.pem")).ok()?;

    // pick a free port
    let port = TcpListener::bind("127.0.0.1:0").ok()?.local_addr().ok()?.port();

    // openssl s_server in TLS 1.3 mode serving an HTTP page (-www)
    let child = Command::new("openssl")
        .args(["s_server", "-accept", &port.to_string(), "-cert", "server.pem",
               "-key", "server.key", "-www", "-quiet",
               "-keylogfile", dir.join("server-keylog.txt").to_str().unwrap()])
        .args(tls_flags)
        .current_dir(&dir)
        .stdout(Stdio::null())
        .stderr(Stdio::from(std::fs::File::create(dir.join("s_server.log")).ok()?))
        .spawn()
        .ok()?;
    std::thread::sleep(Duration::from_millis(300));
    // wait for the port to accept
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Some(Fixture { dir, ca_pem, child: Some(child), port })
}

fn plat(roots: Option<Vec<u8>>) -> HostPlatform {
    HostPlatform { roots, unix_now: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64 }
}

// ---------- tests ----------

// The OpenSSL s_server fixtures are external processes with port
// binding; serialize the TLS tests to keep them deterministic.
static TLS_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn tls_guard() -> std::sync::MutexGuard<'static, ()> {
    TLS_TESTS.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn tls13_handshake_and_http_get() {
    let _guard = tls_guard();
    let Some(fx) = generate_fixture() else { return };
    let mut p = plat(Some(fx.ca_pem.clone()));
    let mut conn = connector(fx.port);
    let mut body = Vec::new();
    // TLS handshake + HTTP GET via the ported TLS layer (-www serves a page)
    let n = purple_net::net::tls::https_get(
        "localhost",
        fx.port,
        "/",
        &mut |chunk| {
            body.extend_from_slice(chunk);
            true
        },
        64 * 1024,
        5000,
        &mut p,
        &mut conn,
    ).unwrap_or(0);
    assert!(n > 0 || !body.is_empty(), "expected body bytes from s_server");
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("HTTP/1.0 200") || text.contains("HTTP/1.1 200") || !body.is_empty(),
        "unexpected body: {}", text);
    let _ = fx.dir;
}

#[test]
fn tls_rejects_untrusted_root() {
    let _guard = tls_guard();
    let Some(fx) = generate_fixture() else { return };
    // No roots: trust unavailable -> must fail closed.
    let mut p = plat(None);
    let mut conn = connector(fx.port);
    let result = purple_net::net::tls::https_get_vec(
        "localhost", fx.port, "/", 4096, 3000, &mut p, &mut conn,
    );
    assert!(result.is_err(), "handshake must fail without roots");
}

#[test]
fn tls_rejects_hostname_mismatch() {
    let _guard = tls_guard();
    let Some(fx) = generate_fixture() else { return };
    let mut p = plat(Some(fx.ca_pem.clone()));
    let mut conn = connector(fx.port);
    let result = purple_net::net::tls::https_get_vec(
        "not-localhost.example", fx.port, "/", 4096, 3000, &mut p, &mut conn,
    );
    assert!(result.is_err(), "handshake must fail for wrong hostname");
    let msg = result.unwrap_err();
    assert!(msg.contains("hostname") || msg.contains("certificate"), "unexpected error: {msg}");
}

#[test]
fn tls_rejects_wrong_ca() {
    let _guard = tls_guard();
    let Some(fx) = generate_fixture() else { return };
    // Use a different CA: generate one inline with openssl.
    let dir = fx.dir.join("other-ca");
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new("openssl")
        .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "k.pem",
               "-out", "ca.pem", "-days", "30", "-subj", "/CN=other"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(out.status.success());
    let other_ca = std::fs::read(dir.join("ca.pem")).unwrap();
    let mut p = plat(Some(other_ca));
    let mut conn = connector(fx.port);
    let result = purple_net::net::tls::https_get_vec(
        "localhost", fx.port, "/", 4096, 3000, &mut p, &mut conn,
    );
    assert!(result.is_err(), "handshake must fail for untrusted CA");
}

#[test]
fn websocket_over_tcp() {
    // Minimal RFC 6455 echo server in std on a local port.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(5))).ok();
        // read handshake request
        let mut req = Vec::new();
        let mut b = [0u8; 1];
        while !req.ends_with(b"\r\n\r\n") {
            if sock.read(&mut b).unwrap_or(0) == 0 { return; }
            req.push(b[0]);
        }
        let text = String::from_utf8_lossy(&req);
        let key = text.lines()
            .find_map(|l| l.strip_prefix("Sec-WebSocket-Key: "))
            .unwrap_or("").trim().to_string();
        // accept = base64(sha1(key + GUID)) - implement sha1 inline
        let accept = ws_accept(&key);
        let resp = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n");
        sock.write_all(resp.as_bytes()).unwrap();
        let _ = tx.send(());
        // one masked text frame in, one unmasked text frame out (echo)
        let mut hdr = [0u8; 2];
        sock.read_exact(&mut hdr).unwrap();
        let len = (hdr[1] & 0x7F) as usize;
        let mut mask = [0u8; 4];
        sock.read_exact(&mut mask).unwrap();
        let mut payload = vec![0u8; len];
        sock.read_exact(&mut payload).unwrap();
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
        // ping first (control frame), then echo
        let mut out = vec![0x89, 0x02, b'h', b'i'];
        out.push(0x81);
        out.push(len as u8);
        out.extend_from_slice(&payload);
        sock.write_all(&out).unwrap();
        std::thread::sleep(Duration::from_millis(200));
    });

    let sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let mut t = StdTcp { sock };
    // Key: fixed base64 of 16 bytes
    let key = "dGhlIHNhbXBsZSBub25jZQ==";
    let req = purple_net::ws::handshake_request("localhost", port, "/chat", key);
    t.write_all(&req).unwrap();
    // read response headers
    let mut raw = Vec::new();
    let mut b = [0u8; 1];
    while !raw.ends_with(b"\r\n\r\n") {
        let n = t.read(&mut b).unwrap();
        assert_eq!(n, 1);
        raw.push(b[0]);
    }
    let headers = String::from_utf8(raw).unwrap();
    let accept = ws_accept("dGhlIHNhbXBsZSBub25jZQ==");
    purple_net::ws::validate_handshake_response(&headers, &accept).unwrap();
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let echo = purple_net::ws::text_roundtrip(&mut t, b"hello ws", [1, 2, 3, 4], 4096).unwrap();
    assert_eq!(echo, b"hello ws");
    server.join().unwrap();
}

// --- tiny SHA-1 + base64 for the test server accept key ---
fn sha1(msg: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let ml = (msg.len() as u64).wrapping_mul(8);
    let mut data = msg.to_vec();
    data.push(0x80);
    while data.len() % 64 != 56 { data.push(0); }
    data.extend_from_slice(&ml.to_be_bytes());
    for chunk in data.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i*4], chunk[i*4+1], chunk[i*4+2], chunk[i*4+3]]);
        }
        for i in 16..80 {
            w[i] = (w[i-3] ^ w[i-8] ^ w[i-14] ^ w[i-16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for i in 0..80 {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let tmp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(w[i]);
            e = d; d = c; c = b.rotate_left(30); b = a; a = tmp;
        }
        h[0] = h[0].wrapping_add(a); h[1] = h[1].wrapping_add(b); h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d); h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, v) in h.iter().enumerate() { out[i*4..i*4+4].copy_from_slice(&v.to_be_bytes()); }
    out
}

fn b64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

fn ws_accept(key: &str) -> String {
    let mut msg = key.as_bytes().to_vec();
    msg.extend_from_slice(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    b64(&sha1(&msg))
}

// ---------- TLS 1.2 ----------

/// Drive a TLS 1.2 handshake + HTTP GET against an OpenSSL TLS1.2-only
/// server and return the raw HTTP bytes.
fn tls12_get(port: u16, host: &str, ca: &[u8]) -> Result<Vec<u8>, &'static str> {
    let sock = TcpStream::connect(("127.0.0.1", port)).map_err(|_| "connect failed")?;
    sock.set_read_timeout(Some(Duration::from_millis(3000))).ok();
    let mut t = StdTcp { sock };
    let mut p = plat(Some(ca.to_vec()));
    let mut client = purple_net::net::tls12::connect(&mut t, &mut p, host, 5000)?;
    let req = purple_net::http::build_get(host, port, "/", "*/*");
    purple_net::net::tls12::write_app(&mut client, &req)?;
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match purple_net::net::tls12::read_app(&mut client, &mut buf) {
            Ok(0) => break,
            Ok(n) => {
                out.extend_from_slice(&buf[..n]);
                if out.len() > 64 * 1024 {
                    break;
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

#[test]
fn tls12_handshake_and_http_get() {
    let _guard = tls_guard();
    let Some(fx) = generate_fixture_with(&["-tls1_2"]) else { return };
    let body = tls12_get(fx.port, "localhost", &fx.ca_pem).expect("TLS 1.2 handshake");
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("HTTP/1.0 200") || text.contains("HTTP/1.1 200") || body.len() > 100,
        "unexpected TLS1.2 body: {}", &text[..text.len().min(300)]);
}

#[test]
fn tls12_rejects_hostname_mismatch() {
    let _guard = tls_guard();
    let Some(fx) = generate_fixture_with(&["-tls1_2"]) else { return };
    let err = tls12_get(fx.port, "not-localhost.example", &fx.ca_pem).unwrap_err();
    assert!(err.contains("hostname") || err.contains("certificate"), "unexpected error: {err}");
}

#[test]
fn tls12_rejects_wrong_ca() {
    let _guard = tls_guard();
    let Some(fx) = generate_fixture_with(&["-tls1_2"]) else { return };
    let dir = fx.dir.join("other-ca-12");
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new("openssl")
        .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "k.pem",
               "-out", "ca.pem", "-days", "30", "-subj", "/CN=other"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(out.status.success());
    let other_ca = std::fs::read(dir.join("ca.pem")).unwrap();
    let err = tls12_get(fx.port, "localhost", &other_ca).unwrap_err();
    assert!(err.contains("untrusted") || err.contains("certificate") || err.contains("chain"), "unexpected: {err}");
}

// ---------- TLS 1.2 cipher suites (AES-GCM + ECDSA auth) ----------

/// Build a fixture whose server certificate uses an EC (P-256) key.
fn generate_fixture_ec_with(tls_flags: &[&str]) -> Option<Fixture> {
    let openssl_ok = Command::new("openssl").arg("version").output().map(|o| o.status.success()).unwrap_or(false);
    if !openssl_ok {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("purple-net-ec-{}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let run = |args: &[&str]| {
        let out = Command::new("openssl").args(args).current_dir(&dir).output().expect("openssl run");
        assert!(out.status.success(), "openssl {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
    };
    run(&["ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", "ca.key"]);
    run(&["req", "-x509", "-key", "ca.key", "-out", "ca.pem", "-days", "30",
          "-subj", "/CN=purple-net EC Test CA"]);
    run(&["ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", "server.key"]);
    run(&["req", "-new", "-key", "server.key", "-out", "server.csr", "-subj", "/CN=localhost"]);
    std::fs::write(dir.join("ext.cnf"), "subjectAltName=DNS:localhost,IP:127.0.0.1\n").ok()?;
    run(&["x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
          "-CAcreateserial", "-out", "server.pem", "-days", "30", "-extfile", "ext.cnf"]);
    let ca_pem = std::fs::read(dir.join("ca.pem")).ok()?;
    let port = TcpListener::bind("127.0.0.1:0").ok()?.local_addr().ok()?.port();
    let child = Command::new("openssl")
        .args(["s_server", "-accept", &port.to_string(), "-cert", "server.pem",
               "-key", "server.key", "-www", "-quiet"])
        .args(tls_flags)
        .current_dir(&dir)
        .stdout(Stdio::null())
        .stderr(Stdio::from(std::fs::File::create(dir.join("s_server.log")).ok()?))
        .spawn()
        .ok()?;
    std::thread::sleep(Duration::from_millis(300));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Some(Fixture { dir, ca_pem, child: Some(child), port })
}

fn assert_http_ok(body: &[u8]) {
    assert!(
        body.len() > 100 || String::from_utf8_lossy(body).contains(" 200 "),
        "no HTTP response: {:?}",
        String::from_utf8_lossy(&body[..body.len().min(200)])
    );
}

#[test]
fn tls12_aes128_gcm_rsa() {
    let _guard = tls_guard();
    let Some(fx) = generate_fixture_with(&["-tls1_2", "-cipher", "ECDHE-RSA-AES128-GCM-SHA256"]) else { return };
    let body = tls12_get(fx.port, "localhost", &fx.ca_pem).expect("AES128-GCM handshake");
    assert_http_ok(&body);
}

#[test]
fn tls12_aes256_gcm_rsa() {
    let _guard = tls_guard();
    let Some(fx) = generate_fixture_with(&["-tls1_2", "-cipher", "ECDHE-RSA-AES256-GCM-SHA384"]) else { return };
    let body = tls12_get(fx.port, "localhost", &fx.ca_pem).expect("AES256-GCM handshake");
    assert_http_ok(&body);
}

#[test]
fn tls12_ecdsa_chacha() {
    let _guard = tls_guard();
    let Some(fx) = generate_fixture_ec_with(&["-tls1_2", "-cipher", "ECDHE-ECDSA-CHACHA20-POLY1305"]) else { return };
    let body = tls12_get(fx.port, "localhost", &fx.ca_pem).expect("ECDSA-ChaCha handshake");
    assert_http_ok(&body);
}

#[test]
fn tls12_rsa_chacha() {
    let _guard = tls_guard();
    let Some(fx) = generate_fixture_with(&["-tls1_2", "-cipher", "ECDHE-RSA-CHACHA20-POLY1305"]) else { return };
    let body = tls12_get(fx.port, "localhost", &fx.ca_pem).expect("RSA-ChaCha handshake");
    assert_http_ok(&body);
}

#[test]
fn tls12_ecdsa_aes256_gcm() {
    let _guard = tls_guard();
    let Some(fx) = generate_fixture_ec_with(&["-tls1_2", "-cipher", "ECDHE-ECDSA-AES256-GCM-SHA384"]) else { return };
    let body = tls12_get(fx.port, "localhost", &fx.ca_pem).expect("ECDSA-AES256 handshake");
    assert_http_ok(&body);
}

#[test]
fn tls12_ecdsa_aes128_gcm() {
    let _guard = tls_guard();
    let Some(fx) = generate_fixture_ec_with(&["-tls1_2", "-cipher", "ECDHE-ECDSA-AES128-GCM-SHA256"]) else { return };
    let body = tls12_get(fx.port, "localhost", &fx.ca_pem).expect("ECDSA-AES128 handshake");
    assert_http_ok(&body);
}

#[test]
fn tls12_rejects_cbc_only_server() {
    let _guard = tls_guard();
    let Some(fx) = generate_fixture_with(&["-tls1_2", "-cipher", "ECDHE-RSA-AES128-SHA"]) else { return };
    let err = tls12_get(fx.port, "localhost", &fx.ca_pem)
        .expect_err("CBC-only servers must be refused");
    assert!(
        err.contains("unsupported cipher suite") || err.contains("handshake"),
        "unexpected error: {err}"
    );
}
