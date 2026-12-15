//! Minimal Purple OS application: smallest useful native program.
//!
//! Lifecycle: the kernel loader maps the APEXEC image and starts `_start`
//! with a 16-byte-aligned stack. There is no libc and no `main`.
//! This template only (1) writes one line to the serial console via the
//! CONSOLE capability and (2) exits. Start here; add capabilities only
//! when a feature truly needs them (manifest requests are not grants —
//! the Creator-signed trust policy decides, see app.toml).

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

#[no_mangle]
pub extern "C" fn _start() -> ! {
    // Console write is kernel-gated on the CONSOLE capability (app.toml:
    // capabilities = "0x01"). Errors are surfaced as exit code 1.
    match api::console_write(b"hello from a minimal Purple OS app\n") {
        Ok(()) => api::exit_process(0),
        Err(_) => api::exit_process(1),
    }
}
