//! Window Management, Frame Decoration, and Hit-Testing Engine.
//!
//! Handles window lifecycle, Z-ordering, window drag/move/resize,
//! titlebar gradients, window control buttons, and client surface rendering.

use super::blend::{frost_backdrop, render_drop_shadow, scale_alpha};
use super::surface::{Rect, Surface};

pub const MAX_WINDOWS: usize = 16;
pub const TITLEBAR_HEIGHT: usize = 36;
pub const BORDER_WIDTH: usize = 1;
pub const SHADOW_MARGIN: usize = 22;

// Modern PurpleOS Dark Desktop Theme Palette
pub const COLOR_TITLE_ACTIVE_TOP: u32 = 0xFF5D289D;
pub const COLOR_TITLE_ACTIVE_BOT: u32 = 0xFF351259;
pub const COLOR_TITLE_INACTIVE_TOP: u32 = 0xFF332E3F;
pub const COLOR_TITLE_INACTIVE_BOT: u32 = 0xFF1D1926;

pub const COLOR_BORDER_ACTIVE: u32 = 0xFF9B6BDB;
pub const COLOR_BORDER_INACTIVE: u32 = 0xFF51445E;

pub const COLOR_CLIENT_BG: u32 = 0xFF100B18;
pub const COLOR_TEXT_WHITE: u32 = 0xFFFFFFFF;
pub const COLOR_TEXT_MUTED: u32 = 0xFFB3A7C7;

pub const COLOR_BTN_CLOSE: u32 = 0xFFFF5F57;
pub const COLOR_BTN_MIN: u32 = 0xFFFEBC2E;
pub const COLOR_BTN_MAX: u32 = 0xFF28C840;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ResizeEdge {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum WindowHitArea {
    None,
    Titlebar,
    CloseButton,
    MinimizeButton,
    MaximizeButton,
    Client(usize, usize),
    ResizeBorder(ResizeEdge),
}

const RESIZE_GRAB: i32 = 10;
pub const MIN_CLIENT_WIDTH: usize = 160;
pub const MIN_CLIENT_HEIGHT: usize = 96;

const CONTROL_DIAMETER: usize = 14;
const CONTROL_GAP: i32 = 6;
const CONTROL_INSET: i32 = 10;
const CONTROLS: [(WindowHitArea, u32); 3] = [
    (WindowHitArea::CloseButton, COLOR_BTN_CLOSE),
    (WindowHitArea::MaximizeButton, COLOR_BTN_MAX),
    (WindowHitArea::MinimizeButton, COLOR_BTN_MIN),
];

fn draw_control(
    target: &mut Surface,
    bounds: Rect,
    color: u32,
    kind: WindowHitArea,
    focused: bool,
) {
    const SAMPLES: i32 = 4;
    let radius = CONTROL_DIAMETER as i32 * SAMPLES;
    for y in 0..CONTROL_DIAMETER as i32 {
        for x in 0..CONTROL_DIAMETER as i32 {
            let (px, py) = (bounds.x + x, bounds.y + y);
            if px < 0 || py < 0 {
                continue;
            }
            let mut hits = 0;
            for sub_y in 0..SAMPLES {
                for sub_x in 0..SAMPLES {
                    let dx = 2 * (x * SAMPLES + sub_x) + 1 - radius;
                    let dy = 2 * (y * SAMPLES + sub_y) + 1 - radius;
                    hits += i32::from(dx * dx + dy * dy <= radius * radius);
                }
            }
            if hits > 0 {
                let c = if focused {
                    color
                } else {
                    0x55B8ACC8
                };
                target.blend_pixel(
                    px as usize,
                    py as usize,
                    scale_alpha(c, (hits * 255 / (SAMPLES * SAMPLES)) as u8),
                );
            }
        }
    }
    if focused {
        let cx = (bounds.x + 7).max(0) as usize;
        let cy = (bounds.y + 7).max(0) as usize;
        let glyph_col = 0xAA240B14u32;
        match kind {
            WindowHitArea::CloseButton => {
                for d in -2i32..=2 {
                    target.blend_pixel(
                        (cx as i32 + d) as usize,
                        (cy as i32 + d) as usize,
                        glyph_col,
                    );
                    target.blend_pixel(
                        (cx as i32 + d) as usize,
                        (cy as i32 - d) as usize,
                        glyph_col,
                    );
                }
            }
            WindowHitArea::MaximizeButton => {
                for d in -2i32..=2 {
                    target.blend_pixel((cx as i32 + d) as usize, cy, glyph_col);
                    target.blend_pixel(cx, (cy as i32 + d) as usize, glyph_col);
                }
            }
            WindowHitArea::MinimizeButton => {
                for d in -2i32..=2 {
                    target.blend_pixel((cx as i32 + d) as usize, cy, glyph_col);
                }
            }
            _ => {}
        }
    }
}

pub struct Window {
    pub id: usize,
    pub title: [u8; 64],
    pub title_len: usize,
    pub x: i32,
    pub y: i32,
    pub client_w: usize,
    pub client_h: usize,
    pub z_order: usize,
    pub is_focused: bool,
    pub is_minimized: bool,
    pub is_maximized: bool,
    pub snap_state: u8,
    /// Native clients can opt into backdrop blur and per-pixel alpha.
    pub is_glass: bool,
    /// Client draws its own titlebar and window controls.
    pub is_csd: bool,
    pub is_visible: bool,
    pub anim_step: u8,
    pub anim_dx: i32,
    pub anim_dy: i32,
    pub focus_pulse: u8,
    pub minimizing: bool,
    pub surface: Surface,
    pub(crate) owner: Option<u32>,
    pub(crate) app_id: Option<crate::kernel::app_runtime::AppId>,
    pub(crate) events: super::client::ClientEvents,

    // Saved geometry for maximize toggle
    pub prev_x: i32,
    pub prev_y: i32,
    pub prev_w: usize,
    pub prev_h: usize,
}

impl Window {
    pub fn new(
        id: usize,
        title: &str,
        x: i32,
        y: i32,
        client_w: usize,
        client_h: usize,
    ) -> Option<Self> {
        let mut surface = Surface::new_window(client_w, client_h)?;
        surface.clear(COLOR_CLIENT_BG);

        let mut win = Self {
            id,
            title: [0; 64],
            title_len: 0,
            x,
            y,
            client_w,
            client_h,
            z_order: 0,
            is_focused: true,
            is_minimized: false,
            is_maximized: false,
            snap_state: 0,
            is_glass: false,
            is_csd: false,
            is_visible: true,
            anim_step: 0,
            anim_dx: 0,
            anim_dy: 36,
            focus_pulse: 6,
            minimizing: false,
            surface,
            owner: None,
            app_id: None,
            events: super::client::ClientEvents::new(),
            prev_x: x,
            prev_y: y,
            prev_w: client_w,
            prev_h: client_h,
        };

        win.set_title(title);
        Some(win)
    }

    pub fn destroy(&mut self) {
        self.surface.destroy();
        self.is_visible = false;
    }

    /// Replace the backing surface while retaining the overlapping client pixels.
    pub fn resize_surface(&mut self, width: usize, height: usize) -> bool {
        if width == 0 || height == 0 {
            return false;
        }
        if width == self.client_w && height == self.client_h {
            return true;
        }
        let Some(mut surface) = Surface::new_window(width, height) else {
            return false;
        };
        surface.clear(if self.is_glass { 0 } else { COLOR_CLIENT_BG });
        surface.blit(
            &self.surface,
            Rect::new(0, 0, width.min(self.client_w), height.min(self.client_h)),
            0,
            0,
            false,
        );
        self.surface.destroy();
        self.surface = surface;
        self.client_w = width;
        self.client_h = height;
        true
    }

    pub fn set_title(&mut self, title: &str) {
        let bytes = title.as_bytes();
        let len = bytes.len().min(63);
        self.title[..len].copy_from_slice(&bytes[..len]);
        self.title_len = len;
    }

    pub fn title_str(&self) -> &str {
        core::str::from_utf8(&self.title[..self.title_len]).unwrap_or("Window")
    }

    #[inline(always)]
    pub fn titlebar_height(&self) -> usize {
        if self.is_csd {
            0
        } else {
            TITLEBAR_HEIGHT
        }
    }

    #[inline(always)]
    pub fn total_w(&self) -> usize {
        self.client_w + (BORDER_WIDTH * 2)
    }

    #[inline(always)]
    pub fn total_h(&self) -> usize {
        self.client_h + self.titlebar_height() + (BORDER_WIDTH * 2)
    }

    pub fn total_rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.total_w(), self.total_h())
    }

    pub fn client_rect(&self) -> Rect {
        Rect::new(
            self.x + BORDER_WIDTH as i32,
            self.y + (self.titlebar_height() + BORDER_WIDTH) as i32,
            self.client_w,
            self.client_h,
        )
    }

    /// Total rect including the animation offset: what the user actually sees.
    pub fn animated_total_rect(&self) -> Rect {
        let mut rect = self.total_rect();
        rect.x += self.anim_x_offset();
        rect.y += self.anim_y_offset();
        rect
    }

    pub fn animated_client_rect(&self) -> Rect {
        let mut rect = self.client_rect();
        rect.x += self.anim_x_offset();
        rect.y += self.anim_y_offset();
        rect
    }

    /// Full invalidation rectangle including outer drop shadows
    pub fn damage_rect(&self) -> Rect {
        let m = SHADOW_MARGIN as i32;
        Rect::new(
            self.x - m,
            self.y - m,
            self.total_w() + (SHADOW_MARGIN * 2),
            self.total_h() + (SHADOW_MARGIN * 2),
        )
    }

    fn control_bounds(&self, index: usize) -> Rect {
        let stride = CONTROL_DIAMETER as i32 + CONTROL_GAP;
        Rect::new(
            self.total_rect().right()
                - CONTROL_INSET
                - CONTROL_DIAMETER as i32
                - index as i32 * stride,
            self.y + BORDER_WIDTH as i32 + (TITLEBAR_HEIGHT - CONTROL_DIAMETER) as i32 / 2,
            CONTROL_DIAMETER,
            CONTROL_DIAMETER,
        )
    }

    /// Determine which part of the window was clicked or grabbed for resizing.
    pub fn hit_test(&self, mx: i32, my: i32) -> WindowHitArea {
        if !self.is_visible || self.is_minimized {
            return WindowHitArea::None;
        }
        let total = self.animated_total_rect();
        if !total.contains(mx, my) {
            return WindowHitArea::None;
        }
        let (dx, dy) = (self.anim_x_offset(), self.anim_y_offset());

        let left = mx - total.x < RESIZE_GRAB;
        let right = total.right() - mx <= RESIZE_GRAB;
        let top = my - total.y < RESIZE_GRAB;
        let bottom = total.bottom() - my <= RESIZE_GRAB;
        if top && left {
            return WindowHitArea::ResizeBorder(ResizeEdge::NorthWest);
        }
        if top && right {
            return WindowHitArea::ResizeBorder(ResizeEdge::NorthEast);
        }
        if bottom && left {
            return WindowHitArea::ResizeBorder(ResizeEdge::SouthWest);
        }
        if bottom && right {
            return WindowHitArea::ResizeBorder(ResizeEdge::SouthEast);
        }
        if left {
            return WindowHitArea::ResizeBorder(ResizeEdge::West);
        }
        if right {
            return WindowHitArea::ResizeBorder(ResizeEdge::East);
        }
        if top {
            return WindowHitArea::ResizeBorder(ResizeEdge::North);
        }
        if bottom {
            return WindowHitArea::ResizeBorder(ResizeEdge::South);
        }

        let title_bottom = self.y + dy + (self.titlebar_height() + BORDER_WIDTH) as i32;
        if !self.is_csd && my < title_bottom {
            for (index, (action, _)) in CONTROLS.iter().enumerate() {
                let bounds = self.control_bounds(index);
                let bounds = Rect::new(bounds.x + dx, bounds.y + dy, bounds.w, bounds.h);
                if bounds.contains(mx, my) {
                    let dx = 2 * (mx - bounds.x) + 1 - CONTROL_DIAMETER as i32;
                    let dy = 2 * (my - bounds.y) + 1 - CONTROL_DIAMETER as i32;
                    if dx * dx + dy * dy <= (CONTROL_DIAMETER * CONTROL_DIAMETER) as i32 {
                        return *action;
                    }
                }
            }
            return WindowHitArea::Titlebar;
        }

        let client = self.animated_client_rect();
        if client.contains(mx, my) {
            let cx = (mx - client.x) as usize;
            let cy = (my - client.y) as usize;
            // CSD windows draw their own chrome (render_decorations returns
            // before the titlebar and controls), so nothing here may steal
            // clicks from the client surface.
            return WindowHitArea::Client(cx, cy);
        }
        WindowHitArea::None
    }

    /// Cubic-bezier ease-out curve (q8: 256 -> 0 over 8 frames).
    #[inline]
    #[allow(dead_code)]
    fn ease_out_q8(step: u8) -> i32 {
        const EASE_OUT_Q8: [i32; 9] = [256, 176, 114, 70, 38, 18, 7, 2, 0];
        EASE_OUT_Q8[step.min(8) as usize]
    }

    /// Trigger a smooth geometry glide from `(from_x, from_y)` to `(self.x, self.y)`.
    pub fn trigger_glide(&mut self, from_x: i32, from_y: i32) {
        self.anim_dx = (from_x - self.x).clamp(-480, 480);
        self.anim_dy = (from_y - self.y).clamp(-360, 360);
        self.anim_step = 0;
    }

    /// Smoothly interpolate X offset using a liquid elastic settle curve
    /// (slight overshoot before settling, matching `anim_y_offset`).
    #[inline]
    pub fn anim_x_offset(&self) -> i32 {
        const LIQUID_X_Q8: [i32; 9] = [256, 148, 72, 22, -16, -24, -12, -3, 0];
        let step = self.anim_step.min(8) as usize;
        (self.anim_dx * LIQUID_X_Q8[step]) / 256
    }

    /// Smoothly interpolate Y offset: full-liquid elastic spring on both ends.
    /// Minimizing anticipates upward then accelerates into the dock; opening
    /// and restoring bloom past target with crisp elastic overshoot and settle.
    #[inline]
    pub fn anim_y_offset(&self) -> i32 {
        let step = self.anim_step.min(8) as usize;
        if self.minimizing {
            const DROP_Q8: [i32; 9] = [0, -24, -6, 52, 128, 204, 262, 282, 256];
            (self.anim_dy * DROP_Q8[step]) / 256
        } else {
            const RISE_Q8: [i32; 9] = [256, 148, 72, 22, -16, -24, -12, -3, 0];
            (self.anim_dy * RISE_Q8[step]) / 256
        }
    }

    /// Render window drop shadow, borders, titlebar, and control buttons
    pub fn render_decorations(&self, dst: &mut Surface) {
        if !self.is_visible || self.is_minimized || !dst.is_valid() {
            return;
        }

        let dx = self.anim_x_offset();
        let dy = self.anim_y_offset();
        let mut tot = self.total_rect();
        tot.x += dx;
        if self.anim_step < 8 && !self.minimizing {
            let energy = (8 - self.anim_step) as u8;
            let rim = scale_alpha(0xFFC084FC, energy.saturating_mul(22));
            super::desktop::render_rounded_glass_rect(
                dst,
                tot.x - 1,
                tot.y + dy - 1,
                tot.w + 2,
                tot.h + 2,
                13,
                0x00000000,
                rim,
            );
        }
        tot.y += dy;

        // 1. Soft Alpha Drop Shadow (+ subtle Aero/Hyprland focus pulse halo)
        render_drop_shadow(dst, tot, SHADOW_MARGIN);
        // Subtle liquid glass top specular sheen on the focused window.
        if self.is_focused && tot.w > 24 {
            let sheen_w = (tot.w / 2).max(24);
            let sheen_x = tot.x + ((tot.w - sheen_w) / 2) as i32;
            dst.fill_rect(Rect::new(sheen_x, tot.y, sheen_w, 1), 0x55FFFFFF);
        }
        if self.is_focused && self.focus_pulse > 0 {
            let glow = scale_alpha(
                crate::kernel::preferences::desktop_accent(),
                self.focus_pulse * 22,
            );
            let ring = Rect::new(tot.x - 1, tot.y - 1, tot.w + 2, tot.h + 2);
            dst.fill_rect(Rect::new(ring.x, ring.y, ring.w, 1), glow);
            dst.fill_rect(Rect::new(ring.x, ring.bottom() - 1, ring.w, 1), glow);
            dst.fill_rect(Rect::new(ring.x, ring.y, 1, ring.h), glow);
            dst.fill_rect(Rect::new(ring.right() - 1, ring.y, 1, ring.h), glow);
        }

        // 2. Modern Translucent Hairline Glass Frame (no clunky opaque borders)
        let light = crate::kernel::preferences::desktop_light_theme();
        let minimal = crate::kernel::preferences::desktop_minimal_theme();
        let accent = crate::kernel::preferences::desktop_accent();
        let rim_color = if self.is_focused {
            scale_alpha(super::blend::interpolate_color(accent, 0xFFFFFFFF, 1, 2), 165)
        } else if light {
            0x668C7FA6
        } else if minimal {
            0x55484452
        } else {
            0x44B8A8D8
        };
        // Alpha-blended 1px hairline border around the window perimeter.
        for x in tot.x.max(0)..tot.right().min(dst.width as i32) {
            let ux = x as usize;
            if tot.y >= 0 && (tot.y as usize) < dst.height {
                dst.blend_pixel(ux, tot.y as usize, rim_color);
            }
            let by = tot.bottom() - 1;
            if by >= 0 && (by as usize) < dst.height {
                dst.blend_pixel(ux, by as usize, scale_alpha(rim_color, 180));
            }
        }
        for y in (tot.y + 1).max(0)..(tot.bottom() - 1).min(dst.height as i32) {
            let uy = y as usize;
            if tot.x >= 0 && (tot.x as usize) < dst.width {
                dst.blend_pixel(tot.x as usize, uy, scale_alpha(rim_color, 190));
            }
            let rx = tot.right() - 1;
            if rx >= 0 && (rx as usize) < dst.width {
                dst.blend_pixel(rx as usize, uy, scale_alpha(rim_color, 190));
            }
        }

        if self.is_csd {
            return;
        }

        // 3. Sleek Liquid-Glass Titlebar (rounded top corners, soft vertical sheen, hairline divider)
        let title_rect = Rect::new(
            self.x + dx + BORDER_WIDTH as i32,
            self.y + dy + BORDER_WIDTH as i32,
            self.client_w,
            TITLEBAR_HEIGHT,
        );

        let tint = if light {
            if self.is_focused { 0xE8F4EFFB } else { 0xDCE8E2F0 }
        } else if minimal {
            if self.is_focused { 0xF014111A } else { 0xE60F0D14 }
        } else if self.is_focused {
            0xC81C142B
        } else {
            0xB814101E
        };
        frost_backdrop(dst, title_rect, 10);
        super::desktop::render_rounded_glass_rect(
            dst,
            title_rect.x,
            title_rect.y,
            title_rect.w,
            title_rect.h,
            8,
            tint,
            if self.is_focused { 0x38FFFFFF } else { 0x1EFFFFFF },
        );
        // Subtle top-half liquid glass luminance fade (modern frosted refraction, no Aero stripe).
        if !minimal && title_rect.w > 16 {
            let fade_rows = (title_rect.h / 2).min(16);
            for row in 0..fade_rows {
                let py = title_rect.y + row as i32;
                if py < 0 || (py as usize) >= dst.height {
                    continue;
                }
                let alpha = (((fade_rows - row) * if self.is_focused { 22 } else { 10 }) / fade_rows) as u8;
                if alpha == 0 {
                    continue;
                }
                let col = ((alpha as u32) << 24) | 0x00FF_FFFF;
                let x0 = (title_rect.x + 6).max(0) as usize;
                let x1 = (title_rect.right() - 6).min(dst.width as i32).max(0) as usize;
                for px in x0..x1 {
                    dst.blend_pixel(px, py as usize, col);
                }
            }
        }
        // Crisp 1px hairline divider between titlebar and client area.
        let div_y = title_rect.bottom() - 1;
        if div_y >= 0 && (div_y as usize) < dst.height {
            let x0 = title_rect.x.max(0) as usize;
            let x1 = title_rect.right().min(dst.width as i32).max(0) as usize;
            let div_col = if light { 0x26000000 } else { 0x22FFFFFF };
            for px in x0..x1 {
                dst.blend_pixel(px, div_y as usize, div_col);
            }
        }

        // 4. Titlebar Text
        let text_color = if self.is_focused {
            COLOR_TEXT_WHITE
        } else {
            COLOR_TEXT_MUTED
        };
        use crate::drivers::font::{self, FontWeight};
        let title_w = font::text_width(self.title_str(), FontWeight::Bold);
        let centered_x = title_rect.x + ((title_rect.w as i32 - title_w as i32) / 2);
        let min_x = title_rect.x + 14;
        let right_guard = self.control_bounds(CONTROLS.len() - 1).x - CONTROL_GAP - title_w as i32;
        let text_x = if centered_x >= min_x && centered_x <= right_guard {
            centered_x
        } else {
            min_x
        }
        .max(0) as usize;
        let text_y = (title_rect.y
            + (TITLEBAR_HEIGHT.saturating_sub(font::DESKTOP_HEIGHT) / 2) as i32)
            .max(0) as usize;
        let right = (self.control_bounds(CONTROLS.len() - 1).x - CONTROL_GAP).max(0) as usize;
        dst.draw_text_styled(
            text_x,
            text_y,
            self.title_str(),
            text_color,
            0,
            true,
            right,
            FontWeight::Bold,
        );

        for (index, (kind, color)) in CONTROLS.iter().enumerate() {
            let mut b = self.control_bounds(index);
            b.x += dx;
            b.y += dy;
            draw_control(dst, b, *color, *kind, self.is_focused);
        }
    }

    /// Blit window client area surface onto destination framebuffer
    pub fn render_content(&self, dst: &mut Surface) {
        if !self.is_visible || self.is_minimized || !dst.is_valid() || !self.surface.is_valid() {
            return;
        }

        let dst_x = self.x + self.anim_x_offset() + BORDER_WIDTH as i32;
        let dst_y = self.y + self.anim_y_offset() + (self.titlebar_height() + BORDER_WIDTH) as i32;
        let src_rect = Rect::new(0, 0, self.client_w, self.client_h);
        let glass = self.is_glass;
        if glass {
            let area = Rect::new(dst_x, dst_y, self.client_w, self.client_h);
            super::blend::frost_backdrop_tinted(dst, area, 0, 0x76130C1F);
            dst.blit_over_opaque(&self.surface, src_rect, dst_x, dst_y);
        } else {
            dst.blit(&self.surface, src_rect, dst_x, dst_y, false);
        }
    }
}
