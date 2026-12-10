// SPDX-License-Identifier: LGPL-2.1-or-later
//! VLC Video Output and Window Provider for PurpleOS Linear Compositor.
//! Port of modules/video_output/purple.c and window_purple.c into Pure Rust.

use alloc::vec;
use alloc::{vec::Vec, string::String, format};
use alloc::sync::Arc;
use vlccore::mutex::Mutex;
use vlccore::es::VideoFormat;
use vlccore::hw_accel::HardwareAccelerator;
use vlccore::vout::{VideoOutput, VideoPicture};
use crate::accel::PurpleHardwareAccelerator;
use crate::syscall::*;

pub const GUI_POINTER: u32 = 1;
pub const GUI_KEY: u32 = 2;
pub const GUI_CLOSE: u32 = 4;
pub const GUI_RESIZE: u32 = 5;
pub const GUI_OVERFLOW: u32 = 6;

#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct GuiEvent {
    pub kind: u32,
    pub x: i32,
    pub y: i32,
    pub detail: u32,
}

#[repr(C)]
struct Startup {
    version: u64,
    window: u64,
    width: u64,
    height: u64,
}

#[derive(Clone)]
pub struct PurpleWindow {
    inner: Arc<Mutex<PurpleWindowInner>>,
}

struct PurpleWindowInner {
    window_id: u32,
    width: u32,
    height: u32,
    active: bool,
    frame_buffer: Vec<u32>,
}

impl PurpleWindow {
    pub fn new(width: u32, height: u32) -> Self {
        let size = (width as usize).checked_mul(height as usize).unwrap_or(0);
        Self {
            inner: Arc::new(Mutex::new(PurpleWindowInner {
                window_id: 0,
                width,
                height,
                active: false,
                frame_buffer: vec![0xFF1E1E2Eu32; size],
            })),
        }
    }

    pub fn open(&self) -> Result<u32, String> {
        let mut inner = self.inner.lock().unwrap();
        if inner.active {
            return Ok(inner.window_id);
        }
        let startup = unsafe { syscall0(SYS_GUI_STARTUP) };
        if startup <= 0 {
            return Err(String::from("Purple GUI startup information unavailable"));
        }
        let startup = unsafe { &*(startup as *const Startup) };
        if startup.version != 1 || startup.window == 0 {
            return Err(String::from("Unsupported Purple GUI startup information"));
        }
        inner.window_id = u32::try_from(startup.window)
            .map_err(|_| String::from("Invalid window handle"))?;
        Self::resize_buffer(&mut inner, startup.width as u32, startup.height as u32)?;
        inner.active = true;
        Ok(inner.window_id)
    }

    fn resize_buffer(inner: &mut PurpleWindowInner, width: u32, height: u32) -> Result<(), String> {
        let size = (width as usize).checked_mul(height as usize)
            .filter(|&count| count != 0)
            .ok_or_else(|| String::from("Invalid window geometry"))?;
        let buffer = &mut inner.frame_buffer;
        buffer.try_reserve(size.saturating_sub(buffer.len()))
            .map_err(|_| String::from("Could not allocate window framebuffer"))?;
        buffer.resize(size, 0xff1e1e2e);
        inner.width = width;
        inner.height = height;
        Ok(())
    }

    pub fn sync_size(&self) -> Result<bool, String> {
        let mut inner = self.inner.lock().unwrap();
        let size = unsafe { syscall1(SYS_GUI_SIZE, inner.window_id as u64) };
        if size <= 0 {
            return Err(format!("SYS_GUI_SIZE failed: {}", size));
        }
        let (width, height) = ((size as u64 >> 32) as u32, size as u32);
        if (width, height) == (inner.width, inner.height) {
            return Ok(false);
        }
        Self::resize_buffer(&mut inner, width, height)?;
        Ok(true)
    }

    pub fn window_id(&self) -> u32 {
        self.inner.lock().unwrap().window_id
    }

    pub fn width(&self) -> u32 {
        self.inner.lock().unwrap().width
    }

    pub fn height(&self) -> u32 {
        self.inner.lock().unwrap().height
    }

    pub fn with_buffer_mut<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&mut [u32]) -> R,
    {
        let mut inner = self.inner.lock().unwrap();
        f(&mut inner.frame_buffer)
    }

    pub fn present(&self) -> Result<(), String> {
        let inner = self.inner.lock().unwrap();
        if !inner.active {
            return Ok(());
        }
        let ptr = inner.frame_buffer.as_ptr() as u64;
        let bytes = core::mem::size_of_val(inner.frame_buffer.as_slice()) as u64;
        let ret = unsafe { syscall3(SYS_GUI_PRESENT, inner.window_id as u64, ptr, bytes) };
        if ret < 0 {
            return Err(format!("SYS_GUI_PRESENT failed: {}", ret));
        }
        Ok(())
    }

    pub fn poll_event(&self) -> Option<GuiEvent> {
        let wid = self.inner.lock().unwrap().window_id;
        let mut evt = GuiEvent::default();
        let ptr = &mut evt as *mut GuiEvent as u64;
        let ret = unsafe { syscall2(SYS_GUI_POLL, wid as u64, ptr) };
        if ret > 0 {
            Some(evt)
        } else {
            None
        }
    }

    pub fn close(&self) {
        let mut inner = self.inner.lock().unwrap();
        if inner.active {
            unsafe { syscall1(SYS_GUI_CLOSE_WINDOW, inner.window_id as u64) };
            inner.active = false;
        }
    }

    pub fn hw_clear(&self, color: u32) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        inner.frame_buffer.fill(color);
        Ok(())
    }

    pub fn hw_fill_rect(&self, x: u32, y: u32, w: u32, h: u32, color: u32) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        let width = inner.width;
        let height = inner.height;
        let x_end = x.saturating_add(w).min(width);
        let y_end = y.saturating_add(h).min(height);
        for cy in y..y_end {
            let row = (cy * width) as usize;
            for cx in x..x_end {
                inner.frame_buffer[row + cx as usize] = color;
            }
        }
        Ok(())
    }

    pub fn hw_blit(&self, src: &[u32], src_pitch: u32, dst_x: u32, dst_y: u32, w: u32, h: u32) -> Result<usize, String> {
        let mut inner = self.inner.lock().unwrap();
        let width = inner.width as usize;
        let height = inner.height as usize;
        let copy_w = (w as usize).min(width.saturating_sub(dst_x as usize));
        let copy_h = (h as usize).min(height.saturating_sub(dst_y as usize));
        let src_stride = (src_pitch / 4) as usize;

        for r in 0..copy_h {
            let dst_row = (dst_y as usize + r) * width + (dst_x as usize);
            let src_row = r * src_stride;
            if src_row + copy_w <= src.len() && dst_row + copy_w <= inner.frame_buffer.len() {
                inner.frame_buffer[dst_row..dst_row + copy_w]
                    .copy_from_slice(&src[src_row..src_row + copy_w]);
            }
        }
        Ok(copy_w * copy_h)
    }
}

pub struct PurpleVideoOutput {
    window: PurpleWindow,
    hw_accel: PurpleHardwareAccelerator,
}

impl PurpleVideoOutput {
    pub fn new(window: PurpleWindow) -> Self {
        Self {
            window,
            hw_accel: PurpleHardwareAccelerator::probe(),
        }
    }

    pub fn hw_accel(&self) -> &PurpleHardwareAccelerator {
        &self.hw_accel
    }

    pub fn hw_accel_mut(&mut self) -> &mut PurpleHardwareAccelerator {
        &mut self.hw_accel
    }
}

impl VideoOutput for PurpleVideoOutput {
    fn open(&mut self, fmt: &VideoFormat) -> Result<(), String> {
        let _ = fmt;
        let _ = self.window.open()?;
        self.hw_accel = PurpleHardwareAccelerator::probe();
        Ok(())
    }

    fn display(&mut self, pic: &VideoPicture) -> Result<(), String> {
        {
            let mut inner = self.window.inner.lock().unwrap();
            let width = inner.width as usize;
            let copy_width = width.min(pic.width as usize);
            let copy_height = (inner.height as usize).min(pic.height as usize);
            let src_stride = pic.pitch as usize;
            if src_stride != 0 && width != 0 {
                for (src, dst) in pic.data.chunks(src_stride)
                    .zip(inner.frame_buffer.chunks_exact_mut(width))
                    .take(copy_height)
                {
                    for (pixel, rgba) in dst[..copy_width].iter_mut().zip(src.chunks_exact(4)) {
                        *pixel = u32::from_le_bytes([rgba[0], rgba[1], rgba[2], rgba[3]]);
                    }
                }
            }
        }
        self.window.present()
    }

    fn set_fullscreen(&mut self, _fs: bool) -> Result<(), String> {
        Ok(())
    }

    fn close(&mut self) {
        self.window.close();
    }

    fn hw_accelerator(&self) -> Option<&dyn HardwareAccelerator> {
        Some(&self.hw_accel)
    }

    fn hw_accelerator_mut(&mut self) -> Option<&mut dyn HardwareAccelerator> {
        Some(&mut self.hw_accel)
    }
}
