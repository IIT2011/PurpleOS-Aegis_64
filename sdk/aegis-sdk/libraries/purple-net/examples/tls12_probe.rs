//! Debug-only handshake probe: connects to 127.0.0.1:<port> and runs the
//! TLS 1.2 client, printing the result. Used while validating suites
//! against `openssl s_server`; not part of the shipped engine.
//!
//! Usage: cargo run --example tls12_probe -- <port> <ca.pem> [host]

use std::io::{Read, Write};
use std::net::TcpStream;

use purple_net::platform::Platform;
use purple_net::transport::Transport;

struct T {
    sock: TcpStream,
}

impl Transport for T {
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

    let sock = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    sock.set_read_timeout(Some(std::time::Duration::from_millis(3000)))
        .ok();
    let mut t = T { sock };
    let mut p = P { roots: Some(ca) };
    match purple_net::net::tls12::connect(&mut t, &mut p, &host, 5000) {
        Ok(mut c) => {
            let req = purple_net::http::build_get(&host, port, "/", "*/*");
            purple_net::net::tls12::write_app(&mut c, &req).unwrap();
            let mut buf = [0u8; 1024];
            match purple_net::net::tls12::read_app(&mut c, &mut buf) {
                Ok(n) => {
                    println!("HANDSHAKE OK, {} bytes:", n);
                    println!("{}", String::from_utf8_lossy(&buf[..n]));
                }
                Err(e) => println!("handshake ok, read failed: {e}"),
            }
        }
        Err(e) => println!("HANDSHAKE FAILED: {e}"),
    }
}
