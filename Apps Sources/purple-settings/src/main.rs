#![no_std]
#![no_main]

mod abi;
mod blur;
mod font;
mod gfx;
mod inter;
mod sys;
mod ui;

use core::arch::naked_asm;
use core::panic::PanicInfo;
use core::ptr;

use abi::{
    abi_version, alloc_pages, close_window, exit, free_pages, poll_event, present, set_glass,
    startup_info, window_size, yield_cpu, FrameBuffer, EINVAL, EVENT_CLOSE, EVENT_FOCUS,
    EVENT_KEY, EVENT_OVERFLOW, EVENT_POINTER, EVENT_RESIZE,
};
use blur::BlurEngine;
use ui::SettingsApp;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    exit(1);
}

#[no_mangle]
#[unsafe(naked)]
pub extern "C" fn _start() -> ! {
    naked_asm!(
        "and rsp, -16",
        "call {main}",
        "mov rdi, 0",
        "mov rax, 60",
        "syscall",
        "ud2",
        main = sym rust_main,
    );
}

extern "C" fn rust_main() -> ! {
    if abi_version() != 1 {
        exit(1);
    }
    let info = match startup_info() {
        Some(i) if i.abi_version == 1 => i,
        _ => exit(1),
    };

    let _ = font::init_from_resources(info.resource_addr, info.resource_size);

    let handle = info.window_handle;
    let init_w = (info.width as u32).max(160);
    let init_h = (info.height as u32).max(96);

    let _ = set_glass(handle, true);

    let mut fb = match FrameBuffer::new(init_w, init_h) {
        Some(b) => b,
        None => exit(2),
    };
    let mut blur = match BlurEngine::new(init_w, init_h) {
        Some(b) => b,
        None => exit(2),
    };

    let app_ptr = match alloc_pages(core::mem::size_of::<SettingsApp>()) {
        Some(p) => p as *mut SettingsApp,
        None => exit(3),
    };
    unsafe {
        ptr::write(app_ptr, SettingsApp::new(handle, init_w, init_h));
    }
    let app = unsafe { &mut *app_ptr };

    loop {
        let mut had_event = false;
        while let Some(ev) = poll_event(handle) {
            had_event = true;
            match ev.kind {
                EVENT_POINTER => app.handle_pointer(ev.x, ev.y, ev.detail, &mut blur),
                EVENT_KEY => app.handle_key((ev.x & 0xFF) as u8),
                EVENT_FOCUS => app.handle_focus(ev.x != 0),
                EVENT_CLOSE => app.should_exit = true,
                EVENT_RESIZE => {
                    let (nw, nh) = window_size(handle);
                    if nw >= 160 && nh >= 96 && fb.resize(nw, nh) && blur.resize(nw, nh) {
                        app.resize(nw, nh);
                    }
                }
                EVENT_OVERFLOW => app.dirty = true,
                _ => {}
            }
            if app.should_exit {
                break;
            }
        }

        if app.should_exit {
            break;
        }

        if !had_event {
            app.tick_idle();
        }

        if app.dirty {
            app.render(fb.as_mut_slice(), &mut blur);
            if present(handle, fb.as_slice()) == EINVAL {
                let (nw, nh) = window_size(handle);
                if nw >= 160 && nh >= 96 && fb.resize(nw, nh) && blur.resize(nw, nh) {
                    app.resize(nw, nh);
                    app.render(fb.as_mut_slice(), &mut blur);
                    let _ = present(handle, fb.as_slice());
                }
            }
        }

        if !had_event {
            yield_cpu();
        }
    }

    let _ = close_window(handle);
    unsafe {
        ptr::drop_in_place(app_ptr);
    }
    free_pages(app_ptr as *mut u8);
    drop(blur);
    drop(fb);
    exit(0);
}
