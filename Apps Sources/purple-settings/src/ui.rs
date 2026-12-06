//! Purple Settings UI: 9 full categories, live blur controls, interactive widgets,
//! global search, and right-side macOS-style window controls.

use crate::abi::{set_glass, BTN_LEFT};
use crate::blur::{apply_night_light, blit_frosted_backdrop, draw_frosted_card, BlurEngine};
use crate::font;
use crate::gfx::{
    argb, draw_line_h, draw_line_v, draw_mac_window_buttons_right, fill_circle, fill_rounded_rect,
    fill_rounded_rect_vgrad, rgb, stroke_rounded_rect, with_alpha,
};
use crate::sys::SysTelemetry;

const TITLEBAR_H: i32 = 44;
const SIDEBAR_W: i32 = 196;
const STATUSBAR_H: i32 = 26;

const COL_TEXT: u32 = rgb(0xF5, 0xF3, 0xFF);
const COL_SUB: u32 = rgb(0xBD, 0xB2, 0xDE);
const COL_MUTED: u32 = rgb(0x88, 0x7D, 0xAE);
const COL_BORDER: u32 = argb(0x48, 0xA7, 0x8B, 0xFA);
const COL_CARD: u32 = argb(0xB8, 0x1D, 0x16, 0x33);
const COL_SURFACE: u32 = argb(0xD0, 0x2B, 0x22, 0x4A);

const ACCENTS: [u32; 5] = [
    rgb(0x93, 0x33, 0xEA), // Purple
    rgb(0x38, 0xBD, 0xF8), // Sky
    rgb(0x34, 0xD3, 0x99), // Emerald
    rgb(0xF4, 0x72, 0xB6), // Rose
    rgb(0xFB, 0xBF, 0x24), // Amber
];

#[derive(Clone, Copy)]
struct Category {
    name: &'static [u8],
    badge_col: u32,
}

const CATEGORIES: [Category; 9] = [
    Category { name: b"System & About", badge_col: rgb(0x93, 0x33, 0xEA) },
    Category { name: b"Appearance & Blur", badge_col: rgb(0xC0, 0x84, 0xFC) },
    Category { name: b"Display", badge_col: rgb(0x38, 0xBD, 0xF8) },
    Category { name: b"Account & Trust", badge_col: rgb(0x34, 0xD3, 0x99) },
    Category { name: b"Network", badge_col: rgb(0x60, 0xA5, 0xFA) },
    Category { name: b"Storage", badge_col: rgb(0xFB, 0xBF, 0x24) },
    Category { name: b"Apps", badge_col: rgb(0xA8, 0x55, 0xF7) },
    Category { name: b"Input", badge_col: rgb(0xF4, 0x72, 0xB6) },
    Category { name: b"Developer & ABI", badge_col: rgb(0xFB, 0x92, 0x3C) },
];

pub struct SettingsApp {
    pub handle: u64,
    pub width: i32,
    pub height: i32,
    pub should_exit: bool,
    pub dirty: bool,
    pub is_maximized: bool,
    pub is_minimized: bool,

    // Navigation & Search
    pub active_cat: usize,
    pub search_buf: [u8; 32],
    pub search_len: usize,
    pub search_focused: bool,

    // Appearance & Live Blur Settings
    pub theme_idx: u8,         // 0=Obsidian, 1=Amethyst, 2=Indigo, 3=Neon
    pub accent_idx: usize,     // 0..4
    pub live_aero: bool,       // 0x110C
    pub animate_blur: bool,    // Continuous animated aurora + blur
    pub blur_radius: i32,      // 0..24
    pub glass_opacity: i32,    // 45..100 (%)
    pub frosted_grain: bool,

    // Display
    pub ui_scale: u8,          // 0=100%, 1=125%, 2=150%
    pub night_light: i32,      // 0..100
    pub vsync_60: bool,

    // Account / Network / Storage / Input
    pub lock_timeout_min: i32, // 1..60
    pub wifi_on: bool,
    pub eth_on: bool,
    pub usb_tether: bool,
    pub key_repeat: i32,       // 1..10
    pub pointer_speed: i32,    // 1..10
    pub natural_scroll: bool,

    // Live Input Tester & Stress
    pub last_key: u8,
    pub last_wheel: i8,
    pub last_ptr_x: i32,
    pub last_ptr_y: i32,
    pub stress_runs: u32,
    pub tick: u32,

    // Pointer state
    pub hovered_win_btn: u8,
    pub prev_buttons: u32,
    pub dragging_slider: u8, // 0=none, 1..6 active slider id
    pub status_msg: [u8; 48],
    pub status_len: usize,

    pub telemetry: SysTelemetry,
}

impl SettingsApp {
    pub fn new(handle: u64, w: u32, h: u32) -> Self {
        let mut tel = SysTelemetry::new();
        tel.refresh_all();
        let mut app = Self {
            handle,
            width: w as i32,
            height: h as i32,
            should_exit: false,
            dirty: true,
            is_maximized: false,
            is_minimized: false,

            active_cat: 1, // Open directly on Appearance & Blur to showcase live blur!
            search_buf: [0; 32],
            search_len: 0,
            search_focused: false,

            theme_idx: 0,
            accent_idx: 0,
            live_aero: true,
            animate_blur: false,
            blur_radius: 12,
            glass_opacity: 86,
            frosted_grain: true,

            ui_scale: 0,
            night_light: 0,
            vsync_60: true,

            lock_timeout_min: 15,
            wifi_on: true,
            eth_on: false,
            usb_tether: true,
            key_repeat: 7,
            pointer_speed: 6,
            natural_scroll: false,

            last_key: 0,
            last_wheel: 0,
            last_ptr_x: 0,
            last_ptr_y: 0,
            stress_runs: 0,
            tick: 0,

            hovered_win_btn: 0,
            prev_buttons: 0,
            dragging_slider: 0,
            status_msg: [0; 48],
            status_len: 0,

            telemetry: tel,
        };
        app.set_status(b"Live Blur Engine active");
        app
    }

    pub fn set_status(&mut self, msg: &[u8]) {
        let n = msg.len().min(48);
        self.status_msg[..n].copy_from_slice(&msg[..n]);
        self.status_len = n;
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        self.width = w as i32;
        self.height = h as i32;
        self.is_maximized = self.width >= 1000;
        self.dirty = true;
    }

    pub fn handle_focus(&mut self, gained: bool) {
        if !gained {
            self.hovered_win_btn = 0;
            self.prev_buttons = 0;
            self.dragging_slider = 0;
            self.dirty = true;
        }
    }

    pub fn tick_idle(&mut self) {
        if self.animate_blur && !self.is_minimized {
            self.tick = self.tick.wrapping_add(1);
            self.dirty = true;
        }
    }

    #[inline]
    fn accent(&self) -> u32 {
        ACCENTS[self.accent_idx.min(ACCENTS.len() - 1)]
    }

    // ========================================================================
    // Input Handling
    // ========================================================================

    pub fn handle_key(&mut self, key: u8) {
        self.last_key = key;
        if self.search_focused {
            match key {
                0x1B => {
                    self.search_focused = false;
                    self.search_len = 0;
                }
                b'\r' | b'\n' => self.search_focused = false,
                0x08 | 0x7F => {
                    if self.search_len > 0 {
                        self.search_len -= 1;
                    }
                }
                b if (0x20..=0x7E).contains(&b) && self.search_len < 32 => {
                    self.search_buf[self.search_len] = b;
                    self.search_len += 1;
                    // Auto-jump to first matching category
                    for (i, cat) in CATEGORIES.iter().enumerate() {
                        if contains_ci(cat.name, &self.search_buf[..self.search_len]) {
                            self.active_cat = i;
                            break;
                        }
                    }
                }
                _ => {}
            }
            self.dirty = true;
            return;
        }

        match key {
            b'/' => {
                self.search_focused = true;
                self.dirty = true;
            }
            0x1B => self.should_exit = true,
            _ => {
                self.dirty = true;
            }
        }
    }

    pub fn handle_pointer(&mut self, x: i32, y: i32, buttons: u32, blur: &mut BlurEngine) {
        self.last_ptr_x = x;
        self.last_ptr_y = y;

        // Right-side macOS circular buttons
        let cls_cx = self.width - 20;
        let max_cx = self.width - 42;
        let min_cx = self.width - 64;
        let btn_cy = TITLEBAR_H / 2;

        let hover = if dist_sq(x, y, cls_cx, btn_cy) <= 100 {
            3
        } else if dist_sq(x, y, max_cx, btn_cy) <= 100 {
            2
        } else if dist_sq(x, y, min_cx, btn_cy) <= 100 {
            1
        } else {
            0
        };
        if hover != self.hovered_win_btn {
            self.hovered_win_btn = hover;
            self.dirty = true;
        }

        let left_held = (buttons & BTN_LEFT) != 0;
        let left_down = left_held && (self.prev_buttons & BTN_LEFT) == 0;
        let wheel = ((buttons >> 8) & 0xFF) as u8 as i8;
        self.prev_buttons = buttons;

        if wheel != 0 {
            self.last_wheel = wheel;
            self.dirty = true;
        }

        if !left_held {
            self.dragging_slider = 0;
        } else if self.dragging_slider != 0 {
            self.update_slider_drag(x);
            return;
        }

        if !left_down {
            return;
        }

        if hover == 3 {
            self.should_exit = true;
            return;
        }

        // Sidebar search box & category list
        if x < SIDEBAR_W && y >= TITLEBAR_H && y < self.height - STATUSBAR_H {
            if y >= TITLEBAR_H + 10 && y <= TITLEBAR_H + 38 {
                self.search_focused = true;
                self.dirty = true;
                return;
            }
            self.search_focused = false;
            let rel = y - (TITLEBAR_H + 50);
            if rel >= 0 {
                let idx = (rel / 36) as usize;
                if idx < CATEGORIES.len() {
                    self.active_cat = idx;
                    self.dirty = true;
                }
            }
            return;
        }

        self.search_focused = false;
        self.handle_page_click(x, y, blur);
    }

    fn slider_x(&self) -> (i32, i32) {
        let sx = SIDEBAR_W + 210;
        let sw = (self.width - sx - 44).max(100);
        (sx, sw)
    }

    fn update_slider_drag(&mut self, mx: i32) {
        let (sx, sw) = self.slider_x();
        let pct = (((mx - sx) * 100) / sw).clamp(0, 100);
        match self.dragging_slider {
            1 => self.blur_radius = (pct * 24) / 100,
            2 => self.glass_opacity = 45 + (pct * 55) / 100,
            3 => self.night_light = pct,
            4 => self.lock_timeout_min = 1 + (pct * 59) / 100,
            5 => self.key_repeat = 1 + (pct * 9) / 100,
            6 => self.pointer_speed = 1 + (pct * 9) / 100,
            _ => {}
        }
        self.dirty = true;
    }

    fn handle_page_click(&mut self, x: i32, y: i32, blur: &mut BlurEngine) {
        let cx = SIDEBAR_W + 20;
        let cw = (self.width - cx - 20).max(200);
        let top = TITLEBAR_H + 54;
        let (sx, sw) = self.slider_x();

        match self.active_cat {
            0 => {
                // Refresh Telemetry button
                if x >= cx + cw - 130 && x <= cx + cw - 12 && y >= TITLEBAR_H + 14 && y <= TITLEBAR_H + 40 {
                    self.telemetry.refresh_all();
                    self.set_status(b"Telemetry refreshed");
                    self.dirty = true;
                }
            }
            1 => {
                // Appearance & Blur
                // Theme presets row: y = top + 28..58
                if y >= top + 28 && y <= top + 58 {
                    let bw = ((cw - 36) / 4).max(60);
                    for i in 0..4 {
                        let bx = cx + 12 + (i as i32) * (bw + 4);
                        if x >= bx && x <= bx + bw {
                            self.theme_idx = i as u8;
                            self.set_status(b"Theme updated");
                            self.dirty = true;
                            return;
                        }
                    }
                }
                // Accent swatches: y = top + 72..94
                if y >= top + 72 && y <= top + 96 {
                    for i in 0..ACCENTS.len() {
                        let acx = cx + 140 + (i as i32) * 28;
                        if dist_sq(x, y, acx, top + 84) <= 144 {
                            self.accent_idx = i;
                            self.dirty = true;
                            return;
                        }
                    }
                }
                // Live Aero toggle: y = top + 112..140
                if y >= top + 112 && y <= top + 140 {
                    self.live_aero = !self.live_aero;
                    let _ = set_glass(self.handle, self.live_aero);
                    self.set_status(if self.live_aero { b"Live Aero enabled" } else { b"Live Aero disabled" });
                    self.dirty = true;
                    return;
                }
                // Animate Blur toggle: y = top + 148..176
                if y >= top + 148 && y <= top + 176 {
                    self.animate_blur = !self.animate_blur;
                    self.dirty = true;
                    return;
                }
                // Frosted Grain toggle: y = top + 184..212
                if y >= top + 184 && y <= top + 212 {
                    self.frosted_grain = !self.frosted_grain;
                    self.dirty = true;
                    return;
                }
                // Blur Radius slider: y = top + 224..252
                if y >= top + 224 && y <= top + 252 && x >= sx - 8 && x <= sx + sw + 8 {
                    self.dragging_slider = 1;
                    self.update_slider_drag(x);
                    return;
                }
                // Glass Opacity slider: y = top + 262..290
                if y >= top + 262 && y <= top + 290 && x >= sx - 8 && x <= sx + sw + 8 {
                    self.dragging_slider = 2;
                    self.update_slider_drag(x);
                }
            }
            2 => {
                // Display
                if y >= top + 28 && y <= top + 58 {
                    let bw = ((cw - 32) / 3).max(60);
                    for i in 0..3 {
                        let bx = cx + 12 + (i as i32) * (bw + 4);
                        if x >= bx && x <= bx + bw {
                            self.ui_scale = i as u8;
                            self.dirty = true;
                            return;
                        }
                    }
                }
                if y >= top + 74 && y <= top + 102 && x >= sx - 8 && x <= sx + sw + 8 {
                    self.dragging_slider = 3;
                    self.update_slider_drag(x);
                    return;
                }
                if y >= top + 114 && y <= top + 142 {
                    self.vsync_60 = !self.vsync_60;
                    self.dirty = true;
                }
            }
            3 => {
                // Account lock timeout slider
                if y >= top + 144 && y <= top + 174 && x >= sx - 8 && x <= sx + sw + 8 {
                    self.dragging_slider = 4;
                    self.update_slider_drag(x);
                }
            }
            4 => {
                // Network toggles
                if y >= top + 16 && y <= top + 46 {
                    self.wifi_on = !self.wifi_on;
                    self.dirty = true;
                } else if y >= top + 52 && y <= top + 82 {
                    self.eth_on = !self.eth_on;
                    self.dirty = true;
                } else if y >= top + 88 && y <= top + 118 {
                    self.usb_tether = !self.usb_tether;
                    self.dirty = true;
                }
            }
            7 => {
                // Input
                if y >= top + 20 && y <= top + 48 && x >= sx - 8 && x <= sx + sw + 8 {
                    self.dragging_slider = 5;
                    self.update_slider_drag(x);
                } else if y >= top + 60 && y <= top + 88 && x >= sx - 8 && x <= sx + sw + 8 {
                    self.dragging_slider = 6;
                    self.update_slider_drag(x);
                } else if y >= top + 98 && y <= top + 126 {
                    self.natural_scroll = !self.natural_scroll;
                    self.dirty = true;
                }
            }
            8 => {
                // Developer Heavy Blur Stress Benchmark
                if y >= top + 160 && y <= top + 194 && x >= cx + 14 && x <= cx + 240 {
                    blur.run_stress_passes(12, 16);
                    self.stress_runs += 1;
                    self.set_status(b"Completed 12-pass heavy blur stress");
                    self.dirty = true;
                }
            }
            _ => {}
        }
    }

    // ========================================================================
    // Rendering
    // ========================================================================

    pub fn render(&mut self, buf: &mut [u32], blur: &mut BlurEngine) {
        let bw = self.width;
        let bh = self.height;

        if self.is_minimized {
            for px in buf.iter_mut() {
                *px = 0;
            }
            fill_rounded_rect(buf, bw, bh, 0, 0, bw, TITLEBAR_H, 10, argb(0xDF, 0x1A, 0x14, 0x2B));
            self.render_titlebar(buf, bw, bh);
            self.dirty = false;
            return;
        }

        // 1. Live Multi-Pass Blur Backdrop
        let alpha = ((self.glass_opacity * 255) / 100).clamp(90, 255) as u8;
        blur.render_and_blur(self.tick, self.theme_idx, self.blur_radius, alpha);
        blit_frosted_backdrop(buf, blur.bg.as_slice(), bw, bh, self.frosted_grain);

        // 2. Translucent Window Chrome
        fill_rounded_rect(buf, bw, bh, 0, 0, bw, TITLEBAR_H, 0, argb(0x90, 0x14, 0x0F, 0x24));
        fill_rounded_rect(
            buf,
            bw,
            bh,
            0,
            TITLEBAR_H,
            SIDEBAR_W,
            bh - TITLEBAR_H - STATUSBAR_H,
            0,
            argb(0x84, 0x0E, 0x0A, 0x1A),
        );
        fill_rounded_rect(
            buf,
            bw,
            bh,
            0,
            bh - STATUSBAR_H,
            bw,
            STATUSBAR_H,
            0,
            argb(0xA4, 0x0F, 0x0B, 0x1D),
        );

        draw_line_h(buf, bw, bh, 0, TITLEBAR_H - 1, bw, COL_BORDER);
        draw_line_v(
            buf,
            bw,
            bh,
            SIDEBAR_W - 1,
            TITLEBAR_H,
            bh - TITLEBAR_H - STATUSBAR_H,
            COL_BORDER,
        );
        draw_line_h(buf, bw, bh, 0, bh - STATUSBAR_H, bw, COL_BORDER);

        self.render_titlebar(buf, bw, bh);
        self.render_sidebar(buf, bw, bh);
        self.render_content(buf, bw, bh);
        self.render_statusbar(buf, bw, bh);

        if self.night_light > 0 {
            apply_night_light(buf, self.night_light);
        }

        stroke_rounded_rect(buf, bw, bh, 0, 0, bw, bh, 1, COL_BORDER);
        self.dirty = false;
    }

    fn render_titlebar(&self, buf: &mut [u32], bw: i32, bh: i32) {
        // Gear-inspired Purple Settings badge
        fill_circle(buf, bw, bh, 24, 22, 10, self.accent());
        fill_circle(buf, bw, bh, 24, 22, 4, rgb(0x14, 0x0F, 0x24));
        font::draw_str(buf, bw, bh, 42, 15, b"Purple Settings", COL_TEXT);

        font::draw_str_truncated(
            buf,
            bw,
            bh,
            184,
            15,
            CATEGORIES[self.active_cat].name,
            (bw - 270).max(60),
            COL_SUB,
        );

        draw_mac_window_buttons_right(
            buf,
            bw,
            bh,
            bw - 64,
            bw - 42,
            bw - 20,
            TITLEBAR_H / 2,
            self.hovered_win_btn,
            self.is_maximized,
        );
    }

    fn render_sidebar(&self, buf: &mut [u32], bw: i32, bh: i32) {
        // Search box
        let sx = 12;
        let sy = TITLEBAR_H + 10;
        let sw = SIDEBAR_W - 24;
        fill_rounded_rect(buf, bw, bh, sx, sy, sw, 28, 7, COL_SURFACE);
        stroke_rounded_rect(
            buf,
            bw,
            bh,
            sx,
            sy,
            sw,
            28,
            7,
            if self.search_focused { self.accent() } else { COL_BORDER },
        );
        if self.search_len == 0 {
            font::draw_str(buf, bw, bh, sx + 10, sy + 7, b"Search (/)...", COL_MUTED);
        } else {
            font::draw_str_truncated(
                buf,
                bw,
                bh,
                sx + 10,
                sy + 7,
                &self.search_buf[..self.search_len],
                sw - 20,
                COL_TEXT,
            );
        }

        // Category pills
        let query = &self.search_buf[..self.search_len];
        for (i, cat) in CATEGORIES.iter().enumerate() {
            let py = TITLEBAR_H + 50 + (i as i32) * 36;
            if py + 32 >= bh - STATUSBAR_H {
                break;
            }
            let active = i == self.active_cat;
            let dimmed = !query.is_empty() && !contains_ci(cat.name, query);
            if active {
                fill_rounded_rect_vgrad(
                    buf,
                    bw,
                    bh,
                    10,
                    py,
                    SIDEBAR_W - 20,
                    30,
                    8,
                    self.accent(),
                    with_alpha(self.accent(), 0xB8),
                    false,
                );
            }
            fill_rounded_rect(
                buf,
                bw,
                bh,
                18,
                py + 8,
                14,
                14,
                4,
                if dimmed { argb(0x40, 0x88, 0x7D, 0xAE) } else { cat.badge_col },
            );
            font::draw_str_truncated(
                buf,
                bw,
                bh,
                40,
                py + 8,
                cat.name,
                SIDEBAR_W - 56,
                if active {
                    COL_TEXT
                } else if dimmed {
                    argb(0x60, 0x88, 0x7D, 0xAE)
                } else {
                    COL_SUB
                },
            );
        }
    }

    fn render_content(&self, buf: &mut [u32], bw: i32, bh: i32) {
        let cx = SIDEBAR_W + 20;
        let cw = (bw - cx - 20).max(200);
        let head_y = TITLEBAR_H + 18;
        font::draw_str(buf, bw, bh, cx, head_y, CATEGORIES[self.active_cat].name, COL_TEXT);

        let top = TITLEBAR_H + 54;
        match self.active_cat {
            0 => self.page_system(buf, bw, bh, cx, top, cw),
            1 => self.page_appearance(buf, bw, bh, cx, top, cw),
            2 => self.page_display(buf, bw, bh, cx, top, cw),
            3 => self.page_account(buf, bw, bh, cx, top, cw),
            4 => self.page_network(buf, bw, bh, cx, top, cw),
            5 => self.page_storage(buf, bw, bh, cx, top, cw),
            6 => self.page_apps(buf, bw, bh, cx, top, cw),
            7 => self.page_input(buf, bw, bh, cx, top, cw),
            _ => self.page_developer(buf, bw, bh, cx, top, cw),
        }
    }

    fn page_system(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        self.draw_btn(buf, bw, bh, cx + cw - 130, TITLEBAR_H + 14, 118, 26, b"Refresh Info", true);
        draw_frosted_card(buf, bw, bh, cx, top, cw, 128, 10, COL_CARD, COL_BORDER);
        font::draw_str(buf, bw, bh, cx + 16, top + 12, b"Purple OS / Aegis64 (x86_64-unknown-none)", COL_TEXT);
        self.draw_multiline(
            buf,
            bw,
            bh,
            cx + 16,
            top + 34,
            cw - 32,
            5,
            &self.telemetry.cpu_out[..self.telemetry.cpu_len],
            COL_SUB,
        );

        draw_frosted_card(buf, bw, bh, cx, top + 140, cw, 118, 10, COL_CARD, COL_BORDER);
        font::draw_str(buf, bw, bh, cx + 16, top + 152, b"Memory & Tasks (0x110A):", COL_TEXT);
        self.draw_multiline(
            buf,
            bw,
            bh,
            cx + 16,
            top + 174,
            cw - 32,
            4,
            &self.telemetry.mem_out[..self.telemetry.mem_len],
            COL_SUB,
        );

        draw_frosted_card(buf, bw, bh, cx, top + 270, cw, 120, 10, COL_CARD, COL_BORDER);
        font::draw_str(buf, bw, bh, cx + 16, top + 282, b"Hardware Inventory (0x110A devices):", COL_TEXT);
        self.draw_multiline(
            buf,
            bw,
            bh,
            cx + 16,
            top + 304,
            cw - 32,
            4,
            &self.telemetry.devices_out[..self.telemetry.devices_len],
            COL_SUB,
        );
    }

    fn page_appearance(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        draw_frosted_card(buf, bw, bh, cx, top, cw, 310, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, bw, bh, cx + 14, top + 8, b"Backdrop Theme", COL_SUB);

        let names: [&[u8]; 4] = [b"Obsidian", b"Amethyst", b"Indigo", b"Neon"];
        let b_w = ((cw - 36) / 4).max(60);
        for i in 0..4 {
            let bx = cx + 12 + (i as i32) * (b_w + 4);
            self.draw_btn(buf, bw, bh, bx, top + 28, b_w, 28, names[i], self.theme_idx as usize == i);
        }

        font::draw_str(buf, bw, bh, cx + 14, top + 78, b"Accent Color", COL_SUB);
        for (i, &col) in ACCENTS.iter().enumerate() {
            let acx = cx + 140 + (i as i32) * 28;
            fill_circle(buf, bw, bh, acx, top + 84, 9, col);
            if self.accent_idx == i {
                fill_circle(buf, bw, bh, acx, top + 84, 3, COL_TEXT);
            }
        }

        self.draw_toggle_row(buf, bw, bh, cx + 14, top + 114, cw - 28, b"Live Aero Compositor Glass (0x110C)", self.live_aero);
        self.draw_toggle_row(buf, bw, bh, cx + 14, top + 150, cw - 28, b"Animated Aurora Backdrop", self.animate_blur);
        self.draw_toggle_row(buf, bw, bh, cx + 14, top + 186, cw - 28, b"Frosted Micro-Grain Texture", self.frosted_grain);

        self.draw_slider_row(buf, bw, bh, cx + 14, top + 228, cw - 28, b"Live Blur Radius", (self.blur_radius * 100) / 24);
        self.draw_slider_row(buf, bw, bh, cx + 14, top + 266, cw - 28, b"Glass Opacity", ((self.glass_opacity - 45) * 100) / 55);
    }

    fn page_display(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        draw_frosted_card(buf, bw, bh, cx, top, cw, 160, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, bw, bh, cx + 14, top + 8, b"UI Scale", COL_SUB);
        let scales: [&[u8]; 3] = [b"100%", b"125%", b"150%"];
        let b_w = ((cw - 32) / 3).max(60);
        for i in 0..3 {
            let bx = cx + 12 + (i as i32) * (b_w + 4);
            self.draw_btn(buf, bw, bh, bx, top + 28, b_w, 28, scales[i], self.ui_scale as usize == i);
        }
        self.draw_slider_row(buf, bw, bh, cx + 14, top + 76, cw - 28, b"Night Light Warmth", self.night_light);
        self.draw_toggle_row(buf, bw, bh, cx + 14, top + 116, cw - 28, b"60 Hz Software Frame Pacing", self.vsync_60);

        draw_frosted_card(buf, bw, bh, cx, top + 174, cw, 140, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, bw, bh, cx + 14, top + 186, b"Compositor Status (0x110A compositor):", COL_TEXT);
        self.draw_multiline(
            buf,
            bw,
            bh,
            cx + 14,
            top + 210,
            cw - 28,
            5,
            &self.telemetry.comp_out[..self.telemetry.comp_len],
            COL_SUB,
        );
    }

    fn page_account(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        draw_frosted_card(buf, bw, bh, cx, top, cw, 200, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, bw, bh, cx + 16, top + 16, b"Active Home Path (0x110B):", COL_SUB);
        font::draw_str(buf, bw, bh, cx + 16, top + 36, self.telemetry.home_bytes(), COL_TEXT);
        font::draw_str(buf, bw, bh, cx + 16, top + 68, b"Trust Policy: APTRUST1 + Creator RSA-2048", COL_SUB);
        font::draw_str(buf, bw, bh, cx + 16, top + 90, b"Capabilities: GUI (0x02) + Shell (0x04)", COL_MUTED);
        self.draw_slider_row(
            buf,
            bw,
            bh,
            cx + 16,
            top + 144,
            cw - 32,
            b"Session Lock (min)",
            ((self.lock_timeout_min - 1) * 100) / 59,
        );
    }

    fn page_network(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        draw_frosted_card(buf, bw, bh, cx, top, cw, 130, 12, COL_CARD, COL_BORDER);
        self.draw_toggle_row(buf, bw, bh, cx + 14, top + 16, cw - 28, b"Wi-Fi Adapter", self.wifi_on);
        self.draw_toggle_row(buf, bw, bh, cx + 14, top + 52, cw - 28, b"Wired Ethernet", self.eth_on);
        self.draw_toggle_row(buf, bw, bh, cx + 14, top + 88, cw - 28, b"Android USB Tethering", self.usb_tether);

        draw_frosted_card(buf, bw, bh, cx, top + 144, cw, 160, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, bw, bh, cx + 14, top + 156, b"Interfaces (0x110A ifconfig):", COL_TEXT);
        self.draw_multiline(
            buf,
            bw,
            bh,
            cx + 14,
            top + 180,
            cw - 28,
            6,
            &self.telemetry.net_out[..self.telemetry.net_len],
            COL_SUB,
        );
    }

    fn page_storage(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        draw_frosted_card(buf, bw, bh, cx, top, cw, 170, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, bw, bh, cx + 16, top + 14, b"Active VFS Mounts (0x110A mount):", COL_TEXT);
        self.draw_multiline(
            buf,
            bw,
            bh,
            cx + 16,
            top + 38,
            cw - 32,
            7,
            &self.telemetry.mount_out[..self.telemetry.mount_len],
            COL_SUB,
        );

        draw_frosted_card(buf, bw, bh, cx, top + 184, cw, 180, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, bw, bh, cx + 16, top + 196, b"Filesystem Space Usage (0x110A df):", COL_TEXT);
        self.draw_multiline(
            buf,
            bw,
            bh,
            cx + 16,
            top + 220,
            cw - 32,
            7,
            &self.telemetry.storage_out[..self.telemetry.storage_len],
            COL_SUB,
        );
    }

    fn page_apps(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        draw_frosted_card(buf, bw, bh, cx, top, cw, 280, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, bw, bh, cx + 16, top + 14, b"/System/Applications (0x110A ls):", COL_TEXT);
        self.draw_multiline(
            buf,
            bw,
            bh,
            cx + 16,
            top + 40,
            cw - 32,
            12,
            &self.telemetry.apps_out[..self.telemetry.apps_len],
            COL_SUB,
        );
    }

    fn page_input(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        draw_frosted_card(buf, bw, bh, cx, top, cw, 150, 12, COL_CARD, COL_BORDER);
        self.draw_slider_row(buf, bw, bh, cx + 14, top + 20, cw - 28, b"Key Repeat Rate", ((self.key_repeat - 1) * 100) / 9);
        self.draw_slider_row(buf, bw, bh, cx + 14, top + 60, cw - 28, b"Pointer Speed", ((self.pointer_speed - 1) * 100) / 9);
        self.draw_toggle_row(buf, bw, bh, cx + 14, top + 98, cw - 28, b"Natural Scroll Direction", self.natural_scroll);

        draw_frosted_card(buf, bw, bh, cx, top + 166, cw, 124, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, bw, bh, cx + 16, top + 180, b"Live Input Event Tester (0x1105):", COL_TEXT);
        let mut line = [b' '; 48];
        let prefix = b"Last Key ASCII: ";
        line[..prefix.len()].copy_from_slice(prefix);
        line[prefix.len()] = if (0x20..=0x7E).contains(&self.last_key) { self.last_key } else { b'.' };
        font::draw_str(buf, bw, bh, cx + 16, top + 208, &line[..prefix.len() + 1], self.accent());
        let wmsg: &[u8] = if self.last_wheel < 0 {
            b"Last Mouse Wheel: Scroll Up"
        } else if self.last_wheel > 0 {
            b"Last Mouse Wheel: Scroll Down"
        } else {
            b"Last Mouse Wheel: None"
        };
        font::draw_str(buf, bw, bh, cx + 16, top + 234, wmsg, COL_SUB);
    }

    fn page_developer(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        draw_frosted_card(buf, bw, bh, cx, top, cw, 220, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, bw, bh, cx + 16, top + 16, b"ABI Arena: 256 MiB / 512 Live Mappings (0x1108)", COL_TEXT);
        font::draw_str(buf, bw, bh, cx + 16, top + 40, b"Bundle Ceiling: 32 MiB (APAPP200)", COL_SUB);
        font::draw_str(buf, bw, bh, cx + 16, top + 64, b"Offscreen Buffers: 2x ARGB8888 Blur Surfaces", COL_SUB);
        font::draw_str(buf, bw, bh, cx + 16, top + 88, b"Production Syscall Ceiling: 0x110C", COL_MUTED);
        self.draw_btn(buf, bw, bh, cx + 16, top + 160, 224, 34, b"Run 12-Pass Blur Stress", true);
    }

    // ========================================================================
    // Shared Widget Helpers
    // ========================================================================

    fn draw_toggle_row(&self, buf: &mut [u32], bw: i32, bh: i32, x: i32, y: i32, w: i32, label: &[u8], on: bool) {
        font::draw_str_truncated(buf, bw, bh, x, y + 6, label, w - 60, COL_TEXT);
        let tx = x + w - 44;
        fill_rounded_rect(buf, bw, bh, tx, y + 3, 42, 22, 11, if on { self.accent() } else { COL_SURFACE });
        fill_circle(buf, bw, bh, if on { tx + 31 } else { tx + 11 }, y + 14, 8, COL_TEXT);
    }

    fn draw_slider_row(&self, buf: &mut [u32], bw: i32, bh: i32, x: i32, y: i32, _w: i32, label: &[u8], pct: i32) {
        font::draw_str(buf, bw, bh, x, y + 4, label, COL_SUB);
        let (sx, sw) = self.slider_x();
        fill_rounded_rect(buf, bw, bh, sx, y + 9, sw, 6, 3, COL_SURFACE);
        let fill = ((pct.clamp(0, 100) * sw) / 100).max(4);
        fill_rounded_rect(buf, bw, bh, sx, y + 9, fill, 6, 3, self.accent());
        fill_circle(buf, bw, bh, sx + fill, y + 12, 7, COL_TEXT);
    }

    fn draw_btn(&self, buf: &mut [u32], bw: i32, bh: i32, x: i32, y: i32, w: i32, h: i32, label: &[u8], active: bool) {
        fill_rounded_rect(buf, bw, bh, x, y, w, h, 7, if active { self.accent() } else { COL_SURFACE });
        stroke_rounded_rect(buf, bw, bh, x, y, w, h, 7, COL_BORDER);
        let tw = font::measure_str(label);
        font::draw_str(buf, bw, bh, x + (w - tw) / 2, y + (h - font::FONT_H) / 2, label, COL_TEXT);
    }

    fn draw_multiline(&self, buf: &mut [u32], bw: i32, bh: i32, x: i32, mut y: i32, max_w: i32, max_lines: usize, data: &[u8], col: u32) {
        let mut pos = 0;
        let mut lines = 0;
        while pos < data.len() && lines < max_lines {
            let st = pos;
            while pos < data.len() && data[pos] != b'\n' && data[pos] != b'\r' {
                pos += 1;
            }
            font::draw_str_truncated(buf, bw, bh, x, y, &data[st..pos], max_w, col);
            y += 17;
            lines += 1;
            while pos < data.len() && (data[pos] == b'\n' || data[pos] == b'\r') {
                pos += 1;
            }
        }
    }

    fn render_statusbar(&self, buf: &mut [u32], bw: i32, bh: i32) {
        let sy = bh - STATUSBAR_H + 6;
        font::draw_str(buf, bw, bh, 14, sy, b"Purple Settings v1.0", COL_MUTED);
        let msg = &self.status_msg[..self.status_len];
        let mw = font::measure_str(msg);
        font::draw_str(buf, bw, bh, (bw - mw - 14).max(160), sy, msg, COL_SUB);
    }
}

#[inline]
fn dist_sq(x0: i32, y0: i32, x1: i32, y1: i32) -> i32 {
    let dx = x0 - x1;
    let dy = y0 - y1;
    dx * dx + dy * dy
}

fn to_lower(b: u8) -> u8 {
    if b >= b'A' && b <= b'Z' { b + 32 } else { b }
}

fn contains_ci(hay: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() { return true; }
    if hay.len() < needle.len() { return false; }
    for i in 0..=(hay.len() - needle.len()) {
        let mut ok = true;
        for j in 0..needle.len() {
            if to_lower(hay[i + j]) != to_lower(needle[j]) {
                ok = false;
                break;
            }
        }
        if ok { return true; }
    }
    false
}
