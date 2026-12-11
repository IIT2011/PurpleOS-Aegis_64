//! Purple OS Native Gecko Platform Backend Shim (`#![no_std]`).
//!
//! Defines the isolated OS-facing ABI & C-FFI boundary for adapting Mozilla
//! Gecko (`nsIWidget`, `CompositorWidget`, `swgl`, networking, notifications,
//! memory protection, and capability sandboxing) onto Purple OS native syscalls
//! without scattering kernel calls through upstream browser code.
//!
//! Licensed under MPL-2.0.

#![cfg_attr(not(test), no_std)]

pub const SYS_ABI_VERSION: u64 = 0x1100;
pub const SYS_STARTUP_INFO: u64 = 0x1101;
pub const SYS_GUI_CREATE: u64 = 0x1102;
pub const SYS_GUI_CLOSE: u64 = 0x1103;
pub const SYS_GUI_PRESENT: u64 = 0x1104;
pub const SYS_GUI_POLL: u64 = 0x1105;
pub const SYS_GUI_SIZE: u64 = 0x1106;
pub const SYS_GUI_NOTIFY: u64 = 0x1110;
pub const SYS_TASK_SLEEP: u64 = 0x111B;

pub const SYS_PURPLE_AUDIO_SET_VOL: u64 = 0x1010;
pub const SYS_PURPLE_NET_DNS_RESOLVE: u64 = 0x1066;
pub const SYS_PURPLE_SEC_CAP_DROP: u64 = 0x1090;
pub const SYS_PURPLE_HEALTH_CHECK: u64 = 0x10B3;

pub const SYS_MMAP: u64 = 9;
pub const SYS_MPROTECT: u64 = 10;
pub const SYS_MUNMAP: u64 = 11;

pub const PROT_READ: i32 = 0x1;
pub const PROT_WRITE: i32 = 0x2;
pub const PROT_EXEC: i32 = 0x4;

pub const MAX_WIDGET_DIM: u32 = 8192;

#[repr(u32)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PurpleSizeMode {
    Normal = 0,
    Minimized = 1,
    Maximized = 2,
    Fullscreen = 3,
}

impl PurpleSizeMode {
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Normal),
            1 => Some(Self::Minimized),
            2 => Some(Self::Maximized),
            3 => Some(Self::Fullscreen),
            _ => None,
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct GeckoWindowEvent {
    pub kind: u32,
    pub arg0: u32,
    pub arg1: u32,
    pub detail: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct GeckoPlatformCapabilities {
    pub hardware_3d_verified: bool,
    pub multiprocess_fork_supported: bool,
    pub wx_enforced: bool,
    pub native_notifications: bool,
    pub native_global_bar: bool,
    pub swgl_software_compositor: bool,
}

impl GeckoPlatformCapabilities {
    pub const CURRENT_PURPLE_OS: Self = Self {
        hardware_3d_verified: false,
        multiprocess_fork_supported: false,
        wx_enforced: true,
        native_notifications: true,
        native_global_bar: true,
        swgl_software_compositor: true,
    };
}

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PurpleWidgetBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl PurpleWidgetBounds {
    pub const fn is_valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && self.width <= MAX_WIDGET_DIM
            && self.height <= MAX_WIDGET_DIM
    }

    pub const fn pixel_bytes_argb32(&self) -> Option<usize> {
        if !self.is_valid() {
            return None;
        }
        match (self.width as usize).checked_mul(self.height as usize) {
            Some(px) => px.checked_mul(4),
            None => None,
        }
    }
}

/// Validates that requested Gecko JIT/memory mapping permissions respect W^X.
#[inline]
pub const fn validate_wx_prot(prot: i32) -> bool {
    (prot & (PROT_WRITE | PROT_EXEC)) != (PROT_WRITE | PROT_EXEC)
}

#[cfg(all(any(target_os = "none", target_os = "aegis64"), target_arch = "x86_64"))]
#[inline]
pub unsafe fn raw_syscall3(num: u64, a1: u64, a2: u64, a3: u64) -> i64 {
    let ret: i64;
    core::arch::asm!(
        "syscall",
        in("rax") num,
        in("rdi") a1,
        in("rsi") a2,
        in("rdx") a3,
        lateout("rax") ret,
        out("rcx") _,
        out("r11") _,
        options(nostack)
    );
    ret
}

#[cfg(all(any(target_os = "none", target_os = "aegis64"), target_arch = "x86_64"))]
#[inline]
pub unsafe fn raw_syscall5(num: u64, a1: u64, a2: u64, a3: u64, a4: u64, a5: u64) -> i64 {
    let ret: i64;
    core::arch::asm!(
        "syscall",
        in("rax") num,
        in("rdi") a1,
        in("rsi") a2,
        in("rdx") a3,
        in("r10") a4,
        in("r8") a5,
        lateout("rax") ret,
        out("rcx") _,
        out("r11") _,
        options(nostack)
    );
    ret
}

#[cfg(not(all(any(target_os = "none", target_os = "aegis64"), target_arch = "x86_64")))]
#[inline]
pub unsafe fn raw_syscall3(_num: u64, _a1: u64, _a2: u64, _a3: u64) -> i64 {
    -38 // -ENOSYS on non-PurpleOS host/unimplemented arch
}

#[cfg(not(all(any(target_os = "none", target_os = "aegis64"), target_arch = "x86_64")))]
#[inline]
pub unsafe fn raw_syscall5(_num: u64, _a1: u64, _a2: u64, _a3: u64, _a4: u64, _a5: u64) -> i64 {
    -38
}

#[no_mangle]
pub extern "C" fn purple_gecko_capabilities() -> GeckoPlatformCapabilities {
    GeckoPlatformCapabilities::CURRENT_PURPLE_OS
}

#[no_mangle]
pub extern "C" fn purple_gecko_validate_wx(prot: i32) -> bool {
    validate_wx_prot(prot)
}

#[no_mangle]
pub unsafe extern "C" fn purple_widget_create(
    title_ptr: *const u8,
    title_len: usize,
    width: u32,
    height: u32,
) -> i64 {
    let bounds = PurpleWidgetBounds {
        x: 0,
        y: 0,
        width,
        height,
    };
    if title_ptr.is_null() || title_len == 0 || !bounds.is_valid() {
        return -22; // -EINVAL
    }
    raw_syscall5(
        SYS_GUI_CREATE,
        title_ptr as u64,
        title_len as u64,
        width as u64,
        height as u64,
        0,
    )
}

#[no_mangle]
pub unsafe extern "C" fn purple_widget_destroy(handle: i64) -> i64 {
    if handle < 0 {
        return -9; // -EBADF
    }
    raw_syscall3(SYS_GUI_CLOSE, handle as u64, 0, 0)
}

#[no_mangle]
pub unsafe extern "C" fn purple_widget_present_argb32(
    handle: i64,
    pixels: *const u32,
    width: u32,
    height: u32,
) -> i64 {
    let bounds = PurpleWidgetBounds {
        x: 0,
        y: 0,
        width,
        height,
    };
    let Some(byte_len) = bounds.pixel_bytes_argb32() else {
        return -22;
    };
    if handle < 0 || pixels.is_null() {
        return -22;
    }
    raw_syscall3(SYS_GUI_PRESENT, handle as u64, pixels as u64, byte_len as u64)
}

#[no_mangle]
pub unsafe extern "C" fn purple_widget_poll_event(
    handle: i64,
    out_event: *mut GeckoWindowEvent,
) -> i64 {
    if handle < 0 || out_event.is_null() {
        return -22;
    }
    raw_syscall3(SYS_GUI_POLL, handle as u64, out_event as u64, 0)
}

#[no_mangle]
pub unsafe extern "C" fn purple_widget_notify(
    title_ptr: *const u8,
    title_len: usize,
    body_ptr: *const u8,
    body_len: usize,
    level: u32,
) -> i64 {
    if title_ptr.is_null() || body_ptr.is_null() || title_len == 0 {
        return -22;
    }
    raw_syscall5(
        SYS_GUI_NOTIFY,
        title_ptr as u64,
        title_len as u64,
        body_ptr as u64,
        body_len as u64,
        level as u64,
    )
}

#[no_mangle]
pub unsafe extern "C" fn purple_widget_drop_sandbox_caps(keep_mask: u64) -> i64 {
    raw_syscall3(SYS_PURPLE_SEC_CAP_DROP, keep_mask, 0, 0)
}

#[cfg(all(not(test), target_os = "none", feature = "standalone-panic"))]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wx_policy() {
        assert!(validate_wx_prot(PROT_READ));
        assert!(validate_wx_prot(PROT_READ | PROT_WRITE));
        assert!(validate_wx_prot(PROT_READ | PROT_EXEC));
        assert!(!validate_wx_prot(PROT_WRITE | PROT_EXEC));
        assert!(!validate_wx_prot(PROT_READ | PROT_WRITE | PROT_EXEC));
    }

    #[test]
    fn test_widget_bounds_and_overflow() {
        let ok = PurpleWidgetBounds {
            x: 0,
            y: 0,
            width: 1280,
            height: 800,
        };
        assert!(ok.is_valid());
        assert_eq!(ok.pixel_bytes_argb32(), Some(1280 * 800 * 4));

        let zero = PurpleWidgetBounds {
            x: 0,
            y: 0,
            width: 0,
            height: 800,
        };
        assert!(!zero.is_valid());
        assert_eq!(zero.pixel_bytes_argb32(), None);

        let huge = PurpleWidgetBounds {
            x: 0,
            y: 0,
            width: 16384,
            height: 16384,
        };
        assert!(!huge.is_valid());
        assert_eq!(huge.pixel_bytes_argb32(), None);
    }

    #[test]
    fn test_capabilities_honesty() {
        let caps = purple_gecko_capabilities();
        assert!(!caps.hardware_3d_verified);
        assert!(!caps.multiprocess_fork_supported);
        assert!(caps.wx_enforced);
        assert!(caps.swgl_software_compositor);
    }

    #[test]
    fn test_ffi_invalid_args() {
        unsafe {
            assert_eq!(purple_widget_create(core::ptr::null(), 4, 800, 600), -22);
            assert_eq!(purple_widget_destroy(-1), -9);
            assert_eq!(
                purple_widget_present_argb32(1, core::ptr::null(), 800, 600),
                -22
            );
            assert_eq!(purple_widget_poll_event(1, core::ptr::null_mut()), -22);
        }
    }
}
