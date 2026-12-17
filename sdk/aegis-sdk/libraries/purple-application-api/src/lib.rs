//! Typed bindings for the Purple OS GUI runtime ABI v1.
//!
//! Source of truth: `sdk/gui/purple_gui.h` and `docs/PURPLE_GUI_ABI.md` in the
//! PurpleOS-Aegis_64 kernel repository, plus the userspace ABI syscall table
//! in `docs/AEGIS64_USERSPACE_ABI.md`. This crate invents no new interface:
//! every number and record layout below is copied from those documents.
//!
//! On `x86_64-unknown-none` the wrappers issue real `syscall` instructions.
//! On host targets (tests, tooling) they return [`AbiError::UnsupportedHost`]
//! instead of fabricating a result; pure helpers (pixel buffers, record
//! layouts) remain fully testable on the host.

#![cfg_attr(not(test), no_std)]

pub mod aegis3d;
pub mod heap;
pub mod net;

/// GUI runtime ABI version returned by syscall `0x1100`.
pub const GUI_ABI_VERSION: u64 = 1;

// Capability bits (bundle manifest). Bit 0x04 is named SHELL in the GUI
// header and STORAGE in the bundle specification; see the `apapplication`
// crate for the documented discrepancy. The kernel binds granted caps to
// the task; requesting a cap in a manifest never grants it by itself.
pub const CAP_CONSOLE: u32 = 0x01;
pub const CAP_GUI: u32 = 0x02;
pub const CAP_SHELL: u32 = 0x04;
/// Network access (maps to the kernel RAW_NET capability; Voidgate
/// still policy-checks every packet).
pub const CAP_NETWORK: u32 = 0x08;

/// GUI & app-runtime syscall numbers (0x1100..=0x111E range).
pub mod sys {
    pub const ABI_VERSION: u64 = 0x1100;
    pub const STARTUP_INFO: u64 = 0x1101;
    pub const CREATE_WINDOW: u64 = 0x1102;
    pub const CLOSE_WINDOW: u64 = 0x1103;
    pub const PRESENT: u64 = 0x1104;
    pub const POLL_EVENT: u64 = 0x1105;
    pub const WINDOW_SIZE: u64 = 0x1106;
    pub const ALLOC: u64 = 0x1108;
    pub const FREE: u64 = 0x1109;
    pub const SET_GLASS: u64 = 0x110c;
    pub const PREFERENCE_GET: u64 = 0x110e;
    pub const PREFERENCE_SET: u64 = 0x110f;
    pub const CONSOLE_WRITE: u64 = 0x1107;
    pub const NOTIFICATION_SEND: u64 = 0x1110;
    pub const DNS_RESOLVE: u64 = 0x111d;
    /// POSIX `exit` (used by freestanding apps to terminate).
    pub const EXIT: u64 = 60;
    pub const CLIPBOARD_PUSH: u64 = 0x1111;
    pub const CLIPBOARD_GET: u64 = 0x1112;
    pub const INSTALL_APP: u64 = 0x1113;
    pub const REMOVE_APP: u64 = 0x1114;
    pub const SYSTEM_TICKS: u64 = 0x1118;
    pub const SLEEP_TICKS: u64 = 0x111b;
    /// POSIX `sched_yield`.
    pub const SCHED_YIELD: u64 = 24;
    /// POSIX `getpid`.
    pub const GETPID: u64 = 39;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbiError {
    /// Not running on Purple OS (host test/tooling environment).
    UnsupportedHost,
    /// Kernel returned a negative errno.
    Kernel(i64),
    /// Argument rejected client-side before any syscall (mirrors kernel
    /// `-EINVAL` validation for the DNS wrapper).
    InvalidInput,
}

impl AbiError {
    pub fn as_str(&self) -> &'static str {
        match self {
            AbiError::UnsupportedHost => "GUI ABI unavailable on this host",
            AbiError::Kernel(_) => "kernel returned an error",
            AbiError::InvalidInput => "invalid input (rejected client-side)",
        }
    }
}

/// 64-byte startup record delivered through syscall `0x1101`
/// (eight little-endian u64 fields, header order).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct StartupRecord {
    pub version: u64,
    pub window: u64,
    pub width: u64,
    pub height: u64,
    pub resources: *const u8,
    pub resources_size: u64,
    pub metadata: *const u8,
    pub metadata_size: u64,
}

// The kernel hands out a raw pointer; the record itself is not Send/Sync
// reasoning — callers must only read it during startup, as existing apps do.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
unsafe impl Send for StartupRecord {}
#[allow(clippy::not_unsafe_ptr_arg_deref)]
unsafe impl Sync for StartupRecord {}

/// 16-byte input event record (kind, x, y, detail as four 32-bit words).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EventRecord {
    pub kind: u32,
    pub x: i32,
    pub y: i32,
    pub detail: u32,
}

pub mod event {
    pub const POINTER: u32 = 1;
    pub const KEY: u32 = 2;
    pub const FOCUS: u32 = 3;
    pub const CLOSE_REQUEST: u32 = 4;
    pub const RESIZE: u32 = 5;
    pub const OVERFLOW: u32 = 6;
}

#[cfg(all(target_os = "none", target_arch = "x86_64"))]
fn raw_syscall3(number: u64, a: u64, b: u64, c: u64) -> i64 {
    let result: i64;
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") number => result,
            in("rdi") a,
            in("rsi") b,
            in("rdx") c,
            out("rcx") _,
            out("r11") _,
            options(nostack),
        );
    }
    result
}

#[cfg(not(all(target_os = "none", target_arch = "x86_64")))]
fn raw_syscall3(_number: u64, _a: u64, _b: u64, _c: u64) -> Result<i64, AbiError> {
    Err(AbiError::UnsupportedHost)
}

/// Six-argument syscall (`sendto`, `recvfrom`, `accept`, ...).
#[cfg(all(target_os = "none", target_arch = "x86_64"))]
pub(crate) fn raw_syscall6(number: u64, a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> i64 {
    let result: i64;
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") number => result,
            in("rdi") a,
            in("rsi") b,
            in("rdx") c,
            in("r10") d,
            in("r8") e,
            in("r9") f,
            out("rcx") _,
            out("r11") _,
            options(nostack),
        );
    }
    result
}

#[cfg(not(all(target_os = "none", target_arch = "x86_64")))]
pub(crate) fn raw_syscall6(
    _number: u64,
    _a: u64,
    _b: u64,
    _c: u64,
    _d: u64,
    _e: u64,
    _f: u64,
) -> Result<i64, AbiError> {
    Err(AbiError::UnsupportedHost)
}

#[cfg(all(target_os = "none", target_arch = "x86_64"))]
fn call3(number: u64, a: u64, b: u64, c: u64) -> Result<i64, AbiError> {
    Ok(raw_syscall3(number, a, b, c))
}

#[cfg(not(all(target_os = "none", target_arch = "x86_64")))]
fn call3(number: u64, a: u64, b: u64, c: u64) -> Result<i64, AbiError> {
    raw_syscall3(number, a, b, c)
}

pub(crate) fn checked(result: Result<i64, AbiError>) -> Result<i64, AbiError> {
    match result? {
        value if value < 0 => Err(AbiError::Kernel(value)),
        value => Ok(value),
    }
}

/// Query the GUI ABI version (syscall `0x1100`).
pub fn abi_version() -> Result<u64, AbiError> {
    Ok(checked(call3(sys::ABI_VERSION, 0, 0, 0))? as u64)
}

/// Fetch the startup record pointer (syscall `0x1101`). Returns null as
/// `Ok(0)` on-target when the kernel provides no record, mirroring the C
/// helper's `> 0` test.
pub fn startup_record_addr() -> Result<u64, AbiError> {
    let value = call3(sys::STARTUP_INFO, 0, 0, 0)?;
    Ok(value as u64)
}

/// Create a task-owned window (syscall `0x1102`). `title` is NUL-terminated
/// UTF-8 as required by the ABI.
pub fn create_window(title: &core::ffi::CStr, width: u64, height: u64) -> Result<u64, AbiError> {
    Ok(checked(call3(
        sys::CREATE_WINDOW,
        title.as_ptr() as u64,
        width,
        height,
    ))? as u64)
}

/// Post one complete frame. `pixels` is a tightly packed XRGB8888 buffer
/// (ARGB8888 when glass mode is enabled via [`set_glass`]).
pub fn present(window: u64, pixels: &[u8]) -> Result<(), AbiError> {
    checked(call3(
        sys::PRESENT,
        window,
        pixels.as_ptr() as u64,
        pixels.len() as u64,
    ))?;
    Ok(())
}

/// Poll one event for `window`: `Ok(Some(event))`, `Ok(None)` when the
/// queue is empty, per the ABI's 1/0 result convention.
pub fn poll_event(window: u64, event: &mut EventRecord) -> Result<Option<EventRecord>, AbiError> {
    let result = call3(sys::POLL_EVENT, window, event as *mut EventRecord as u64, 0)?;
    match result {
        1 => Ok(Some(*event)),
        0 => Ok(None),
        value => Err(AbiError::Kernel(value)),
    }
}

/// Current client size packed as width in the high 32 bits, height low.
pub fn window_size(window: u64) -> Result<(u32, u32), AbiError> {
    let packed = checked(call3(sys::WINDOW_SIZE, window, 0, 0))? as u64;
    Ok(((packed >> 32) as u32, packed as u32))
}

/// Enable live blurred acrylic + ARGB8888 presentation for an owned window.
pub fn set_glass(window: u64, enabled: bool) -> Result<(), AbiError> {
    checked(call3(sys::SET_GLASS, window, enabled as u64, 0))?;
    Ok(())
}

/// Close an owned window.
pub fn close_window(window: u64) -> Result<(), AbiError> {
    checked(call3(sys::CLOSE_WINDOW, window, 0, 0))?;
    Ok(())
}

/// Map zeroed, writable, non-executable memory (syscall `0x1108`).
pub fn alloc(bytes: u64) -> Result<*mut u8, AbiError> {
    let addr = checked(call3(sys::ALLOC, bytes, 0, 0))? as u64;
    Ok(addr as *mut u8)
}

/// Free an entire mapping at its exact base (syscall `0x1109`).
pub fn free(base: *mut u8) -> Result<(), AbiError> {
    checked(call3(sys::FREE, base as u64, 0, 0))?;
    Ok(())
}

/// Monotonic 100 Hz PIT tick counter (syscall `0x1118`).
pub fn system_ticks() -> Result<u64, AbiError> {
    Ok(checked(call3(sys::SYSTEM_TICKS, 0, 0, 0))? as u64)
}

/// Sleep the calling GUI task for `ticks` 100 Hz ticks (1..=100 clamped by
/// the kernel; syscall `0x111b`).
pub fn sleep_ticks(ticks: u64) -> Result<(), AbiError> {
    checked(call3(sys::SLEEP_TICKS, ticks, 0, 0))?;
    Ok(())
}

/// Yield the scheduler (`sched_yield`, syscall 24).
pub fn yield_now() -> Result<(), AbiError> {
    checked(call3(sys::SCHED_YIELD, 0, 0, 0))?;
    Ok(())
}

/// Write bytes to the serial console (syscall `0x1107`). Kernel-gated on
/// the CONSOLE capability; the ABI documents up to 256 bytes per call —
/// longer slices are rejected client-side rather than silently truncated.
pub fn console_write(bytes: &[u8]) -> Result<(), AbiError> {
    if bytes.len() > 256 {
        return Err(AbiError::InvalidInput);
    }
    checked(call3(
        sys::CONSOLE_WRITE,
        bytes.as_ptr() as u64,
        bytes.len() as u64,
        0,
    ))?;
    Ok(())
}

/// Resolve a hostname to an IPv4 address (syscall `0x111D`).
///
/// Kernel contract (`dns_resolve_sys`): host length must be 1..=253,
/// `"localhost"` (any case) resolves to 127.0.0.1 in-kernel, other names
/// go through the kernel resolver (`-ENOENT` when unresolvable). Dispatch
/// does not require the NETWORK capability bit (outside today's grantable
/// envelope); it requires running as a native app task. On host targets
/// this returns `UnsupportedHost` — resolution is never simulated.
/// Fill `buf` with kernel entropy (POSIX `getrandom`, syscall 318).
pub fn getrandom(buf: &mut [u8]) -> Result<usize, AbiError> {
    let n = checked(call3(318, buf.as_mut_ptr() as u64, buf.len() as u64, 0))?;
    Ok(n as usize)
}

/// Read a POSIX clock (`CLOCK_REALTIME` = 0, `CLOCK_MONOTONIC` = 1) as
/// (seconds, nanoseconds).
pub fn clock_gettime(clock_id: i32) -> Result<(i64, i64), AbiError> {
    let mut ts = [0i64; 2];
    checked(call3(228, clock_id as u64, ts.as_mut_ptr() as u64, 0))?;
    Ok((ts[0], ts[1]))
}

/// Copy the AegisDetect-authenticated HTTPS CA bundle (syscall `0x111e`).
/// With `None` the required size is returned; otherwise the number of
/// bytes copied.
pub fn https_roots(buf: Option<&mut [u8]>) -> Result<usize, AbiError> {
    let (ptr, len) = match buf {
        Some(b) => (b.as_mut_ptr() as u64, b.len() as u64),
        None => (0, 0),
    };
    let n = checked(call3(0x111e, ptr, len, 0))?;
    Ok(n as usize)
}

pub fn dns_resolve(host: &str, out_ipv4: &mut [u8; 4]) -> Result<(), AbiError> {
    let raw = host.as_bytes();
    if raw.is_empty() || raw.len() > 253 {
        return Err(AbiError::InvalidInput);
    }
    // checked() maps the kernel's 0 to Ok; negative errno propagates.
    checked(call3(
        sys::DNS_RESOLVE,
        raw.as_ptr() as u64,
        raw.len() as u64,
        out_ipv4.as_mut_ptr() as u64,
    ))?;
    Ok(())
}

/// Format an IPv4 address into `out`, returning bytes written (no NUL).
pub fn format_ipv4(ip: [u8; 4], out: &mut [u8]) -> usize {
    let mut pos = 0;
    for (i, octet) in ip.iter().enumerate() {
        if i > 0 && pos < out.len() {
            out[pos] = b'.';
            pos += 1;
        }
        let mut buf = [0u8; 3];
        let mut n = *octet;
        let mut digits = 0;
        if n == 0 {
            buf[0] = b'0';
            digits = 1;
        } else {
            while n > 0 && digits < 3 {
                buf[digits] = b'0' + (n % 10);
                n /= 10;
                digits += 1;
            }
            buf[..digits].reverse();
        }
        for &d in &buf[..digits] {
            if pos < out.len() {
                out[pos] = d;
                pos += 1;
            }
        }
    }
    pos
}

/// Terminate the calling task (POSIX `exit`, syscall 60). Diverges on
/// target; panics on host so tests can never mistake it for a real exit.
pub fn exit_process(code: i64) -> ! {
    #[cfg(all(target_os = "none", target_arch = "x86_64"))]
    {
        unsafe {
            core::arch::asm!(
                "syscall",
                in("rax") sys::EXIT,
                in("rdi") code,
                options(noreturn),
            );
        }
    }
    #[cfg(not(all(target_os = "none", target_arch = "x86_64")))]
    {
        let _ = code;
        panic!("exit_process is only available on Purple OS targets");
    }
}

/// Send a desktop notification (syscall `0x1110`); level 0..=3.
pub fn notify(
    title: &core::ffi::CStr,
    body: &core::ffi::CStr,
    level: u64,
) -> Result<i64, AbiError> {
    call3(
        sys::NOTIFICATION_SEND,
        title.as_ptr() as u64,
        body.as_ptr() as u64,
        level,
    )
}

/// Pure framebuffer helpers shared by applications. Buffers are tightly
/// packed 32-bit pixels (XRGB8888 opaque; ARGB8888 under glass mode), four
/// bytes per pixel in little-endian byte order, matching what existing
/// Purple OS applications present.
pub mod framebuffer {
    /// Fill every whole pixel in `pixels` with `argb`, ignoring a trailing
    /// partial pixel. Returns the number of pixels written.
    pub fn fill_solid(pixels: &mut [u8], argb: u32) -> usize {
        let bytes = argb.to_le_bytes();
        let mut written = 0;
        for chunk in pixels.as_chunks_mut::<4>().0 {
            chunk.copy_from_slice(&bytes);
            written += 1;
        }
        written
    }

    /// Fill the rectangle at (`x`, `y`) of size `w`×`h` in a `stride`-byte
    /// row-major buffer. Out-of-range requests are clipped; nothing is
    /// written outside the buffer.
    pub fn fill_rect(
        pixels: &mut [u8],
        stride: usize,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        argb: u32,
    ) {
        if stride < 4 || !stride.is_multiple_of(4) {
            return;
        }
        let bytes = argb.to_le_bytes();
        for row in y..y.saturating_add(h) {
            let start = row
                .saturating_mul(stride)
                .saturating_add(x.saturating_mul(4));
            let end = start.saturating_add(w.saturating_mul(4));
            if end > pixels.len() || start >= end {
                continue;
            }
            for chunk in pixels[start..end].as_chunks_mut::<4>().0 {
                chunk.copy_from_slice(&bytes);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_layouts_match_abi() {
        assert_eq!(core::mem::size_of::<StartupRecord>(), 64);
        assert_eq!(core::mem::size_of::<EventRecord>(), 16);
        assert_eq!(core::mem::align_of::<StartupRecord>(), 8);
    }

    #[test]
    fn host_calls_report_unsupported_instead_of_faking() {
        #[cfg(not(all(target_os = "none", target_arch = "x86_64")))]
        {
            assert_eq!(abi_version(), Err(AbiError::UnsupportedHost));
            assert_eq!(
                alloc(4096).map(|p| p as u64),
                Err(AbiError::UnsupportedHost)
            );
        }
    }

    #[test]
    fn ipv4_formatting_and_dns_validation() {
        let mut buf = [0u8; 16];
        let n = format_ipv4([127, 0, 0, 1], &mut buf);
        assert_eq!(&buf[..n], b"127.0.0.1");
        let n = format_ipv4([0, 0, 0, 0], &mut buf);
        assert_eq!(&buf[..n], b"0.0.0.0");
        let n = format_ipv4([255, 254, 10, 9], &mut buf);
        assert_eq!(&buf[..n], b"255.254.10.9");
        // Client-side validation mirrors the kernel's 1..=253 host rule and
        // never reaches a syscall on a host target.
        let mut ip = [0u8; 4];
        assert_eq!(dns_resolve("", &mut ip), Err(AbiError::InvalidInput));
        let long_host = "a".repeat(254);
        assert_eq!(
            dns_resolve(&long_host, &mut ip),
            Err(AbiError::InvalidInput)
        );
        #[cfg(not(all(target_os = "none", target_arch = "x86_64")))]
        assert_eq!(
            dns_resolve("localhost", &mut ip),
            Err(AbiError::UnsupportedHost)
        );
        assert_eq!(console_write(&[0u8; 257]), Err(AbiError::InvalidInput));
    }

    #[test]
    fn fill_solid_writes_whole_pixels() {
        let mut buf = [0u8; 10];
        assert_eq!(framebuffer::fill_solid(&mut buf, 0x1122_3344), 2);
        assert_eq!(&buf[..8], &0x1122_3344u32.to_le_bytes().repeat(2));
        assert_eq!(&buf[8..], &[0, 0]);
    }

    #[test]
    fn fill_rect_clips_to_buffer() {
        let mut buf = vec![0u8; 4 * 4 * 4];
        framebuffer::fill_rect(&mut buf, 16, 14, 0, 8, 1, 0xFFFF_FFFF);
        // x=14 is past the 4-pixel row: nothing may be written or panic.
        assert!(buf.iter().all(|&b| b == 0));
        framebuffer::fill_rect(&mut buf, 16, 1, 1, 2, 2, 0x0102_0304);
        let px = 0x0102_0304u32.to_le_bytes();
        assert_eq!(&buf[16 + 4..16 + 8], &px);
        assert_eq!(&buf[32 + 8..32 + 12], &px);
    }
}
