//! Purple Settings UI: 9 full categories, live blur controls, interactive widgets,
//! global search, and right-side macOS-style window controls.

use crate::abi::{account_profile_info, preference_get, preference_set, set_glass, switch_account_profile, BTN_LEFT};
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

const SHORTCUT_LABELS: [&[u8]; 13] = [
    b"Applications launcher", b"Next window", b"Previous window",
    b"Workspace 1", b"Workspace 2", b"Workspace 3", b"Workspace 4",
    b"Window overview", b"Notifications", b"Clipboard history",
    b"Focus mode", b"Screenshot", b"Lock session",
];
const SHORTCUT_PREFS: [&str; 13] = [
    "desktop.shortcut.launcher", "desktop.hk.next", "desktop.hk.prev",
    "desktop.hk.ws1", "desktop.hk.ws2", "desktop.hk.ws3", "desktop.hk.ws4",
    "desktop.hk.overview", "desktop.hk.notify", "desktop.hk.clipboard",
    "desktop.hk.focus", "desktop.hk.screenshot", "desktop.hk.lock",
];
const SHORTCUT_DEFAULT_KEYS: [u8; 13] = [b' ', b'\t', b'\t', b'1', b'2', b'3', b'4', b'o', b'n', b'v', b'f', b's', b'l'];
const SHORTCUT_MODIFIERS: [&[u8]; 13] = [
    b"Alt", b"Alt", b"Alt+Shift", b"Ctrl+Alt", b"Ctrl+Alt", b"Ctrl+Alt",
    b"Ctrl+Alt", b"Ctrl+Alt", b"Ctrl+Alt", b"Ctrl+Alt", b"Ctrl+Alt", b"Ctrl+Alt", b"Ctrl+Alt",
];

#[derive(Clone, Copy)]
struct Category {
    name: &'static [u8],
    badge_col: u32,
}

const CATEGORIES: [Category; 9] = [
    Category {
        name: b"System & About",
        badge_col: rgb(0x93, 0x33, 0xEA),
    },
    Category {
        name: b"Appearance & Blur",
        badge_col: rgb(0xC0, 0x84, 0xFC),
    },
    Category {
        name: b"Display",
        badge_col: rgb(0x38, 0xBD, 0xF8),
    },
    Category {
        name: b"Account & Trust",
        badge_col: rgb(0x34, 0xD3, 0x99),
    },
    Category {
        name: b"Network",
        badge_col: rgb(0x60, 0xA5, 0xFA),
    },
    Category {
        name: b"Storage",
        badge_col: rgb(0xFB, 0xBF, 0x24),
    },
    Category {
        name: b"Apps",
        badge_col: rgb(0xA8, 0x55, 0xF7),
    },
    Category {
        name: b"Input",
        badge_col: rgb(0xF4, 0x72, 0xB6),
    },
    Category {
        name: b"Developer & ABI",
        badge_col: rgb(0xFB, 0x92, 0x3C),
    },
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
    pub preferences_dirty: bool,
    pub dock_vlc: bool,
    pub vlc_workspace: u8,
    pub terminal_workspace: u8,
    pub files_workspace: u8,
    pub settings_workspace: u8,
    pub wallpaper_idx: u8,
    pub splash_idx: u8,
    pub launcher_key: u8,
    pub reduce_motion: bool,
    pub high_contrast: bool,
    pub light_theme: bool,
    pub desktop_widgets: bool,
    pub cursor_style: u8,
    pub content_scroll: i32,
    pub pin_setup: bool,
    pub pin_buf: [u8; 12],
    pub pin_len: usize,
    pub shortcut_action: usize,
    pub shortcut_capture: bool,
    pub profile_count: usize,
    pub active_profile: usize,

    // Appearance & Live Blur Settings
    pub theme_idx: u8,      // 0=Obsidian, 1=Amethyst, 2=Indigo, 3=Neon
    pub accent_idx: usize,  // 0..4
    pub live_aero: bool,    // 0x110C
    pub animate_blur: bool, // Continuous animated aurora + blur
    pub blur_radius: i32,   // 0..24
    pub glass_opacity: i32, // 45..100 (%)
    pub frosted_grain: bool,

    // Display
    pub night_light: i32, // 0..100 (applied dynamically to rendered glass)

    // Live Input Tester & Stress
    pub last_key: u8,
    pub last_wheel: i8,
    pub last_ptr_x: i32,
    pub last_ptr_y: i32,
    pub last_btns: u32,
    pub stress_runs: u32,
    pub last_stress_kcycles: u32,
    pub tick: u32,
    pub idle_subtick: u8,
    pub blur_dirty: bool,

    // Pointer state
    pub hovered_win_btn: u8,
    pub prev_buttons: u32,
    pub dragging_slider: u8, // 0=none, 1..3 active slider id
    pub status_msg: [u8; 48],
    pub status_len: usize,

    pub telemetry: SysTelemetry,
}

impl SettingsApp {
    pub fn new(handle: u64, w: u32, h: u32) -> Self {
        let mut tel = SysTelemetry::new();
        tel.refresh_all();
        let (profile_count, active_profile) = account_profile_info().unwrap_or((1, 0));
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
            preferences_dirty: false,
            dock_vlc: false,
            vlc_workspace: 4,
            terminal_workspace: 4,
            files_workspace: 4,
            settings_workspace: 4,
            wallpaper_idx: 0,
            splash_idx: 0,
            launcher_key: b' ',
            reduce_motion: false,
            high_contrast: false,
            light_theme: false,
            desktop_widgets: false,
            cursor_style: 0,
            content_scroll: 0,
            pin_setup: false,
            pin_buf: [0; 12],
            pin_len: 0,
            shortcut_action: 0,
            shortcut_capture: false,
            profile_count,
            active_profile,

            theme_idx: 0,
            accent_idx: 0,
            live_aero: true,
            animate_blur: false,
            blur_radius: 12,
            glass_opacity: 86,
            frosted_grain: true,

            night_light: 0,

            last_key: 0,
            last_wheel: 0,
            last_ptr_x: 0,
            last_ptr_y: 0,
            last_btns: 0,
            stress_runs: 0,
            last_stress_kcycles: 0,
            tick: 0,
            idle_subtick: 0,
            blur_dirty: true,

            hovered_win_btn: 0,
            prev_buttons: 0,
            dragging_slider: 0,
            status_msg: [0; 48],
            status_len: 0,

            telemetry: tel,
        };
        app.set_status(b"Live Blur Engine active");
        app.load_preferences();
        app
    }

    fn load_preferences(&mut self) {
        let mut encoded = [0; 64];
        if let Ok(length) = preference_get("desktop.appearance", &mut encoded) {
            if let Some(values) = parse_appearance_preferences(&encoded[..length]) {
                self.theme_idx = values[0].min(3) as u8;
                self.accent_idx = values[1].min((ACCENTS.len() - 1) as u32) as usize;
                self.live_aero = values[2] != 0;
                self.blur_radius = values[3].min(24) as i32;
                self.glass_opacity = values[4].clamp(45, 100) as i32;
                self.frosted_grain = values[5] != 0;
                self.night_light = values[6].min(100) as i32;
                let _ = set_glass(self.handle, self.live_aero);
                self.blur_dirty = true;
            } else {
                self.set_status(b"Saved appearance settings were invalid");
            }
        }
        let mut dock = [0; 64];
        if let Ok(length) = preference_get("desktop.dock", &mut dock) {
            self.dock_vlc = core::str::from_utf8(&dock[..length])
                .is_ok_and(|pins| pins.split(',').any(|id| id == "vlc"));
        }
        let mut workspace = [0; 4];
        if let Ok(length) = preference_get("desktop.ws.vlc", &mut workspace) {
            if length == 1 && (b'0'..=b'3').contains(&workspace[0]) {
                self.vlc_workspace = workspace[0] - b'0';
            }
        }
        let mut terminal_workspace = [0; 4];
        if let Ok(length) = preference_get("desktop.ws.terminal", &mut terminal_workspace) {
            if length == 1 && (b'0'..=b'3').contains(&terminal_workspace[0]) {
                self.terminal_workspace = terminal_workspace[0] - b'0';
            }
        }
        self.files_workspace = read_workspace_preference("desktop.ws.purple.files");
        self.settings_workspace = read_workspace_preference("desktop.ws.purple.settings");
        let mut wallpaper = [0; 4];
        if let Ok(length) = preference_get("desktop.wallpaper", &mut wallpaper) {
            if length == 1 && (b'0'..=b'2').contains(&wallpaper[0]) {
                self.wallpaper_idx = wallpaper[0] - b'0';
            }
        }
        let mut splash = [0; 4];
        if let Ok(length) = preference_get("desktop.splash", &mut splash) {
            if length == 1 && (b'0'..=b'2').contains(&splash[0]) {
                self.splash_idx = splash[0] - b'0';
            }
        }
        let mut shortcut = [0; 4];
        if let Ok(length) = preference_get("desktop.shortcut.launcher", &mut shortcut) {
            if length == 1 && (shortcut[0] == b' ' || shortcut[0].is_ascii_alphabetic()) {
                self.launcher_key = shortcut[0].to_ascii_lowercase();
            }
        }
        let mut accessibility = [0; 8];
        if let Ok(length) = preference_get("desktop.accessibility", &mut accessibility) {
            if length == 3 && accessibility[1] == b',' {
                self.reduce_motion = accessibility[0] == b'1';
                self.high_contrast = accessibility[2] == b'1';
            }
        }
        let mut visual = [0; 4];
        if let Ok(length) = preference_get("desktop.visual", &mut visual) {
            self.light_theme = length == 1 && visual[0] == b'1';
        }
        let mut cursor = [0; 4];
        if let Ok(length) = preference_get("desktop.cursor", &mut cursor) {
            if length == 1 && (b'0'..=b'3').contains(&cursor[0]) { self.cursor_style = cursor[0] - b'0'; }
        }
        let mut widgets = [0; 4];
        if let Ok(length) = preference_get("desktop.widgets", &mut widgets) {
            self.desktop_widgets = length == 1 && widgets[0] == b'1';
        }
    }

    fn save_preferences(&mut self) {
        let values = self.appearance_values();
        let mut encoded = [0; 64];
        let mut length = 0;
        for (index, value) in values.into_iter().enumerate() {
            if index != 0 {
                encoded[length] = b',';
                length += 1;
            }
            push_u32(value, &mut encoded, &mut length);
        }
        match preference_set("desktop.appearance", &encoded[..length]) {
            Ok(true) => self.set_status(b"Appearance saved to this device"),
            Ok(false) => self.set_status(b"Appearance saved for this session"),
            Err(_) => self.set_status(b"Could not save appearance settings"),
        }
        self.preferences_dirty = false;
        self.dirty = true;
    }

    fn appearance_values(&self) -> [u32; 7] {
        [
            self.theme_idx as u32,
            self.accent_idx as u32,
            if self.live_aero { 1 } else { 0 },
            self.blur_radius.max(0) as u32,
            self.glass_opacity.max(0) as u32,
            if self.frosted_grain { 1 } else { 0 },
            self.night_light.max(0) as u32,
        ]
    }

    fn save_accessibility(&mut self) {
        let value = [
            if self.reduce_motion { b'1' } else { b'0' },
            b',',
            if self.high_contrast { b'1' } else { b'0' },
        ];
        match preference_set("desktop.accessibility", &value) {
            Ok(true) => self.set_status(b"Accessibility settings saved to this device"),
            Ok(false) => self.set_status(b"Accessibility settings saved for this session"),
            Err(_) => self.set_status(b"Could not save accessibility settings"),
        }
        self.dirty = true;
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
        self.blur_dirty = true;
        self.dirty = true;
    }

    pub fn handle_focus(&mut self, gained: bool) {
        if !gained {
            if self.preferences_dirty {
                self.save_preferences();
            }
            self.hovered_win_btn = 0;
            self.prev_buttons = 0;
            self.dragging_slider = 0;
            self.dirty = true;
        }
    }

    pub fn tick_idle(&mut self) {
        if self.animate_blur && !self.reduce_motion && !self.is_minimized {
            self.idle_subtick = self.idle_subtick.wrapping_add(1);
            if (self.idle_subtick & 3) == 0 {
                self.tick = self.tick.wrapping_add(1);
                self.blur_dirty = true;
                self.dirty = true;
            }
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
        if self.shortcut_capture {
            if key == 0x1b {
                self.shortcut_capture = false;
                self.set_status(b"Shortcut change cancelled");
            } else if (0x20..=0x7e).contains(&key) {
                let value = [key.to_ascii_lowercase()];
                match preference_set(SHORTCUT_PREFS[self.shortcut_action], &value) {
                    Ok(true) => self.set_status(b"Shortcut key saved"),
                    Ok(false) => self.set_status(b"Shortcut key saved for this session"),
                    Err(_) => self.set_status(b"Could not save shortcut key"),
                }
                if self.shortcut_action == 0 {
                    self.launcher_key = value[0];
                }
                self.shortcut_capture = false;
            }
            self.dirty = true;
            return;
        }
        if self.pin_setup {
            match key {
                b'0'..=b'9' if self.pin_len < self.pin_buf.len() => {
                    self.pin_buf[self.pin_len] = key;
                    self.pin_len += 1;
                }
                0x08 | 0x7f if self.pin_len > 0 => {
                    self.pin_len -= 1;
                    self.pin_buf[self.pin_len] = 0;
                }
                b'\r' | b'\n' => {
                    match crate::abi::set_session_pin(&self.pin_buf[..self.pin_len]) {
                        Ok(()) => self.set_status(b"Session PIN set; Ctrl+Alt+L locks"),
                        Err(_) => self.set_status(b"PIN was not saved; check persistent storage"),
                    }
                    self.pin_buf.fill(0);
                    self.pin_len = 0;
                    self.pin_setup = false;
                }
                0x1b => {
                    self.pin_buf.fill(0);
                    self.pin_len = 0;
                    self.pin_setup = false;
                    self.set_status(b"PIN setup cancelled");
                }
                _ => {}
            }
            self.dirty = true;
            return;
        }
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
            b'r' | b'R' => {
                self.telemetry.refresh_all();
                self.set_status(b"Live system telemetry refreshed");
                self.dirty = true;
            }
            b'1'..=b'9' => {
                let idx = (key - b'1') as usize;
                if idx < CATEGORIES.len() {
                    self.active_cat = idx;
                    self.set_status(CATEGORIES[idx].name);
                    self.dirty = true;
                }
            }
            0x1B => self.should_exit = true,
            _ => {
                self.dirty = true;
            }
        }
    }

    pub fn handle_pointer(&mut self, x: i32, y: i32, buttons: u32, blur: &mut BlurEngine) {
        let released = (self.prev_buttons & BTN_LEFT) != 0 && (buttons & BTN_LEFT) == 0;
        self.handle_pointer_inner(x, y, buttons, blur);
        if released && self.preferences_dirty {
            self.save_preferences();
        }
    }

    fn handle_pointer_inner(&mut self, x: i32, y: i32, buttons: u32, blur: &mut BlurEngine) {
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
        self.last_btns = buttons & 0x07;

        if wheel != 0 {
            self.last_wheel = wheel;
            self.dirty = true;
        } else if self.active_cat == 7 {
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
        let sw = (self.width - sx - 86).max(100);
        (sx, sw)
    }

    fn update_slider_drag(&mut self, mx: i32) {
        let (sx, sw) = self.slider_x();
        let pct = (((mx - sx) * 100) / sw).clamp(0, 100);
        match self.dragging_slider {
            1 => {
                self.blur_radius = (pct * 24) / 100;
                self.blur_dirty = true;
            }
            2 => {
                self.glass_opacity = 45 + (pct * 55) / 100;
                self.blur_dirty = true;
            }
            3 => self.night_light = pct,
            _ => {}
        }
        self.preferences_dirty = true;
        self.dirty = true;
    }

    fn handle_page_click(&mut self, x: i32, y: i32, blur: &mut BlurEngine) {
        let cx = SIDEBAR_W + 20;
        let cw = (self.width - cx - 20).max(200);
        let top = TITLEBAR_H + 54;
        let (sx, sw) = self.slider_x();

        // Global Refresh Telemetry button available across all telemetry tabs
        if matches!(self.active_cat, 0 | 2 | 3 | 4 | 5 | 6 | 8)
            && x >= cx + cw - 130
            && x <= cx + cw - 12
            && y >= TITLEBAR_H + 14
            && y <= TITLEBAR_H + 40
        {
            self.telemetry.refresh_all();
            self.set_status(b"Live system telemetry refreshed");
            self.dirty = true;
            return;
        }

        match self.active_cat {
            0 => {}
            1 => {
                if self.content_scroll > 0 {
                    if y >= top + 60 && y <= top + 88 {
                        let bw = ((cw - 36) / 2).max(60);
                        for index in 0..2 {
                            let bx = cx + 12 + index as i32 * (bw + 4);
                            if x >= bx && x <= bx + bw {
                                self.light_theme = index == 1;
                                let value = if self.light_theme { b"1" } else { b"0" };
                                match preference_set("desktop.visual", value) {
                                    Ok(true) => self.set_status(b"Light theme saved to this device"),
                                    Ok(false) => self.set_status(b"Light theme saved for this session"),
                                    Err(_) => self.set_status(b"Could not save display theme"),
                                }
                                self.dirty = true;
                                return;
                            }
                        }
                    }
                    if y >= top + 116 && y <= top + 146 {
                        let bw = ((cw - 40) / 4).max(60);
                        for index in 0..4 {
                            let bx = cx + 12 + index as i32 * (bw + 4);
                            if x >= bx && x <= bx + bw {
                                self.cursor_style = index as u8;
                                let value = [b'0' + self.cursor_style];
                                let _ = preference_set("desktop.cursor", &value);
                                self.set_status(b"Cursor theme updated");
                                self.dirty = true;
                                return;
                            }
                        }
                    }
                    if y >= top + 154 && y <= top + 184 {
                        self.desktop_widgets = !self.desktop_widgets;
                        let value = if self.desktop_widgets { b"1" } else { b"0" };
                        match preference_set("desktop.widgets", value) {
                            Ok(true) => self.set_status(b"Desktop widget preference saved"),
                            Ok(false) => self.set_status(b"Desktop widget set for this session"),
                            Err(_) => self.set_status(b"Could not save desktop widget setting"),
                        }
                        self.dirty = true;
                        return;
                    }
                    if y >= top + 210 && y <= top + 238 {
                        self.content_scroll = 0;
                        self.dirty = true;
                    }
                    return;
                }
                // Appearance & Blur
                // Theme presets row: y = top + 28..58
                if y >= top + 28 && y <= top + 58 {
                    let bw = ((cw - 36) / 4).max(60);
                    for i in 0..4 {
                        let bx = cx + 12 + (i as i32) * (bw + 4);
                        if x >= bx && x <= bx + bw {
                            self.theme_idx = i as u8;
                            self.preferences_dirty = true;
                            self.blur_dirty = true;
                            self.set_status(b"Backdrop theme updated");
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
                            self.preferences_dirty = true;
                            self.dirty = true;
                            return;
                        }
                    }
                }
                // Live Aero toggle: y = top + 112..140
                if y >= top + 112 && y <= top + 140 {
                    self.live_aero = !self.live_aero;
                    self.preferences_dirty = true;
                    self.blur_dirty = true;
                    let _ = set_glass(self.handle, self.live_aero);
                    self.set_status(if self.live_aero {
                        b"Live Aero enabled"
                    } else {
                        b"Live Aero disabled"
                    });
                    self.dirty = true;
                    return;
                }
                // Animate Blur toggle: y = top + 148..176
                if y >= top + 148 && y <= top + 176 {
                    self.animate_blur = !self.animate_blur;
                    self.preferences_dirty = true;
                    self.dirty = true;
                    return;
                }
                // Frosted Grain toggle: y = top + 184..212
                if y >= top + 184 && y <= top + 212 {
                    self.frosted_grain = !self.frosted_grain;
                    self.preferences_dirty = true;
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
                if y >= top + 316 && y <= top + 354 {
                    let bw = ((cw - 36) / 3).max(60);
                    for index in 0..3 {
                        let bx = cx + 12 + index as i32 * (bw + 4);
                        if x >= bx && x <= bx + bw {
                            self.wallpaper_idx = index as u8;
                            let value = [b'0' + self.wallpaper_idx];
                            match preference_set("desktop.wallpaper", &value) {
                                Ok(true) => self.set_status(b"Wallpaper saved to this device"),
                                Ok(false) => self.set_status(b"Wallpaper saved for this session"),
                                Err(_) => self.set_status(b"Could not save wallpaper"),
                            }
                            let splash_value = [b'0' + self.wallpaper_idx];
                            let _ = preference_set("desktop.splash", &splash_value);
                            self.splash_idx = self.wallpaper_idx;
                            self.dirty = true;
                            return;
                        }
                    }
                }
                if y >= top + 354 && y <= top + 380 {
                    self.content_scroll = 1;
                    self.dirty = true;
                    return;
                }
            }
            2 => {
                // Dynamic Bochs VBE + Compositor Resolution Switcher
                if y >= top + 28 && y <= top + 58 {
                    let modes: [(u32, u32); 4] =
                        [(800, 600), (1024, 768), (1280, 720), (1280, 800)];
                    let bw = ((cw - 36) / 4).max(60);
                    for i in 0..4 {
                        let bx = cx + 12 + (i as i32) * (bw + 4);
                        if x >= bx && x <= bx + bw {
                            let (mw, mh) = modes[i];
                            if self.telemetry.set_resolution(mw, mh) {
                                self.set_status(b"Display resolution updated dynamically");
                            } else {
                                self.set_status(b"Resolution switch failed (needs Bochs VBE)");
                            }
                            self.dirty = true;
                            return;
                        }
                    }
                }
                if y >= top + 74 && y <= top + 102 && x >= sx - 8 && x <= sx + sw + 8 {
                    self.dragging_slider = 3;
                    self.update_slider_drag(x);
                }
            }
            3 => {
                if y >= top + 28 && y <= top + 52 && x >= cx + 12 && x <= cx + cw - 12 {
                    if self.profile_count > 1 {
                        let next = (self.active_profile + 1) % self.profile_count;
                        match switch_account_profile(next) {
                            Ok(()) => {
                                self.active_profile = next;
                                self.load_preferences();
                                self.telemetry.refresh_all();
                                self.set_status(b"Switched profile; other apps were closed");
                            }
                            Err(_) => self.set_status(b"Could not switch profile"),
                        }
                        self.dirty = true;
                    }
                } else if y >= top + 114 && y <= top + 142 && x >= cx + 12 && x <= cx + cw - 12 {
                    self.pin_setup = true;
                    self.pin_buf.fill(0);
                    self.pin_len = 0;
                    self.set_status(b"Type a new 4-12 digit PIN and press Enter to save");
                    self.dirty = true;
                }
            }
            4 => {
                // Live Ping Loopback Test button
                if y >= top + 266 && y <= top + 300 && x >= cx + 14 && x <= cx + 220 {
                    self.telemetry.run_ping_test();
                    self.set_status(b"Executed ICMP echo to 127.0.0.1");
                    self.dirty = true;
                }
            }
            6 => {
                if y >= top + 148 && y <= top + 180 {
                    if x < cx + 196 {
                        self.dock_vlc = !self.dock_vlc;
                        let saved = if self.dock_vlc {
                            b"vlc".as_slice()
                        } else {
                            b"".as_slice()
                        };
                        match preference_set("desktop.dock", saved) {
                            Ok(true) => self.set_status(b"Dock pins saved to this device"),
                            Ok(false) => self.set_status(b"Dock pin saved for this session"),
                            Err(_) => self.set_status(b"Could not save dock pins"),
                        }
                    } else {
                        self.vlc_workspace = (self.vlc_workspace + 1) % 5;
                        let value = if self.vlc_workspace < 4 {
                            [b'0' + self.vlc_workspace]
                        } else {
                            [0]
                        };
                        let length = if self.vlc_workspace < 4 { 1 } else { 0 };
                        match preference_set("desktop.ws.vlc", &value[..length]) {
                            Ok(true) => self.set_status(b"VLC workspace rule saved"),
                            Ok(false) => {
                                self.set_status(b"VLC workspace rule saved for this session")
                            }
                            Err(_) => self.set_status(b"Could not save VLC workspace rule"),
                        }
                    }
                    self.dirty = true;
                } else if y >= top + 182 && y <= top + 214 {
                    self.terminal_workspace = (self.terminal_workspace + 1) % 5;
                    let value = if self.terminal_workspace < 4 {
                        [b'0' + self.terminal_workspace]
                    } else {
                        [0]
                    };
                    let length = usize::from(self.terminal_workspace < 4);
                    match preference_set("desktop.ws.terminal", &value[..length]) {
                        Ok(true) => self.set_status(b"Terminal workspace rule saved"),
                        Ok(false) => {
                            self.set_status(b"Terminal workspace rule saved for this session")
                        }
                        Err(_) => self.set_status(b"Could not save Terminal workspace rule"),
                    }
                    self.dirty = true;
                } else if y >= top + 216 && y <= top + 248 {
                    let (app_id, workspace) = if x < cx + cw / 2 {
                        self.files_workspace = (self.files_workspace + 1) % 5;
                        ("purple.files", self.files_workspace)
                    } else {
                        self.settings_workspace = (self.settings_workspace + 1) % 5;
                        ("purple.settings", self.settings_workspace)
                    };
                    let key = if app_id == "purple.files" { "desktop.ws.purple.files" } else { "desktop.ws.purple.settings" };
                    let value = if workspace < 4 { [b'0' + workspace] } else { [0] };
                    let length = usize::from(workspace < 4);
                    match preference_set(key, &value[..length]) {
                        Ok(true) => self.set_status(b"Application workspace rule saved"),
                        Ok(false) => self.set_status(b"Workspace rule saved for this session"),
                        Err(_) => self.set_status(b"Could not save workspace rule"),
                    }
                    self.dirty = true;
                }
            }
            7 => {
                if y >= top + 282 && y <= top + 310 {
                    let button_width = 112;
                    for index in 0..3 {
                        let bx = cx + 14 + index as i32 * (button_width + 8);
                        if x >= bx && x <= bx + button_width {
                            match index {
                                0 => self.shortcut_action = (self.shortcut_action + SHORTCUT_LABELS.len() - 1) % SHORTCUT_LABELS.len(),
                                1 => self.shortcut_action = (self.shortcut_action + 1) % SHORTCUT_LABELS.len(),
                                _ => {
                                    self.shortcut_capture = true;
                                    self.set_status(b"Press the new shortcut key; Esc cancels");
                                }
                            }
                            self.dirty = true;
                            return;
                        }
                    }
                }
                if y >= top + 318 && y <= top + 346 {
                    self.reduce_motion = !self.reduce_motion;
                    self.save_accessibility();
                } else if y >= top + 350 && y <= top + 378 {
                    self.high_contrast = !self.high_contrast;
                    self.save_accessibility();
                }
            }
            8 => {
                // Developer Heavy Blur Stress Benchmark + Telemetry Refresh
                if y >= top + 168 && y <= top + 202 && x >= cx + 14 && x <= cx + 234 {
                    let start = read_tsc();
                    blur.run_stress_passes(12, 16);
                    let elapsed = read_tsc().saturating_sub(start);
                    self.last_stress_kcycles = (elapsed / 12_000).min(u32::MAX as u64) as u32;
                    self.stress_runs += 1;
                    self.blur_dirty = true;
                    self.set_status(b"Completed 12-pass blur stress test");
                    self.dirty = true;
                } else if y >= top + 168 && y <= top + 202 && x >= cx + 250 && x <= cx + 450 {
                    self.telemetry.refresh_all();
                    self.set_status(b"Queried gpu3d, video, & trust telemetry");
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
            fill_rounded_rect(
                buf,
                bw,
                bh,
                0,
                0,
                bw,
                TITLEBAR_H,
                10,
                argb(0xDF, 0x1A, 0x14, 0x2B),
            );
            self.render_titlebar(buf, bw, bh);
            if self.light_theme { apply_light_palette(buf); }
            self.dirty = false;
            return;
        }

        // 1. Live Multi-Pass Blur Backdrop (cached until theme/radius/opacity/tick changes)
        let alpha = if self.live_aero {
            ((self.glass_opacity * 255) / 100).clamp(115, 245) as u8
        } else {
            255
        };
        if self.blur_dirty {
            blur.render_and_blur(self.tick, self.theme_idx, self.blur_radius, alpha);
            self.blur_dirty = false;
        }
        blit_frosted_backdrop(buf, blur.bg.as_slice(), bw, bh, self.frosted_grain);

        // 2. Translucent Window Chrome
        fill_rounded_rect(
            buf,
            bw,
            bh,
            0,
            0,
            bw,
            TITLEBAR_H,
            0,
            argb(0x90, 0x14, 0x0F, 0x24),
        );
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

        // Draw opaque-backed status bar strip AFTER content so text never bleeds behind it
        fill_rounded_rect(
            buf,
            bw,
            bh,
            0,
            bh - STATUSBAR_H,
            bw,
            STATUSBAR_H,
            0,
            argb(0xF0, 0x0F, 0x0B, 0x1D),
        );
        draw_line_h(buf, bw, bh, 0, bh - STATUSBAR_H, bw, COL_BORDER);
        self.render_statusbar(buf, bw, bh);

        if self.night_light > 0 {
            apply_night_light(buf, self.night_light);
        }

        stroke_rounded_rect(buf, bw, bh, 0, 0, bw, bh, 1, COL_BORDER);
        if self.light_theme { apply_light_palette(buf); }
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
            if self.search_focused {
                self.accent()
            } else {
                COL_BORDER
            },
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
                if dimmed {
                    argb(0x40, 0x88, 0x7D, 0xAE)
                } else {
                    cat.badge_col
                },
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
        font::draw_str(
            buf,
            bw,
            bh,
            cx,
            head_y,
            CATEGORIES[self.active_cat].name,
            COL_TEXT,
        );

        if matches!(self.active_cat, 0 | 2 | 3 | 4 | 5 | 6 | 8) {
            self.draw_btn(
                buf,
                bw,
                bh,
                cx + cw - 130,
                TITLEBAR_H + 14,
                118,
                26,
                b"Refresh Info",
                true,
            );
        }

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
        let max_bottom = bh - STATUSBAR_H - 8;
        draw_frosted_card(buf, bw, bh, cx, top, cw, 54, 10, COL_CARD, COL_BORDER);
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 16,
            top + 10,
            cw - 32,
            top + 50,
            &self.telemetry.ver_out[..self.telemetry.ver_len],
            COL_TEXT,
        );

        draw_frosted_card(buf, bw, bh, cx, top + 62, cw, 92, 10, COL_CARD, COL_BORDER);
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 70,
            b"Processor & Topology (cpuinfo)",
            COL_TEXT,
        );
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 16,
            top + 90,
            cw - 32,
            top + 150,
            &self.telemetry.cpu_out[..self.telemetry.cpu_len],
            COL_SUB,
        );

        draw_frosted_card(buf, bw, bh, cx, top + 162, cw, 92, 10, COL_CARD, COL_BORDER);
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 170,
            b"Memory & Frame Accounting (mem)",
            COL_TEXT,
        );
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 16,
            top + 190,
            cw - 32,
            top + 250,
            &self.telemetry.mem_out[..self.telemetry.mem_len],
            COL_SUB,
        );

        let last_h = (max_bottom - (top + 262)).max(60);
        draw_frosted_card(
            buf,
            bw,
            bh,
            cx,
            top + 262,
            cw,
            last_h,
            10,
            COL_CARD,
            COL_BORDER,
        );
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 270,
            b"System Uptime & Hardware Devices",
            COL_TEXT,
        );
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 16,
            top + 290,
            cw - 32,
            top + 312,
            &self.telemetry.uptime_out[..self.telemetry.uptime_len],
            self.accent(),
        );
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 16,
            top + 310,
            cw - 32,
            top + 262 + last_h - 6,
            &self.telemetry.devices_out[..self.telemetry.devices_len],
            COL_SUB,
        );
    }

    fn page_appearance(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        if self.content_scroll > 0 {
            draw_frosted_card(buf, bw, bh, cx, top, cw, 252, 12, COL_CARD, COL_BORDER);
            font::draw_str(buf, bw, bh, cx + 14, top + 10, b"Desktop visual options", COL_TEXT);
            font::draw_str(buf, bw, bh, cx + 14, top + 40, b"Color mode", COL_SUB);
            let mode_w = ((cw - 36) / 2).max(60);
            self.draw_btn(buf, bw, bh, cx + 12, top + 60, mode_w, 28, b"Amethyst Dark", !self.light_theme);
            self.draw_btn(buf, bw, bh, cx + 16 + mode_w, top + 60, mode_w, 28, b"Lavender Light", self.light_theme);
            font::draw_str(buf, bw, bh, cx + 14, top + 98, b"Cursor Theme", COL_SUB);
            let cursor_w = ((cw - 40) / 4).max(60);
            let cursor_names: [&[u8]; 4] = [b"White", b"Lavender", b"High Contrast", b"Large"];
            for (index, label) in cursor_names.iter().enumerate() {
                let x = cx + 12 + index as i32 * (cursor_w + 4);
                self.draw_btn(buf, bw, bh, x, top + 116, cursor_w, 28, label, self.cursor_style as usize == index);
            }
            self.draw_toggle_row(buf, bw, bh, cx + 14, top + 154, cw - 28, b"Show compact clock and memory widget", self.desktop_widgets);
            font::draw_str(buf, bw, bh, cx + 14, top + 188, b"Workspace color accents keep your wallpaper.", COL_MUTED);
            self.draw_btn(buf, bw, bh, cx + 12, top + 210, cw - 24, 26, b"Back to Appearance", false);
            return;
        }
        draw_frosted_card(buf, bw, bh, cx, top, cw, 380, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, bw, bh, cx + 14, top + 8, b"Backdrop Theme", COL_SUB);

        let names: [&[u8]; 4] = [b"Obsidian", b"Aurora", b"Indigo", b"Neon"];
        let b_w = ((cw - 36) / 4).max(60);
        for i in 0..4 {
            let bx = cx + 12 + (i as i32) * (b_w + 4);
            self.draw_btn(
                buf,
                bw,
                bh,
                bx,
                top + 28,
                b_w,
                28,
                names[i],
                self.theme_idx as usize == i,
            );
        }

        font::draw_str(buf, bw, bh, cx + 14, top + 78, b"Accent Color", COL_SUB);
        for (i, &col) in ACCENTS.iter().enumerate() {
            let acx = cx + 140 + (i as i32) * 28;
            if self.accent_idx == i {
                fill_circle(buf, bw, bh, acx, top + 84, 11, COL_TEXT);
            }
            fill_circle(buf, bw, bh, acx, top + 84, 9, col);
            if self.accent_idx == i {
                fill_circle(buf, bw, bh, acx, top + 84, 3, COL_TEXT);
            }
        }

        self.draw_toggle_row(
            buf,
            bw,
            bh,
            cx + 14,
            top + 114,
            cw - 28,
            b"Live Aero Compositor Glass (0x110C)",
            self.live_aero,
        );
        self.draw_toggle_row(
            buf,
            bw,
            bh,
            cx + 14,
            top + 150,
            cw - 28,
            b"Animated Aurora Backdrop",
            self.animate_blur,
        );
        self.draw_toggle_row(
            buf,
            bw,
            bh,
            cx + 14,
            top + 186,
            cw - 28,
            b"Frosted Micro-Grain Texture",
            self.frosted_grain,
        );

        let mut blur_val = [0u8; 16];
        let blur_label = fmt_num_suffix(self.blur_radius, b" px", &mut blur_val);
        self.draw_slider_row_val(
            buf,
            bw,
            bh,
            cx + 14,
            top + 228,
            cw - 28,
            b"Live Blur Radius",
            (self.blur_radius * 100) / 24,
            blur_label,
        );

        let mut op_val = [0u8; 16];
        let op_label = fmt_num_suffix(self.glass_opacity, b"%", &mut op_val);
        self.draw_slider_row_val(
            buf,
            bw,
            bh,
            cx + 14,
            top + 266,
            cw - 28,
            b"Glass Opacity",
            ((self.glass_opacity - 45) * 100) / 55,
            op_label,
        );

        font::draw_str(
            buf,
            bw,
            bh,
            cx + 14,
            top + 306,
            b"Wallpaper + next boot splash palette",
            COL_SUB,
        );
        let wallpaper_names: [&[u8]; 3] = [b"Nebula / Purple", b"Aurora / Ocean", b"Rose Dusk / Rose"];
        let w = ((cw - 36) / 3).max(60);
        for (index, name) in wallpaper_names.iter().enumerate() {
            let x = cx + 12 + index as i32 * (w + 4);
            self.draw_btn(
                buf,
                bw,
                bh,
                x,
                top + 326,
                w,
                28,
                name,
                self.wallpaper_idx as usize == index,
            );
        }
        if self.content_scroll == 0 {
            self.draw_btn(buf, bw, bh, cx + 12, top + 354, cw - 24, 24, b"More visual options", false);
        }

        self.draw_btn(buf, bw, bh, cx + 12, top + 354, cw - 24, 24, b"More visual options", false);
    }

    fn page_display(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        let max_bottom = bh - STATUSBAR_H - 8;
        draw_frosted_card(buf, bw, bh, cx, top, cw, 112, 12, COL_CARD, COL_BORDER);
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 14,
            top + 8,
            b"Dynamic Video Resolution (Bochs VBE + Compositor)",
            COL_SUB,
        );
        let modes: [(u32, u32, &[u8]); 4] = [
            (800, 600, b"800x600"),
            (1024, 768, b"1024x768"),
            (1280, 720, b"1280x720"),
            (1280, 800, b"1280x800"),
        ];
        let b_w = ((cw - 36) / 4).max(60);
        for (i, &(mw, mh, label)) in modes.iter().enumerate() {
            let bx = cx + 12 + (i as i32) * (b_w + 4);
            let active = self.telemetry.res_w == mw && self.telemetry.res_h == mh;
            self.draw_btn(buf, bw, bh, bx, top + 28, b_w, 28, label, active);
        }
        let mut nl_val = [0u8; 16];
        let nl_label = fmt_num_suffix(self.night_light, b"%", &mut nl_val);
        self.draw_slider_row_val(
            buf,
            bw,
            bh,
            cx + 14,
            top + 72,
            cw - 28,
            b"Night Light Warmth",
            self.night_light,
            nl_label,
        );

        draw_frosted_card(
            buf,
            bw,
            bh,
            cx,
            top + 122,
            cw,
            118,
            12,
            COL_CARD,
            COL_BORDER,
        );
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 14,
            top + 130,
            b"GPU & 3D Acceleration Engine (gpu3d)",
            COL_TEXT,
        );
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 14,
            top + 150,
            cw - 28,
            top + 236,
            &self.telemetry.gpu_out[..self.telemetry.gpu_len],
            COL_SUB,
        );

        let comp_h = (max_bottom - (top + 250)).max(80);
        draw_frosted_card(
            buf,
            bw,
            bh,
            cx,
            top + 250,
            cw,
            comp_h,
            12,
            COL_CARD,
            COL_BORDER,
        );
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 14,
            top + 258,
            b"Active Framebuffer & Compositor (video / compositor)",
            COL_TEXT,
        );
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 14,
            top + 278,
            cw - 28,
            top + 250 + comp_h - 6,
            &self.telemetry.comp_out[..self.telemetry.comp_len],
            COL_SUB,
        );
    }

    fn page_account(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        let max_bottom = bh - STATUSBAR_H - 8;
        draw_frosted_card(buf, bw, bh, cx, top, cw, 148, 12, COL_CARD, COL_BORDER);
        font::draw_str_truncated(
            buf,
            bw,
            bh,
            cx + 16,
            top + 12,
            if self.profile_count > 1 { b"User profile: click the home path to switch" } else { b"Active User Home Path (0x110B)" },
            cw - 32,
            COL_SUB,
        );
        font::draw_str_truncated(
            buf,
            bw,
            bh,
            cx + 16,
            top + 39,
            self.telemetry.home_bytes(),
            cw - 32,
            COL_TEXT,
        );
        font::draw_str_truncated(
            buf,
            bw,
            bh,
            cx + 16,
            top + 66,
            b"Trust Anchor: APTRUST1 + Creator RSA-2048",
            cw - 32,
            COL_SUB,
        );
        font::draw_str_truncated(
            buf,
            bw,
            bh,
            cx + 16,
            top + 93,
            b"Granted Capabilities: GUI (0x02) + Shell (0x04)",
            cw - 32,
            COL_MUTED,
        );
        let mut masked_pin = [0u8; 64];
        let pin_prompt = if self.pin_setup {
            let prefix = b"New lock PIN: ";
            let suffix = b"  (Enter saves)";
            masked_pin[..prefix.len()].copy_from_slice(prefix);
            masked_pin[prefix.len()..prefix.len() + self.pin_len].fill(b'*');
            let end = prefix.len() + self.pin_len;
            masked_pin[end..end + suffix.len()].copy_from_slice(suffix);
            &masked_pin[..end + suffix.len()]
        } else {
            b"Change lock PIN (4-12 digits) | Ctrl+Alt+L to lock"
        };
        font::draw_str_truncated(
            buf, bw, bh, cx + 16, top + 120, pin_prompt, cw - 32, COL_TEXT,
        );

        draw_frosted_card(
            buf,
            bw,
            bh,
            cx,
            top + 158,
            cw,
            140,
            12,
            COL_CARD,
            COL_BORDER,
        );
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 168,
            b"AegisDetect Integrity Baseline (aegisdetect)",
            COL_TEXT,
        );
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 16,
            top + 190,
            cw - 32,
            top + 292,
            &self.telemetry.trust_out[..self.telemetry.trust_len],
            COL_SUB,
        );

        let cmd_h = (max_bottom - (top + 306)).max(60);
        draw_frosted_card(
            buf,
            bw,
            bh,
            cx,
            top + 306,
            cw,
            cmd_h,
            12,
            COL_CARD,
            COL_BORDER,
        );
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 314,
            b"Command Database Signature (cmd verify)",
            COL_TEXT,
        );
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 16,
            top + 338,
            cw - 32,
            top + 306 + cmd_h - 6,
            &self.telemetry.cmd_out[..self.telemetry.cmd_len],
            COL_SUB,
        );
    }

    fn page_network(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        let max_bottom = bh - STATUSBAR_H - 8;
        draw_frosted_card(buf, bw, bh, cx, top, cw, 210, 12, COL_CARD, COL_BORDER);
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 14,
            top + 12,
            b"Live Network Interfaces (ifconfig)",
            COL_TEXT,
        );
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 14,
            top + 34,
            cw - 28,
            top + 204,
            &self.telemetry.net_out[..self.telemetry.net_len],
            COL_SUB,
        );

        let ping_h = (max_bottom - (top + 220)).max(90);
        draw_frosted_card(
            buf,
            bw,
            bh,
            cx,
            top + 220,
            cw,
            ping_h,
            12,
            COL_CARD,
            COL_BORDER,
        );
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 14,
            top + 230,
            b"ICMP Loopback & Stack Check (ping 127.0.0.1)",
            COL_TEXT,
        );
        self.draw_btn(
            buf,
            bw,
            bh,
            cx + 14,
            top + 266,
            200,
            32,
            b"Ping 127.0.0.1",
            true,
        );
        if self.telemetry.ping_len > 0 {
            self.draw_multiline_bounded(
                buf,
                bw,
                bh,
                cx + 14,
                top + 308,
                cw - 28,
                top + 220 + ping_h - 6,
                &self.telemetry.ping_out[..self.telemetry.ping_len],
                self.accent(),
            );
        }
    }

    fn page_storage(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        let max_bottom = bh - STATUSBAR_H - 8;
        draw_frosted_card(buf, bw, bh, cx, top, cw, 114, 12, COL_CARD, COL_BORDER);
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 10,
            b"Block Devices & GPT Partitions (disks)",
            COL_TEXT,
        );
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 16,
            top + 32,
            cw - 32,
            top + 108,
            &self.telemetry.disks_out[..self.telemetry.disks_len],
            COL_SUB,
        );

        draw_frosted_card(
            buf,
            bw,
            bh,
            cx,
            top + 124,
            cw,
            124,
            12,
            COL_CARD,
            COL_BORDER,
        );
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 134,
            b"PurpleFS Volume Status (df)",
            COL_TEXT,
        );
        let total = self.telemetry.storage_total_blocks;
        let free = self.telemetry.storage_free_blocks.min(total);
        let used = total.saturating_sub(free);
        if total == 0 {
            font::draw_str(buf, bw, bh, cx + 16, top + 162, b"Filesystem statistics unavailable", COL_MUTED);
        } else {
            let track_x = cx + 16;
            let track_w = cw - 32;
            fill_rounded_rect(buf, bw, bh, track_x, top + 162, track_w, 12, 6, COL_SURFACE);
            let used_w = ((used.saturating_mul(track_w as u64) / total).min(track_w as u64) as i32).max(3);
            fill_rounded_rect(buf, bw, bh, track_x, top + 162, used_w, 12, 6, self.accent());
            let total_mib = (total / 256).min(i32::MAX as u64) as i32;
            let used_mib = (used / 256).min(i32::MAX as u64) as i32;
            let free_mib = (free / 256).min(i32::MAX as u64) as i32;
            let mut value = [0u8; 32];
            let mut len = 0;
            push_bytes(&mut value, &mut len, b"Used ");
            push_u32(used_mib as u32, &mut value, &mut len);
            push_bytes(&mut value, &mut len, b" MiB of ");
            push_u32(total_mib as u32, &mut value, &mut len);
            push_bytes(&mut value, &mut len, b" MiB");
            font::draw_str(buf, bw, bh, cx + 16, top + 181, &value[..len], COL_SUB);
            let mut free_value = [0u8; 24];
            let mut free_len = 0;
            push_bytes(&mut free_value, &mut free_len, b"Free: ");
            push_u32(free_mib as u32, &mut free_value, &mut free_len);
            push_bytes(&mut free_value, &mut free_len, b" MiB");
            font::draw_str(buf, bw, bh, cx + 16, top + 202, &free_value[..free_len], COL_TEXT);
        }

        let mnt_h = (max_bottom - (top + 258)).max(80);
        draw_frosted_card(
            buf,
            bw,
            bh,
            cx,
            top + 258,
            cw,
            mnt_h,
            12,
            COL_CARD,
            COL_BORDER,
        );
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 268,
            b"Active VFS Mountpoints (mount)",
            COL_TEXT,
        );
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 16,
            top + 288,
            cw - 32,
            top + 258 + mnt_h - 6,
            &self.telemetry.mount_out[..self.telemetry.mount_len],
            COL_SUB,
        );
    }

    fn page_apps(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        let max_bottom = bh - STATUSBAR_H - 8;
        draw_frosted_card(buf, bw, bh, cx, top, cw, 258, 12, COL_CARD, COL_BORDER);
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 12,
            b"Signed Bundles in /System/Applications",
            COL_TEXT,
        );
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 16,
            top + 34,
            cw - 32,
            top + 142,
            &self.telemetry.apps_out[..self.telemetry.apps_len],
            COL_SUB,
        );
        self.draw_btn(
            buf,
            bw,
            bh,
            cx + 16,
            top + 148,
            168,
            28,
            b"Pin VLC to Dock",
            self.dock_vlc,
        );
        let workspace = match self.vlc_workspace {
            0 => b"VLC: Main".as_slice(),
            1 => b"VLC: Work".as_slice(),
            2 => b"VLC: Media".as_slice(),
            3 => b"VLC: Tools".as_slice(),
            _ => b"VLC: Current".as_slice(),
        };
        self.draw_btn(buf, bw, bh, cx + 194, top + 148, 168, 28, workspace, false);

        let terminal_workspace = match self.terminal_workspace {
            0 => b"Terminal: Main".as_slice(),
            1 => b"Terminal: Work".as_slice(),
            2 => b"Terminal: Media".as_slice(),
            3 => b"Terminal: Tools".as_slice(),
            _ => b"Terminal: Current".as_slice(),
        };
        self.draw_btn(
            buf,
            bw,
            bh,
            cx + 16,
            top + 182,
            168,
            28,
            terminal_workspace,
            false,
        );

        let files_workspace = match self.files_workspace {
            0 => b"Files: Main".as_slice(), 1 => b"Files: Work".as_slice(),
            2 => b"Files: Media".as_slice(), 3 => b"Files: Tools".as_slice(),
            _ => b"Files: Current".as_slice(),
        };
        let rule_width = (cw - 40) / 2;
        self.draw_btn(buf, bw, bh, cx + 16, top + 216, rule_width, 28, files_workspace, false);
        let settings_workspace = match self.settings_workspace {
            0 => b"Settings: Main".as_slice(), 1 => b"Settings: Work".as_slice(),
            2 => b"Settings: Media".as_slice(), 3 => b"Settings: Tools".as_slice(),
            _ => b"Settings: Current".as_slice(),
        };
        self.draw_btn(buf, bw, bh, cx + 24 + rule_width, top + 216, rule_width, 28, settings_workspace, false);

        let task_h = (max_bottom - (top + 268)).max(56);
        draw_frosted_card(
            buf,
            bw,
            bh,
            cx,
            top + 268,
            cw,
            task_h,
            12,
            COL_CARD,
            COL_BORDER,
        );
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 278,
            b"Active Kernel & Ring 3 Tasks (tasks)",
            COL_TEXT,
        );
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 16,
            top + 300,
            cw - 32,
            top + 234 + task_h - 6,
            &self.telemetry.tasks_out[..self.telemetry.tasks_len],
            COL_SUB,
        );
    }

    fn page_input(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        let max_bottom = bh - STATUSBAR_H - 8;
        draw_frosted_card(buf, bw, bh, cx, top, cw, 128, 12, COL_CARD, COL_BORDER);
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 12,
            b"Hardware Mouse & Keyboard Subsystems (mouse)",
            COL_TEXT,
        );
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 16,
            top + 34,
            cw - 32,
            top + 122,
            &self.telemetry.mouse_out[..self.telemetry.mouse_len],
            COL_SUB,
        );

        let test_h = (max_bottom - (top + 138)).max(110);
        draw_frosted_card(
            buf,
            bw,
            bh,
            cx,
            top + 138,
            cw,
            test_h,
            12,
            COL_CARD,
            COL_BORDER,
        );
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 150,
            b"Live Input Event Monitor (0x1105)",
            COL_TEXT,
        );

        let mut line = [b' '; 48];
        let prefix = b"Last Key ASCII: ";
        line[..prefix.len()].copy_from_slice(prefix);
        line[prefix.len()] = if (0x20..=0x7E).contains(&self.last_key) {
            self.last_key
        } else {
            b'.'
        };
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 180,
            &line[..prefix.len() + 1],
            self.accent(),
        );

        let mut ptr_buf = [0u8; 48];
        let ptr_txt = fmt_ptr(
            self.last_ptr_x,
            self.last_ptr_y,
            self.last_btns,
            &mut ptr_buf,
        );
        font::draw_str(buf, bw, bh, cx + 16, top + 206, ptr_txt, COL_TEXT);

        let wmsg: &[u8] = if self.last_wheel < 0 {
            b"Last Mouse Wheel: Scroll Up"
        } else if self.last_wheel > 0 {
            b"Last Mouse Wheel: Scroll Down"
        } else {
            b"Last Mouse Wheel: None"
        };
        font::draw_str(buf, bw, bh, cx + 16, top + 232, wmsg, COL_SUB);
        let mut key_value = [SHORTCUT_DEFAULT_KEYS[self.shortcut_action]];
        if self.shortcut_action == 0 {
            key_value[0] = self.launcher_key;
        } else if let Ok(1) = preference_get(SHORTCUT_PREFS[self.shortcut_action], &mut key_value) {
        }
        let one_key = [key_value[0]];
        let key_name: &[u8] = match key_value[0] {
            b' ' => b"Space",
            b'\t' => b"Tab",
            _ => &one_key,
        };
        let mut chord = [0u8; 72];
        let mut chord_len = 0;
        let action = SHORTCUT_LABELS[self.shortcut_action];
        chord[..action.len()].copy_from_slice(action);
        chord_len += action.len();
        chord[chord_len..chord_len + 3].copy_from_slice(b"  [");
        chord_len += 3;
        let modifiers = SHORTCUT_MODIFIERS[self.shortcut_action];
        chord[chord_len..chord_len + modifiers.len()].copy_from_slice(modifiers);
        chord_len += modifiers.len();
        chord[chord_len] = b'+';
        chord_len += 1;
        chord[chord_len..chord_len + key_name.len()].copy_from_slice(key_name);
        chord_len += key_name.len();
        chord[chord_len] = b']';
        chord_len += 1;
        font::draw_str(buf, bw, bh, cx + 16, top + 260, &chord[..chord_len], COL_TEXT);
        let labels: [&[u8]; 3] = [b"Previous", b"Next", b"Set key"];
        for (index, label) in labels.iter().enumerate() {
            let x = cx + 14 + index as i32 * 120;
            self.draw_btn(
                buf,
                bw,
                bh,
                x,
                top + 282,
                112,
                28,
                label,
                index == 2 && self.shortcut_capture,
            );
        }
        self.draw_toggle_row(
            buf,
            bw,
            bh,
            cx + 14,
            top + 318,
            cw - 28,
            b"Reduce desktop motion",
            self.reduce_motion,
        );
        self.draw_toggle_row(
            buf,
            bw,
            bh,
            cx + 14,
            top + 350,
            cw - 28,
            b"Increase desktop contrast",
            self.high_contrast,
        );
    }

    fn page_developer(&self, buf: &mut [u32], bw: i32, bh: i32, cx: i32, top: i32, cw: i32) {
        let max_bottom = bh - STATUSBAR_H - 8;
        draw_frosted_card(buf, bw, bh, cx, top, cw, 214, 12, COL_CARD, COL_BORDER);
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 14,
            b"ABI Arena: 256 MiB / 512 Live Mappings (0x1108)",
            COL_TEXT,
        );
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 38,
            b"Bundle Ceiling: 32 MiB (APAPP200, Ed25519 + APTRUST1)",
            COL_SUB,
        );
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 62,
            b"Offscreen Buffers: 2x ARGB8888 Blur Surfaces (cached)",
            COL_SUB,
        );
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 86,
            b"Framebuffer: Write-Combining PAT1 + Dirty-Rect Present",
            COL_MUTED,
        );

        let mut stress_buf = [0u8; 48];
        let stress_txt = fmt_stress(self.stress_runs, self.last_stress_kcycles, &mut stress_buf);
        font::draw_str(buf, bw, bh, cx + 16, top + 118, stress_txt, self.accent());

        self.draw_btn(
            buf,
            bw,
            bh,
            cx + 16,
            top + 166,
            216,
            34,
            b"Run 12-Pass Blur Stress",
            true,
        );
        self.draw_btn(
            buf,
            bw,
            bh,
            cx + 244,
            top + 166,
            200,
            34,
            b"Refresh GPU / Video",
            false,
        );

        let vid_h = (max_bottom - (top + 224)).max(76);
        draw_frosted_card(
            buf,
            bw,
            bh,
            cx,
            top + 224,
            cw,
            vid_h,
            12,
            COL_CARD,
            COL_BORDER,
        );
        font::draw_str(
            buf,
            bw,
            bh,
            cx + 16,
            top + 234,
            b"Framebuffer & Video Mode (video)",
            COL_TEXT,
        );
        self.draw_multiline_bounded(
            buf,
            bw,
            bh,
            cx + 16,
            top + 256,
            cw - 32,
            top + 224 + vid_h - 6,
            &self.telemetry.video_out[..self.telemetry.video_len],
            COL_SUB,
        );
    }

    // ========================================================================
    // Shared Widget Helpers
    // ========================================================================

    fn draw_toggle_row(
        &self,
        buf: &mut [u32],
        bw: i32,
        bh: i32,
        x: i32,
        y: i32,
        w: i32,
        label: &[u8],
        on: bool,
    ) {
        font::draw_str_truncated(buf, bw, bh, x, y + 6, label, w - 60, COL_TEXT);
        let tx = x + w - 44;
        fill_rounded_rect(
            buf,
            bw,
            bh,
            tx,
            y + 3,
            42,
            22,
            11,
            if on { self.accent() } else { COL_SURFACE },
        );
        fill_circle(
            buf,
            bw,
            bh,
            if on { tx + 31 } else { tx + 11 },
            y + 14,
            8,
            COL_TEXT,
        );
    }

    fn draw_slider_row_val(
        &self,
        buf: &mut [u32],
        bw: i32,
        bh: i32,
        x: i32,
        y: i32,
        w: i32,
        label: &[u8],
        pct: i32,
        val_txt: &[u8],
    ) {
        font::draw_str(buf, bw, bh, x, y + 4, label, COL_SUB);
        let (sx, sw) = self.slider_x();
        let vw = font::measure_str(val_txt);
        font::draw_str(
            buf,
            bw,
            bh,
            (x + w - vw).max(sx + sw + 8),
            y + 4,
            val_txt,
            COL_TEXT,
        );
        fill_rounded_rect(buf, bw, bh, sx, y + 9, sw, 6, 3, COL_SURFACE);
        let fill = ((pct.clamp(0, 100) * sw) / 100).max(4);
        fill_rounded_rect(buf, bw, bh, sx, y + 9, fill, 6, 3, self.accent());
        fill_circle(buf, bw, bh, sx + fill, y + 12, 7, COL_TEXT);
    }

    fn draw_btn(
        &self,
        buf: &mut [u32],
        bw: i32,
        bh: i32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        label: &[u8],
        active: bool,
    ) {
        fill_rounded_rect(
            buf,
            bw,
            bh,
            x,
            y,
            w,
            h,
            7,
            if active { self.accent() } else { COL_SURFACE },
        );
        stroke_rounded_rect(buf, bw, bh, x, y, w, h, 7, COL_BORDER);
        let tw = font::measure_str(label);
        font::draw_str(
            buf,
            bw,
            bh,
            x + (w - tw) / 2,
            y + (h - font::FONT_H) / 2,
            label,
            COL_TEXT,
        );
    }

    fn draw_multiline_bounded(
        &self,
        buf: &mut [u32],
        bw: i32,
        bh: i32,
        x: i32,
        mut y: i32,
        max_w: i32,
        max_y: i32,
        data: &[u8],
        col: u32,
    ) {
        let mut pos = 0;
        while pos < data.len() && (data[pos] == b'\n' || data[pos] == b'\r') {
            pos += 1;
        }
        while pos < data.len() && y + 20 <= max_y {
            let st = pos;
            while pos < data.len() && data[pos] != b'\n' && data[pos] != b'\r' {
                pos += 1;
            }
            font::draw_str_truncated(buf, bw, bh, x, y, &data[st..pos], max_w, col);
            y += 22;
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

fn apply_light_palette(pixels: &mut [u32]) {
    for pixel in pixels {
        let alpha = *pixel & 0xFF00_0000;
        let (r, g, b) = ((*pixel >> 16) & 255, (*pixel >> 8) & 255, *pixel & 255);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let luma = (r * 54 + g * 183 + b * 19) >> 8;
        let sat = max - min;
        let (nr, ng, nb) = if luma < 92 {
            (246, 243, 250)
        } else if luma > 210 && sat < 74 {
            (39, 30, 50)
        } else if sat < 48 {
            let shade = 48 + (luma - 92).min(90) / 2;
            (shade, shade.saturating_sub(5), shade + 8)
        } else {
            continue;
        };
        *pixel = alpha | (nr << 16) | (ng << 8) | nb;
    }
}

#[inline]
fn dist_sq(x0: i32, y0: i32, x1: i32, y1: i32) -> i32 {
    let dx = x0 - x1;
    let dy = y0 - y1;
    dx * dx + dy * dy
}

fn to_lower(b: u8) -> u8 {
    if b >= b'A' && b <= b'Z' {
        b + 32
    } else {
        b
    }
}

fn contains_ci(hay: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if hay.len() < needle.len() {
        return false;
    }
    for i in 0..=(hay.len() - needle.len()) {
        let mut ok = true;
        for j in 0..needle.len() {
            if to_lower(hay[i + j]) != to_lower(needle[j]) {
                ok = false;
                break;
            }
        }
        if ok {
            return true;
        }
    }
    false
}

#[inline]
fn read_tsc() -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe {
        core::arch::asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags));
    }
    ((hi as u64) << 32) | (lo as u64)
}

fn push_u32(val: u32, out: &mut [u8], pos: &mut usize) {
    if val == 0 {
        if *pos < out.len() {
            out[*pos] = b'0';
            *pos += 1;
        }
        return;
    }
    let mut tmp = [0u8; 10];
    let mut n = 0;
    let mut v = val;
    while v > 0 && n < 10 {
        tmp[n] = b'0' + (v % 10) as u8;
        v /= 10;
        n += 1;
    }
    for i in (0..n).rev() {
        if *pos < out.len() {
            out[*pos] = tmp[i];
            *pos += 1;
        }
    }
}

fn push_bytes(bytes: &mut [u8], position: &mut usize, value: &[u8]) {
    let length = value.len().min(bytes.len().saturating_sub(*position));
    bytes[*position..*position + length].copy_from_slice(&value[..length]);
    *position += length;
}

fn parse_appearance_preferences(input: &[u8]) -> Option<[u32; 7]> {
    let mut values = [0; 7];
    let mut index = 0;
    let mut value = 0u32;
    let mut digits = 0;
    for byte in input.iter().copied().chain(core::iter::once(b',')) {
        if byte.is_ascii_digit() {
            value = value.checked_mul(10)?.checked_add(u32::from(byte - b'0'))?;
            digits += 1;
            if digits > 10 {
                return None;
            }
        } else if byte == b',' && digits > 0 && index < values.len() {
            values[index] = value;
            index += 1;
            value = 0;
            digits = 0;
        } else {
            return None;
        }
    }
    (index == values.len()).then_some(values)
}

fn read_workspace_preference(key: &str) -> u8 {
    let mut value = [0u8; 2];
    if matches!(preference_get(key, &mut value), Ok(1)) && (b'0'..=b'3').contains(&value[0]) {
        value[0] - b'0'
    } else {
        4
    }
}

fn fmt_num_suffix<'a>(val: i32, suffix: &[u8], buf: &'a mut [u8; 16]) -> &'a [u8] {
    let mut pos = 0;
    push_u32(val.max(0) as u32, buf, &mut pos);
    for &b in suffix {
        if pos < buf.len() {
            buf[pos] = b;
            pos += 1;
        }
    }
    &buf[..pos]
}

fn fmt_stress<'a>(runs: u32, kcycles: u32, buf: &'a mut [u8; 48]) -> &'a [u8] {
    let mut pos = 0;
    for &b in b"Stress runs: " {
        if pos < buf.len() {
            buf[pos] = b;
            pos += 1;
        }
    }
    push_u32(runs, buf, &mut pos);
    if runs > 0 {
        for &b in b"  (" {
            if pos < buf.len() {
                buf[pos] = b;
                pos += 1;
            }
        }
        push_u32(kcycles, buf, &mut pos);
        for &b in b" kcycles/pass)" {
            if pos < buf.len() {
                buf[pos] = b;
                pos += 1;
            }
        }
    }
    &buf[..pos]
}

fn fmt_ptr<'a>(x: i32, y: i32, btns: u32, buf: &'a mut [u8; 48]) -> &'a [u8] {
    let mut pos = 0;
    for &b in b"Pointer: (" {
        if pos < buf.len() {
            buf[pos] = b;
            pos += 1;
        }
    }
    push_u32(x.max(0) as u32, buf, &mut pos);
    for &b in b", " {
        if pos < buf.len() {
            buf[pos] = b;
            pos += 1;
        }
    }
    push_u32(y.max(0) as u32, buf, &mut pos);
    for &b in b")  Buttons: 0x" {
        if pos < buf.len() {
            buf[pos] = b;
            pos += 1;
        }
    }
    let hex = b"0123456789ABCDEF";
    if pos < buf.len() {
        buf[pos] = hex[(btns & 0xF) as usize];
        pos += 1;
    }
    &buf[..pos]
}
