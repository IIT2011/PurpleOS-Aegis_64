//! UI Purple OS application (GUI ABI v1).
//!
//! The kernel compositor owns the framebuffer; apps own window *handles*
//! issued to their task. Flow: read the startup record (the loader may
//! pre-create a window with the manifest title/size), fill a frame in
//! task-owned memory, `present` it (the kernel copies), then poll events
//! until the user asks to close. Handles die with the task.

#![no_std]
#![no_main]

use core::ffi::CStr;
use core::panic::PanicInfo;
use purple_application_api::{self as api, event, framebuffer, StartupRecord};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {
        unsafe { core::arch::asm!("hlt") }
    }
}

const TITLE: &[u8] = b"{{APP_TITLE}}\0";

#[no_mangle]
pub extern "C" fn _start() -> ! {
    let title = unsafe { CStr::from_bytes_with_nul_unchecked(TITLE) };
    let (mut window, mut width, mut height) = (0u64, 640u64, 400u64);
    if let Ok(addr) = api::startup_record_addr() {
        if addr > 0 {
            let record = unsafe { &*(addr as *const StartupRecord) };
            window = record.window;
            if record.width > 0 { width = record.width; }
            if record.height > 0 { height = record.height; }
        }
    }
    if window == 0 {
        match api::create_window(title, width, height) {
            Ok(handle) => window = handle,
            Err(_) => api::exit_process(1),
        }
    }
    let Some(bytes) = (width as usize).checked_mul(height as usize).and_then(|px| px.checked_mul(4)) else {
        api::exit_process(1)
    };
    let frame_ptr = match api::alloc(bytes as u64) {
        Ok(ptr) if !ptr.is_null() => ptr,
        _ => api::exit_process(1),
    };
    let frame = unsafe { core::slice::from_raw_parts_mut(frame_ptr, bytes) };
    // Deep purple field with a lighter inner panel (XRGB8888, opaque).
    framebuffer::fill_solid(frame, 0xFF2A_1450);
    framebuffer::fill_rect(frame, width as usize * 4, 24, 24, (width as usize).saturating_sub(48), (height as usize).saturating_sub(48), 0xFF6B_3FA0);
    if api::present(window, frame).is_err() {
        api::exit_process(1);
    }
    let mut evt = api::EventRecord::default();
    loop {
        match api::poll_event(window, &mut evt) {
            Ok(Some(record)) if record.kind == event::CLOSE_REQUEST => {
                let _ = api::close_window(window);
                let _ = api::free(frame.as_mut_ptr());
                api::exit_process(0);
            }
            _ => {
                let _ = api::yield_now();
            }
        }
    }
}
