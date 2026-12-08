// SPDX-License-Identifier: LGPL-2.1-or-later
use core::alloc::{GlobalAlloc, Layout};
use core::panic::PanicInfo;
use vlc_platform_purple::syscall::{syscall1, SYS_GUI_ALLOC, SYS_GUI_FREE};

struct PurpleAllocator;

// The GUI memory ABI returns zeroed, page-aligned mappings and frees them by base address.
unsafe impl GlobalAlloc for PurpleAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > 4096 {
            return core::ptr::null_mut();
        }
        let address = syscall1(SYS_GUI_ALLOC, layout.size().max(1) as u64);
        if address > 0 { address as *mut u8 } else { core::ptr::null_mut() }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        syscall1(SYS_GUI_FREE, ptr as u64);
    }
}

#[global_allocator]
static ALLOCATOR: PurpleAllocator = PurpleAllocator;

fn exit(status: u64) -> ! {
    unsafe {
        syscall1(60, status);
        core::arch::asm!("ud2", options(noreturn));
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    exit(1)
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    super::run();
    exit(0)
}
