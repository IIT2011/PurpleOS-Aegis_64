//! Networking-oriented Purple OS application (DNS only).
//!
//! What actually exists: syscall `0x111D` resolves a hostname to an IPv4
//! address in-kernel (`localhost` short-circuits to 127.0.0.1; other
//! names use the kernel resolver). There is **no** general socket API
//! exposed to GUI-ABI apps in ABI v1, and the NETWORK capability bit is
//! outside today's grantable envelope — this template therefore
//! demonstrates resolution + error handling only, and says so in its
//! output. It requests GUI|CONSOLE so it runs as a native GUI task,
//! logging results to the serial console; it never opens a window.

#![no_std]
#![no_main]

use core::panic::PanicInfo;
use purple_application_api as api;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {
        unsafe { core::arch::asm!("hlt") }
    }
}

fn log_ip(label: &[u8], host: &str) {
    let _ = api::console_write(label);
    let _ = api::console_write(host.as_bytes());
    let mut ip = [0u8; 4];
    match api::dns_resolve(host, &mut ip) {
        Ok(()) => {
            let mut buf = [0u8; 16];
            let n = api::format_ipv4(ip, &mut buf);
            let _ = api::console_write(b" -> ");
            let _ = api::console_write(&buf[..n]);
            let _ = api::console_write(b"\n");
        }
        Err(api::AbiError::Kernel(code)) => {
            let _ = api::console_write(b" -> kernel error ");
            // Hand-rolled signed decimal (no alloc in this template).
            let mut buf = [0u8; 12];
            let mut n = code as i64;
            let neg = n < 0;
            if neg { n = -n; }
            let mut i = buf.len();
            if n == 0 { i -= 1; buf[i] = b'0'; }
            while n > 0 {
                i -= 1;
                buf[i] = b'0' + (n % 10) as u8;
                n /= 10;
            }
            if neg {
                let _ = api::console_write(b"-");
            }
            let _ = api::console_write(&buf[i..]);
            let _ = api::console_write(b"\n");
        }
        Err(e) => {
            let _ = api::console_write(b" -> ");
            let _ = api::console_write(e.as_str().as_bytes());
            let _ = api::console_write(b"\n");
        }
    }
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    log_ip(b"resolve ", "localhost");
    log_ip(b"resolve ", "example.com");
    let _ = api::console_write(b"note: DNS only; no socket API for GUI apps in ABI v1\n");
    api::exit_process(0)
}
