//! Purple OS GUI ABI v1 syscall wrappers & Monitor Telemetry ABI.
#![allow(dead_code)]

use core::arch::asm;

pub const SYS_ABI_VERSION: u64 = 0x1100;
pub const SYS_STARTUP_INFO: u64 = 0x1101;
pub const SYS_CREATE_WINDOW: u64 = 0x1102;
pub const SYS_CLOSE_WINDOW: u64 = 0x1103;
pub const SYS_PRESENT: u64 = 0x1104;
pub const SYS_POLL_EVENT: u64 = 0x1105;
pub const SYS_WINDOW_SIZE: u64 = 0x1106;
pub const SYS_SERIAL_LOG: u64 = 0x1107;
pub const SYS_ALLOC: u64 = 0x1108;
pub const SYS_FREE: u64 = 0x1109;
pub const SYS_SET_GLASS: u64 = 0x110C;
pub const SYS_PREFERENCE_GET: u64 = 0x110E;
pub const SYS_NOTIFICATION_SEND: u64 = 0x1110;
pub const SYS_SYSTEM_TICKS: u64 = 0x1118;
pub const SYS_MONITOR_SNAPSHOT: u64 = 0x1119;
pub const SYS_TASK_CONTROL: u64 = 0x111A;
pub const SYS_SLEEP_TICKS: u64 = 0x111B;
pub const SYS_YIELD: u64 = 24;
pub const SYS_GETPID: u64 = 39;
pub const SYS_EXIT: u64 = 60;

pub const EPERM: i64 = -1;
pub const ESRCH: i64 = -3;
pub const ENOMEM: i64 = -12;
pub const EINVAL: i64 = -22;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StartupInfo {
    pub abi_version: u64,
    pub window_handle: u64,
    pub width: u64,
    pub height: u64,
    pub resource_addr: u64,
    pub resource_size: u64,
    pub metadata_addr: u64,
    pub metadata_size: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct RawEvent {
    pub kind: u32,
    pub x: i32,
    pub y: i32,
    pub detail: u32,
}

pub const EVENT_POINTER: u32 = 1;
pub const EVENT_KEY: u32 = 2;
pub const EVENT_FOCUS: u32 = 3;
pub const EVENT_CLOSE: u32 = 4;
pub const EVENT_RESIZE: u32 = 5;
pub const EVENT_OVERFLOW: u32 = 6;

pub const BTN_LEFT: u32 = 1 << 0;
pub const BTN_RIGHT: u32 = 1 << 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MonitorTaskEntry {
    pub id: u32,
    pub ppid: u32,
    pub state: u8,
    pub priority: u8,
    pub is_user: u8,
    pub is_native: u8,
    pub cpu_id: u8,
    pub name_len: u8,
    pub cgroup_id: u16,
    pub cpu_ticks: u64,
    pub mem_kib: u32,
    pub _pad: u32,
    pub name: [u8; 32],
}

impl MonitorTaskEntry {
    pub const EMPTY: Self = Self {
        id: 0,
        ppid: 0,
        state: 0,
        priority: 0,
        is_user: 0,
        is_native: 0,
        cpu_id: 0,
        name_len: 0,
        cgroup_id: 0,
        cpu_ticks: 0,
        mem_kib: 0,
        _pad: 0,
        name: [0; 32],
    };

    pub fn name_bytes(&self) -> &[u8] {
        &self.name[..(self.name_len as usize).min(self.name.len())]
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MonitorSnapshot {
    pub ticks: u64,
    pub online_cpus: u32,
    pub sched_policy: u8,
    pub gpu_3d_active: u8,
    pub disk_mounted: u8,
    pub cpu_brand_len: u8,
    pub total_ram_kib: u64,
    pub free_ram_kib: u64,
    pub used_ram_kib: u64,
    pub heap_used_bytes: u64,
    pub heap_total_bytes: u64,
    pub zram_saved_kib: u64,
    pub zram_pages: u32,
    pub task_count: u16,
    pub refresh_hz: u16,
    pub cpu_brand: [u8; 48],
    pub core_kinds: [u8; 16],
    pub core_busy_ticks: [u64; 16],
    pub tasks: [MonitorTaskEntry; 32],
}

impl MonitorSnapshot {
    pub const EMPTY: Self = Self {
        ticks: 0,
        online_cpus: 1,
        sched_policy: 0,
        gpu_3d_active: 0,
        disk_mounted: 0,
        cpu_brand_len: 0,
        total_ram_kib: 0,
        free_ram_kib: 0,
        used_ram_kib: 0,
        heap_used_bytes: 0,
        heap_total_bytes: 0,
        zram_saved_kib: 0,
        zram_pages: 0,
        task_count: 0,
        refresh_hz: 60,
        cpu_brand: [0; 48],
        core_kinds: [0; 16],
        core_busy_ticks: [0; 16],
        tasks: [MonitorTaskEntry::EMPTY; 32],
    };

    pub fn brand_bytes(&self) -> &[u8] {
        &self.cpu_brand[..(self.cpu_brand_len as usize).min(self.cpu_brand.len())]
    }
}

#[inline(always)]
unsafe fn syscall0(num: u64) -> i64 {
    let ret: i64;
    asm!(
        "syscall",
        inlateout("rax") num => ret,
        lateout("rcx") _,
        lateout("r11") _,
        options(nostack)
    );
    ret
}

#[inline(always)]
unsafe fn syscall1(num: u64, a1: u64) -> i64 {
    let ret: i64;
    asm!(
        "syscall",
        inlateout("rax") num => ret,
        in("rdi") a1,
        lateout("rcx") _,
        lateout("r11") _,
        options(nostack)
    );
    ret
}

#[inline(always)]
unsafe fn syscall2(num: u64, a1: u64, a2: u64) -> i64 {
    let ret: i64;
    asm!(
        "syscall",
        inlateout("rax") num => ret,
        in("rdi") a1,
        in("rsi") a2,
        lateout("rcx") _,
        lateout("r11") _,
        options(nostack)
    );
    ret
}

#[inline(always)]
unsafe fn syscall3(num: u64, a1: u64, a2: u64, a3: u64) -> i64 {
    let ret: i64;
    asm!(
        "syscall",
        inlateout("rax") num => ret,
        in("rdi") a1,
        in("rsi") a2,
        in("rdx") a3,
        lateout("rcx") _,
        lateout("r11") _,
        options(nostack)
    );
    ret
}

pub fn abi_version() -> i64 {
    unsafe { syscall0(SYS_ABI_VERSION) }
}

pub fn startup_info() -> Option<StartupInfo> {
    let ptr = unsafe { syscall0(SYS_STARTUP_INFO) };
    if ptr <= 0 {
        return None;
    }
    Some(unsafe { *(ptr as *const StartupInfo) })
}

pub fn close_window(handle: u64) -> i64 {
    unsafe { syscall1(SYS_CLOSE_WINDOW, handle) }
}

pub fn set_glass(handle: u64, enabled: bool) -> i64 {
    unsafe { syscall2(SYS_SET_GLASS, handle, u64::from(enabled)) }
}

pub fn window_size(handle: u64) -> (u32, u32) {
    let packed = unsafe { syscall1(SYS_WINDOW_SIZE, handle) };
    if packed < 0 {
        return (0, 0);
    }
    let v = packed as u64;
    (((v >> 32) & 0xFFFF_FFFF) as u32, (v & 0xFFFF_FFFF) as u32)
}

pub fn poll_event(handle: u64) -> Option<RawEvent> {
    let mut ev = RawEvent::default();
    let res = unsafe { syscall2(SYS_POLL_EVENT, handle, (&mut ev as *mut RawEvent) as u64) };
    if res == 1 {
        Some(ev)
    } else {
        None
    }
}

pub fn present(handle: u64, pixels: &[u32]) -> i64 {
    let byte_len = (pixels.len() * 4) as u64;
    unsafe { syscall3(SYS_PRESENT, handle, pixels.as_ptr() as u64, byte_len) }
}

pub fn alloc_pages(bytes: usize) -> Option<*mut u8> {
    if bytes == 0 {
        return None;
    }
    let res = unsafe { syscall1(SYS_ALLOC, bytes as u64) };
    if res <= 0 {
        None
    } else {
        Some(res as *mut u8)
    }
}

pub fn free_pages(base: *mut u8) -> i64 {
    if base.is_null() {
        return 0;
    }
    unsafe { syscall1(SYS_FREE, base as u64) }
}

pub fn system_ticks() -> u64 {
    let t = unsafe { syscall0(SYS_SYSTEM_TICKS) };
    if t < 0 {
        0
    } else {
        t as u64
    }
}

pub fn monitor_snapshot(out: &mut MonitorSnapshot) -> i64 {
    unsafe {
        syscall2(
            SYS_MONITOR_SNAPSHOT,
            (out as *mut MonitorSnapshot) as u64,
            core::mem::size_of::<MonitorSnapshot>() as u64,
        )
    }
}

pub fn task_control(op: u64, target: u64) -> i64 {
    unsafe { syscall2(SYS_TASK_CONTROL, op, target) }
}

pub fn sleep_ticks(ticks: u64) {
    unsafe {
        let _ = syscall1(SYS_SLEEP_TICKS, ticks);
    }
}

pub fn yield_cpu() {
    unsafe {
        let _ = syscall0(SYS_YIELD);
    }
}

pub fn getpid() -> i64 {
    unsafe { syscall0(SYS_GETPID) }
}

pub fn exit(status: i32) -> ! {
    unsafe {
        let _ = syscall1(SYS_EXIT, status as u64);
    }
    loop {
        unsafe { asm!("hlt", options(nomem, nostack)) };
    }
}

pub struct FrameBuffer {
    ptr: *mut u32,
    cap_pixels: usize,
    pub width: u32,
    pub height: u32,
}

impl FrameBuffer {
    pub fn new(width: u32, height: u32) -> Option<Self> {
        let pixels = (width as usize).saturating_mul(height as usize).max(1);
        let bytes = pixels.saturating_mul(4);
        let raw = alloc_pages(bytes)?;
        Some(Self {
            ptr: raw as *mut u32,
            cap_pixels: pixels,
            width,
            height,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) -> bool {
        let needed = (width as usize).saturating_mul(height as usize).max(1);
        if needed <= self.cap_pixels {
            self.width = width;
            self.height = height;
            return true;
        }
        let bytes = needed.saturating_mul(4);
        if let Some(new_raw) = alloc_pages(bytes) {
            free_pages(self.ptr as *mut u8);
            self.ptr = new_raw as *mut u32;
            self.cap_pixels = needed;
            self.width = width;
            self.height = height;
            true
        } else {
            false
        }
    }

    #[inline]
    pub fn as_slice(&self) -> &[u32] {
        let len = (self.width as usize).saturating_mul(self.height as usize);
        unsafe { core::slice::from_raw_parts(self.ptr, len) }
    }

    #[inline]
    pub fn as_mut_slice(&mut self) -> &mut [u32] {
        let len = (self.width as usize).saturating_mul(self.height as usize);
        unsafe { core::slice::from_raw_parts_mut(self.ptr, len) }
    }
}

impl Drop for FrameBuffer {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            free_pages(self.ptr as *mut u8);
            self.ptr = core::ptr::null_mut();
        }
    }
}
