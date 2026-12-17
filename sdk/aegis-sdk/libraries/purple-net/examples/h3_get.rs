//! Debug-only HTTP/3 probe. Usage:
//!   cargo run --example h3_get -- <port> <ca.pem> <host> <path>
//! Not part of the shipped engine.

use std::io::Read;
use std::net::UdpSocket;
use std::time::Duration;

use purple_net::http3::H3Client;
use purple_net::platform::Platform;
use purple_net::transport::Datagram;

struct Udp {
    sock: UdpSocket,
}

impl Datagram for Udp {
    fn send(&mut self, datagram: &[u8]) -> Result<(), &'static str> {
        self.sock
            .send(datagram)
            .map(|_| ())
            .map_err(|_| "udp send error")
    }
    fn recv(&mut self, buf: &mut [u8], timeout_ms: u64) -> Result<usize, &'static str> {
        self.sock
            .set_read_timeout(Some(Duration::from_millis(timeout_ms.max(1))))
            .ok();
        match self.sock.recv(buf) {
            Ok(n) => Ok(n),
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
    let host = args.get(3).cloned().unwrap_or_else(|| "localhost".into());
    let path = args.get(4).cloned().unwrap_or_else(|| "/".into());

    use std::net::ToSocketAddrs;
    let addr = (host.as_str(), port)
        .to_socket_addrs()
        .expect("resolve host")
        .find(|a| a.is_ipv4())
        .expect("no IPv4 address");
    let sock = UdpSocket::bind("0.0.0.0:0").expect("bind udp");
    sock.connect(addr).expect("udp connect");
    eprintln!("connected to {addr}");
    let mut dgram = Udp { sock };
    let mut plat = P { roots: Some(ca) };

    let mut client = match H3Client::connect(&mut dgram, &mut plat, &host, 10_000) {
        Ok(c) => c,
        Err(e) => {
            println!("CONNECT FAILED: {e}");
            return;
        }
    };
    println!("handshake confirmed");
    match client.get(&path, 10_000) {
        Ok(resp) => {
            println!("status: {}", resp.status);
            for (n, v) in &resp.headers {
                println!("header: {n}: {v}");
            }
            println!("body: {}", String::from_utf8_lossy(&resp.body));
        }
        Err(e) => {
            println!("REQUEST FAILED: {e}");
            for line in client.quic().take_trace() {
                eprintln!("TRACE {line}");
            }
        }
    }
    let _ = client.close();
}
