//! Native Purple Desktop UI Shell Subsystem for Aegis64.
//!
//! Provides the refined Purple Bar (top floating panel) and Purple Dock
//! (bottom floating shelf with Looking Glass-inspired floor reflection).
//! Focuses exclusively on the desktop shell bars and visual refinement.

use super::blend::{frost_backdrop, interpolate_color, scale_alpha};
use super::cursor::Cursor;
use super::debugger::{
    dbg_button_rects, render_debugger, snapshot_tasks, task_row_rect, DebuggerState,
    MAX_VISIBLE_TASKS,
};
use super::help::{help_back_rect, help_row_rect, render_help, HelpState, HELP_PAGES};
use super::icons::{shell_icon, ShellIcon};
use super::surface::{Rect, Surface};
use super::window::Window;
use crate::drivers::font::{self, FontWeight, DESKTOP_HEIGHT};
use crate::kernel::app_runtime::{self, AppId};

pub const COLOR_GLASS_BASE: u32 = 0xA9120724; // Sleek frosted acrylic glass
pub const COLOR_GLASS_BORDER: u32 = 0x568C67C8; // Translucent neon violet border
pub const COLOR_GLASS_HIGHLIGHT: u32 = 0x34FFFFFF; // Top specular sheen line
pub const COLOR_AMETHYST_ACCENT: u32 = 0xFFA855F7; // Primary vibrant amethyst
pub const COLOR_NEON_VIOLET: u32 = 0xFFC084FC; // Highlight / active indicator
pub const COLOR_CYAN_ACCENT: u32 = 0xFF38BDF8; // Electric cyan
pub const COLOR_TEXT_PRIMARY: u32 = 0xFFF8FAFC;
pub const COLOR_TEXT_MUTED: u32 = 0xFF94A3B8;

const PINNED: [DockItem; 4] = [
    DockItem::Pinned("terminal"),
    DockItem::Pinned("purple.files"),
    DockItem::Monitor,
    DockItem::Pinned("purple.settings"),
];
pub const DOCK_CAPACITY: usize = PINNED.len() + super::MAX_WINDOWS;
const PANEL_ROWS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockItem {
    Pinned(&'static str),
    App(AppId),
    Monitor,
    Overflow,
}

impl DockItem {
    pub fn app_id(&self) -> Option<&str> {
        match self {
            Self::Pinned(id) => Some(id),
            Self::App(id) => Some(id.as_str()),
            Self::Monitor => Some("purple.monitor"),
            _ => None,
        }
    }

    pub fn windows(self, windows: &[Option<Window>]) -> impl Iterator<Item = &Window> {
        windows.iter().flatten().filter(move |window| {
            window.is_visible
                && window
                    .app_id
                    .is_some_and(|id| self == Self::Overflow || self.app_id() == Some(id.as_str()))
        })
    }

    fn appearance(&self) -> (&str, super::icons::TablerAppIcon, u32) {
        match self {
            Self::Monitor => (
                "System Monitor",
                super::icons::TablerAppIcon::Monitor,
                0xFF83B8FF,
            ),
            Self::Overflow => (
                "Open Windows",
                super::icons::TablerAppIcon::Code,
                COLOR_NEON_VIOLET,
            ),
            _ => app_appearance(self.app_id().unwrap_or("")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dock {
    pub items: [DockItem; DOCK_CAPACITY],
    pub len: usize,
}

impl Dock {
    pub const EMPTY: Self = Self {
        items: [DockItem::Overflow; DOCK_CAPACITY],
        len: 0,
    };

    pub fn collect(width: usize, windows: &[Option<Window>]) -> Self {
        let capacity = (width.saturating_sub(DOCK_PADDING_H * 2 + EDGE_MARGIN * 2)
            + DOCK_ICON_SPACING)
            / (DOCK_ICON_SIZE + DOCK_ICON_SPACING);
        let mut dock = Self::EMPTY;
        dock.items[..PINNED.len()].copy_from_slice(&PINNED);
        dock.len = PINNED.len();
        let mut saved_pins = [0u8; 64];
        if let Some(length) = crate::kernel::preferences::get(b"desktop.dock", &mut saved_pins)
            .ok()
            .flatten()
        {
            if let Ok(saved) = core::str::from_utf8(&saved_pins[..length]) {
                for value in saved.split(',').filter(|id| !id.is_empty()) {
                    let Some(id) = app_runtime::launcher_for_id(value) else {
                        continue;
                    };
                    if dock.items[..dock.len]
                        .iter()
                        .all(|item| item.app_id() != Some(id.as_str()))
                        && dock.len < capacity.min(DOCK_CAPACITY)
                    {
                        dock.items[dock.len] = DockItem::App(id);
                        dock.len += 1;
                    }
                }
            }
        }
        for id in windows
            .iter()
            .flatten()
            .filter(|window| window.is_visible)
            .filter_map(|window| window.app_id)
        {
            if dock.items[..dock.len]
                .iter()
                .all(|item| item.app_id() != Some(id.as_str()))
                && dock.len < DOCK_CAPACITY
            {
                dock.items[dock.len] = DockItem::App(id);
                dock.len += 1;
            }
        }
        dock.items[PINNED.len()..dock.len].sort_unstable_by(|a, b| a.app_id().cmp(&b.app_id()));
        if dock.len > capacity {
            dock.len = capacity;
            if capacity > 0 {
                dock.items[capacity - 1] = DockItem::Overflow;
            }
        }
        dock.items[dock.len..].fill(DockItem::Overflow);
        dock
    }
}

pub const DOCK_ICON_SIZE: usize = 40;
pub const DOCK_ICON_SPACING: usize = 12;
pub const DOCK_PADDING_H: usize = 18;
pub const DOCK_HEIGHT: usize = 62;
pub const BAR_HEIGHT: usize = 28;
pub const ANIMATION_HZ: u64 = 60;
static DISPLAY_REFRESH_HZ: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(ANIMATION_HZ);

pub fn current_refresh_hz() -> u64 {
    DISPLAY_REFRESH_HZ
        .load(core::sync::atomic::Ordering::Relaxed)
        .clamp(30, 240)
}

pub fn set_refresh_hz(hz: u64) {
    DISPLAY_REFRESH_HZ.store(hz.clamp(30, 240), core::sync::atomic::Ordering::Release);
}
pub const DOCK_LIFT: u8 = 8;
const EDGE_MARGIN: usize = 20;
const BAR_ENTRANCE_TICKS: u64 = ANIMATION_HZ / 3;
const LOGO_SIZE: usize = 20;
const TRAY_WIDTH: usize = 240;
const REFLECTION_HEIGHT: usize = 18;
fn bar_rect(width: usize, _tick: u64) -> Rect {
    Rect::new(0, 0, width, BAR_HEIGHT)
}

fn logo_rect(_bar: Rect) -> Rect {
    Rect::new(0, 0, 40, BAR_HEIGHT)
}

/// Top-bar Help button (fixed from the right edge, left of any
/// clock-width variance — see render_desktop_shell layout).
fn help_button_rect(bar: Rect) -> Rect {
    Rect::new(bar.right() - 60, 2, 52, BAR_HEIGHT - 4)
}

/// Top-bar Debug button (immediately left of Help).
fn debug_button_rect(bar: Rect) -> Rect {
    Rect::new(bar.right() - 120, 2, 52, BAR_HEIGHT - 4)
}

fn dock_rect(width: usize, height: usize, count: usize) -> Option<Rect> {
    if count == 0 {
        return None;
    }
    let dock_width = DOCK_PADDING_H * 2 + count * DOCK_ICON_SIZE + (count - 1) * DOCK_ICON_SPACING;
    if width < dock_width + EDGE_MARGIN * 2
        || height < BAR_HEIGHT + DOCK_HEIGHT + REFLECTION_HEIGHT + EDGE_MARGIN * 2
    {
        return None;
    }
    Some(Rect::new(
        ((width - dock_width) / 2) as i32,
        (height - DOCK_HEIGHT - REFLECTION_HEIGHT) as i32,
        dock_width,
        DOCK_HEIGHT,
    ))
}

fn dock_icon(dock: Rect, index: usize, lift: u8) -> Rect {
    let x = DOCK_PADDING_H + index * (DOCK_ICON_SIZE + DOCK_ICON_SPACING);
    let y = (dock.h - DOCK_ICON_SIZE) / 2;
    Rect::new(
        dock.x + x as i32,
        dock.y + y as i32 - lift as i32,
        DOCK_ICON_SIZE,
        DOCK_ICON_SIZE,
    )
}

fn global_app_menu_items(app_name: &str) -> &'static [&'static str] {
    if app_name.starts_with("Terminal") {
        &["Shell", "Edit", "View", "Window", "Help"]
    } else if app_name.contains("Files") {
        &["File", "Edit", "View", "Go", "Help"]
    } else if app_name.contains("Settings") {
        &["System", "Display", "Audio", "Network", "Help"]
    } else {
        &["File", "Edit", "View", "Go", "Window", "Help"]
    }
}

fn global_menu_entries(idx: u8) -> &'static [(&'static str, &'static str, DesktopAction)] {
    match idx {
        0 => &[
            ("Open /tmp Media...", "O", DesktopAction::SendActiveKey(b'o')),
            ("Play / Pause", "Space", DesktopAction::SendActiveKey(b' ')),
            ("Close Window", "Esc", DesktopAction::CloseFocusedWindow),
        ],
        1 => &[
            ("Play / Pause", "Space", DesktopAction::SendActiveKey(b' ')),
            ("Volume Up", "+", DesktopAction::SendActiveKey(b'+')),
            ("Volume Down", "-", DesktopAction::SendActiveKey(b'-')),
        ],
        2 => &[
            ("Mute Audio", "M", DesktopAction::SendActiveKey(b'm')),
            ("Aegis3D Visualizer", "L", DesktopAction::SendActiveKey(b'l')),
        ],
        3 => &[
            ("Toggle 3D Stage", "L", DesktopAction::SendActiveKey(b'l')),
            ("Cycle 3D Mesh", "V", DesktopAction::SendActiveKey(b'v')),
        ],
        5 | 6 => &[
            ("Play Queue", "P", DesktopAction::SendActiveKey(b'p')),
            ("Control Center", "", DesktopAction::ShowPanel(Panel::QuickSettings)),
            ("Applications", "", DesktopAction::ShowPanel(Panel::Applications(Launcher::NEW))),
        ],
        7 => &[
            ("System Overview", "", DesktopAction::ShowPanel(Panel::Overview)),
            ("Task Manager", "", DesktopAction::ShowPanel(Panel::TaskManager)),
        ],
        _ => &[
            ("Control Center", "", DesktopAction::ShowPanel(Panel::QuickSettings)),
            ("Notifications", "", DesktopAction::ShowPanel(Panel::Notifications)),
        ],
    }
}

pub fn hovered_dock_icon(
    width: usize,
    height: usize,
    layout: &Dock,
    lift: &[u8; DOCK_CAPACITY],
    cursor: &Cursor,
) -> Option<usize> {
    if !cursor.visible {
        return None;
    }
    let dock = dock_rect(width, height, layout.len)?;
    lift[..layout.len]
        .iter()
        .enumerate()
        .position(|(index, &offset)| dock_icon(dock, index, offset).contains(cursor.x, cursor.y))
}

/// Areas that can change when only desktop chrome is visible.
pub fn animated_regions(width: usize, height: usize, layout: &Dock) -> [Rect; 2] {
    let top = Rect::new(0, 0, width, BAR_HEIGHT);
    let bottom = dock_rect(width, height, layout.len).map_or(Rect::new(0, 0, 0, 0), |dock| {
        let margin = 2;
        let label_margin = 120;
        let above = DESKTOP_HEIGHT + DOCK_LIFT as usize + 12;
        Rect::new(
            dock.x - label_margin,
            dock.y - above as i32,
            dock.w + label_margin as usize * 2,
            dock.h + REFLECTION_HEIGHT + above + margin,
        )
    });
    [top, bottom]
}

pub fn update_dock_lift(
    width: usize,
    height: usize,
    cursor: &Cursor,
    layout: &Dock,
    lift: &mut [u8; DOCK_CAPACITY],
    elapsed: u8,
) {
    let reduce_motion = crate::kernel::preferences::accessibility_flags().0;
    let Some(dock) = dock_rect(width, height, layout.len) else {
        return;
    };
    let mut hovered_idx: Option<usize> = None;
    if cursor.visible {
        for index in 0..layout.len {
            let base = dock_icon(dock, index, 0);
            let hover_area = Rect::new(
                base.x - 4,
                base.y - DOCK_LIFT as i32 - 4,
                base.w + 8,
                base.h + DOCK_LIFT as usize + 8,
            );
            if hover_area.contains(cursor.x, cursor.y) {
                hovered_idx = Some(index);
                break;
            }
        }
    }
    let step = elapsed.max(1);
    for (index, offset) in lift[..layout.len].iter_mut().enumerate() {
        let target = if reduce_motion {
            0
        } else {
            match hovered_idx {
                Some(h) if h == index => DOCK_LIFT,
                Some(h) if h.abs_diff(index) == 1 => DOCK_LIFT / 2,
                Some(h) if h.abs_diff(index) == 2 => DOCK_LIFT / 4,
                _ => 0,
            }
        };
        if *offset < target {
            *offset = (*offset).saturating_add(step).min(target);
        } else if *offset > target {
            *offset = (*offset).saturating_sub(step).max(target);
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DesktopAction {
    None,
    PurpleLogoClick,
    TrayClick,
    DockIconClick(DockItem),
    StopTask(u32),
    FocusWindow(usize),
    ShowPanel(Panel),
    SendActiveKey(u8),
    CloseFocusedWindow,
    Power(crate::kernel::power::Action),
    SetPowerProfile(u8),
    LaunchApp(crate::kernel::app_runtime::AppId),
    OpenHelpPage(u8),
    HelpBack,
    DebuggerSelect(u32),
    DebuggerKill(u32),
    DebuggerSuspend(u32),
    DebuggerResume(u32),
}

#[inline(always)]
fn isqrt(val: usize) -> usize {
    let mut x = 0;
    while (x + 1) * (x + 1) <= val {
        x += 1;
    }
    x
}

/// Render an anti-aliased rounded rectangle filled with translucent glass and bordered with a subtle highlight.
pub fn render_rounded_glass_rect(
    target: &mut Surface,
    x: i32,
    y: i32,
    w: usize,
    h: usize,
    radius: usize,
    fill_color: u32,
    border_color: u32,
) {
    if !target.is_valid() || w == 0 || h == 0 {
        return;
    }

    let r = radius.min(w / 2).min(h / 2);
    let r_sq = r * r;
    let top_fill = interpolate_color(fill_color, 0xB8AD85D2, 1, 3);
    let bottom_fill = interpolate_color(fill_color, 0xDC080413, 1, 3);
    let cut_at = |edge_d: usize| -> usize {
        if r == 0 || edge_d >= r {
            0
        } else {
            let dy = r.saturating_sub(edge_d + 1);
            r.saturating_sub(isqrt(r_sq - dy * dy))
        }
    };

    for row in 0..h {
        let py = y + row as i32;
        if py < 0 || py as usize >= target.height {
            continue;
        }

        let edge_distance = row.min(h - 1 - row);
        let dy = r.saturating_sub(edge_distance + 1);
        let cut = cut_at(edge_distance);
        let prev_cut = if edge_distance == 0 {
            w
        } else {
            cut_at(edge_distance - 1)
        };
        let fill = interpolate_color(top_fill, bottom_fill, row, h - 1);
        let rim = interpolate_color(COLOR_GLASS_HIGHLIGHT, border_color, row, h - 1);
        let start = cut.max(x.saturating_neg().max(0) as usize);
        let end = (w - cut).min((target.width as i32 - x).max(0) as usize);
        for col in start..end {
            let px = (x + col as i32) as usize;
            let on_side = col == cut || col + 1 == w - cut;
            let on_rim = on_side || edge_distance == 0 || col < prev_cut || col >= w - prev_cut;
            let body = if on_side && dy != 0 {
                scale_alpha(fill, 156)
            } else {
                fill
            };
            target.blend_pixel(px, py as usize, body);
            if on_rim {
                target.blend_pixel(px, py as usize, rim);
            }
        }
    }
}

/// Inverted alpha-decaying reflection of the dock onto the wallpaper floor (Looking Glass heritage)
fn render_dock_reflection(target: &mut Surface, dock_rect: Rect) {
    let dock_bottom = dock_rect.bottom();
    let reflection_h = REFLECTION_HEIGHT.min(target.height.saturating_sub(dock_bottom as usize));
    if reflection_h == 0 || dock_rect.w == 0 || dock_rect.h == 0 {
        return;
    }
    let r = 22usize.min(dock_rect.w / 2).min(dock_rect.h / 2);
    let r_sq = r * r;

    for row in 0..reflection_h {
        let src_y = dock_bottom - 1 - (row * dock_rect.h / reflection_h) as i32;
        let dst_y = dock_bottom + row as i32;
        if dst_y < 0 || dst_y as usize >= target.height {
            continue;
        }
        let src_row = (src_y - dock_rect.y).max(0) as usize;
        let edge_d = src_row.min(dock_rect.h.saturating_sub(1 + src_row));
        let src_cut = if r == 0 || edge_d >= r {
            0
        } else {
            let dy = r.saturating_sub(edge_d + 1);
            r.saturating_sub(isqrt(r_sq - dy * dy))
        };
        let remaining = reflection_h - row;
        let opacity = (105 * remaining * remaining / (reflection_h * reflection_h)) as u8;
        let inset = row * dock_rect.w / (reflection_h * 16);
        let width = dock_rect.w - 2 * inset;
        for col in 0..width {
            let src_col = col * dock_rect.w / width;
            if src_col < src_cut || src_col >= dock_rect.w - src_cut {
                continue;
            }
            let src_x = dock_rect.x as usize + src_col;
            let dst_x = dock_rect.x as usize + inset + col;
            if dst_x >= target.width {
                break;
            }
            let source = target.get_pixel(src_x, src_y as usize);
            target.blend_pixel(dst_x, dst_y as usize, scale_alpha(source, opacity));
        }
    }
}

/// Render the macOS-style Global Application Bar across the top of the display
fn render_purple_bar(
    target: &mut Surface,
    anim_tick: u64,
    active_app: Option<&str>,
    cursor: Option<&Cursor>,
) {
    if !target.is_valid()
        || target.width < LOGO_SIZE + EDGE_MARGIN * 2
        || target.height < BAR_HEIGHT
    {
        return;
    }

    let bar = bar_rect(target.width, anim_tick);
    let glass_color = crate::kernel::preferences::desktop_glass_color();

    // 1. Frosted acrylic glass panel spanning x = 0..target.width, y = 0..BAR_HEIGHT
    let light = crate::kernel::preferences::desktop_light_theme();
    let minimal = crate::kernel::preferences::desktop_minimal_theme();
    if !minimal {
        frost_backdrop(target, bar, 8);
    }
    for py in 0..BAR_HEIGHT {
        let border_tint = if py == 0 {
            0x20FFFFFF // Subtle specular sheen line at top
        } else if py == BAR_HEIGHT - 1 {
            0x408C67C8 // Crisp bottom separator border
        } else {
            0
        };
        unsafe {
            let row_ptr = target.pixels.add(py * target.stride);
            for px in 0..target.width {
                let p = row_ptr.add(px);
                let base = if light { 0xE8F1ECFA } else { glass_color };
                let mut c = super::blend::blend_pixels(base, *p);
                if border_tint != 0 {
                    c = super::blend::blend_pixels(border_tint, c);
                }
                *p = c;
            }
        }
    }

    // 2. Purple OS mark (macOS Apple logo equivalent) at x = 10, y = 3
    super::icons::render_purple_mark(target, 10, 3);

    // 3. Active Application Title in System Font (Inter) — native top bar without fake global menus
    let app_name = active_app_label(active_app);
    let text_y = (BAR_HEIGHT.saturating_sub(font::DESKTOP_HEIGHT)) / 2;

    // 4. Right Side macOS Status Items (Clock, Control Center, Battery, Volume, WiFi)
    // Debug + Help buttons at the far right (fixed rects, see hit_test);
    // the tray items then lay out leftward from there.
    let help_rect = help_button_rect(bar);
    let dbg_rect = debug_button_rect(bar);
    for (rect, label) in [(dbg_rect, "Debug"), (help_rect, "Help")] {
        let hov = cursor.is_some_and(|c| rect.contains(c.x, c.y));
        render_rounded_glass_rect(
            target,
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            10,
            if hov { 0xD6473364 } else { 0x289933EA },
            0x409C60E8,
        );
        let tw = font::text_width(label, FontWeight::Bold) as i32;
        target.draw_text_bold(
            (rect.x + (rect.w as i32 - tw) / 2).max(0) as usize,
            text_y,
            label,
            COLOR_TEXT_PRIMARY,
            0,
            true,
        );
    }
    let mut right_x = dbg_rect.x - 8;

    // 4a. Digital Clock: "Sat 21 Nov 13:10"
    let time = crate::drivers::rtc::get_time();
    let dow = day_of_week(time.year, time.month, time.day);
    let mon = month_name(time.month);

    let mut clock_buf = [0u8; 32];
    let mut len = 0;
    for b in dow.bytes() {
        clock_buf[len] = b;
        len += 1;
    }
    clock_buf[len] = b' ';
    len += 1;
    if time.day >= 10 {
        clock_buf[len] = b'0' + (time.day / 10);
        len += 1;
    }
    clock_buf[len] = b'0' + (time.day % 10);
    len += 1;
    clock_buf[len] = b' ';
    len += 1;
    for b in mon.bytes() {
        clock_buf[len] = b;
        len += 1;
    }
    clock_buf[len] = b' ';
    len += 1;

    clock_buf[len] = b'0' + (time.hour / 10) % 10;
    len += 1;
    clock_buf[len] = b'0' + (time.hour % 10);
    len += 1;
    clock_buf[len] = b':';
    len += 1;
    clock_buf[len] = b'0' + (time.minute / 10) % 10;
    len += 1;
    clock_buf[len] = b'0' + (time.minute % 10);
    len += 1;

    let full_text = core::str::from_utf8(&clock_buf[..len]).unwrap_or("");
    let clock_w = font::text_width(full_text, FontWeight::Regular) as i32;
    right_x -= clock_w;
    let clock_x = right_x;
    render_rounded_glass_rect(
        target,
        clock_x - 7,
        2,
        clock_w as usize + 14,
        24,
        10,
        if light { 0x249944DD } else { 0x289933EA },
        if light { 0x389944DD } else { 0x409C60E8 },
    );

    target.draw_text(
        clock_x as usize,
        text_y,
        full_text,
        if light { 0xFF21182B } else { COLOR_TEXT_PRIMARY },
        0,
        true,
    );

    right_x -= 22;
    shell_icon(target, ShellIcon::Chevron, right_x, 5, 18, COLOR_TEXT_MUTED);
    right_x -= 30;
    let bat_y = (BAR_HEIGHT as i32 - 10) / 2;
    let power = crate::drivers::battery::status();
    for by in 0..10 {
        for bx in 0..20 {
            let is_border = by == 0 || by == 9 || bx == 0 || bx == 19;
            if is_border {
                let border_col = if power.present { 0xA0E2E8F0 } else { 0x709CA3AF };
                target.blend_pixel((right_x + bx) as usize, (bat_y + by) as usize, border_col);
            } else if power.present && by >= 2 && by <= 7 && bx >= 2 {
                let fill_cols = ((power.percent as i32).clamp(0, 100) * 15 / 100).max(1);
                if bx < 2 + fill_cols {
                    let fill_col = if power.charging {
                        0xE038BDF8
                    } else if power.percent <= 20 {
                        0xE0F59E0B
                    } else {
                        0xE034D399
                    };
                    target.blend_pixel((right_x + bx) as usize, (bat_y + by) as usize, fill_col);
                }
            } else if !power.present && by >= 3 && by <= 6 && (bx == 6 || bx == 12) {
                // AC mains plug prongs when no battery is present
                target.blend_pixel((right_x + bx) as usize, (bat_y + by) as usize, 0xD034D399);
            }
        }
    }
    for ny in 3..7 {
        target.blend_pixel(
            (right_x + 20) as usize,
            (bat_y + ny) as usize,
            if power.present { 0xA0E2E8F0 } else { 0x709CA3AF },
        );
    }
    right_x -= 24;
    let icon_y = (BAR_HEIGHT as i32 - 16) / 2;
    let vol_col = if crate::drivers::audio::get_volume() == 0 {
        COLOR_TEXT_MUTED
    } else {
        COLOR_TEXT_PRIMARY
    };
    super::icons::render_icon_mask(
        target,
        right_x,
        icon_y,
        &super::icons::ICON_VOLUME_FULL,
        vol_col,
    );
    right_x -= 24;
    let wifi_col = if network_ready() {
        0xFF38BDF8
    } else {
        COLOR_TEXT_MUTED
    };
    super::icons::render_icon_mask(
        target,
        right_x,
        icon_y,
        &super::icons::ICON_WIFI_FULL,
        wifi_col,
    );

    let top_text = if light { 0xFF21182B } else { COLOR_TEXT_PRIMARY };
    target.draw_text_styled(
        42,
        text_y,
        app_name,
        top_text,
        0,
        true,
        (right_x - 8).max(0) as usize,
        FontWeight::Bold,
    );
    let menu_x = 56 + font::text_width(app_name, FontWeight::Bold) as i32;
    if menu_x + 4 < right_x - 8 {
        target.fill_rect(Rect::new(menu_x, 7, 1, 14), if light { 0x30000000 } else { 0x35FFFFFF });
    }
    let mut item_x = menu_x + 8;
    if item_x < right_x - 8 {
        for &label in global_app_menu_items(app_name) {
            let item_w = font::text_width(label, FontWeight::Regular) + 12;
            if item_x + item_w as i32 >= right_x - 8 {
                break;
            }
            target.draw_text_styled(
                item_x as usize + 6,
                text_y,
                label,
                if light { 0xFF3A3046 } else { 0xFFE6DFF0 },
                0,
                true,
                (right_x - 8).max(0) as usize,
                FontWeight::Regular,
            );
            item_x += item_w as i32 + 2;
        }
        if crate::kernel::desktop_services::focus_mode_enabled() {
            let focus_x = item_x + 4;
            if focus_x + 44 < right_x - 8 {
                target.draw_text_styled(
                    focus_x as usize,
                    text_y,
                    "Focus",
                    crate::kernel::preferences::desktop_accent(),
                    0,
                    true,
                    (right_x - 8) as usize,
                    FontWeight::Bold,
                );
            }
        }
    }
}

fn active_app_label(active_app: Option<&str>) -> &str {
    match active_app {
        Some(title) if title.contains("Terminal") => "Terminal",
        Some(title) if title.contains("Files") => "Purple Files",
        Some(title) if title.contains("Monitor") || title.contains("Resources") => {
            "Activity Monitor"
        }
        Some(title) if title.contains("Settings") => "Purple Settings",
        Some(title) if !title.is_empty() => title,
        _ => "Purple OS",
    }
}

/// Render the refined Purple Dock at the bottom of the screen
fn render_purple_dock(
    target: &mut Surface,
    layout: &Dock,
    lift: &[u8; DOCK_CAPACITY],
    windows: &[Option<Window>],
    cursor: &Cursor,
    show_tooltip: bool,
) {
    if !target.is_valid() {
        return;
    }
    let Some(dock) = dock_rect(target.width, target.height, layout.len) else {
        return;
    };
    let minimal = crate::kernel::preferences::desktop_minimal_theme();
    let light = crate::kernel::preferences::desktop_light_theme();
    if !minimal {
        super::blend::render_drop_shadow(target, dock, 14);
        frost_backdrop(target, dock, 22);
    }
    render_rounded_glass_rect(
        target,
        dock.x,
        dock.y,
        dock.w,
        dock.h,
        22,
        if light { 0xEAF5F0FC } else if minimal { 0xF0111117 } else { 0xD2150E22 },
        if light { 0x806D51A2 } else if minimal { 0x685A36A8 } else { 0x58B48CFF },
    );
    if !minimal && dock.w > 48 {
        target.fill_rect(Rect::new(dock.x + 22, dock.y + 1, dock.w - 44, 1), 0x38FFFFFF);
    }
    for (i, offset) in lift[..layout.len].iter().copied().enumerate() {
        let icon = dock_icon(dock, i, offset);
        let (ix, iy) = (icon.x, icon.y);
        if offset != 0 {
            let glow = scale_alpha(COLOR_NEON_VIOLET, offset * 12);
            render_rounded_glass_rect(
                target,
                ix - 2,
                iy - 2,
                icon.w + 4,
                icon.h + 4,
                12,
                scale_alpha(glow, 64),
                glow,
            );
        }

        let item = layout.items[i];
        let (_, glyph, accent) = item.appearance();
        let base = interpolate_color(0xFF191120, accent, 1, 5);
        render_rounded_glass_rect(
            target,
            ix,
            iy,
            icon.w,
            icon.h,
            11,
            base,
            scale_alpha(accent, 120),
        );
        let inset = (DOCK_ICON_SIZE as i32 - 24) / 2;
        super::icons::tabler_app_icon(target, glyph, ix + inset, iy + inset, 24, accent);
        let mut open = false;
        let mut visible = false;
        let mut focused = false;
        for window in item.windows(windows) {
            open = true;
            visible |= !window.is_minimized;
            focused |= window.is_focused && !window.is_minimized;
        }
        if open {
            let width = if focused {
                18
            } else if visible {
                6
            } else {
                12
            };
            let x = ix + (icon.w - width) as i32 / 2;
            let y = dock.bottom() - 7;
            let color = if focused { COLOR_TEXT_PRIMARY } else { accent };
            render_rounded_glass_rect(
                target,
                x,
                y,
                width,
                4,
                2,
                if visible { color } else { 0xFF21152E },
                color,
            );
        }
    }

    // 4. Inverted mirror reflection pass below dock (Looking Glass heritage)
    if !minimal && !crate::kernel::preferences::accessibility_flags().0 {
        render_dock_reflection(target, dock);
    }

    if !show_tooltip {
        return;
    }
    if let Some(index) = hovered_dock_icon(target.width, target.height, layout, lift, cursor) {
        let icon = dock_icon(dock, index, lift[index]);
        let (label, _, _) = layout.items[index].appearance();
        let label_width = font::text_width(label, FontWeight::Regular);
        let width = (label_width + 20).min(224);
        let height = DESKTOP_HEIGHT + 6;
        let x = (icon.x + (icon.w as i32 - width as i32) / 2)
            .clamp(0, target.width.saturating_sub(width) as i32);
        let y = icon.y - height as i32 - 5;
        tile(target, Rect::new(x, y, width, height), false, 0xF51D142B);
        clipped_text(
            target,
            x + 10,
            y + 3,
            width - 20,
            label,
            FontWeight::Regular,
        );
    }
}

pub fn render_top_bar(
    target: &mut Surface,
    tick: u64,
    active_app: Option<&str>,
) {
    render_purple_bar(target, tick, active_app, None);
}

pub fn render_desktop_shell(
    target: &mut Surface,
    tick: u64,
    layout: &Dock,
    lift: &[u8; DOCK_CAPACITY],
    windows: &[Option<Window>],
    cursor: &Cursor,
    active_app: Option<&str>,
    panel: Panel,
) {
    render_purple_bar(target, tick, active_app, Some(cursor));
    render_purple_dock(
        target,
        layout,
        lift,
        windows,
        cursor,
        !matches!(panel, Panel::DockWindows(_, _)),
    );
}

/// Render a crisp live twinkling starfield over the nebula wallpaper.
pub fn render_live_aurora_stars(target: &mut Surface, anim_tick: u64) {
    if !target.is_valid()
        || crate::kernel::preferences::desktop_minimal_theme()
        || crate::kernel::preferences::desktop_light_theme()
    {
        return;
    }
    const STARS: [(u16, u16, u8, u32); 28] = [
        (84, 62, 0, 0xFFE8DDFF), (164, 118, 3, 0xFFD0B8FF), (242, 48, 7, 0xFFFFFFFF),
        (318, 174, 2, 0xFFB8E6FF), (412, 82, 5, 0xFFF3D9FF), (496, 134, 9, 0xFFFFFFFF),
        (588, 54, 1, 0xFFD9C2FF), (674, 108, 6, 0xFFC8E4FF), (768, 66, 4, 0xFFFFFFFF),
        (852, 146, 8, 0xFFEAD4FF), (944, 72, 11, 0xFFFFFFFF), (1038, 128, 2, 0xFFC5DCFF),
        (1126, 68, 5, 0xFFF0D0FF), (1214, 142, 10, 0xFFFFFFFF), (92, 310, 4, 0xFFD7C6FF),
        (148, 490, 8, 0xFFFFFFFF), (78, 628, 1, 0xFFC6DFFF), (188, 684, 6, 0xFFEBD2FF),
        (1112, 340, 3, 0xFFFFFFFF), (1188, 464, 7, 0xFFDCC8FF), (1142, 592, 9, 0xFFC6E2FF),
        (1224, 664, 2, 0xFFFFFFFF), (320, 690, 5, 0xFFE6D4FF), (960, 680, 11, 0xFFFFFFFF),
        (54, 198, 7, 0xFFE2C9FF), (1232, 240, 4, 0xFFD2E8FF), (268, 560, 10, 0xFFFFFFFF),
        (1042, 512, 6, 0xFFF0D4FF),
    ];
    let w = target.width as i32;
    let h = target.height as i32;
    for &(sx, sy, phase, col) in &STARS {
        let px = ((sx as i32) * w) / 1280;
        let py = ((sy as i32) * h) / 800;
        if px < 2 || py < BAR_HEIGHT as i32 + 4 || px + 2 >= w || py + 2 >= h {
            continue;
        }
        let cycle = ((anim_tick as usize / 2 + phase as usize) % 16) as i32;
        let tri = if cycle < 8 { cycle } else { 15 - cycle };
        let alpha = (60 + tri * 26).min(255) as u8;
        target.blend_pixel(px as usize, py as usize, scale_alpha(col, alpha));
        if tri >= 5 {
            let arm_a = ((tri - 4) * 52).min(170) as u8;
            let arm = scale_alpha(col, arm_a);
            target.blend_pixel((px - 1) as usize, py as usize, arm);
            target.blend_pixel((px + 1) as usize, py as usize, arm);
            target.blend_pixel(px as usize, (py - 1) as usize, arm);
            target.blend_pixel(px as usize, (py + 1) as usize, arm);
        }
    }
}

/// Optional compact desktop information card, drawn under windows so it never
/// steals focus or obscures application content.
pub fn render_desktop_widgets(target: &mut Surface) {
    if !crate::kernel::preferences::desktop_widgets_enabled() || target.width < 240 || target.height < 150 {
        return;
    }
    let rect = Rect::new(18, BAR_HEIGHT as i32 + 16, 224, 92);
    frost_backdrop(target, rect, 14);
    let light = crate::kernel::preferences::desktop_light_theme();
    render_rounded_glass_rect(
        target, rect.x, rect.y, rect.w, rect.h, 14,
        if light { 0xDDF7F2FF } else { 0xC9191127 },
        if light { 0x806D51A2 } else { 0x568C67C8 },
    );
    let primary = if light { 0xFF231A31 } else { COLOR_TEXT_PRIMARY };
    let secondary = if light { 0xFF645A70 } else { COLOR_TEXT_MUTED };
    text(target, rect.x + 12, rect.y + 8, "PurpleOS", secondary, true);
    let time = crate::drivers::rtc::get_time();
    let clock = [
        b'0' + time.hour / 10,
        b'0' + time.hour % 10,
        b':',
        b'0' + time.minute / 10,
        b'0' + time.minute % 10,
    ];
    if let Ok(clock) = core::str::from_utf8(&clock) {
        target.draw_text_styled(
            (rect.x + 12) as usize,
            (rect.y + 29) as usize,
            clock,
            primary,
            0,
            true,
            (rect.right() - 10) as usize,
            FontWeight::Bold,
        );
    }
    let total = crate::mm::pmm::total_frames_count();
    let used = total.saturating_sub(crate::mm::pmm::free_frames_count());
    let mut memory = [0u8; 32];
    let prefix = b"RAM ";
    memory[..prefix.len()].copy_from_slice(prefix);
    let mut len = prefix.len();
    len += crate::fs::vfs::format_u64((used / 256) as u64, &mut memory[len..]);
    memory[len..len + 4].copy_from_slice(b" MiB");
    len += 4;
    if let Ok(value) = core::str::from_utf8(&memory[..len]) {
        text(target, rect.x + 84, rect.y + 52, value, secondary, false);
    }
    let stats3d = crate::drivers::gpu3d::get_stats();
    let mut gpu_line = [0u8; 32];
    let gprefix = b"Aegis3D: ";
    gpu_line[..gprefix.len()].copy_from_slice(gprefix);
    let mut glen = gprefix.len();
    glen += crate::fs::vfs::format_u64(stats3d.frames_rendered, &mut gpu_line[glen..]);
    let gsuffix = b" frames";
    let gcopy = gsuffix.len().min(gpu_line.len().saturating_sub(glen));
    gpu_line[glen..glen + gcopy].copy_from_slice(&gsuffix[..gcopy]);
    glen += gcopy;
    if let Ok(gtext) = core::str::from_utf8(&gpu_line[..glen]) {
        text(target, rect.x + 12, rect.y + 71, gtext, COLOR_NEON_VIOLET, false);
    }
}

/// Decode pointer input using the geometry shown in the last presented frame.
pub fn hit_test(
    x: i32,
    y: i32,
    width: usize,
    height: usize,
    tick: u64,
    active_app: Option<&str>,
    layout: &Dock,
    lift: &[u8; DOCK_CAPACITY],
) -> DesktopAction {
    let bar = bar_rect(width, tick);
    if logo_rect(bar).contains(x, y) {
        return DesktopAction::PurpleLogoClick;
    }
    if debug_button_rect(bar).contains(x, y) {
        return DesktopAction::ShowPanel(Panel::Debugger(DebuggerState::NEW));
    }
    if help_button_rect(bar).contains(x, y) {
        return DesktopAction::ShowPanel(Panel::Help(HelpState::NEW));
    }
    if tray_rect(bar).contains(x, y) {
        return DesktopAction::TrayClick;
    }
    let app_name = active_app_label(active_app);
    let menu_x = 56 + font::text_width(app_name, FontWeight::Bold) as i32;
    let mut item_x = menu_x + 8;
    for (idx, &label) in global_app_menu_items(app_name).iter().enumerate() {
        let item_w = font::text_width(label, FontWeight::Regular) + 12;
        if Rect::new(item_x, 2, item_w, BAR_HEIGHT - 4).contains(x, y) {
            return DesktopAction::ShowPanel(Panel::GlobalMenu(idx as u8, item_x));
        }
        item_x += item_w as i32 + 2;
    }
    if let Some(dock) = dock_rect(width, height, layout.len) {
        for (index, offset) in lift[..layout.len].iter().copied().enumerate() {
            if dock_icon(dock, index, offset).contains(x, y) {
                return DesktopAction::DockIconClick(layout.items[index]);
            }
        }
    }

    DesktopAction::None
}

/// Compute 3-letter day of week for Gregorian date (Sakamoto algorithm)
fn day_of_week(year: u16, month: u8, day: u8) -> &'static str {
    let m = month as i32;
    let mut y = year as i32;
    let d = day as i32;
    let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    if m < 3 {
        y -= 1;
    }
    let idx = if m >= 1 && m <= 12 {
        (m - 1) as usize
    } else {
        0
    };
    let dow = ((y + y / 4 - y / 100 + y / 400 + t[idx] + d) % 7 + 7) % 7;
    match dow {
        0 => "Sun",
        1 => "Mon",
        2 => "Tue",
        3 => "Wed",
        4 => "Thu",
        5 => "Fri",
        _ => "Sat",
    }
}

/// Convert 1-based month integer to 3-letter month abbreviation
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
        12 => "Dec",
        _ => "---",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Closed,
    Applications(Launcher),
    DockWindows(DockItem, usize),
    AppError(&'static str),
    QuickSettings,
    Detail(QuickItem),
    Power,
    PowerBusy,
    PowerError(&'static str),
    Overview,
    TaskManager,
    Notifications,
    Clipboard,
    GlobalMenu(u8, i32),
    Help(HelpState),
    Debugger(DebuggerState),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickItem {
    Wifi,
    Bluetooth,
    Power,
    Settings,
    Resources,
    Volume,
    PowerProfile,
}

fn app_appearance(id: &str) -> (&str, super::icons::TablerAppIcon, u32) {
    match id {
        "terminal" => (
            "Purple Terminal",
            super::icons::TablerAppIcon::Terminal,
            0xFF63DFC9,
        ),
        "purple.files" => (
            "Purple Files",
            super::icons::TablerAppIcon::Files,
            0xFFFFC078,
        ),
        "purple.settings" => (
            "Purple Settings",
            super::icons::TablerAppIcon::Settings,
            COLOR_NEON_VIOLET,
        ),
        "purple.monitor" => (
            "System Monitor",
            super::icons::TablerAppIcon::Monitor,
            0xFF38BDF8,
        ),
        "purple.gecko" => (
            "Purple Gecko",
            super::icons::TablerAppIcon::Code,
            0xFFB87BFF,
        ),
        _ => (id, super::icons::TablerAppIcon::Code, COLOR_NEON_VIOLET),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Launcher {
    query: [u8; 32],
    len: usize,
    page: usize,
    selection: usize,
}

impl Launcher {
    pub const NEW: Self = Self {
        query: [0; 32],
        len: 0,
        page: 0,
        selection: 0,
    };

    fn results(self) -> ([Option<AppId>; PANEL_ROWS], bool) {
        let query = &self.query[..self.len];
        let contains = |value: &str| {
            query.is_empty()
                || value
                    .as_bytes()
                    .windows(query.len())
                    .any(|part| part.eq_ignore_ascii_case(query))
        };
        let mut matches = app_runtime::launchers()
            .filter(|id| contains(id.as_str()) || contains(app_appearance(id.as_str()).0))
            .skip(self.page * PANEL_ROWS);
        let rows = core::array::from_fn(|_| matches.next());
        (rows, matches.next().is_some())
    }

    pub fn selected(self) -> Option<AppId> {
        self.results().0[self.selection]
    }

    pub fn input(&mut self, byte: u8) {
        match byte {
            b'\t' => {
                let (rows, more) = self.results();
                if rows.get(self.selection + 1).is_some_and(Option::is_some) {
                    self.selection += 1;
                } else {
                    self.page = if more { self.page + 1 } else { 0 };
                    self.selection = 0;
                }
                return;
            }
            8 | 127 if self.len > 0 => {
                self.len -= 1;
                self.query[self.len] = 0;
            }
            b' '..=b'~' if self.len < self.query.len() => {
                self.query[self.len] = byte;
                self.len += 1;
            }
            _ => return,
        }
        self.page = 0;
        self.selection = 0;
    }
}

const QUICK_ITEMS: [(QuickItem, &str, ShellIcon, &str, u32); 6] = [
    (
        QuickItem::Wifi,
        "Wi-Fi",
        ShellIcon::Wifi,
        "Unavailable",
        0xFF89BAFF,
    ),
    (
        QuickItem::Bluetooth,
        "Bluetooth",
        ShellIcon::Bluetooth,
        "Unavailable",
        0xFFB8A3FF,
    ),
    (
        QuickItem::Power,
        "Power",
        ShellIcon::Power,
        "Shut down",
        0xFFFFB39E,
    ),
    (
        QuickItem::Settings,
        "Settings",
        ShellIcon::Settings,
        "Display info",
        0xFFCBB0FF,
    ),
    (
        QuickItem::Volume,
        "Sound",
        ShellIcon::Settings,
        "Volume",
        0xFF72D6E8,
    ),
    (
        QuickItem::PowerProfile,
        "Profile",
        ShellIcon::Power,
        "Balanced",
        0xFFF6C177,
    ),
];

fn network_ready() -> bool {
    crate::net::nic_ready()
}

fn tray_rect(bar: Rect) -> Rect {
    Rect::new(bar.right() - TRAY_WIDTH as i32, 0, TRAY_WIDTH, BAR_HEIGHT)
}

static PANEL_ANIM_STEP: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(6);

pub fn set_panel_anim_step(step: u8) {
    PANEL_ANIM_STEP.store(step.min(6), core::sync::atomic::Ordering::Relaxed);
}

#[inline]
fn panel_glide_offset() -> i32 {
    // Springy 44px settle via the shared motion engine (EaseOutBack
    // overshoots slightly, then rests). Reduced-motion/minimal tier
    // snaps instantly via duration_scale 0.
    if super::motion::duration_scale_pct() == 0 {
        return 0;
    }
    let step = PANEL_ANIM_STEP.load(core::sync::atomic::Ordering::Relaxed).min(6) as i32;
    let eased = super::motion::EaseCurve::EaseOutBack.evaluate_permille(step * 1000 / 6);
    ((44 * (1000 - eased)) / 1000).clamp(-6, 44)
}

/// Coarse panel identity for animation resets: restarts the glide
/// only when the panel *kind* changes, not on in-panel state edits
/// (launcher search / debugger filter typing used to restart the
/// glide every keystroke).
pub fn panel_kind(panel: Panel) -> u8 {
    match panel {
        Panel::Closed => 0,
        Panel::Applications(_) => 1,
        Panel::DockWindows(..) => 2,
        Panel::AppError(_) => 3,
        Panel::QuickSettings => 4,
        Panel::Detail(_) => 5,
        Panel::Power => 6,
        Panel::PowerBusy => 7,
        Panel::PowerError(_) => 8,
        Panel::Overview => 9,
        Panel::TaskManager => 10,
        Panel::Notifications => 11,
        Panel::Clipboard => 12,
        Panel::GlobalMenu(..) => 13,
        Panel::Help(_) => 14,
        Panel::Debugger(_) => 15,
    }
}

pub fn render_toast_overlay(target: &mut Surface, now_ticks: u64) {
    let Some(toast) = crate::kernel::desktop_services::latest_toast(now_ticks) else {
        return;
    };
    let w = 312usize.min(target.width.saturating_sub(32));
    let h = 66usize;
    if w < 180 || target.height < BAR_HEIGHT + h + 24 {
        return;
    }
    let elapsed_ms = crate::drivers::pit::ticks_to_millis(now_ticks.saturating_sub(toast.tick)) as i32;
    let progress = ((elapsed_ms * 1000) / 220).clamp(0, 1000);
    let eased = super::motion::EaseCurve::EaseOutCubic.evaluate_permille(progress);
    let slide = if super::motion::duration_scale_pct() == 0 {
        0
    } else {
        ((24 * (1000 - eased)) / 1000).max(0)
    };
    let x = (target.width.saturating_sub(w + 16)) as i32 + slide;
    let y = (BAR_HEIGHT + 12) as i32;
    let area = Rect::new(x, y, w, h);
    if super::motion::blur_enabled() {
        frost_backdrop(target, area, 14);
    }
    let accent = match toast.level {
        crate::kernel::desktop_services::NotificationLevel::Warning => 0xFFF59E0B,
        crate::kernel::desktop_services::NotificationLevel::Error => 0xFFF43F5E,
        crate::kernel::desktop_services::NotificationLevel::Success => 0xFF34D399,
        crate::kernel::desktop_services::NotificationLevel::Info => COLOR_AMETHYST_ACCENT,
    };
    render_rounded_glass_rect(target, x, y, w, h, 14, 0xDB19102A, accent);
    text(target, x + 14, y + 12, toast.title(), COLOR_TEXT_PRIMARY, true);
    text(target, x + 14, y + 36, toast.body(), COLOR_TEXT_MUTED, false);
}

pub fn render_alt_tab_strip(target: &mut Surface, windows: &[Option<Window>], focused_id: Option<usize>) {
    let mut visible_ids = [0usize; 6];
    let mut count = 0usize;
    for w in windows.iter().flatten() {
        if w.is_visible && count < visible_ids.len() {
            visible_ids[count] = w.id;
            count += 1;
        }
    }
    if count == 0 {
        return;
    }
    let card_w = 148usize;
    let card_h = 74usize;
    let gap = 12usize;
    let total_w = (count * card_w + count.saturating_sub(1) * gap + 28).min(target.width.saturating_sub(32));
    let total_h = card_h + 44;
    if target.height < total_h + 32 || total_w < 160 {
        return;
    }
    let sx = ((target.width - total_w) / 2) as i32;
    let sy = ((target.height - total_h) / 2) as i32;
    let strip = Rect::new(sx, sy, total_w, total_h);
    if super::motion::blur_enabled() {
        frost_backdrop(target, strip, 18);
    }
    render_rounded_glass_rect(target, sx, sy, total_w, total_h, 18, 0xDF180E29, 0xB89B6CFF);
    text(target, sx + 16, sy + 10, "Window Switcher (Alt+Tab)", COLOR_TEXT_MUTED, false);
    let mut cx = sx + 14;
    let cy = sy + 32;
    for &wid in &visible_ids[..count] {
        if cx + card_w as i32 > sx + total_w as i32 - 10 {
            break;
        }
        if let Some(win) = windows.iter().flatten().find(|w| w.id == wid) {
            let is_active = Some(wid) == focused_id;
            let fill = if is_active { 0xFF39235C } else { 0xCC221636 };
            let border = if is_active { COLOR_NEON_VIOLET } else { 0x667C5AA8 };
            render_rounded_glass_rect(target, cx, cy, card_w, card_h, 12, fill, border);
            let label = win.title_str();
            target.draw_text_styled(
                (cx + 10) as usize,
                (cy + 16) as usize,
                label,
                COLOR_TEXT_PRIMARY,
                0,
                is_active,
                (cx + card_w as i32 - 10) as usize,
                if is_active {
                    crate::drivers::font::FontWeight::Bold
                } else {
                    crate::drivers::font::FontWeight::Regular
                },
            );
            let sub = if win.is_minimized { "Minimized" } else if is_active { "Focused" } else { "Open" };
            text(target, cx + 10, cy + 42, sub, COLOR_TEXT_MUTED, false);
        }
        cx += (card_w + gap) as i32;
    }
}

pub fn panel_region(width: usize, height: usize, panel: Panel) -> Rect {
    let bar = bar_rect(width, BAR_ENTRANCE_TICKS);
    let glide = panel_glide_offset();
    let y = bar.bottom() + 4 - glide;
    let (w, h) = match panel {
        Panel::Closed => return Rect::new(0, 0, 0, 0),
        Panel::Applications(launcher) => {
            let rows = launcher.results().0.iter().flatten().count().max(1);
            (374, 148 + 46 * rows)
        }
        Panel::DockWindows(_, _) => (330, 326),
        Panel::AppError(_) => (376, 88),
        Panel::QuickSettings => (342, 284),
        Panel::Overview => (360, 326),
        Panel::TaskManager => (360, 326),
        Panel::Help(_) => (392, 430),
        Panel::Debugger(_) => (470, 486),
        Panel::Notifications | Panel::Clipboard => (360, 326),
        Panel::GlobalMenu(idx, _) => {
            let count = global_menu_entries(idx).len().max(1);
            (238, 16 + count * 34)
        }
        Panel::Detail(_) => (376, 200),
        Panel::Power | Panel::PowerBusy | Panel::PowerError(_) => {
            let w = 340;
            let h = 212;
            return if width >= w && height >= h {
                Rect::new(((width - w) / 2) as i32, ((height - h) / 2) as i32, w, h)
            } else {
                Rect::new(0, 0, 0, 0)
            };
        }
    };
    if bar.w < w || height < y as usize + h {
        return Rect::new(0, 0, 0, 0);
    }
    match panel {
        Panel::Applications(_) | Panel::AppError(_) => Rect::new(4, y, w, h),
        Panel::GlobalMenu(_, anchor_x) => {
            let clamped_x = anchor_x.clamp(4, width.saturating_sub(w + 4) as i32);
            Rect::new(clamped_x, y, w, h)
        }
        Panel::DockWindows(_, _) => {
            let bottom = DOCK_HEIGHT + REFLECTION_HEIGHT + h + 14;
            if height < y as usize + bottom {
                return Rect::new(0, 0, 0, 0);
            }
            Rect::new(((width - w) / 2) as i32, (height - bottom) as i32 + glide, w, h)
        }
        _ => Rect::new(bar.right() - w as i32 - 4, y, w, h),
    }
}

pub(super) fn tile(target: &mut Surface, rect: Rect, hover: bool, fill: u32) {
    let high_contrast = crate::kernel::preferences::accessibility_flags().1;
    render_rounded_glass_rect(
        target,
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        13,
        if high_contrast {
            0xF0181024
        } else if hover {
            0xD6473364
        } else {
            fill
        },
        if high_contrast {
            0xFFFFFFFF
        } else {
            0x705E4B79
        },
    );
}

pub(super) fn text(target: &mut Surface, x: i32, y: i32, label: &str, color: u32, bold: bool) {
    let color = if crate::kernel::preferences::accessibility_flags().1 && color == COLOR_TEXT_MUTED
    {
        COLOR_TEXT_PRIMARY
    } else {
        color
    };
    let ux = x.max(0) as usize;
    let uy = y.max(0) as usize;
    if bold {
        target.draw_text_bold(ux, uy, label, color, 0, true);
    } else {
        target.draw_text(ux, uy, label, color, 0, true);
    }
}

fn list_row(panel: Rect, index: usize, top: i32) -> Rect {
    Rect::new(
        panel.x + 12,
        panel.y + top + index as i32 * 46,
        panel.w - 24,
        41,
    )
}

fn app_pages(panel: Rect) -> [Rect; 2] {
    let y = panel.bottom() - 35;
    [
        Rect::new(panel.x + 12, y, 88, 25),
        Rect::new(panel.right() - 100, y, 88, 25),
    ]
}

fn quick_tile(panel: Rect, index: usize) -> Rect {
    let column = (panel.w - 43) / 2;
    let x = panel.x + 16 + (index % 2 * (column + 11)) as i32;
    Rect::new(x, panel.y + 66 + (index / 2) as i32 * 64, column, 55)
}

fn detail_back(panel: Rect) -> Rect {
    Rect::new(panel.x + 16, panel.bottom() - 48, 92, 32)
}

impl Panel {
    pub fn is_power(self) -> bool {
        matches!(self, Self::Power | Self::PowerBusy | Self::PowerError(_))
    }
}

fn power_buttons(panel: Rect) -> [Rect; 2] {
    let width = (panel.w - 52) / 2;
    [
        Rect::new(panel.x + 20, panel.y + 57, width, 76),
        Rect::new(panel.x + 32 + width as i32, panel.y + 57, width, 76),
    ]
}

fn power_cancel(panel: Rect) -> Rect {
    Rect::new(panel.right() - 112, panel.bottom() - 46, 92, 28)
}

fn dim_desktop(target: &mut Surface) {
    if !target.is_valid() {
        return;
    }
    let total = target.height.saturating_mul(target.stride);
    unsafe {
        for i in 0..total {
            let p = target.pixels.add(i);
            *p = super::blend::blend_pixels(0x7205010B, *p);
        }
    }
}

fn render_power(target: &mut Surface, panel: Panel, area: Rect, cursor: &Cursor) {
    dim_desktop(target);
    frost_backdrop(target, area, 20);
    render_rounded_glass_rect(
        target, area.x, area.y, area.w, area.h, 20, 0xE51B1028, 0xA87857A1,
    );
    text(target, area.x + 20, area.y + 16, "Power", 0xFFF6F6F6, true);

    let buttons = power_buttons(area);
    for (i, (label, icon, color, fill)) in [
        ("Shutdown", ShellIcon::Power, 0xFFFFB8A8, 0xFF662D36),
        ("Restart", ShellIcon::Restart, 0xFFB9EAB8, 0xFF285342),
    ]
    .into_iter()
    .enumerate()
    {
        let button = buttons[i];
        let fill = if panel != Panel::PowerBusy && button.contains(cursor.x, cursor.y) {
            interpolate_color(fill, color, 1, 4)
        } else {
            fill
        };
        tile(target, button, false, fill);
        shell_icon(
            target,
            icon,
            button.x + (button.w as i32 - 24) / 2,
            button.y + 10,
            24,
            color,
        );
        text(
            target,
            button.x + (button.w as i32 - font::text_width(label, FontWeight::Bold) as i32) / 2,
            button.y + 45,
            label,
            COLOR_TEXT_PRIMARY,
            true,
        );
    }

    match panel {
        Panel::PowerBusy => text(
            target,
            area.x + 20,
            area.bottom() - 37,
            "Syncing system disk...",
            0xFFE1E1E1,
            false,
        ),
        _ => {
            if let Panel::PowerError(message) = panel {
                text(
                    target,
                    area.x + 20,
                    area.y + 136,
                    "Power action cancelled",
                    0xFFFFFFFF,
                    true,
                );
                let label = if message.len() > 24 {
                    "Check serial log"
                } else {
                    message
                };
                text(
                    target,
                    area.x + 20,
                    area.bottom() - 31,
                    label,
                    0xFFE1E1E1,
                    false,
                );
            }
            let cancel = power_cancel(area);
            tile(
                target,
                cancel,
                cancel.contains(cursor.x, cursor.y),
                0xFF393939,
            );
            text(
                target,
                cancel.x + 20,
                cancel.y + 6,
                "Cancel",
                0xFFF6F6F6,
                false,
            );
        }
    }
}

pub fn render_panel(
    target: &mut Surface,
    panel: Panel,
    cursor: &Cursor,
    windows: &[Option<Window>],
) {
    let area = panel_region(target.width, target.height, panel);
    if area.w == 0 {
        return;
    }
    if panel.is_power() {
        render_power(target, panel, area, cursor);
        return;
    }
    let hovered = |rect: Rect| rect.contains(cursor.x, cursor.y);
    let profile = crate::kernel::preferences::power_profile();
    let saver = profile == 0;
    if !saver {
        super::blend::render_drop_shadow(target, area, 16);
        frost_backdrop(target, area, if profile == 2 { 26 } else { 18 });
    }
    render_rounded_glass_rect(
        target,
        area.x,
        area.y,
        area.w,
        area.h,
        18,
        if saver { 0xF51A1126 } else { 0xCC1E142B },
        0xA88264AA,
    );
    if area.w > 44 {
        target.fill_rect(Rect::new(area.x + 20, area.y + 1, area.w - 40, 1), 0x34FFFFFF);
    }
    let x = area.x + 16;
    let y = area.y + 14;
    match panel {
        Panel::Closed => {}
        Panel::Applications(launcher) => {
            text(target, x, y, "Applications", COLOR_TEXT_PRIMARY, true);
            let search = Rect::new(x - 4, y + 25, area.w - 24, 30);
            tile(target, search, true, 0xFF261B36);
            let query = core::str::from_utf8(&launcher.query[..launcher.len]).unwrap_or("");
            if query.is_empty() {
                text(
                    target,
                    x + 6,
                    y + 30,
                    "Type to search",
                    COLOR_TEXT_MUTED,
                    false,
                );
            } else {
                clipped_text(
                    target,
                    x + 6,
                    y + 30,
                    search.w - 20,
                    query,
                    FontWeight::Regular,
                );
            }
            let (entries, more) = launcher.results();
            if entries[0].is_none() {
                let message = if query.is_empty() {
                    "No installed applications"
                } else {
                    "No matching applications"
                };
                text(target, x, y + 92, message, COLOR_TEXT_MUTED, false);
            }
            text(target, x, y + 62, "System & productivity", COLOR_TEXT_MUTED, true);
            text(target, x + 218, y + 62, "Media", 0xFF9E88C5, true);
            for (index, entry) in entries.iter().enumerate() {
                if let Some(entry) = entry {
                    let row = list_row(area, index, 104);
                    tile(target, row, hovered(row), 0xFF261B36);
                    if index == launcher.selection {
                        target.fill_rect(
                            Rect::new(row.x + 3, row.y + 9, 2, row.h - 18),
                            COLOR_NEON_VIOLET,
                        );
                    }
                    let (label, icon, color) = app_appearance(entry.as_str());
                    super::icons::tabler_app_icon(target, icon, row.x + 8, row.y + 7, 27, color);
                    clipped_text(
                        target,
                        row.x + 40,
                        row.y + 12,
                        row.w - 48,
                        label,
                        FontWeight::Bold,
                    );
                    let category = "SYSTEM";
                    let category_w = font::text_width(category, FontWeight::Regular);
                    target.draw_text_styled(
                        (row.right() - category_w as i32 - 12).max(0) as usize,
                        (row.y + 14).max(0) as usize,
                        category,
                        COLOR_TEXT_MUTED,
                        0,
                        true,
                        (row.right() - 7).max(0) as usize,
                        FontWeight::Regular,
                    );
                }
            }
            if launcher.page == 0 && !more && entries[0].is_some() {
                text(
                    target,
                    x,
                    area.bottom() - 30,
                    "Tab to select    Enter to open",
                    COLOR_TEXT_MUTED,
                    false,
                );
            } else {
                render_page_buttons(target, area, launcher.page, more, cursor);
            }
        }
        Panel::DockWindows(item, page) => {
            clipped_text(
                target,
                x,
                y,
                area.w - 32,
                item.appearance().0,
                FontWeight::Bold,
            );
            let mut list = item.windows(windows).skip(page * PANEL_ROWS);
            for (index, window) in list.by_ref().take(PANEL_ROWS).enumerate() {
                let row = list_row(area, index, 47);
                tile(target, row, hovered(row), 0xFF261B36);
                let status = if window.is_minimized {
                    "Minimized"
                } else if window.is_focused {
                    "Focused"
                } else {
                    ""
                };
                let title_y = row.y + if status.is_empty() { 12 } else { 2 };
                clipped_text(
                    target,
                    row.x + 10,
                    title_y,
                    row.w - 20,
                    window.title_str(),
                    FontWeight::Bold,
                );
                text(
                    target,
                    row.x + 10,
                    row.y + 20,
                    status,
                    COLOR_TEXT_MUTED,
                    false,
                );
            }
            render_page_buttons(target, area, page, list.next().is_some(), cursor);
        }
        Panel::AppError(error) => {
            text(
                target,
                x,
                y,
                "Application could not start",
                COLOR_TEXT_PRIMARY,
                true,
            );
            text(target, x, y + 28, error, COLOR_TEXT_MUTED, false);
        }
        Panel::QuickSettings => {
            text(target, x, y, "Quick Settings", COLOR_TEXT_PRIMARY, true);
            let status = if network_ready() {
                "Wired adapter detected"
            } else {
                "No network adapter"
            };
            text(target, x, y + 21, status, COLOR_TEXT_MUTED, false);
            for (index, (item, label, icon, subtitle, accent)) in
                QUICK_ITEMS.iter().copied().enumerate()
            {
                let row = quick_tile(area, index);
                tile(target, row, hovered(row), 0xFF2D203F);
                shell_icon(target, icon, row.x + 10, row.y + 16, 22, accent);
                let subtitle = if item == QuickItem::PowerProfile {
                    match crate::kernel::preferences::power_profile() {
                        0 => "Saver",
                        2 => "Performance",
                        _ => "Balanced",
                    }
                } else {
                    subtitle
                };
                target.draw_text_styled(
                    (row.x + 40) as usize,
                    (row.y + 8) as usize,
                    label,
                    COLOR_TEXT_PRIMARY,
                    0,
                    true,
                    (row.right() - 8) as usize,
                    crate::drivers::font::FontWeight::Bold,
                );
                target.draw_text_styled(
                    (row.x + 40) as usize,
                    (row.y + 28) as usize,
                    subtitle,
                    COLOR_TEXT_MUTED,
                    0,
                    true,
                    (row.right() - 8) as usize,
                    crate::drivers::font::FontWeight::Regular,
                );
            }
        }
        Panel::Detail(item) => {
            let (_, title, icon, _, accent) = QUICK_ITEMS
                .iter()
                .copied()
                .find(|entry| entry.0 == item)
                .unwrap();
            text(target, x, y, title, COLOR_TEXT_PRIMARY, true);
            shell_icon(target, icon, area.right() - 41, y, 24, accent);
            match item {
                QuickItem::Wifi => {
                    text(
                        target,
                        x,
                        y + 34,
                        "Wi-Fi controls unavailable",
                        COLOR_TEXT_MUTED,
                        false,
                    );
                    let wired = if network_ready() {
                        "Wired adapter detected"
                    } else {
                        "No wired adapter detected"
                    };
                    text(target, x, y + 55, wired, COLOR_TEXT_MUTED, false);
                }
                QuickItem::Bluetooth => text(
                    target,
                    x,
                    y + 34,
                    "Bluetooth controls unavailable",
                    COLOR_TEXT_MUTED,
                    false,
                ),
                QuickItem::Power => {}
                QuickItem::Settings => {
                    let mut mode_buf = [0u8; 40];
                    let prefix = b"Display: ";
                    mode_buf[..prefix.len()].copy_from_slice(prefix);
                    let mut len = prefix.len();
                    len += crate::fs::vfs::format_u64(target.width as u64, &mut mode_buf[len..]);
                    if len < mode_buf.len() {
                        mode_buf[len] = b'x';
                        len += 1;
                    }
                    len += crate::fs::vfs::format_u64(target.height as u64, &mut mode_buf[len..]);
                    let suffix = b" ARGB";
                    let n = suffix.len().min(mode_buf.len() - len);
                    mode_buf[len..len + n].copy_from_slice(&suffix[..n]);
                    len += n;
                    if let Ok(mode_str) = core::str::from_utf8(&mode_buf[..len]) {
                        text(target, x, y + 34, mode_str, COLOR_TEXT_MUTED, false);
                    }
                    text(
                        target,
                        x,
                        y + 55,
                        "Compositor: Live Aero Glass",
                        COLOR_TEXT_MUTED,
                        false,
                    );
                }
                QuickItem::Resources => {
                    let total = crate::mm::pmm::total_frames_count();
                    let used = total.saturating_sub(crate::mm::pmm::free_frames_count());
                    let mut number = [0; 20];
                    let len = crate::fs::vfs::format_u64((used / 256) as u64, &mut number);
                    text(
                        target,
                        x,
                        y + 33,
                        "Memory used (MiB)",
                        COLOR_TEXT_MUTED,
                        false,
                    );
                    if let Ok(value) = core::str::from_utf8(&number[..len]) {
                        text(target, x + 158, y + 33, value, COLOR_TEXT_PRIMARY, true);
                    }
                    let meter = area.w - 32;
                    target.fill_rect(Rect::new(x, y + 65, meter, 6), 0xFF463854);
                    let filled = used.saturating_mul(meter).checked_div(total).unwrap_or(0);
                    target.fill_rect(Rect::new(x, y + 65, filled, 6), accent);
                }
                QuickItem::Volume => {
                    let volume = crate::drivers::audio::get_volume();
                    let mut label = [0; 32];
                    let prefix = b"Output volume: ";
                    label[..prefix.len()].copy_from_slice(prefix);
                    let mut len = prefix.len();
                    len += crate::fs::vfs::format_u64(volume as u64, &mut label[len..]);
                    label[len] = b'%';
                    len += 1;
                    if let Ok(value) = core::str::from_utf8(&label[..len]) {
                        text(target, x, y + 36, value, COLOR_TEXT_PRIMARY, true);
                    }
                    let meter = Rect::new(x, y + 68, area.w - 32, 8);
                    target.fill_rect(meter, 0xFF463854);
                    target.fill_rect(
                        Rect::new(meter.x, meter.y, meter.w * volume as usize / 100, meter.h),
                        accent,
                    );
                    text(
                        target,
                        x,
                        y + 92,
                        if crate::drivers::audio::is_available() {
                            "Audio device ready"
                        } else {
                            "Software volume control"
                        },
                        COLOR_TEXT_MUTED,
                        false,
                    );
                }
                QuickItem::PowerProfile => {
                    text(target, x, y + 34, if crate::kernel::cpu_power::available() { "CPU energy/performance policy" } else { "CPU power policy unavailable" }, COLOR_TEXT_MUTED, false);
                    let labels = ["Saver", "Balanced", "Performance"];
                    for (index, label) in labels.iter().enumerate() {
                        let button = power_profile_button(area, index);
                        let active = crate::kernel::preferences::power_profile() as usize == index;
                        tile(target, button, hovered(button), if active { accent } else { 0xFF312342 });
                        let weight = if active {
                            crate::drivers::font::FontWeight::Bold
                        } else {
                            crate::drivers::font::FontWeight::Regular
                        };
                        let label_w = font::text_width(label, weight) as i32;
                        text(
                            target,
                            button.x + (button.w as i32 - label_w) / 2,
                            button.y + 7,
                            label,
                            COLOR_TEXT_PRIMARY,
                            active,
                        );
                    }
                    target.draw_text_styled(
                        x as usize,
                        (y + 98) as usize,
                        if crate::kernel::cpu_power::available() {
                            "Hardware policy may be firmware limited"
                        } else {
                            "Intel HWP controls unavailable"
                        },
                        COLOR_TEXT_MUTED,
                        0,
                        true,
                        (area.right() - 16) as usize,
                        crate::drivers::font::FontWeight::Regular,
                    );
                }
            }
            let back = detail_back(area);
            tile(target, back, hovered(back), 0xFF312342);
            text(
                target,
                back.x + 13,
                back.y + 8,
                "Back",
                COLOR_TEXT_PRIMARY,
                false,
            );
        }
        Panel::Overview => {
            text(target, x, y, "Window overview", COLOR_TEXT_PRIMARY, true);
            let mut row = 0;
            for window in windows
                .iter()
                .flatten()
                .filter(|w| w.is_visible && !w.is_minimized)
            {
                if row == PANEL_ROWS {
                    break;
                }
                let item = list_row(area, row, 42);
                tile(target, item, hovered(item), 0xFF261B36);
                clipped_text(
                    target,
                    item.x + 10,
                    item.y + 12,
                    item.w - 20,
                    window.title_str(),
                    FontWeight::Bold,
                );
                row += 1;
            }
            if row == 0 {
                text(
                    target,
                    x,
                    y + 44,
                    "No open windows",
                    COLOR_TEXT_MUTED,
                    false,
                );
            }
        }
        Panel::Help(state) => {
            render_help(target, area, state, cursor);
        }
        Panel::Debugger(state) => {
            render_debugger(target, area, state, cursor);
        }
        Panel::TaskManager => {
            text(
                target,
                x,
                y,
                "System Monitor & Tasks",
                COLOR_TEXT_PRIMARY,
                true,
            );
            let total = crate::mm::pmm::total_frames_count();
            let used = total.saturating_sub(crate::mm::pmm::free_frames_count());
            let mut memory = [0; 40];
            let prefix = b"Memory used: ";
            memory[..prefix.len()].copy_from_slice(prefix);
            let mut memory_len = prefix.len();
            memory_len +=
                crate::fs::vfs::format_u64((used / 256) as u64, &mut memory[memory_len..]);
            let suffix = b" MiB";
            memory[memory_len..memory_len + suffix.len()].copy_from_slice(suffix);
            memory_len += suffix.len();
            if let Ok(value) = core::str::from_utf8(&memory[..memory_len]) {
                text(target, x, y + 22, value, COLOR_TEXT_MUTED, false);
            }
            let mut tasks = [crate::kernel::task::NativeTaskInfo::EMPTY; 5];
            let count = crate::kernel::task::native_snapshot(&mut tasks);
            if count == 0 {
                text(
                    target,
                    x,
                    y + 48,
                    "No running GUI applications",
                    COLOR_TEXT_MUTED,
                    false,
                );
            }
            for (index, task) in tasks[..count].iter().enumerate() {
                let row = list_row(area, index, 48);
                tile(target, row, hovered(row), 0xFF261B36);
                let title = task.app_id.as_ref().map_or("Application", |id| id.as_str());
                clipped_text(
                    target,
                    row.x + 10,
                    row.y + 4,
                    row.w - 90,
                    title,
                    FontWeight::Bold,
                );
                let status = match task.state {
                    crate::kernel::task::TaskState::Running => "Running",
                    crate::kernel::task::TaskState::Ready => "Ready",
                    crate::kernel::task::TaskState::Sleeping => "Sleeping",
                    crate::kernel::task::TaskState::Blocked => "Blocked",
                    _ => "Stopped",
                };
                let mut id_text = [0; 24];
                let prefix = b"PID ";
                id_text[..prefix.len()].copy_from_slice(prefix);
                let mut len = prefix.len();
                len += crate::fs::vfs::format_u64(task.id as u64, &mut id_text[len..]);
                if let Ok(id_label) = core::str::from_utf8(&id_text[..len]) {
                    text(
                        target,
                        row.x + 10,
                        row.y + 22,
                        id_label,
                        COLOR_TEXT_MUTED,
                        false,
                    );
                }
                text(
                    target,
                    row.x + 78,
                    row.y + 22,
                    status,
                    COLOR_TEXT_MUTED,
                    false,
                );
                let stop = Rect::new(row.right() - 72, row.y + 8, 60, 25);
                tile(target, stop, hovered(stop), 0xFF542D42);
                text(
                    target,
                    stop.x + 12,
                    stop.y + 5,
                    "Stop",
                    COLOR_TEXT_PRIMARY,
                    false,
                );
            }
        }
        Panel::Notifications => {
            text(target, x, y, "Notifications", COLOR_TEXT_PRIMARY, true);
            let hint = "Backspace dismisses";
            let hint_w = font::text_width(hint, FontWeight::Regular) as i32;
            text(
                target,
                area.right() - 16 - hint_w,
                y,
                hint,
                COLOR_TEXT_MUTED,
                false,
            );
            let mut entries = [crate::kernel::desktop_services::Notification::EMPTY; 5];
            let count = crate::kernel::desktop_services::recent(&mut entries);
            if count == 0 {
                text(
                    target,
                    x,
                    y + 48,
                    if crate::kernel::desktop_services::focus_mode_enabled() {
                        "Routine notifications hidden in Focus Mode"
                    } else {
                        "You're all caught up"
                    },
                    COLOR_TEXT_MUTED,
                    false,
                );
            }
            for (index, note) in entries[..count].iter().enumerate() {
                let row = list_row(area, index, 48);
                tile(target, row, hovered(row), 0xFF261B36);
                clipped_text(
                    target,
                    row.x + 10,
                    row.y + 5,
                    row.w - 20,
                    note.title(),
                    FontWeight::Bold,
                );
                clipped_text(
                    target,
                    row.x + 10,
                    row.y + 22,
                    row.w - 20,
                    note.body(),
                    FontWeight::Regular,
                );
            }
        }
        Panel::Clipboard => {
            text(target, x, y, "Clipboard history", COLOR_TEXT_PRIMARY, true);
            let hint = "Ctrl+Alt+V";
            let hint_w = font::text_width(hint, FontWeight::Regular) as i32;
            text(
                target,
                area.right() - 16 - hint_w,
                y,
                hint,
                COLOR_TEXT_MUTED,
                false,
            );
            let mut count = 0;
            for index in 0..5 {
                let Some(item) = crate::kernel::desktop_services::clipboard_get(index) else {
                    break;
                };
                let row = list_row(area, index, 42);
                tile(target, row, hovered(row), 0xFF261B36);
                clipped_text(
                    target,
                    row.x + 10,
                    row.y + 12,
                    row.w - 20,
                    item.as_str(),
                    FontWeight::Regular,
                );
                count += 1;
            }
            if count == 0 {
                text(
                    target,
                    x,
                    y + 48,
                    "Clipboard history is empty",
                    COLOR_TEXT_MUTED,
                    false,
                );
            }
        }
        Panel::GlobalMenu(idx, _) => {
            let entries = global_menu_entries(idx);
            for (row_idx, (label, shortcut, _)) in entries.iter().enumerate() {
                let row = Rect::new(area.x + 8, area.y + 8 + row_idx as i32 * 34, area.w - 16, 30);
                tile(target, row, hovered(row), 0xFF281C38);
                clipped_text(
                    target,
                    row.x + 10,
                    row.y + 5,
                    row.w.saturating_sub(56) as usize,
                    label,
                    FontWeight::Regular,
                );
                if !shortcut.is_empty() {
                    let sw = font::text_width(shortcut, FontWeight::Regular) as i32;
                    text(
                        target,
                        row.right() - 10 - sw,
                        row.y + 5,
                        shortcut,
                        COLOR_TEXT_MUTED,
                        false,
                    );
                }
            }
        }
        Panel::Power | Panel::PowerBusy | Panel::PowerError(_) => {}
    }
}

/// Full-screen animated shutdown / restart transition overlay.
pub fn render_power_transition(
    target: &mut Surface,
    action: crate::kernel::power::Action,
    step: usize,
    total_steps: usize,
) {
    if !target.is_valid() || total_steps == 0 {
        return;
    }
    let progress = (step + 1).min(total_steps);
    let dim_alpha = 0x44 + (progress * 0x8C / total_steps) as u32;
    let dim_color = (dim_alpha << 24) | 0x05_010B;
    let total = target.height.saturating_mul(target.stride);
    unsafe {
        for i in 0..total {
            let p = target.pixels.add(i);
            *p = super::blend::blend_pixels(dim_color, *p);
        }
    }

    let w = 420usize.min(target.width.saturating_sub(32));
    let h = 188usize.min(target.height.saturating_sub(32));
    let area = Rect::new(
        ((target.width.saturating_sub(w)) / 2) as i32,
        ((target.height.saturating_sub(h)) / 2) as i32,
        w,
        h,
    );
    frost_backdrop(target, area, 20);
    render_rounded_glass_rect(
        target,
        area.x,
        area.y,
        area.w,
        area.h,
        20,
        0xEA1B1028,
        0xC09366DC,
    );

    let (title, subtitle, icon, icon_col) = match action {
        crate::kernel::power::Action::Shutdown => (
            "Shutting down Purple OS...",
            "Syncing filesystems and powering off",
            ShellIcon::Power,
            0xFFFF9C88,
        ),
        crate::kernel::power::Action::Restart => (
            "Restarting Purple OS...",
            "Syncing filesystems and resetting system",
            ShellIcon::Restart,
            0xFF7CF0A8,
        ),
    };

    shell_icon(
        target,
        icon,
        area.x + (area.w as i32 - 28) / 2,
        area.y + 22,
        28,
        icon_col,
    );
    let title_w = font::text_width(title, FontWeight::Bold) as i32;
    text(
        target,
        area.x + (area.w as i32 - title_w) / 2,
        area.y + 62,
        title,
        COLOR_TEXT_PRIMARY,
        true,
    );
    let sub_w = font::text_width(subtitle, FontWeight::Regular) as i32;
    text(
        target,
        area.x + (area.w as i32 - sub_w) / 2,
        area.y + 88,
        subtitle,
        COLOR_TEXT_MUTED,
        false,
    );

    // Rotating 8-dot spinner + smooth progress bar
    const SPINNER: [(i32, i32); 8] = [
        (0, -10),
        (7, -7),
        (10, 0),
        (7, 7),
        (0, 10),
        (-7, 7),
        (-10, 0),
        (-7, -7),
    ];
    let sx = area.x + (area.w as i32) / 2;
    let sy = area.y + 126;
    for (idx, (dx, dy)) in SPINNER.iter().enumerate() {
        let dist = (8 + idx - (step % 8)) % 8;
        let alpha = match dist {
            0 => 0xFF,
            1 => 0xC8,
            2 => 0x90,
            _ => 0x42,
        };
        let dot_col = (alpha << 24) | (icon_col & 0x00FF_FFFF);
        for oy in -2..=2 {
            for ox in -2..=2 {
                if ox * ox + oy * oy <= 4 {
                    let px = sx + dx + ox;
                    let py = sy + dy + oy;
                    if px >= 0 && py >= 0 {
                        target.blend_pixel(px as usize, py as usize, dot_col);
                    }
                }
            }
        }
    }

    let bar_w = w.saturating_sub(64);
    let bar_x = area.x + 32;
    let bar_y = area.bottom() - 28;
    render_rounded_glass_rect(target, bar_x, bar_y, bar_w, 8, 4, 0x702F2344, 0x50A78BFA);
    let fill_w = (bar_w * progress / total_steps).max(8);
    render_rounded_glass_rect(target, bar_x, bar_y, fill_w, 8, 4, icon_col, icon_col);
}

pub(super) fn clipped_text(
    target: &mut Surface,
    x: i32,
    y: i32,
    width: usize,
    label: &str,
    weight: FontWeight,
) {
    if x >= 0 && y >= 0 {
        target.draw_text_styled(
            x as usize,
            y as usize,
            label,
            COLOR_TEXT_PRIMARY,
            0,
            true,
            x as usize + width,
            weight,
        );
    }
}

fn render_page_buttons(target: &mut Surface, area: Rect, page: usize, more: bool, cursor: &Cursor) {
    let [previous, next] = app_pages(area);
    for (button, enabled, label) in [(previous, page > 0, "Previous"), (next, more, "Next")] {
        if enabled {
            tile(
                target,
                button,
                button.contains(cursor.x, cursor.y),
                0xFF261B36,
            );
            text(
                target,
                button.x + 9,
                button.y + 5,
                label,
                COLOR_TEXT_PRIMARY,
                false,
            );
        }
    }
}

fn power_profile_button(area: Rect, index: usize) -> Rect {
    let width = (area.w - 40) / 3;
    Rect::new(
        area.x + 16 + index as i32 * (width as i32 + 4),
        area.y + 72,
        width,
        30,
    )
}

pub fn window_panel(item: DockItem, page: usize, windows: &[Option<Window>]) -> Panel {
    let count = item.windows(windows).count();
    if count == 0 {
        Panel::Closed
    } else {
        Panel::DockWindows(item, page.min((count - 1) / PANEL_ROWS))
    }
}

fn clicked_page(area: Rect, page: usize, more: bool, x: i32, y: i32) -> Option<usize> {
    let [previous, next] = app_pages(area);
    if page > 0 && previous.contains(x, y) {
        Some(page - 1)
    } else if more && next.contains(x, y) {
        Some(page + 1)
    } else {
        None
    }
}

/// A click inside a popup is always consumed, including its background.
pub fn panel_action(
    panel: Panel,
    area: Rect,
    x: i32,
    y: i32,
    windows: &[Option<Window>],
) -> DesktopAction {
    match panel {
        Panel::Applications(mut launcher) => {
            let (entries, more) = launcher.results();
            for (index, entry) in entries.into_iter().enumerate() {
                if let Some(entry) = entry.filter(|_| list_row(area, index, 104).contains(x, y)) {
                    return DesktopAction::LaunchApp(entry);
                }
            }
            if let Some(page) = clicked_page(area, launcher.page, more, x, y) {
                launcher.page = page;
                launcher.selection = 0;
                return DesktopAction::ShowPanel(Panel::Applications(launcher));
            }
        }
        Panel::DockWindows(item, page) => {
            let mut list = item.windows(windows).skip(page * PANEL_ROWS);
            for (index, window) in list.by_ref().take(PANEL_ROWS).enumerate() {
                if list_row(area, index, 47).contains(x, y) {
                    return DesktopAction::FocusWindow(window.id);
                }
            }
            if let Some(page) = clicked_page(area, page, list.next().is_some(), x, y) {
                return DesktopAction::ShowPanel(Panel::DockWindows(item, page));
            }
        }
        Panel::QuickSettings => {
            if let Some(index) =
                (0..QUICK_ITEMS.len()).find(|&i| quick_tile(area, i).contains(x, y))
            {
                let item = QUICK_ITEMS[index].0;
                return DesktopAction::ShowPanel(if item == QuickItem::Power {
                    Panel::Power
                } else {
                    Panel::Detail(item)
                });
            }
        }
        Panel::Detail(item) => {
            if detail_back(area).contains(x, y) {
                return DesktopAction::ShowPanel(Panel::QuickSettings);
            }
            if item == QuickItem::Volume {
                let track = Rect::new(area.x + 16, area.y + 82, area.w - 32, 12);
                if track.contains(x, y) {
                    let volume = ((x - track.x) as usize * 100 / track.w.max(1)).min(100) as u8;
                    crate::drivers::audio::set_volume(volume);
                }
            } else if item == QuickItem::PowerProfile {
                for index in 0..3 {
                    if power_profile_button(area, index).contains(x, y) {
                        return DesktopAction::SetPowerProfile(index as u8);
                    }
                }
            }
        }
        Panel::Overview => {
            for (index, window) in windows
                .iter()
                .flatten()
                .filter(|w| w.is_visible && !w.is_minimized)
                .enumerate()
            {
                if index < PANEL_ROWS && list_row(area, index, 42).contains(x, y) {
                    return DesktopAction::FocusWindow(window.id);
                }
            }
        }
        Panel::Help(state) => {
            if state.page.is_some() {
                if help_back_rect(area).contains(x, y) {
                    return DesktopAction::HelpBack;
                }
            } else {
                for (i, _) in HELP_PAGES.iter().enumerate() {
                    if help_row_rect(area, i).contains(x, y) {
                        return DesktopAction::OpenHelpPage(i as u8);
                    }
                }
            }
        }
        Panel::Debugger(state) => {
            let (tasks, count) = snapshot_tasks();
            for (i, row) in tasks[..count.min(MAX_VISIBLE_TASKS)].iter().enumerate() {
                if task_row_rect(area, i).contains(x, y) {
                    return DesktopAction::DebuggerSelect(row.id);
                }
            }
            if state.selected != 0 {
                let buttons = dbg_button_rects(area);
                if buttons[0].contains(x, y) {
                    return DesktopAction::DebuggerKill(state.selected);
                }
                if buttons[1].contains(x, y) {
                    return DesktopAction::DebuggerSuspend(state.selected);
                }
                if buttons[2].contains(x, y) {
                    return DesktopAction::DebuggerResume(state.selected);
                }
            }
        }
        Panel::TaskManager => {
            let mut tasks = [crate::kernel::task::NativeTaskInfo::EMPTY; 5];
            let count = crate::kernel::task::native_snapshot(&mut tasks);
            for (index, task) in tasks[..count].iter().enumerate() {
                let row = list_row(area, index, 48);
                if !row.contains(x, y) {
                    continue;
                }
                let stop = Rect::new(row.right() - 72, row.y + 8, 60, 25);
                if stop.contains(x, y) {
                    return DesktopAction::StopTask(task.id);
                }
                if let Some(window) = windows.iter().flatten().find(|window| {
                    window.owner == Some(task.id) && window.is_visible && !window.is_minimized
                }) {
                    return DesktopAction::FocusWindow(window.id);
                }
            }
        }
        Panel::Notifications => {
            let mut entries = [crate::kernel::desktop_services::Notification::EMPTY; 5];
            let count = crate::kernel::desktop_services::recent(&mut entries);
            for (index, note) in entries[..count].iter().enumerate() {
                if list_row(area, index, 48).contains(x, y) {
                    crate::kernel::desktop_services::mark_read(note.id);
                }
            }
        }
        Panel::Clipboard => {}
        Panel::GlobalMenu(idx, _) => {
            let entries = global_menu_entries(idx);
            for (row_idx, (_, _, action)) in entries.iter().enumerate() {
                let row = Rect::new(area.x + 8, area.y + 8 + row_idx as i32 * 34, area.w - 16, 30);
                if row.contains(x, y) {
                    return *action;
                }
            }
            return DesktopAction::ShowPanel(Panel::Closed);
        }
        Panel::Power | Panel::PowerError(_) => {
            use crate::kernel::power::Action;
            if power_cancel(area).contains(x, y) {
                return DesktopAction::ShowPanel(Panel::QuickSettings);
            }
            for (button, action) in power_buttons(area)
                .into_iter()
                .zip([Action::Shutdown, Action::Restart])
            {
                if button.contains(x, y) {
                    return DesktopAction::Power(action);
                }
            }
        }
        _ => {}
    }
    DesktopAction::ShowPanel(panel)
}
