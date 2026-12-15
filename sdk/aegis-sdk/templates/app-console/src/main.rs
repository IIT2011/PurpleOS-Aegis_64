//! Console-oriented Purple OS application.
//!
//! Demonstrates the startup record: the kernel hands native tasks a
//! 64-byte record (GUI ABI version, initial window handle/size, and
//! pointers to the bundle's read-only resources/metadata sections).
//! This template reads the record, reports section sizes on the serial
//! console, and exits. It requests CONSOLE only and creates no window;
//! on a console task the window fields are typically zero.

#![no_std]
#![no_main]

use core::panic::PanicInfo;
use purple_application_api::{self as api, StartupRecord};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {
        unsafe { core::arch::asm!("hlt") }
    }
}

fn write_num(mut n: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    if n == 0 {
        let _ = api::console_write(b"0");
        return;
    }
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    let _ = api::console_write(&buf[i..]);
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    let mut code = 0;
    match api::abi_version() {
        Ok(version) => {
            let _ = api::console_write(b"GUI ABI version: ");
            write_num(version);
            let _ = api::console_write(b"\n");
        }
        Err(_) => code = 1,
    }
    if let Ok(addr) = api::startup_record_addr() {
        if addr > 0 {
            // Record is kernel-owned read-only memory for this task.
            let record = unsafe { &*(addr as *const StartupRecord) };
            let _ = api::console_write(b"startup resources=");
            write_num(record.resources_size);
            let _ = api::console_write(b" metadata=");
            write_num(record.metadata_size);
            let _ = api::console_write(b"\n");
        } else {
            let _ = api::console_write(b"no startup record provided\n");
        }
    }
    api::exit_process(code)
}
