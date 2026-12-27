//! Surface and Geometry Primitives for Aegis64 Native Compositor.
//!
//! Provides off-screen pixel buffers, 2D clipping rectangles, damage region
//! tracking, and high-performance pixel operations without external dependencies.

use crate::drivers::dma::{alloc_coherent, free_coherent};

/// 2D Axis-Aligned Bounding Box (Rectangle)
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: usize, h: usize) -> Self {
        Self { x, y, w, h }
    }

    #[inline(always)]
    pub const fn right(&self) -> i32 {
        self.x + self.w as i32
    }

    #[inline(always)]
    pub const fn bottom(&self) -> i32 {
        self.y + self.h as i32
    }

    /// Check if this rectangle contains point (px, py)
    #[inline(always)]
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    /// Check if two rectangles overlap
    #[inline(always)]
    pub fn intersects(&self, other: &Rect) -> bool {
        self.x < other.right()
            && self.right() > other.x
            && self.y < other.bottom()
            && self.bottom() > other.y
    }

    /// Calculate the intersection bounding box of two rectangles
    pub fn intersection(&self, other: &Rect) -> Option<Rect> {
        let x1 = self.x.max(other.x);
        let y1 = self.y.max(other.y);
        let x2 = self.right().min(other.right());
        let y2 = self.bottom().min(other.bottom());

        if x1 < x2 && y1 < y2 {
            Some(Rect {
                x: x1,
                y: y1,
                w: (x2 - x1) as usize,
                h: (y2 - y1) as usize,
            })
        } else {
            None
        }
    }

    /// Calculate the minimal bounding box enclosing both rectangles
    pub fn union(&self, other: &Rect) -> Rect {
        let x1 = self.x.min(other.x);
        let y1 = self.y.min(other.y);
        let x2 = self.right().max(other.right());
        let y2 = self.bottom().max(other.bottom());

        Rect {
            x: x1,
            y: y1,
            w: (x2 - x1) as usize,
            h: (y2 - y1) as usize,
        }
    }
}

/// Tracks damaged (dirty) screen regions to minimize blitting overhead
#[derive(Copy, Clone, Debug)]
pub struct DamageTracker {
    pub dirty: Option<Rect>,
}

impl DamageTracker {
    pub const fn new() -> Self {
        Self { dirty: None }
    }

    pub fn mark_dirty(&mut self, rect: Rect) {
        if rect.w == 0 || rect.h == 0 {
            return;
        }
        match self.dirty {
            Some(existing) => self.dirty = Some(existing.union(&rect)),
            None => self.dirty = Some(rect),
        }
    }

    pub fn reset(&mut self) {
        self.dirty = None;
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty.is_some()
    }
}

/// Bounded list of screen regions changed in one frame, used to present only
/// what actually changed. When the list fills up, new regions are folded into
/// the last entry: the copy grows but stays correct.
pub const MAX_DAMAGE_RECTS: usize = 128;

#[derive(Copy, Clone)]
pub struct DamageList {
    rects: [Rect; MAX_DAMAGE_RECTS],
    len: usize,
}

impl DamageList {
    pub const fn new() -> Self {
        Self {
            rects: [Rect::new(0, 0, 0, 0); MAX_DAMAGE_RECTS],
            len: 0,
        }
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_slice(&self) -> &[Rect] {
        &self.rects[..self.len]
    }

    pub fn push(&mut self, rect: Rect) {
        if rect.w == 0 || rect.h == 0 {
            return;
        }
        if self.len < MAX_DAMAGE_RECTS {
            self.rects[self.len] = rect;
            self.len += 1;
        } else {
            let last = &mut self.rects[MAX_DAMAGE_RECTS - 1];
            *last = last.union(&rect);
        }
    }

    /// Push `rect` clipped to `screen`, if it intersects at all.
    pub fn push_clipped(&mut self, rect: Rect, screen: Rect) {
        if let Some(visible) = rect.intersection(&screen) {
            self.push(visible);
        }
    }
}

/// ARGB8888 Pixel Surface (Off-Screen Framebuffer or Mapped Display)
pub struct Surface {
    pub width: usize,
    pub height: usize,
    pub stride: usize, // Pixels per horizontal scanline
    pub pixels: *mut u32,
    memory: SurfaceMemory,
    pub byte_size: usize,
}

/// Where a surface's pixels come from. Only buffers that may be handed to a
/// device need physically contiguous frames; CPU-only surfaces can live in the
/// general kernel heap.
#[derive(Copy, Clone, PartialEq, Eq)]
enum SurfaceMemory {
    /// Wraps memory owned by someone else (for example the linear framebuffer).
    Unowned,
    /// Physically contiguous PMM frames, identity mapped.
    Frames,
    /// General kernel heap allocation.
    Heap,
}

const HEAP_ALIGN: usize = 16;
/// Largest window surface placed on the general heap. Bigger surfaces stay on
/// the frame allocator so one large window cannot exhaust the kernel heap.
const WINDOW_HEAP_LIMIT: usize = 2 * 1024 * 1024;
/// Free heap kept available for the rest of the kernel after a surface alloc.
const HEAP_HEADROOM: usize = 1024 * 1024;

fn heap_alloc_zeroed(byte_size: usize) -> Option<*mut u32> {
    let (allocated, total) = crate::mm::heap::get_status();
    if total == 0 || byte_size.saturating_add(HEAP_HEADROOM) > total.saturating_sub(allocated) {
        return None;
    }
    let layout = core::alloc::Layout::from_size_align(byte_size, HEAP_ALIGN).ok()?;
    let ptr = unsafe { alloc::alloc::alloc_zeroed(layout) };
    (!ptr.is_null()).then(|| ptr.cast())
}

unsafe impl Send for Surface {}
unsafe impl Sync for Surface {}

pub const MAX_SURFACE_DIM: usize = 8192;
pub const MAX_SURFACE_BYTES: usize = 160 * 1024 * 1024;

impl Surface {
    fn checked_bytes(width: usize, height: usize) -> Option<usize> {
        if width == 0 || height == 0 || width > MAX_SURFACE_DIM || height > MAX_SURFACE_DIM {
            return None;
        }
        let byte_size = width
            .checked_mul(height)?
            .checked_mul(core::mem::size_of::<u32>())?;
        (byte_size <= MAX_SURFACE_BYTES).then_some(byte_size)
    }

    /// Allocate a new offscreen surface using coherent physical memory
    pub fn new(width: usize, height: usize) -> Option<Self> {
        let byte_size = Self::checked_bytes(width, height)?;
        let (ptr, _) = unsafe { alloc_coherent(byte_size)? };

        Some(Self {
            width,
            height,
            stride: width,
            pixels: ptr as *mut u32,
            memory: SurfaceMemory::Frames,
            byte_size,
        })
    }

    /// Allocate a window surface. Window pixels are only ever touched by the
    /// CPU today (the display path copies them), so small surfaces come from
    /// the general heap and fall back to the frame allocator when the heap is
    /// tight or the surface is large.
    pub fn new_window(width: usize, height: usize) -> Option<Self> {
        let byte_size = Self::checked_bytes(width, height)?;
        if byte_size <= WINDOW_HEAP_LIMIT {
            if let Some(pixels) = heap_alloc_zeroed(byte_size) {
                return Some(Self {
                    width,
                    height,
                    stride: width,
                    pixels,
                    memory: SurfaceMemory::Heap,
                    byte_size,
                });
            }
        }
        Self::new(width, height)
    }

    /// Wrap an existing unowned memory region (e.g., hardware linear framebuffer)
    pub const fn from_raw(width: usize, height: usize, stride: usize, pixels: *mut u32) -> Self {
        Self {
            width,
            height,
            stride,
            pixels,
            memory: SurfaceMemory::Unowned,
            byte_size: 0,
        }
    }

    /// Empty uninitialized surface handle
    pub const fn empty() -> Self {
        Self {
            width: 0,
            height: 0,
            stride: 0,
            pixels: core::ptr::null_mut(),
            memory: SurfaceMemory::Unowned,
            byte_size: 0,
        }
    }

    /// Deallocate physical memory if this surface owns its buffer
    pub fn destroy(&mut self) {
        if self.pixels.is_null() || self.byte_size == 0 {
            return;
        }
        match self.memory {
            SurfaceMemory::Frames => unsafe {
                free_coherent(self.pixels as *mut u8, self.byte_size);
            },
            SurfaceMemory::Heap => {
                if let Ok(layout) =
                    core::alloc::Layout::from_size_align(self.byte_size, HEAP_ALIGN)
                {
                    unsafe { alloc::alloc::dealloc(self.pixels.cast(), layout) };
                }
            }
            SurfaceMemory::Unowned => return,
        }
        self.pixels = core::ptr::null_mut();
        self.memory = SurfaceMemory::Unowned;
        self.byte_size = 0;
        self.width = 0;
        self.height = 0;
        self.stride = 0;
    }

    #[inline(always)]
    pub fn is_valid(&self) -> bool {
        !self.pixels.is_null()
            && self.width > 0
            && self.height > 0
            && self.stride >= self.width
            && self.stride.checked_mul(self.height).is_some()
    }

    /// Clear entire surface with a solid color
    pub fn clear(&mut self, color: u32) {
        if !self.is_valid() {
            return;
        }
        unsafe {
            for py in 0..self.height {
                let row = self.pixels.add(py * self.stride);
                for px in 0..self.width {
                    *row.add(px) = color;
                }
            }
        }
    }

    /// Read pixel at coordinate (x, y)
    #[inline(always)]
    pub fn get_pixel(&self, x: usize, y: usize) -> u32 {
        if x < self.width && y < self.height && !self.pixels.is_null() {
            unsafe { *self.pixels.add(y * self.stride + x) }
        } else {
            0
        }
    }

    /// Set pixel at coordinate (x, y) with boundary checking
    #[inline(always)]
    pub fn set_pixel(&mut self, x: usize, y: usize, color: u32) {
        if x < self.width && y < self.height && !self.pixels.is_null() {
            unsafe {
                *self.pixels.add(y * self.stride + x) = color;
            }
        }
    }

    /// Blend pixel at coordinate (x, y) using SourceOver alpha blending
    #[inline(always)]
    pub fn blend_pixel(&mut self, x: usize, y: usize, color: u32) {
        if x < self.width && y < self.height && !self.pixels.is_null() {
            unsafe {
                let offset = y * self.stride + x;
                let dst = *self.pixels.add(offset);
                *self.pixels.add(offset) = super::blend::blend_pixels(color, dst);
            }
        }
    }

    /// Blend antialiased mask/image coverage even when translucent surfaces
    /// are disabled by the software-rendering fallback.
    #[inline(always)]
    pub fn blend_pixel_coverage(&mut self, x: usize, y: usize, color: u32) {
        if x < self.width && y < self.height && !self.pixels.is_null() {
            unsafe {
                let offset = y * self.stride + x;
                let dst = *self.pixels.add(offset);
                *self.pixels.add(offset) = super::blend::blend_pixels_coverage(color, dst);
            }
        }
    }

    /// Fill a rectangle with a solid color, clipped to surface boundaries
    pub fn fill_rect(&mut self, rect: Rect, color: u32) {
        if !self.is_valid() || rect.w == 0 || rect.h == 0 {
            return;
        }

        let x1 = rect.x.max(0) as usize;
        let y1 = rect.y.max(0) as usize;
        let x2 = (rect.right().max(0) as usize).min(self.width);
        let y2 = (rect.bottom().max(0) as usize).min(self.height);

        if x1 >= x2 || y1 >= y2 {
            return;
        }

        let fill_w = x2 - x1;
        unsafe {
            for py in y1..y2 {
                let row_ptr = self.pixels.add(py * self.stride + x1);
                for px in 0..fill_w {
                    *row_ptr.add(px) = color;
                }
            }
        }
    }

    /// Draw a line using Bresenham's algorithm
    pub fn draw_line(&mut self, mut x0: i32, mut y0: i32, x1: i32, y1: i32, color: u32) {
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;

        loop {
            if x0 >= 0 && (x0 as usize) < self.width && y0 >= 0 && (y0 as usize) < self.height {
                self.set_pixel(x0 as usize, y0 as usize, color);
            }
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }

    pub fn draw_text(
        &mut self,
        x: usize,
        y: usize,
        text: &str,
        fg: u32,
        bg: u32,
        transparent: bool,
    ) {
        self.draw_text_styled(
            x,
            y,
            text,
            fg,
            bg,
            transparent,
            self.width,
            crate::drivers::font::FontWeight::Regular,
        );
    }

    pub fn draw_text_bold(
        &mut self,
        x: usize,
        y: usize,
        text: &str,
        fg: u32,
        bg: u32,
        transparent: bool,
    ) {
        self.draw_text_styled(
            x,
            y,
            text,
            fg,
            bg,
            transparent,
            self.width,
            crate::drivers::font::FontWeight::Bold,
        );
    }

    pub fn draw_text_styled(
        &mut self,
        x: usize,
        y: usize,
        text: &str,
        fg: u32,
        bg: u32,
        transparent: bool,
        right: usize,
        weight: crate::drivers::font::FontWeight,
    ) {
        use crate::drivers::font::{
            self,
            inter::{Glyph, SUBPIXELS},
        };
        let right = right.min(self.width);
        if !self.is_valid() || x >= right || y >= self.height {
            return;
        }
        let face = font::desktop_face(weight);
        let height = if face.is_some() {
            font::DESKTOP_HEIGHT
        } else {
            font::FONT_HEIGHT
        };
        if !transparent {
            let width = font::text_width(text, weight).min(right - x);
            self.fill_rect(Rect::new(x as i32, y as i32, width, height), bg);
        }
        let mut pen = x * SUBPIXELS;
        for c in text.chars().take_while(|&c| c != '\0' && c != '\n') {
            let byte = u8::try_from(u32::from(c)).unwrap_or(b'?');
            if let Some(face) = face {
                let glyph = face.glyph(byte);
                if pen + glyph.advance > right * SUBPIXELS {
                    break;
                }
                let left = ((pen + SUBPIXELS / 2) / SUBPIXELS) as isize;
                for (row, coverage) in glyph.coverage.iter().take(self.height - y).enumerate() {
                    let row_ptr = unsafe { self.pixels.add((y + row) * self.stride) };
                    for (column, &alpha) in coverage.iter().enumerate() {
                        let px = left + Glyph::x_offset(column);
                        if alpha == 0 || px < x as isize || px >= right as isize {
                            continue;
                        }
                        let dst = unsafe { row_ptr.add(px as usize) };
                        unsafe { *dst = font::blend_alpha(fg, *dst, alpha) };
                    }
                }
                pen += glyph.advance;
            } else {
                let left = pen / SUBPIXELS;
                if left + font::FONT_WIDTH > right {
                    break;
                }
                for row in 0..font::FONT_HEIGHT.min(self.height - y) {
                    let row_ptr = unsafe { self.pixels.add((y + row) * self.stride) };
                    for column in 0..font::FONT_WIDTH {
                        let alpha = font::get_glyph_alpha(byte, row, column, weight);
                        if alpha == 0 {
                            continue;
                        }
                        let dst = unsafe { row_ptr.add(left + column) };
                        unsafe { *dst = font::blend_alpha(fg, *dst, alpha) };
                    }
                }
                pen += font::FONT_WIDTH * SUBPIXELS;
            }
        }
    }

    /// Fast SourceOver blit onto an opaque destination (e.g. compositor back buffer).
    /// Skips destination-alpha math and avoids per-pixel function-call overhead.
    pub fn blit_over_opaque(&mut self, src: &Surface, src_rect: Rect, dst_x: i32, dst_y: i32) {
        if !self.is_valid() || !src.is_valid() || src_rect.w == 0 || src_rect.h == 0 {
            return;
        }
        let s_x = src_rect.x.max(0) as usize;
        let s_y = src_rect.y.max(0) as usize;
        let s_r = (src_rect.right().max(0) as usize).min(src.width);
        let s_b = (src_rect.bottom().max(0) as usize).min(src.height);
        if s_x >= s_r || s_y >= s_b {
            return;
        }
        let copy_w = s_r - s_x;
        let copy_h = s_b - s_y;
        let d_x1 = dst_x.max(0) as usize;
        let d_y1 = dst_y.max(0) as usize;
        let d_x2 = ((dst_x + copy_w as i32).max(0) as usize).min(self.width);
        let d_y2 = ((dst_y + copy_h as i32).max(0) as usize).min(self.height);
        if d_x1 >= d_x2 || d_y1 >= d_y2 {
            return;
        }
        let actual_w = d_x2 - d_x1;
        let actual_h = d_y2 - d_y1;
        let src_start_x = if dst_x < 0 { s_x + (-dst_x as usize) } else { s_x };
        let src_start_y = if dst_y < 0 { s_y + (-dst_y as usize) } else { s_y };
        unsafe {
            for row in 0..actual_h {
                let s_ptr = src.pixels.add((src_start_y + row) * src.stride + src_start_x);
                let d_ptr = self.pixels.add((d_y1 + row) * self.stride + d_x1);
                for col in 0..actual_w {
                    let s_px = *s_ptr.add(col);
                    let a_hi = s_px & 0xFF00_0000;
                    if a_hi == 0 {
                        continue;
                    }
                    if a_hi == 0xFF00_0000 {
                        *d_ptr.add(col) = s_px;
                        continue;
                    }
                    let a = s_px >> 24;
                    let inv = 256 - a;
                    let d_px = *d_ptr.add(col);
                    let rb = (((s_px & 0x00FF_00FF) * a + (d_px & 0x00FF_00FF) * inv) >> 8)
                        & 0x00FF_00FF;
                    let g = (((s_px & 0x0000_FF00) * a + (d_px & 0x0000_FF00) * inv) >> 8)
                        & 0x0000_FF00;
                    *d_ptr.add(col) = 0xFF00_0000 | rb | g;
                }
            }
        }
    }

    /// Blit a region, with optional alpha blending.
    pub fn blit(&mut self, src: &Surface, src_rect: Rect, dst_x: i32, dst_y: i32, alpha: bool) {
        if !self.is_valid() || !src.is_valid() || src_rect.w == 0 || src_rect.h == 0 {
            return;
        }

        // Clamp src_rect inside source surface bounds
        let s_x = src_rect.x.max(0) as usize;
        let s_y = src_rect.y.max(0) as usize;
        let s_r = (src_rect.right().max(0) as usize).min(src.width);
        let s_b = (src_rect.bottom().max(0) as usize).min(src.height);

        if s_x >= s_r || s_y >= s_b {
            return;
        }

        let copy_w = s_r - s_x;
        let copy_h = s_b - s_y;

        // Clip destination coordinates
        let d_x1 = dst_x.max(0) as usize;
        let d_y1 = dst_y.max(0) as usize;
        let d_x2 = ((dst_x + copy_w as i32).max(0) as usize).min(self.width);
        let d_y2 = ((dst_y + copy_h as i32).max(0) as usize).min(self.height);

        if d_x1 >= d_x2 || d_y1 >= d_y2 {
            return;
        }

        let actual_w = d_x2 - d_x1;
        let actual_h = d_y2 - d_y1;

        let src_start_x = if dst_x < 0 {
            s_x + (-dst_x as usize)
        } else {
            s_x
        };
        let src_start_y = if dst_y < 0 {
            s_y + (-dst_y as usize)
        } else {
            s_y
        };

        unsafe {
            for row in 0..actual_h {
                let src_row = (src_start_y + row) * src.stride + src_start_x;
                let dst_row = (d_y1 + row) * self.stride + d_x1;

                if alpha {
                    let s_ptr = src.pixels.add(src_row);
                    let d_ptr = self.pixels.add(dst_row);
                    for col in 0..actual_w {
                        let s_px = *s_ptr.add(col);
                        let a = (s_px >> 24) & 0xFF;
                        if a == 0 {
                            continue;
                        }
                        if a == 255 {
                            *d_ptr.add(col) = s_px;
                            continue;
                        }
                        let d_px = *d_ptr.add(col);
                        let inv = 256 - a;
                        let rb = (((s_px & 0x00FF_00FF) * a + (d_px & 0x00FF_00FF) * inv) >> 8)
                            & 0x00FF_00FF;
                        let g = (((s_px & 0x0000_FF00) * a + (d_px & 0x0000_FF00) * inv) >> 8)
                            & 0x0000_FF00;
                        let dst_a = (d_px >> 24) & 0xFF;
                        let out_a = (a + ((dst_a * inv) >> 8)).min(255);
                        *d_ptr.add(col) = (out_a << 24) | rb | g;
                    }
                } else {
                    core::ptr::copy_nonoverlapping(
                        src.pixels.add(src_row),
                        self.pixels.add(dst_row),
                        actual_w,
                    );
                }
            }
        }
    }
}
