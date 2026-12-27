//! AegisDRM: Capability-Gated Ring-3 Display, Atomic Page-Flip & Input IPC Boundary
//!
//! Provides the privilege-separation contract that lets a Ring-3 display server
//! (or isolated compositor service) drive the framebuffer and receive input events
//! without granting Ring-0 privileges or raw MMIO/physmap access.

use crate::drivers::video;
use crate::kernel::{posix, uaccess};
use crate::sync::Spinlock;

/// Capability bit required for a Ring-3 process to become Display Master.
pub const CAP_DISPLAY_MASTER: u64 = 1 << 28;
pub const INPUT_QUEUE_CAPACITY: usize = 256;

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct DrmDisplayInfo {
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub bpp: u32,
    pub master_pid: u32,
    pub flip_count: u64,
    pub vsync_hz: u32,
    pub flags: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct DrmAtomicFlip {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub stride_bytes: u32,
    pub flags: u32,
    pub user_buf: u64,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct DrmInputEvent {
    pub kind: u16, // 1 = key, 2 = mouse_move, 3 = mouse_button, 4 = wheel
    pub code: u16,
    pub value: i32,
    pub x: i32,
    pub y: i32,
    pub timestamp_ms: u64,
}

struct DrmState {
    master_pid: Option<u32>,
    flip_count: u64,
    dropped_events: u64,
    ring: [DrmInputEvent; INPUT_QUEUE_CAPACITY],
    head: usize,
    tail: usize,
    count: usize,
}

impl DrmState {
    const fn new() -> Self {
        Self {
            master_pid: None,
            flip_count: 0,
            dropped_events: 0,
            ring: [DrmInputEvent {
                kind: 0,
                code: 0,
                value: 0,
                x: 0,
                y: 0,
                timestamp_ms: 0,
            }; INPUT_QUEUE_CAPACITY],
            head: 0,
            tail: 0,
            count: 0,
        }
    }
}

static DRM_STATE: Spinlock<DrmState> = Spinlock::new(DrmState::new());

/// Acquire exclusive Ring-3 Display Master lease (requires CAP_DISPLAY_MASTER).
pub fn acquire_master(pid: u32, cap_mask: u64) -> Result<(), i64> {
    if (cap_mask & CAP_DISPLAY_MASTER) == 0 {
        return Err(-posix::EPERM);
    }
    let mut st = DRM_STATE.lock();
    if let Some(owner) = st.master_pid {
        if owner != pid {
            return Err(-posix::EBUSY);
        }
    }
    st.master_pid = Some(pid);
    Ok(())
}

/// Release Display Master lease (called on voluntary release or process exit/crash).
pub fn release_master(pid: u32) {
    let mut st = DRM_STATE.lock();
    if st.master_pid == Some(pid) {
        st.master_pid = None;
        st.head = 0;
        st.tail = 0;
        st.count = 0;
    }
}

/// Returns true if a Ring-3 display server currently holds the Display Master lease.
pub fn has_ring3_master() -> bool {
    DRM_STATE.lock().master_pid.is_some()
}

/// Query current framebuffer geometry and lease metadata.
pub fn get_display_info() -> DrmDisplayInfo {
    let st = DRM_STATE.lock();
    let (w, h, pitch, bpp) = video::get_fb_info()
        .map(|(w, h, p, b, _)| (w as u32, h as u32, p as u32, b as u32))
        .unwrap_or((video::get_width() as u32, video::get_height() as u32, (video::get_width() * 4) as u32, 32));
    DrmDisplayInfo {
        width: w,
        height: h,
        pitch,
        bpp,
        master_pid: st.master_pid.unwrap_or(0),
        flip_count: st.flip_count,
        vsync_hz: 60,
        flags: if st.master_pid.is_some() { 1 } else { 0 },
    }
}

/// Submit a bounds-checked atomic dirty-rect flip from Ring-3 user memory.
/// Copies scanline-by-scanline through SMAP-guarded `uaccess::copy_from_user`
/// so Ring 3 never receives raw MMIO or linear-framebuffer pointers.
pub fn submit_atomic_flip(pid: u32, flip: &DrmAtomicFlip) -> Result<u64, i64> {
    {
        let st = DRM_STATE.lock();
        if st.master_pid != Some(pid) {
            return Err(-posix::EPERM);
        }
    }
    let fb_w = video::get_width() as u32;
    let fb_h = video::get_height() as u32;
    if flip.width == 0
        || flip.height == 0
        || flip.x.saturating_add(flip.width) > fb_w
        || flip.y.saturating_add(flip.height) > fb_h
    {
        return Err(-posix::EINVAL);
    }
    let row_bytes = (flip.width as usize).checked_mul(4).ok_or(-posix::EINVAL)?;
    let stride = if flip.stride_bytes == 0 {
        row_bytes
    } else {
        flip.stride_bytes as usize
    };
    // Support up to 8K DCI width (8192 px * 4 bytes = 32768 bytes/scanline)
    if stride < row_bytes || row_bytes > 32768 {
        return Err(-posix::EINVAL);
    }

    if (flip.flags & 1) != 0 {
        video::wait_for_vblank_bounded();
    }
    let w_px = flip.width as usize;
    let mut row_bytes_buf = alloc::vec![0u8; row_bytes];
    let mut row_px = alloc::vec![0u32; w_px];
    let slice = &mut row_bytes_buf[..row_bytes];
    for row in 0..flip.height {
        let src_off = (row as u64).checked_mul(stride as u64).ok_or(-posix::EFAULT)?;
        let src_ptr = flip.user_buf.checked_add(src_off).ok_or(-posix::EFAULT)?;
        uaccess::copy_from_user(src_ptr, slice)?;
        for col in 0..w_px {
            let off = col * 4;
            row_px[col] = u32::from_le_bytes([
                slice[off],
                slice[off + 1],
                slice[off + 2],
                slice[off + 3],
            ]);
        }
        video::blit_rect(&row_px[..w_px], flip.x as usize, (flip.y + row) as usize, w_px, 1, w_px);
    }

    let mut st = DRM_STATE.lock();
    st.flip_count = st.flip_count.wrapping_add(1);
    Ok(st.flip_count)
}

/// Push a hardware input event into the bounded Ring-3 input queue.
pub fn push_input_event(ev: DrmInputEvent) {
    let mut st = DRM_STATE.lock();
    if st.master_pid.is_none() {
        return;
    }
    if st.count >= INPUT_QUEUE_CAPACITY {
        st.dropped_events = st.dropped_events.wrapping_add(1);
        return;
    }
    let tail = st.tail;
    st.ring[tail] = ev;
    st.tail = (tail + 1) % INPUT_QUEUE_CAPACITY;
    st.count += 1;
}

/// Drain up to `out.len()` input events for the active Ring-3 Display Master.
pub fn poll_input_events(pid: u32, out: &mut [DrmInputEvent]) -> Result<usize, i64> {
    let mut st = DRM_STATE.lock();
    if st.master_pid != Some(pid) {
        return Err(-posix::EPERM);
    }
    let mut n = 0usize;
    while n < out.len() && st.count > 0 {
        let head = st.head;
        out[n] = st.ring[head];
        st.head = (head + 1) % INPUT_QUEUE_CAPACITY;
        st.count -= 1;
        n += 1;
    }
    Ok(n)
}
