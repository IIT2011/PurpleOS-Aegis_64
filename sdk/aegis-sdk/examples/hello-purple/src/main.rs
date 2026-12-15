//! Minimal official Purple OS starter application.
//!
//! Freestanding GUI ABI v1 client in the style of the in-kernel-tree
//! applications: query the startup record, present one frame into the
//! kernel-owned window, then poll events until a close request arrives.
//! Build with `build.sh` (links `build/common/purple_gui.ld`), then pack
//! with `ap-pack` or the kernel tree's `package_gui_app.py`.
//!
//! There is deliberately no fake desktop here: on a host build the ABI
//! wrappers report `UnsupportedHost` and the program exits.

#![no_std]
#![no_main]

use core::ffi::CStr;
use core::panic::PanicInfo;
use purple_application_api::{event, framebuffer, StartupRecord};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {
        unsafe { core::arch::asm!("hlt") }
    }
}

fn exit(code: i64) -> ! {
    unsafe {
        core::arch::asm!(
            "syscall",
            in("rax") 60i64,
            in("rdi") code,
            options(noreturn),
        );
    }
}

const TITLE: &[u8] = b"Hello Purple\0";
const FALLBACK_W: u64 = 640;
const FALLBACK_H: u64 = 400;

#[no_mangle]
pub extern "C" fn _start() -> ! {
    let title = unsafe { CStr::from_bytes_with_nul_unchecked(TITLE) };

    // ABI handshake: record the version actually provided by the kernel.
    let _abi = purple_application_api::abi_version();

    let (mut window, mut width, mut height) = (0u64, FALLBACK_W, FALLBACK_H);
    if let Ok(addr) = purple_application_api::startup_record_addr() {
        if addr > 0 {
            let record = unsafe { &*(addr as *const StartupRecord) };
            window = record.window;
            if record.width > 0 {
                width = record.width;
            }
            if record.height > 0 {
                height = record.height;
            }
        }
    }
    if window == 0 {
        match purple_application_api::create_window(title, width, height) {
            Ok(handle) => {
                window = handle;
                if let Ok((w, h)) = purple_application_api::window_size(window) {
                    if w > 0 {
                        width = w as u64;
                    }
                    if h > 0 {
                        height = h as u64;
                    }
                }
            }
            Err(_) => exit(1),
        }
    }

    let bytes = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4));
    let Some(bytes) = bytes else { exit(1) };
    let frame = match purple_application_api::alloc(bytes as u64) {
        Ok(ptr) if !ptr.is_null() => unsafe { core::slice::from_raw_parts_mut(ptr, bytes) },
        _ => exit(1),
    };
    // Deep purple field with a lighter inner panel (XRGB8888, opaque).
    framebuffer::fill_solid(frame, 0xFF2A_1450);
    let stride = width as usize * 4;
    framebuffer::fill_rect(
        frame,
        stride,
        24,
        24,
        (width as usize).saturating_sub(48),
        (height as usize).saturating_sub(48),
        0xFF6B_3FA0,
    );
    if purple_application_api::present(window, frame).is_err() {
        exit(1);
    }

    let mut evt = purple_application_api::EventRecord::default();
    loop {
        match purple_application_api::poll_event(window, &mut evt) {
            Ok(Some(record)) if record.kind == event::CLOSE_REQUEST => {
                let _ = purple_application_api::close_window(window);
                let _ = purple_application_api::free(frame.as_mut_ptr());
                exit(0);
            }
            Ok(_) => {
                let _ = purple_application_api::yield_now();
            }
            Err(_) => {
                let _ = purple_application_api::yield_now();
            }
        }
    }
}
