//! Global Application Bar (macOS-style full-width frosted liquid-glass bar).
//!
//! Zero menus are hardcoded in the OS: a focused native app only displays menus
//! in the bar when it explicitly exports its menu schema to the compositor via
//! `SYS_APP_MENU_EXPORT` (`0x1121`). Clicking an exported item delivers
//! `EVENT_MENU_ACTION` (`7`) with `detail = action_id` back to the owning app.

use alloc::string::String;
use alloc::vec::Vec;
use crate::compositor::desktop::BAR_HEIGHT;
use crate::drivers::font::{text_width, FontWeight, DESKTOP_HEIGHT};
use crate::compositor::surface::{Rect, Surface};

const GLOBAL_BAR_H: usize = 32;
const MAX_MENUS_PER_WINDOW: usize = 16;
const MAX_ITEMS_PER_MENU: usize = 16;
const MAX_REGISTERED_WINDOWS: usize = 16;

#[derive(Clone)]
pub struct ExportedMenuItem {
    pub label: String,
    pub shortcut: String,
    pub action_id: u32,
}

#[derive(Clone)]
pub struct ExportedMenu {
    pub title: String,
    pub items: Vec<ExportedMenuItem>,
}

struct WindowMenuEntry {
    window_id: usize,
    menus: Vec<ExportedMenu>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GlobalMenuClick {
    None,
    Consumed,
    AppAction { window_id: usize, action_id: u32 },
}

struct GlobalBarState {
    last_window_id: Option<usize>,
    last_app_hash: u64,
    /// Smooth 0..256 morph progress when active app or exported menus change.
    morph_q8: i32,
    /// Spring-damped gliding liquid hover pill position & width (x4 fixed-point).
    pill_x_q2: i32,
    pill_w_q2: i32,
    pill_vx_q2: i32,
    pill_vw_q2: i32,
    pill_alpha_q8: i32,
    /// Currently open menu index on the focused window's exported menu bar.
    open_menu: Option<usize>,
    open_anchor_x: i32,
    /// Spring-damped elastic dropdown open progress (0..256).
    dropdown_q8: i32,
    dropdown_vel_q8: i32,
    /// Press squish impulse (0..256).
    squish_q8: i32,
}

impl GlobalBarState {
    const fn new() -> Self {
        Self {
            last_window_id: None,
            last_app_hash: 0,
            morph_q8: 256,
            pill_x_q2: 0,
            pill_w_q2: 0,
            pill_vx_q2: 0,
            pill_vw_q2: 0,
            pill_alpha_q8: 0,
            open_menu: None,
            open_anchor_x: 0,
            dropdown_q8: 0,
            dropdown_vel_q8: 0,
            squish_q8: 0,
        }
    }
}

static GLOBAL_BAR: crate::sync::Spinlock<GlobalBarState> =
    crate::sync::Spinlock::new(GlobalBarState::new());
static EXPORTED_MENUS: crate::sync::Spinlock<Vec<WindowMenuEntry>> =
    crate::sync::Spinlock::new(Vec::new());

fn fnv1a_str(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn app_display_name(active_app: Option<&str>) -> &str {
    match active_app {
        Some(s) if !s.trim().is_empty() => s.trim(),
        _ => "Purple",
    }
}

/// Export (or clear if empty) a native app window's menu schema.
/// Wire format (UTF-8 lines):
///   M:<MenuTitle>
///   I:<ItemLabel>|<Shortcut>|<action_id>
pub fn export_window_menus_spec(window_id: usize, spec: &str) -> bool {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        clear_window_menus(window_id);
        return true;
    }

    let mut menus: Vec<ExportedMenu> = Vec::new();
    for raw_line in trimmed.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(title) = line.strip_prefix("M:") {
            let title = title.trim();
            if !title.is_empty() && menus.len() < MAX_MENUS_PER_WINDOW {
                menus.push(ExportedMenu {
                    title: String::from(&title[..title.len().min(32)]),
                    items: Vec::new(),
                });
            }
        } else if let Some(rest) = line.strip_prefix("I:") {
            if let Some(cur) = menus.last_mut() {
                if cur.items.len() < MAX_ITEMS_PER_MENU {
                    let mut parts = rest.splitn(3, '|');
                    let label = parts.next().unwrap_or("").trim();
                    let shortcut = parts.next().unwrap_or("").trim();
                    let action_str = parts.next().unwrap_or("0").trim();
                    let action_id = action_str.parse::<u32>().unwrap_or(0);
                    if !label.is_empty() {
                        cur.items.push(ExportedMenuItem {
                            label: String::from(&label[..label.len().min(40)]),
                            shortcut: String::from(&shortcut[..shortcut.len().min(16)]),
                            action_id,
                        });
                    }
                }
            }
        }
    }

    let mut reg = EXPORTED_MENUS.lock();
    if let Some(existing) = reg.iter_mut().find(|e| e.window_id == window_id) {
        existing.menus = menus;
    } else {
        if reg.len() >= MAX_REGISTERED_WINDOWS {
            reg.remove(0);
        }
        reg.push(WindowMenuEntry { window_id, menus });
    }
    drop(reg);

    let mut g = GLOBAL_BAR.lock();
    if g.last_window_id == Some(window_id) {
        g.morph_q8 = 48;
        g.open_menu = None;
    }
    true
}

/// Remove exported menus when a window closes or unexports its menu bar.
pub fn clear_window_menus(window_id: usize) {
    let mut reg = EXPORTED_MENUS.lock();
    reg.retain(|e| e.window_id != window_id);
    drop(reg);
    let mut g = GLOBAL_BAR.lock();
    if g.last_window_id == Some(window_id) {
        g.open_menu = None;
        g.dropdown_q8 = 0;
        g.morph_q8 = 48;
    }
}

fn clone_window_menus(window_id: Option<usize>) -> Vec<ExportedMenu> {
    let Some(wid) = window_id else {
        return Vec::new();
    };
    let reg = EXPORTED_MENUS.lock();
    reg.iter()
        .find(|e| e.window_id == wid)
        .map(|e| e.menus.clone())
        .unwrap_or_default()
}

pub fn has_active_animation() -> bool {
    let g = GLOBAL_BAR.lock();
    g.morph_q8 < 254
        || g.squish_q8 > 2
        || (g.open_menu.is_some() && g.dropdown_q8 < 254)
        || (g.open_menu.is_none() && g.dropdown_q8 > 2)
        || g.pill_vx_q2.abs() > 1
        || g.pill_vw_q2.abs() > 1
}

pub fn close_menu() {
    GLOBAL_BAR.lock().open_menu = None;
}

/// Handle a left-click on the full-width macOS Global Application Bar or its dropdown.
pub fn handle_click(
    x: i32,
    y: i32,
    active_window_id: Option<usize>,
    active_app: Option<&str>,
    screen_w: usize,
) -> GlobalMenuClick {
    let Some(wid) = active_window_id else {
        close_menu();
        return GlobalMenuClick::None;
    };
    let menus = clone_window_menus(Some(wid));
    if menus.is_empty() {
        close_menu();
        return GlobalMenuClick::None;
    }

    let open_info = {
        let g = GLOBAL_BAR.lock();
        g.open_menu.map(|idx| (idx, g.open_anchor_x))
    };

    // 1. Check open dropdown first
    if let Some((menu_idx, anchor_x)) = open_info {
        if let Some(menu) = menus.get(menu_idx) {
            if !menu.items.is_empty() {
                let dw = 244usize;
                let dh = 12 + menu.items.len() * 30;
                let dx = anchor_x.clamp(8, (screen_w as i32 - dw as i32 - 8).max(8));
                let dy = GLOBAL_BAR_H as i32 + 4;
                if x >= dx && x < dx + dw as i32 && y >= dy && y < dy + dh as i32 {
                    let row = ((y - dy - 6).max(0) as usize) / 30;
                    if let Some(ent) = menu.items.get(row) {
                        GLOBAL_BAR.lock().open_menu = None;
                        return GlobalMenuClick::AppAction {
                            window_id: wid,
                            action_id: ent.action_id,
                        };
                    }
                }
            }
        }
    }

    // 2. Check exported menu items along the top global bar
    if y >= 0 && y < GLOBAL_BAR_H as i32 {
        let app_name = app_display_name(active_app);
        let app_w = text_width(app_name, FontWeight::Bold).min(160) as i32;
        let mut mx = 42 + app_w + 14;
        for (i, menu) in menus.iter().enumerate() {
            let lw = text_width(&menu.title, FontWeight::Regular) as i32 + 16;
            if x >= mx && x < mx + lw {
                let mut g = GLOBAL_BAR.lock();
                g.squish_q8 = 256;
                if g.open_menu == Some(i) {
                    g.open_menu = None;
                } else {
                    g.open_menu = Some(i);
                    g.open_anchor_x = mx - 4;
                    g.dropdown_q8 = 96;
                    g.dropdown_vel_q8 = 48;
                }
                return GlobalMenuClick::Consumed;
            }
            mx += lw + 2;
        }
    }

    if open_info.is_some() {
        GLOBAL_BAR.lock().open_menu = None;
    }
    GlobalMenuClick::None
}

/// Renders the elastic liquid-glass dropdown menu cleanly below the macOS Global Bar.
pub fn render_dropdown(
    target: &mut Surface,
    active_window_id: Option<usize>,
    cursor_x: i32,
    cursor_y: i32,
) {
    let menus = clone_window_menus(active_window_id);
    let (menu_idx, anchor_x, anim_q8) = {
        let mut g = GLOBAL_BAR.lock();
        if menus.is_empty() {
            g.open_menu = None;
            g.dropdown_q8 = 0;
            return;
        }
        if g.open_menu.is_some() {
            let diff = 256 - g.dropdown_q8;
            g.dropdown_vel_q8 = (g.dropdown_vel_q8 * 140 + diff * 110) >> 8;
            g.dropdown_q8 = (g.dropdown_q8 + g.dropdown_vel_q8).clamp(0, 272);
            if diff.abs() < 4 && g.dropdown_vel_q8.abs() < 4 {
                g.dropdown_q8 = 256;
                g.dropdown_vel_q8 = 0;
            }
        } else if g.dropdown_q8 > 0 {
            g.dropdown_q8 = (g.dropdown_q8 * 145) >> 8;
            if g.dropdown_q8 < 6 {
                g.dropdown_q8 = 0;
            }
        }
        match g.open_menu {
            Some(idx) if g.dropdown_q8 > 8 => (idx, g.open_anchor_x, g.dropdown_q8),
            _ => return,
        }
    };

    let Some(menu) = menus.get(menu_idx) else {
        return;
    };
    if menu.items.is_empty() {
        return;
    }

    let dw = 244usize;
    let full_h = 16 + menu.items.len() * 30;
    let scale_q8 = anim_q8.clamp(160, 256);
    let dh = ((full_h as i32 * scale_q8) >> 8).max(40) as usize;
    let slide_y = ((256 - anim_q8.min(256)) * 6) >> 8;
    let dx = anchor_x.clamp(8, (target.width as i32 - dw as i32 - 8).max(8));
    let dy = GLOBAL_BAR_H as i32 + 4 - slide_y;
    let rect = Rect::new(dx, dy, dw, dh);

    let glassy = crate::kernel::preferences::glassy_enabled();
    if glassy {
        crate::compositor::blend::render_drop_shadow(target, rect, 12);
        crate::compositor::blend::frost_backdrop(target, rect, 16);
    }
    let fill = if glassy { 0xEC140F24 } else { 0xF8140F24 };
    crate::ui::glass::rounded_glass(target, rect.x, rect.y, rect.w, rect.h, 11, fill, 0x58FFFFFF);

    let clip_bottom = dy + dh as i32 - 6;
    for (i, ent) in menu.items.iter().enumerate() {
        let ry = dy + 8 + (i as i32) * 30;
        if ry + 26 > clip_bottom {
            break;
        }
        let row_rect = Rect::new(dx + 6, ry, dw.saturating_sub(12), 26);
        let hovered = row_rect.contains(cursor_x, cursor_y);
        if hovered {
            crate::ui::glass::rounded_glass(
                target,
                row_rect.x,
                row_rect.y,
                row_rect.w,
                row_rect.h,
                7,
                0x58A855F7,
                0x6AE9D5FF,
            );
        }
        target.draw_text_styled(
            (row_rect.x + 10) as usize,
            (row_rect.y + 5) as usize,
            &ent.label,
            if hovered { 0xFFFFFFFF } else { 0xFFEBE4F7 },
            0,
            true,
            (row_rect.right() - 8) as usize,
            FontWeight::Regular,
        );
        if !ent.shortcut.is_empty() {
            let sw = text_width(&ent.shortcut, FontWeight::Regular) as i32;
            target.draw_text_styled(
                (row_rect.right() - sw - 8).max(row_rect.x + 10) as usize,
                (row_rect.y + 5) as usize,
                &ent.shortcut,
                0xFF9F92B8,
                0,
                true,
                (row_rect.right() - 4) as usize,
                FontWeight::Regular,
            );
        }
    }
}

fn blend_rect(target: &mut Surface, rect: Rect, color: u32) {
    let x0 = rect.x.max(0) as usize;
    let y0 = rect.y.max(0) as usize;
    let x1 = ((rect.x + rect.w as i32).max(0) as usize).min(target.width);
    let y1 = ((rect.y + rect.h as i32).max(0) as usize).min(target.height);
    for y in y0..y1 {
        for x in x0..x1 {
            target.blend_pixel(x, y, color);
        }
    }
}

pub fn render(
    target: &mut Surface,
    active_window_id: Option<usize>,
    active_app: Option<&str>,
    quick_open: bool,
) {
    render_with_cursor(target, active_window_id, active_app, quick_open, -1, -1);
}

/// Full-width macOS-style Frosted Liquid-Glass Global Application Bar.
pub fn render_with_cursor(
    target: &mut Surface,
    active_window_id: Option<usize>,
    active_app: Option<&str>,
    quick_open: bool,
    cursor_x: i32,
    cursor_y: i32,
) {
    if !target.is_valid() || target.width < 320 || target.height < BAR_HEIGHT {
        return;
    }
    let w = target.width;
    let glassy = crate::kernel::preferences::glassy_enabled();
    let text_col = 0xFFF4F1FA;
    let dim_col = 0xFFB5AACB;
    let accent_col = 0xFFA855F7;
    let bar_rect = Rect::new(0, 0, w, GLOBAL_BAR_H);

    // Full-width frosted liquid-glass strip + crisp 1px bottom hairline
    if glassy {
        crate::compositor::blend::frost_backdrop(target, bar_rect, 16);
        blend_rect(target, bar_rect, 0x9E120D1F);
    } else {
        target.fill_rect(bar_rect, 0xEE120D1F);
    }
    blend_rect(target, Rect::new(0, GLOBAL_BAR_H as i32 - 1, w, 1), 0x34FFFFFF);

    let app_name = app_display_name(active_app);
    let (morph_q8, open_menu_idx) = {
        let mut g = GLOBAL_BAR.lock();
        let h = fnv1a_str(app_name);
        if g.last_window_id != active_window_id || h != g.last_app_hash {
            g.last_window_id = active_window_id;
            g.last_app_hash = h;
            g.morph_q8 = 32;
            g.open_menu = None;
            g.dropdown_q8 = 0;
        }
        if g.morph_q8 < 256 {
            g.morph_q8 = (g.morph_q8 + ((256 - g.morph_q8) >> 2).max(14)).min(256);
        }
        if g.squish_q8 > 0 {
            g.squish_q8 = (g.squish_q8 * 170) >> 8;
        }
        (g.morph_q8, g.open_menu)
    };

    // Subtle violet liquid shimmer along bottom hairline when switching apps
    if morph_q8 < 248 {
        let rim_a = (((256 - morph_q8) * 160) >> 8).clamp(0, 160) as u32;
        blend_rect(
            target,
            Rect::new(0, GLOBAL_BAR_H as i32 - 1, w, 1),
            (rim_a << 24) | 0xC084FC,
        );
    }

    let text_y = GLOBAL_BAR_H.saturating_sub(DESKTOP_HEIGHT) / 2;

    // ── Left Side: Purple Mark (P) + Bold Active App Name (+ App-Exported Menus if any) ──
    render_purple_mark(target, 12, 4);

    let slide_x = ((256 - morph_q8) * 10) >> 8;
    let app_x = 42 + slide_x;
    let app_w = text_width(app_name, FontWeight::Bold).min(160);
    target.draw_text_styled(
        app_x as usize,
        text_y,
        app_name,
        text_col,
        0,
        true,
        (app_x + app_w as i32 + 4) as usize,
        FontWeight::Bold,
    );

    // ── Right Side: NTP Local Clock + System Tray + Dynamic Audio Waveform ──
    let t = crate::net::sntp::local_wall_time();
    let dow = day_of_week_name(t.year as i32, t.month, t.day);
    let mon = month_name(t.month);
    let datetime = if crate::kernel::preferences::clock_12h_enabled() {
        let (h12, ampm) = match t.hour {
            0 => (12, "AM"),
            1..=11 => (t.hour, "AM"),
            12 => (12, "PM"),
            _ => (t.hour - 12, "PM"),
        };
        alloc::format!("{} {} {}  {}:{:02} {}", dow, mon, t.day, h12, t.minute, ampm)
    } else {
        alloc::format!("{} {} {}  {:02}:{:02}", dow, mon, t.day, t.hour, t.minute)
    };
    let clock_w = text_width(&datetime, FontWeight::Regular);
    let clock_x = (w as i32 - clock_w as i32 - 14).max(400);
    target.draw_text_styled(
        clock_x as usize,
        text_y,
        &datetime,
        text_col,
        0,
        true,
        w.saturating_sub(6),
        FontWeight::Regular,
    );

    let net_ok = crate::net::nic_ready();
    let vol = crate::drivers::audio::get_volume();
    let muted = vol == 0;
    let audio_playing = crate::drivers::audio::is_streaming();
    let tray_x = clock_x - 102;
    let iy = (GLOBAL_BAR_H as i32 - 14) / 2;

    // Glassy TrayFluidEngine: spring-gliding liquid hover capsule across live tray & clock
    let tray_hover_target = if cursor_y >= 0 && cursor_y < GLOBAL_BAR_H as i32 {
        if cursor_x >= clock_x - 6 && cursor_x < w as i32 - 4 {
            Some((clock_x - 6, clock_w + 12))
        } else if cursor_x >= tray_x - 6 && cursor_x < tray_x + 18 {
            Some((tray_x - 5, 22))
        } else if cursor_x >= tray_x + 18 && cursor_x < tray_x + 40 {
            Some((tray_x + 17, 22))
        } else if cursor_x >= tray_x + 40 && cursor_x < tray_x + 66 {
            Some((tray_x + 39, 26))
        } else if cursor_x >= tray_x + 66 && cursor_x < tray_x + 92 {
            Some((tray_x + 65, 22))
        } else {
            None
        }
    } else {
        None
    };
    let (th_x, th_w, th_alpha) = crate::glassy::subengines::tray_fluid::step_tray_hover(tray_hover_target);
    if quick_open {
        crate::ui::glass::rounded_glass(
            target,
            tray_x - 8,
            4,
            102,
            GLOBAL_BAR_H - 8,
            7,
            0x48A855F7,
            0x6CE9D5FF,
        );
    } else if th_alpha > 8 {
        let fa = ((th_alpha * 72) >> 8).clamp(0, 96) as u32;
        let ra = ((th_alpha * 100) >> 8).clamp(0, 120) as u32;
        crate::ui::glass::rounded_glass(
            target,
            th_x,
            4,
            th_w,
            GLOBAL_BAR_H - 8,
            7,
            (fa << 24) | 0xA855F7,
            (ra << 24) | 0xE9D5FF,
        );
    }

    draw_wifi_icon(target, tray_x, iy, if net_ok { 0xFF38BDF8 } else { dim_col });
    draw_volume_icon(target, tray_x + 22, iy, if muted { dim_col } else { text_col }, muted || vol == 0);
    draw_battery_icon(target, tray_x + 44, iy, 0xFFEDE9FE);
    draw_settings_gear_icon(target, tray_x + 70, iy, if quick_open { accent_col } else { text_col });

    let audio_env = crate::glassy::subengines::tray_fluid::step_audio_envelope(audio_playing && !muted);
    let mut left_limit = tray_x - 20;
    if audio_env > 12 {
        let wave_x = tray_x - 62;
        draw_waveform_pill(target, wave_x, (GLOBAL_BAR_H as i32 - 20) / 2, crate::drivers::pit::get_ticks());
        left_limit = wave_x - 14;
    }

    // ── App-Exported Dynamic Menus (ONLY shown when the active app exported them) ──
    let menus = clone_window_menus(active_window_id);
    if menus.is_empty() {
        let mut g = GLOBAL_BAR.lock();
        g.pill_alpha_q8 = (g.pill_alpha_q8 - 32).max(0);
        return;
    }

    let mut item_rects: [(i32, usize); MAX_MENUS_PER_WINDOW] = [(0, 0); MAX_MENUS_PER_WINDOW];
    let mut visible_count = 0usize;
    let mut mx = app_x + app_w as i32 + 14;
    let mut active_pill: Option<(i32, usize)> = None;

    for (i, menu) in menus.iter().enumerate().take(MAX_MENUS_PER_WINDOW) {
        let lw = text_width(&menu.title, FontWeight::Regular) + 16;
        if mx + lw as i32 > left_limit {
            break;
        }
        item_rects[i] = (mx, lw);
        visible_count = i + 1;
        if (cursor_x >= mx && cursor_x < mx + lw as i32 && cursor_y >= 0 && cursor_y < GLOBAL_BAR_H as i32)
            || open_menu_idx == Some(i)
        {
            active_pill = Some((mx, lw));
        }
        mx += lw as i32 + 2;
    }

    // Fluid spring-gliding liquid highlight pill
    let (pill_x, pill_w, pill_alpha, squish_q8) = {
        let mut g = GLOBAL_BAR.lock();
        if let Some((tx, tw)) = active_pill {
            let tx_q2 = tx << 2;
            let tw_q2 = (tw as i32) << 2;
            if g.pill_alpha_q8 < 16 {
                g.pill_x_q2 = tx_q2;
                g.pill_w_q2 = tw_q2;
                g.pill_vx_q2 = 0;
                g.pill_vw_q2 = 0;
            } else {
                g.pill_vx_q2 = (g.pill_vx_q2 * 136 + (tx_q2 - g.pill_x_q2) * 116) >> 8;
                g.pill_vw_q2 = (g.pill_vw_q2 * 136 + (tw_q2 - g.pill_w_q2) * 116) >> 8;
                g.pill_x_q2 += g.pill_vx_q2;
                g.pill_w_q2 += g.pill_vw_q2;
            }
            g.pill_alpha_q8 = (g.pill_alpha_q8 + 44).min(256);
        } else {
            g.pill_alpha_q8 = (g.pill_alpha_q8 - 32).max(0);
            g.pill_vx_q2 = 0;
            g.pill_vw_q2 = 0;
        }
        (g.pill_x_q2 >> 2, (g.pill_w_q2 >> 2).max(20) as usize, g.pill_alpha_q8, g.squish_q8)
    };

    if pill_alpha > 8 {
        let sq = (squish_q8 * 2) >> 8;
        let fill_a = ((pill_alpha * 90) >> 8).clamp(0, 110) as u32;
        let rim_a = ((pill_alpha * 110) >> 8).clamp(0, 130) as u32;
        crate::ui::glass::rounded_glass(
            target,
            pill_x - sq,
            4 + sq,
            pill_w + (sq * 2) as usize,
            (GLOBAL_BAR_H - 8).saturating_sub((sq * 2) as usize),
            7,
            (fill_a << 24) | 0xA855F7,
            (rim_a << 24) | 0xE9D5FF,
        );
    }

    for i in 0..visible_count {
        let (ix, iw) = item_rects[i];
        let highlighted = open_menu_idx == Some(i)
            || (cursor_x >= ix && cursor_x < ix + iw as i32 && cursor_y >= 0 && cursor_y < GLOBAL_BAR_H as i32);
        target.draw_text_styled(
            (ix + 8) as usize,
            text_y,
            &menus[i].title,
            if highlighted { 0xFFFFFFFF } else { 0xFFE2DAF0 },
            0,
            true,
            (ix + iw as i32 - 4) as usize,
            FontWeight::Regular,
        );
    }
}

fn render_purple_mark(target: &mut Surface, x: i32, y: i32) {
    if let Some((_, _, swell, p_int, _)) = crate::compositor::motion::liquid_press_sample(0, 0, 120, GLOBAL_BAR_H) {
        let s = (swell / 2).clamp(0, 3);
        let a = (p_int >> 1).min(140);
        crate::ui::glass::rounded_glass(
            target,
            x - 2 - s,
            y - 2 - s,
            26 + (s as usize) * 2,
            26 + (s as usize) * 2,
            8,
            (a << 24) | 0xA855F7,
            (a << 24) | 0xE8D4FF,
        );
    }
    crate::compositor::icons::render_purple_mark(target, x, y);
}

fn draw_waveform_pill(target: &mut Surface, x: i32, y: i32, ticks: u64) {
    crate::ui::glass::rounded_glass(target, x, y, 50, 20, 10, 0x44A855F7, 0x60C084FC);
    let phase = (ticks / 4) as usize;
    let heights: [usize; 5] = [
        4 + ((phase * 3 + 1) % 9),
        5 + ((phase * 5 + 3) % 9),
        4 + ((phase * 7 + 2) % 10),
        5 + ((phase * 3 + 5) % 8),
        4 + ((phase * 5 + 1) % 9),
    ];
    for (i, h) in heights.iter().enumerate() {
        let bx = x + 10 + (i as i32) * 6;
        let by = y + (20 - *h as i32) / 2;
        target.fill_rect(Rect::new(bx, by, 3, *h), 0xFFE9D5FF);
    }
}

#[inline]
fn blend_tray_px(target: &mut Surface, x: i32, y: i32, rgb: u32, alpha: u8) {
    if alpha == 0 || x < 0 || y < 0 || x as usize >= target.width || y as usize >= target.height {
        return;
    }
    let idx = (y as usize) * target.stride + (x as usize);
    unsafe {
        let dst = *target.pixels.add(idx);
        *target.pixels.add(idx) = crate::drivers::font::blend_alpha(0xFF00_0000 | (rgb & 0x00FF_FFFF), dst, alpha);
    }
}

#[inline]
fn isqrt_u32(n: u32) -> u32 {
    if n == 0 {
        return 0;
    }
    let mut x = n;
    let mut y = (x + 1) >> 1;
    while y < x {
        x = y;
        y = (x + n / x) >> 1;
    }
    x
}

/// Smooth anti-aliased Wi-Fi arcs + center dot (14x14).
fn draw_wifi_icon(target: &mut Surface, x: i32, y: i32, col: u32) {
    // Center of arcs near bottom-center: (cx, cy) = (7.0, 11.5) in 4x subpixel units -> (28, 46)
    let cx = 28i32;
    let cy = 46i32;
    for py in 0..14i32 {
        for px in 0..14i32 {
            let mut hits = 0u32;
            for sy in 0..4i32 {
                for sx in 0..4i32 {
                    let dx = px * 4 + sx - cx;
                    let dy = py * 4 + sy - cy;
                    let r2 = (dx * dx + dy * dy) as u32;
                    // Center dot: r <= 1.55px (6.2 subpx -> r2 <= 38)
                    if r2 <= 38 {
                        hits += 1;
                        continue;
                    }
                    // Upper 90-degree cone: dy < 0 and |dx| <= -dy
                    if dy < 0 && dx.abs() <= -dy {
                        let r = isqrt_u32(r2);
                        // 3 crisp arcs at r = 15..20, 26..31, 37..42 subpx
                        if (15..=20).contains(&r)
                            || (26..=31).contains(&r)
                            || (37..=42).contains(&r)
                        {
                            hits += 1;
                        }
                    }
                }
            }
            if hits > 0 {
                let a = ((hits * 255) / 16) as u8;
                blend_tray_px(target, x + px, y + py, col, a);
            }
        }
    }
}

/// Smooth anti-aliased speaker cone + curved sound waves or red mute X (15x14).
fn draw_volume_icon(target: &mut Surface, x: i32, y: i32, col: u32, muted: bool) {
    for py in 0..14i32 {
        for px in 0..15i32 {
            let mut hits = 0u32;
            let mut mute_hits = 0u32;
            for sy in 0..4i32 {
                for sx in 0..4i32 {
                    let u = px * 4 + sx; // 0..60
                    let v = py * 4 + sy; // 0..56
                    // Speaker body: x in 4..15, y in 20..36
                    let in_box = (4..=15).contains(&u) && (20..=36).contains(&v);
                    // Speaker cone: x in 15..29, flaring linearly from y=20..36 to y=10..46
                    let in_cone = if (15..=29).contains(&u) {
                        let t = u - 15; // 0..14
                        let half = 8 + (t * 10) / 14;
                        (v - 28).abs() <= half
                    } else {
                        false
                    };
                    if in_box || in_cone {
                        hits += 1;
                        continue;
                    }
                    if muted {
                        // Crisp diagonal X centered at (44, 28)
                        let dx = u - 44;
                        let dy = v - 28;
                        if dx.abs() <= 11 && dy.abs() <= 11 {
                            if (dx - dy).abs() <= 3 || (dx + dy).abs() <= 3 {
                                mute_hits += 1;
                            }
                        }
                    } else {
                        // Two smooth curved sound waves centered at (28, 28)
                        let dx = u - 28;
                        let dy = v - 28;
                        if dx > 4 && dy.abs() <= dx {
                            let r = isqrt_u32((dx * dx + dy * dy) as u32);
                            if (10..=14).contains(&r) || (21..=25).contains(&r) {
                                hits += 1;
                            }
                        }
                    }
                }
            }
            if hits > 0 {
                blend_tray_px(target, x + px, y + py, col, ((hits * 255) / 16) as u8);
            }
            if mute_hits > 0 {
                blend_tray_px(target, x + px, y + py, 0xFFEF4444, ((mute_hits * 255) / 16) as u8);
            }
        }
    }
}

/// Sleek rounded-pill battery icon with terminal cap and smooth charge fill (20x14).
fn draw_battery_icon(target: &mut Surface, x: i32, y: i32, col: u32) {
    let bat = crate::drivers::battery::status();
    let (smooth_pct, shimmer) = crate::glassy::subengines::tray_fluid::step_battery_fluid(bat.percent, bat.charging);
    let pct = smooth_pct as usize;
    let fill_w = ((pct * 12) / 100).max(2).min(12);
    let fill_col = if bat.charging {
        0xFF38BDF8
    } else if pct < 20 {
        0xFFEF4444
    } else {
        0xFF34D399
    };
    // Rounded outer shell (17x10 at y+2..y+12)
    for py in 2..12i32 {
        for px in 0..17i32 {
            let corner = (px == 0 || px == 16) && (py == 2 || py == 11);
            let border = px == 0 || px == 16 || py == 2 || py == 11;
            if corner {
                blend_tray_px(target, x + px, y + py, col, 72);
            } else if border {
                blend_tray_px(target, x + px, y + py, col, 225);
            }
        }
    }
    // Rounded positive terminal nub
    for py in 5..9i32 {
        blend_tray_px(target, x + 17, y + py, col, 210);
        if py == 6 || py == 7 {
            blend_tray_px(target, x + 18, y + py, col, 160);
        }
    }
    // Inner charge fill with 1px breathing room
    target.fill_rect(Rect::new(x + 2, y + 4, fill_w, 6), fill_col);
    if bat.charging && shimmer < fill_w {
        target.fill_rect(Rect::new(x + 2 + shimmer as i32, y + 4, 2.min(fill_w - shimmer), 6), 0xFFE0F2FE);
    }
}

/// Crisp anti-aliased 8-tooth circular settings gear (14x14).
fn draw_settings_gear_icon(target: &mut Surface, x: i32, y: i32, col: u32) {
    let cx = 28i32;
    let cy = 28i32;
    for py in 0..14i32 {
        for px in 0..14i32 {
            let mut hits = 0u32;
            for sy in 0..4i32 {
                for sx in 0..4i32 {
                    let dx = px * 4 + sx - cx;
                    let dy = py * 4 + sy - cy;
                    let r2 = (dx * dx + dy * dy) as u32;
                    let r = isqrt_u32(r2);
                    // Hollow center hole: r < 10 subpx (2.5px)
                    if r < 10 {
                        continue;
                    }
                    // Main ring: 10..=19 subpx
                    if r <= 19 {
                        hits += 1;
                        continue;
                    }
                    // 8 crisp gear teeth (4 cardinal + 4 diagonal) extending to r <= 26
                    if r <= 26 {
                        let ax = dx.abs();
                        let ay = dy.abs();
                        let on_cardinal = ax <= 5 || ay <= 5;
                        let on_diag = (ax - ay).abs() <= 6;
                        if on_cardinal || on_diag {
                            hits += 1;
                        }
                    }
                }
            }
            if hits > 0 {
                blend_tray_px(target, x + px, y + py, col, ((hits * 255) / 16) as u8);
            }
        }
    }
}

fn day_of_week_name(year: i32, month: u8, day: u8) -> &'static str {
    let (y, m) = if month < 3 {
        (year - 1, month as i32 + 12)
    } else {
        (year, month as i32)
    };
    let k = y % 100;
    let j = y / 100;
    let h = (day as i32 + (13 * (m + 1)) / 5 + k + k / 4 + j / 4 + 5 * j).rem_euclid(7);
    match h {
        0 => "Sat",
        1 => "Sun",
        2 => "Mon",
        3 => "Tue",
        4 => "Wed",
        5 => "Thu",
        _ => "Fri",
    }
}

fn month_name(month: u8) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    }
}
