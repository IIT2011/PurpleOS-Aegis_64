//! Debug-only QUIC probe against a local UDP peer (the quinn-based
//! test server). Usage:
//!   cargo run --example quic_echo -- <port> <ca.pem> [message]
//! Not part of the shipped engine.

use std::io::Read;
use std::net::UdpSocket;
use std::time::Duration;

use purple_net::net::quic::QuicConnection;
use purple_net::platform::Platform;
use purple_net::transport::Datagram;

struct Udp {
    sock: UdpSocket,
}

impl Datagram for Udp {
    fn send(&mut self, datagram: &[u8]) -> Result<(), &'static str> {
        if std::env::var("QUIC_DUMP").is_ok() {
            let mut s = String::new();
            for b in datagram { s.push_str(&format!("{b:02x}")); }
            eprintln!("SEND {}: {}", datagram.len(), s);
        }
        self.sock.send(datagram).map(|_| ()).map_err(|_| "udp send error")
    }
    fn recv(&mut self, buf: &mut [u8], timeout_ms: u64) -> Result<usize, &'static str> {
        self.sock
            .set_read_timeout(Some(Duration::from_millis(timeout_ms.max(1))))
            .ok();
        match self.sock.recv(buf) {
            Ok(n) => {
                if std::env::var("QUIC_DUMP").is_ok() {
                    let mut s = String::new();
                    for b in &buf[..n.min(24)] { s.push_str(&format!("{b:02x}")); }
                    eprintln!("RECV {n}: {s}...");
                }
                Ok(n)
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                Err("timeout")
            }
            Err(_) => Err("udp recv error"),
        }
    }
}

struct P {
    roots: Option<Vec<u8>>,
}

impl Platform for P {
    fn random(&mut self, out: &mut [u8]) {
        let mut f = std::fs::File::open("/dev/urandom").expect("urandom");
        f.read_exact(out).expect("urandom read");
    }
    fn unix_now(&mut self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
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

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let port: u16 = args.get(1).expect("port").parse().unwrap();
    let ca = std::fs::read(args.get(2).expect("ca path")).unwrap();
    let message = match args.get(3) {
        Some(path) if path.starts_with('@') => std::fs::read(&path[1..]).expect("message file"),
        Some(m) => m.clone().into_bytes(),
        None => b"hello over quic".to_vec(),
    };

    let sock = UdpSocket::bind("127.0.0.1:0").expect("bind udp");
    sock.connect(("127.0.0.1", port)).expect("udp connect");
    let mut dgram = Udp { sock };
    let mut plat = P { roots: Some(ca) };

    let mut conn = match QuicConnection::connect(&mut dgram, &mut plat, "localhost", 10_000) {
        Ok(c) => c,
        Err(e) => {
            println!("CONNECT FAILED: {e}");
            return;
        }
    };
    println!("handshake confirmed");

    let id = match conn.open_bi() {
        Ok(id) => id,
        Err(e) => {
            println!("open_bi failed: {e}");
            return;
        }
    };
    if let Err(e) = conn.write_stream(id, &message, true, 10_000) {
        println!("write failed: {e}");
        for line in conn.take_trace() {
            eprintln!("TRACE {line}");
        }
        return;
    }
    let mut got = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match conn.read_stream(id, &mut buf, 10_000) {
            Ok(0) => break,
            Ok(n) => {
                got.extend_from_slice(&buf[..n]);
                if got.len() >= message.len() {
                    break;
                }
            }
            Err(e) => {
                println!("read failed: {e}");
                for line in conn.take_trace() {
                    eprintln!("TRACE {line}");
                }
                return;
            }
        }
    }
    println!("echo: {}", String::from_utf8_lossy(&got));
    assert_eq!(got, message, "echo mismatch");
    println!("ECHO OK");
}
