//! netd - Ring 3 network service for Purple OS.
//!
//! A native application process that owns the userspace networking engine
//! (`purple-net`): TLS, HTTP and WebSocket run here, not in the kernel.
//! Clients reach it over a loopback TCP endpoint (127.0.0.1:7777) using a
//! one-line request protocol:
//!
//!   GET <https-url>\n
//!
//! and receive the response body streamed back, followed by a
//! `netd: ...` trailer line.
//!
//! Everything privileged stays in the kernel: socket(2) requires the
//! NETWORK manifest capability (mapped to PURPLE_CAP_RAW_NET), and
//! Voidgate policy-checks every packet.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::panic::PanicInfo;

use purple_application_api as api;
use purple_application_api::heap::KernelHeap;
use purple_application_api::net::{self, SockAddr};
use purple_net::platform::Platform;
use purple_net::transport::Transport;

#[global_allocator]
static HEAP: KernelHeap = KernelHeap::new();

const HEAP_BYTES: u64 = 64 << 20;
const SERVICE_PORT: u16 = 7777;
const RECV_TIMEOUT_MS: u64 = 20_000;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {
        unsafe { core::arch::asm!("hlt") }
    }
}

/// Byte-stream transport over one connected socket fd.
struct SockTransport {
    fd: i32,
}

impl Transport for SockTransport {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, &'static str> {
        net::recv(self.fd, buf).map_err(|_| "socket read failed")
    }

    fn write_all(&mut self, buf: &[u8]) -> Result<(), &'static str> {
        let mut off = 0;
        while off < buf.len() {
            let n = net::send(self.fd, &buf[off..]).map_err(|_| "socket write failed")?;
            if n == 0 {
                return Err("socket closed");
            }
            off += n;
        }
        Ok(())
    }
}

/// Platform services from the kernel ABI: entropy, clocks, CA roots.
struct SysPlatform {
    roots: Option<Vec<u8>>,
}

impl Platform for SysPlatform {
    fn random(&mut self, out: &mut [u8]) {
        let mut off = 0;
        while off < out.len() {
            match api::getrandom(&mut out[off..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => off += n,
            }
        }
        if off < out.len() {
            // Fail closed: never fall back to weak randomness.
            panic!("entropy unavailable");
        }
    }

    fn unix_now(&mut self) -> i64 {
        api::clock_gettime(0).map(|(sec, _)| sec).unwrap_or(0)
    }

    fn now_ms(&mut self) -> u64 {
        api::clock_gettime(1)
            .map(|(sec, nsec)| (sec as u64) * 1000 + (nsec as u64) / 1_000_000)
            .unwrap_or(0)
    }

    fn roots_pem(&mut self) -> Option<Vec<u8>> {
        if self.roots.is_none() {
            let size = api::https_roots(None).ok()?;
            let mut buf = alloc::vec![0u8; size];
            let n = api::https_roots(Some(&mut buf)).ok()?;
            buf.truncate(n);
            self.roots = Some(buf);
        }
        self.roots.clone()
    }
}

fn parse_https_url(url: &str) -> Result<(&str, u16, &str), &'static str> {
    let rest = url
        .strip_prefix("https://")
        .ok_or("netd supports https:// URLs only")?;
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if hostport.is_empty() || hostport.bytes().any(|b| b <= 0x20) {
        return Err("bad host in URL");
    }
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() && !h.contains(':') => {
            (h, p.parse::<u16>().map_err(|_| "bad port in URL")?)
        }
        _ => (hostport, 443),
    };
    Ok((host, port, path))
}

fn resolve(host: &str) -> Result<[u8; 4], &'static str> {
    if let Ok(ip) = host.parse::<core::net::Ipv4Addr>() {
        return Ok(ip.octets());
    }
    let mut ip = [0u8; 4];
    api::dns_resolve(host, &mut ip).map_err(|_| "DNS resolution failed")?;
    Ok(ip)
}

/// Perform one HTTPS GET through `purple-net`, streaming the body into
/// `sink`. Returns the number of body bytes delivered.
fn fetch(url: &str, mut sink: impl FnMut(&[u8]) -> bool) -> Result<usize, &'static str> {
    let (host, port, path) = parse_https_url(url)?;
    // Local status endpoint: answers without touching the network.
    if host == "netd.local" {
        let msg = alloc::format!(
            "netd 0.1.0: Ring 3 networking service alive (requested {path})\n"
        );
        let n = msg.len();
        if sink(msg.as_bytes()) {
            return Ok(n);
        }
        return Err("client closed");
    }

    let mut plat = SysPlatform { roots: None };
    let mut connector = |h: &str, p: u16, _timeout: u64| -> Result<Box<dyn Transport>, &'static str> {

        let ip = resolve(h)?;

        let fd = net::socket(net::AF_INET, net::SOCK_STREAM).map_err(|_| "socket failed")?;
        net::set_socket_timeout(fd, net::SO_RCVTIMEO, RECV_TIMEOUT_MS)
            .map_err(|_| "setsockopt failed")?;
        if net::connect(
            fd,
            SockAddr::V4 {
                ip,
                port: p,
            },
        )
        .is_err()
        {
            let _ = net::close(fd);
            return Err("TCP connect failed");
        }
        Ok(Box::new(SockTransport { fd }))
    };
    let r = purple_net::net::tls::https_get(
        host,
        port,
        path,
        &mut sink,
        4 << 20,
        RECV_TIMEOUT_MS,
        &mut plat,
        &mut connector,
    );
    r
}

fn handle(fd: i32) {
    let _ = api::console_write(b"netd: serving request\n");
    // Read one request line (bounded).
    let mut req: Vec<u8> = Vec::new();
    let mut buf = [0u8; 256];
    while req.len() < 1024 && !req.iter().any(|b| *b == b'\n') {
        match net::recv(fd, &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => req.extend_from_slice(&buf[..n]),
        }
    }
    let line = core::str::from_utf8(&req).unwrap_or("").trim();
    let url = line.strip_prefix("GET ").unwrap_or("");
    let mut client_failed = false;
    let result = if url.is_empty() {
        Err("malformed request (expected: GET <https-url>)")
    } else {
        fetch(url, |chunk| {
            // The loopback peer's receive buffer is finite: retry until the
            // client drains it instead of dropping response bytes.
            let mut off = 0;
            while off < chunk.len() {
                match net::send(fd, &chunk[off..]) {
                    Ok(0) => api::sleep_ticks(1).unwrap_or(()),
                    Ok(n) => off += n,
                    Err(_) => {
                        client_failed = true;
                        return false;
                    }
                }
            }
            true
        })
    };
    let trailer = match result {
        Ok(n) => alloc::format!("\nnetd: OK ({n} body bytes)\n"),
        Err(e) => alloc::format!("\nnetd: ERROR {e}\n"),
    };
    let _ = client_failed;
    let mut off = 0;
    while off < trailer.len() {
        match net::send(fd, &trailer.as_bytes()[off..]) {
            Ok(0) => api::sleep_ticks(1).unwrap_or(()),
            Ok(n) => off += n,
            Err(_) => break,
        }
    }
}

fn serve() -> Result<(), api::AbiError> {
    let base = api::alloc(HEAP_BYTES)?;
    unsafe { HEAP.init(base, HEAP_BYTES as usize) };
    let _ = api::console_write(b"netd: Ring 3 network service, TcpListener 127.0.0.1:7777\n");

    let listen_fd = net::socket(net::AF_INET, net::SOCK_STREAM)?;
    net::bind(
        listen_fd,
        SockAddr::V4 {
            ip: [127, 0, 0, 1],
            port: SERVICE_PORT,
        },
    )?;
    net::listen(listen_fd, 8)?;
    // Poll instead of blocking inside accept: the service loop sleeps
    // between attempts so the kernel is never parked in one syscall.
    net::set_nonblocking(listen_fd, true)?;
    let mut peer = SockAddr::V4 {
        ip: [0; 4],
        port: 0,
    };
    loop {
        match net::accept(listen_fd, &mut peer) {
            Ok(fd) => {
                handle(fd);
                let _ = net::close(fd);
            }
            Err(_) => api::sleep_ticks(1).unwrap_or(()),
        }
    }
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    let code = match serve() {
        Ok(()) => 0,
        Err(e) => {
            let msg = alloc::format!("netd: fatal: {}\n", e.as_str());
            let _ = api::console_write(msg.as_bytes());
            1
        }
    };
    api::exit_process(code)
}
