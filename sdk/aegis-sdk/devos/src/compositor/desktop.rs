//! Native Purple Desktop UI Shell Subsystem for Aegis64.
//!
//! Provides the refined Purple Bar (top floating panel) and Purple Dock
//! (bottom floating shelf with Looking Glass-inspired floor reflection).
//! Focuses exclusively on the desktop shell bars and visual refinement.

use super::blend::{frost_backdrop, interpolate_color, scale_alpha};
use super::cursor::Cursor;
use super::icons::{shell_icon, ShellIcon};
use super::surface::{Rect, Surface};
use super::window::Window;
use crate::drivers::font::{self, FontWeight, DESKTOP_HEIGHT};
use crate::kernel::app_runtime::{self, AppId};

pub const COLOR_AMETHYST_ACCENT: u32 = 0xFFA855F7; // Primary vibrant amethyst
pub const COLOR_NEON_VIOLET: u32 = 0xFFC084FC; // Highlight / active indicator
pub const COLOR_TEXT_PRIMARY: u32 = 0xFFF8FAFC;
pub const COLOR_TEXT_MUTED: u32 = 0xFF94A3B8;

/// Maximum number of configurable dock pins. Each pin uses one preference
/// entry and the preference store is bounded, so this stays finite.
pub const MAX_DOCK_PINS: usize = 8;
/// Pins shown on first boot. Every one of them can be removed afterwards.
pub const DEFAULT_DOCK_PINS: [&str; 4] = [
    "terminal",
    "purple.files",
    "purple.monitor",
    "purple.settings",
];
pub const DOCK_CAPACITY: usize = MAX_DOCK_PINS + super::MAX_WINDOWS;
const PANEL_ROWS: usize = 5;
const DOCK_MENU_W: usize = 200;
const DOCK_MENU_H: usize = 72;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockItem {
    App(AppId),
    Overflow,
}

impl DockItem {
    pub fn app_id(&self) -> Option<&str> {
        match self {
            Self::App(id) => Some(id.as_str()),
            Self::Overflow => None,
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
            Self::Overflow => (
                "Open Windows",
                super::icons::TablerAppIcon::Code,
                COLOR_NEON_VIOLET,
            ),
            Self::App(_) => app_appearance(self.app_id().unwrap_or("")),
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

    fn push(&mut self, id: AppId, capacity: usize) -> bool {
        if self.len < capacity {
            self.items[self.len] = DockItem::App(id);
            self.len += 1;
            true
        } else {
            false
        }
    }

    pub fn collect(width: usize, windows: &[Option<Window>], pins: &[Option<AppId>]) -> Self {
        let capacity = ((width.saturating_sub(DOCK_PADDING_H * 2 + EDGE_MARGIN * 2)
            + DOCK_ICON_SPACING)
            / (DOCK_ICON_SIZE + DOCK_ICON_SPACING))
            .min(DOCK_CAPACITY);
        let mut dock = Self::EMPTY;
        let mut truncated = false;
        for pin in pins.iter().flatten().copied() {
            if !dock.push(pin, capacity) {
                truncated = true;
            }
        }
        let pinned_len = dock.len;
        for id in windows
            .iter()
            .flatten()
            .filter(|window| window.is_visible)
            .filter_map(|window| window.app_id)
        {
            if dock.items[..dock.len]
                .iter()
                .any(|item| item.app_id() == Some(id.as_str()))
            {
                continue;
            }
            if !dock.push(id, capacity) {
                truncated = true;
            }
        }
        dock.items[pinned_len..dock.len].sort_unstable_by(|a, b| a.app_id().cmp(&b.app_id()));
        if truncated && capacity > 0 {
            dock.items[capacity - 1] = DockItem::Overflow;
        }
        dock.items[dock.len..].fill(DockItem::Overflow);
        dock
    }
}

pub const DOCK_ICON_SIZE: usize = 40;
pub const DOCK_ICON_SPACING: usize = 12;
pub const DOCK_PADDING_H: usize = 18;
pub const DOCK_HEIGHT: usize = 62;
pub const BAR_HEIGHT: usize = 32;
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
/// Vertical extent a dock icon can be lifted above its resting position once
/// Glassy drives the dock.
///
/// Glassy composes the lift from magnification, hover and the launch bounce
/// (`glassy::subengines::dock`). With the shipped configuration this is at
/// most:
/// - magnification at `max_scale = 1.45`: `(1.45 - 1) * DOCK_ICON_SIZE / 2`
///   = 9 px above the icon centre,
/// - hover lift: 8 px,
/// - launch bounce: clamped to one icon extent, `DOCK_ICON_SIZE` = 40 px.
/// The 57 px sum is rounded up to 64 px so spring overshoot stays inside the
/// damage region.
#[allow(dead_code)]
const DOCK_MAX_LIFT: usize = 64;
pub(crate) const EDGE_MARGIN: usize = 20;
pub(crate) const REFLECTION_HEIGHT: usize = 18;
fn bar_rect(width: usize) -> Rect {
    Rect::new(0, 0, width, BAR_HEIGHT)
}

fn logo_rect(_bar: Rect) -> Rect {
    // Matches the left floating brand + workspace island drawn by src/ui/bar.rs.
    Rect::new(12, 10, 260, 34)
}

/// Dynamic integer UI scale percentage based on active display height.
/// Keeps icons, dock, and spacing sharp and proportionate from 720p to 4K.
pub fn ui_scale_pct(height: usize) -> usize {
    if height > 1600 {
        200
    } else if height >= 1200 {
        150
    } else if height >= 900 {
        125
    } else {
        100
    }
}

#[inline]
#[allow(dead_code)]
fn scale_px(base: usize, height: usize) -> usize {
    (base * ui_scale_pct(height) + 50) / 100
}

const RAIL_W: usize = 50;
const RAIL_ICON_SZ: usize = 34;
const RAIL_ICON_STEP: usize = 46;
const RAIL_APPS_TOP: usize = 16;

static ACTIVE_WORKSPACE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

pub fn active_workspace() -> u8 {
    ACTIVE_WORKSPACE.load(core::sync::atomic::Ordering::Acquire)
}

pub fn set_active_workspace(ws: u8) {
    ACTIVE_WORKSPACE.store(ws.min(2), core::sync::atomic::Ordering::Release);
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum SquishMode {
    Idle,
    /// Right-click: compress cleanly while options menu is open, rebound on close.
    RightClickHold,
    /// Left-click: compress sharply for `frames_left`, then spring-reexpand with liquid overshoot.
    LeftClickCompress(u8),
}

#[derive(Copy, Clone)]
struct DockSquish {
    scale_w: i32, // fixed-point * 100 (10000 = 100%)
    scale_h: i32,
    vel_w: i32,
    vel_h: i32,
    mode: SquishMode,
}

impl DockSquish {
    const NEUTRAL: Self = Self {
        scale_w: 10000,
        scale_h: 10000,
        vel_w: 0,
        vel_h: 0,
        mode: SquishMode::Idle,
    };
}

static DOCK_SQUISH: crate::sync::Spinlock<[DockSquish; DOCK_CAPACITY]> =
    crate::sync::Spinlock::new([DockSquish::NEUTRAL; DOCK_CAPACITY]);

/// Left-click: compress sharply into a liquid droplet, then elastically re-expand & overshoot.
pub fn trigger_dock_left_click_pulse(index: usize) {
    if index >= DOCK_CAPACITY {
        return;
    }
    let mut arr = DOCK_SQUISH.lock();
    let s = &mut arr[index];
    s.mode = SquishMode::LeftClickCompress(4);
    s.vel_w = -950;
    s.vel_h = -750;
}

/// Right-click: compress smoothly and hold compressed while the dock options menu is visible.
pub fn trigger_dock_right_click_compress(index: usize) {
    if index >= DOCK_CAPACITY {
        return;
    }
    let mut arr = DOCK_SQUISH.lock();
    for (i, s) in arr.iter_mut().enumerate() {
        if i == index {
            s.mode = SquishMode::RightClickHold;
            s.vel_w = -680;
            s.vel_h = -520;
        } else if s.mode == SquishMode::RightClickHold {
            s.mode = SquishMode::Idle;
        }
    }
}

/// Release any right-click compression so the icon rebounds elastically to 100%.
pub fn release_dock_compress() {
    let mut arr = DOCK_SQUISH.lock();
    for s in arr.iter_mut() {
        if s.mode == SquishMode::RightClickHold {
            s.mode = SquishMode::Idle;
            s.vel_w = 520;
            s.vel_h = 460;
        }
    }
}

/// Advance all dock icon liquid springs by one frame. Returns `true` while any icon is animating.
pub fn step_dock_squish(menu_open: bool) -> bool {
    let mut arr = DOCK_SQUISH.lock();
    let mut active = false;
    for s in arr.iter_mut() {
        if !menu_open && s.mode == SquishMode::RightClickHold {
            s.mode = SquishMode::Idle;
            s.vel_w = 520;
            s.vel_h = 460;
        }
        let (target_w, target_h) = match s.mode {
            SquishMode::RightClickHold => (7600, 8200),
            SquishMode::LeftClickCompress(rem) => {
                if rem > 1 {
                    s.mode = SquishMode::LeftClickCompress(rem - 1);
                    (7100, 7800)
                } else {
                    // Transition from compression to elastic liquid re-expansion overshoot
                    s.mode = SquishMode::Idle;
                    s.vel_w = 1350;
                    s.vel_h = 1150;
                    (10000, 10000)
                }
            }
            SquishMode::Idle => (10000, 10000),
        };

        // Underdamped liquid spring (k=0.34, damping=0.68)
        let force_w = ((target_w - s.scale_w) * 34) / 100;
        let force_h = ((target_h - s.scale_h) * 34) / 100;
        s.vel_w = ((s.vel_w + force_w) * 68) / 100;
        s.vel_h = ((s.vel_h + force_h) * 68) / 100;
        s.scale_w = (s.scale_w + s.vel_w).clamp(6400, 12400);
        s.scale_h = (s.scale_h + s.vel_h).clamp(6800, 12000);

        if s.mode != SquishMode::Idle
            || (s.scale_w - target_w).abs() > 35
            || (s.scale_h - target_h).abs() > 35
            || s.vel_w.abs() > 20
            || s.vel_h.abs() > 20
        {
            active = true;
        } else {
            s.scale_w = target_w;
            s.scale_h = target_h;
            s.vel_w = 0;
            s.vel_h = 0;
        }
    }
    active
}

fn dock_squish_pct(index: usize) -> (i32, i32) {
    if index >= DOCK_CAPACITY {
        return (100, 100);
    }
    let arr = DOCK_SQUISH.lock();
    (arr[index].scale_w / 100, arr[index].scale_h / 100)
}

pub fn dock_rect(width: usize, height: usize, count: usize) -> Option<Rect> {
    let _ = count;
    if width < RAIL_W + 64 || height < BAR_HEIGHT + 240 {
        return None;
    }
    let top = BAR_HEIGHT + 12;
    let rail_h = height.saturating_sub(top + 16);
    Some(Rect::new(12, top as i32, RAIL_W, rail_h))
}

fn dock_icon(dock: Rect, index: usize, lift: u8) -> Rect {
    let x = dock.x + ((dock.w.saturating_sub(RAIL_ICON_SZ)) / 2) as i32 + (lift as i32 / 3);
    let y = dock.y + RAIL_APPS_TOP as i32 + (index * RAIL_ICON_STEP) as i32;
    Rect::new(x, y, RAIL_ICON_SZ, RAIL_ICON_SZ)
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
    let rail = dock_rect(width, height, layout.len).map_or(Rect::new(0, 0, 0, 0), |dock| {
        Rect::new(
            (dock.x - 4).max(0),
            (dock.y - 4).max(0),
            (dock.w + 180).min(width),
            (dock.h + 8).min(height),
        )
    });
    [top, rail]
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
        // Liquid spring-like ease: faster proportional rise, silky exponential settle.
        if *offset < target {
            let delta = (target - *offset).max(1);
            let inc = ((delta as u16 * 3 + 3) / 4).max(step as u16).min(delta as u16) as u8;
            *offset = (*offset).saturating_add(inc).min(target);
        } else if *offset > target {
            let delta = (*offset - target).max(1);
            let dec = ((delta as u16 + 2) / 3).max(step as u16).min(delta as u16) as u8;
            *offset = (*offset).saturating_sub(dec).max(target);
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DesktopAction {
    None,
    PurpleLogoClick,
    TrayClick,
    DockIconClick(DockItem),
    DockTileWindows,
    DockOverview,
    DockAppMenu,
    StopTask(u32),
    FocusWindow(usize),
    ShowPanel(Panel),
    Power(crate::kernel::power::Action),
    SetPowerProfile(u8),
    LaunchApp(crate::kernel::app_runtime::AppId),
    /// Pin an app to the dock (from the launcher).
    PinApp(crate::kernel::app_runtime::AppId),
    /// Remove a dock entry's pin.
    UnpinApp(DockItem),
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
    // Every glass surface in the compositor runs through rust-glass, so the
    // whole UI shares one glass shading and its liquid motion.
    crate::ui::glass::rounded_glass(target, x, y, w, h, radius, fill_color, border_color);
}

/// Inverted alpha-decaying reflection of the dock onto the wallpaper floor (Looking Glass heritage)
#[allow(dead_code)]
fn render_dock_reflection(target: &mut Surface, dock_rect: Rect) {
    if !crate::kernel::preferences::glassy_enabled() {
        return;
    }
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

/// Render the sleek Left Vertical Floating Glass Rail (workspaces + apps + utilities).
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
    let glassy_on = crate::kernel::preferences::glassy_enabled();
    if !minimal && glassy_on {
        super::blend::render_drop_shadow(target, dock, 14);
        frost_backdrop(target, dock, 20);
    }
    let dock_fill = if minimal { 0xF0111117 } else if glassy_on { 0x94151022 } else { 0xEA151022 };
    let dock_border = 0x3CFFFFFF;
    let rail_r = 16usize;
    render_rounded_glass_rect(
        target,
        dock.x,
        dock.y,
        dock.w,
        dock.h,
        rail_r,
        dock_fill,
        dock_border,
    );
    // Top specular glass highlight
    if dock.w > 24 && dock.y + 1 >= 0 && ((dock.y + 1) as usize) < target.height {
        let y = (dock.y + 1) as usize;
        let x0 = (dock.x + 12).max(0) as usize;
        let x1 = (dock.right() - 12).min(target.width as i32).max(0) as usize;
        for px in x0..x1 {
            target.blend_pixel(px, y, 0x26FFFFFF);
        }
    }

    // ── Middle Section: Vertical Pinned & Running App Icons ──
    let icon_radius = 10usize;
    let glyph_size = 20usize;
    for (i, offset) in lift[..layout.len].iter().copied().enumerate() {
        let icon = dock_icon(dock, i, offset);
        if icon.bottom() > dock.bottom() - 124 {
            break;
        }
        let (sw_pct, sh_pct) = dock_squish_pct(i);
        let dw = ((icon.w as i32 * sw_pct) / 100).clamp(22, 44) as usize;
        let dh = ((icon.h as i32 * sh_pct) / 100).clamp(22, 44) as usize;
        let ix = icon.x + (icon.w as i32 - dw as i32) / 2;
        let iy = icon.y + (icon.h as i32 - dh as i32) / 2;
        let deform = ((100 - sw_pct).abs() + (100 - sh_pct).abs()) as u8;
        let rad = ((icon_radius as i32 * sw_pct.min(sh_pct)) / 100).clamp(7, 14) as usize;

        let item = layout.items[i];
        let (_, glyph, accent) = item.appearance();

        if offset != 0 || deform > 2 {
            let glow_alpha = offset.saturating_mul(12).max(deform.saturating_mul(6).min(210));
            let glow = scale_alpha(if deform > 2 { accent } else { COLOR_NEON_VIOLET }, glow_alpha);
            render_rounded_glass_rect(
                target,
                ix - 2,
                iy - 2,
                dw + 4,
                dh + 4,
                rad + 1,
                scale_alpha(glow, 72),
                glow,
            );
        }

        let base = interpolate_color(0xC2171128, accent, 1 + (deform as usize / 18).min(2), 5);
        render_rounded_glass_rect(
            target,
            ix,
            iy,
            dw,
            dh,
            rad,
            base,
            scale_alpha(accent, 115u8.saturating_add(deform.saturating_mul(3))),
        );
        let gsz = ((glyph_size as i32 * sw_pct.min(sh_pct)) / 100).clamp(14, 24) as usize;
        let gx = ix + (dw as i32 - gsz as i32) / 2;
        let gy = iy + (dh as i32 - gsz as i32) / 2;
        super::icons::tabler_app_icon(target, glyph, gx, gy, gsz, accent);

        let mut open = false;
        let mut visible = false;
        let mut focused = false;
        for window in item.windows(windows) {
            open = true;
            visible |= !window.is_minimized;
            focused |= window.is_focused && !window.is_minimized;
        }
        if open {
            let ind_h = if focused { 16 } else if visible { 8 } else { 6 };
            let ind_y = iy + (icon.h as i32 - ind_h as i32) / 2;
            let color = if focused { COLOR_NEON_VIOLET } else { accent };
            render_rounded_glass_rect(
                target,
                dock.x + 2,
                ind_y,
                3,
                ind_h,
                1,
                color,
                0xFFE9D5FF,
            );
        }
    }

    // ── Bottom Section: Divider + 3 Interactive Utility Buttons (Tile, Overview, Apps) ──
    let bot_top = dock.bottom() - 116;
    let mut hovered_util: Option<(Rect, &'static str)> = None;
    if bot_top > dock.y + 180 {
        target.fill_rect(Rect::new(dock.x + 12, bot_top, dock.w - 24, 1), 0x28FFFFFF);
        let cx = dock.x + (dock.w as i32 / 2);
        let btn_rects = [
            (Rect::new(dock.x + 8, bot_top + 9, dock.w - 16, 28), "Tile Windows"),
            (Rect::new(dock.x + 8, bot_top + 41, dock.w - 16, 28), "Overview"),
            (Rect::new(dock.x + 8, bot_top + 73, dock.w - 16, 28), "Applications"),
        ];
        for (idx, (rect, label)) in btn_rects.iter().enumerate() {
            let is_hov = rect.contains(cursor.x, cursor.y);
            if is_hov {
                render_rounded_glass_rect(target, rect.x, rect.y, rect.w, rect.h, 8, 0x38A855F7, 0x70C084FC);
                hovered_util = Some((*rect, *label));
            }
            let col = if is_hov { 0xFFFFFFFF } else { 0xFFB8AED0 };
            match idx {
                0 => {
                    // 1. 2x2 Window Grid -> Tile Windows
                    let gy = bot_top + 16;
                    target.fill_rect(Rect::new(cx - 7, gy, 5, 5), col);
                    target.fill_rect(Rect::new(cx + 2, gy, 5, 5), col);
                    target.fill_rect(Rect::new(cx - 7, gy + 8, 5, 5), col);
                    target.fill_rect(Rect::new(cx + 2, gy + 8, 5, 5), col);
                }
                1 => {
                    // 2. Viewfinder -> Overview / Mission Control
                    let cy = bot_top + 48;
                    render_rounded_glass_rect(target, cx - 7, cy, 14, 14, 4, 0x00000000, col);
                    render_rounded_glass_rect(target, cx - 2, cy + 5, 4, 4, 2, col, col);
                }
                _ => {
                    // 3. Hamburger -> Applications Launcher
                    let my = bot_top + 80;
                    target.fill_rect(Rect::new(cx - 7, my, 14, 2), col);
                    target.fill_rect(Rect::new(cx - 7, my + 5, 14, 2), col);
                    target.fill_rect(Rect::new(cx - 7, my + 10, 14, 2), col);
                }
            }
        }
    }

    if show_tooltip {
        if let Some((urect, label)) = hovered_util {
            let label_width = font::text_width(label, FontWeight::Regular);
            let width = (label_width + 20).min(200);
            let height = DESKTOP_HEIGHT + 8;
            let x = (dock.right() + 10).min(target.width.saturating_sub(width) as i32);
            let y = urect.y + (urect.h as i32 - height as i32) / 2;
            let tip_rect = Rect::new(x, y, width, height);
            frost_backdrop(target, tip_rect, 10);
            render_rounded_glass_rect(target, x, y, width, height, 10, 0xCC161024, 0x48FFFFFF);
            clipped_text(target, x + 10, y + 4, width - 20, label, FontWeight::Regular);
        }
    }

    if !show_tooltip {
        return;
    }
    if let Some(index) = hovered_dock_icon(target.width, target.height, layout, lift, cursor) {
        let icon = dock_icon(dock, index, lift[index]);
        let (label, _, _) = layout.items[index].appearance();
        let label_width = font::text_width(label, FontWeight::Regular);
        let width = (label_width + 20).min(200);
        let height = DESKTOP_HEIGHT + 8;
        let x = (dock.right() + 10).min(target.width.saturating_sub(width) as i32);
        let y = icon.y + (icon.h as i32 - height as i32) / 2;
        let tip_rect = Rect::new(x, y, width, height);
        frost_backdrop(target, tip_rect, 10);
        render_rounded_glass_rect(target, x, y, width, height, 10, 0xCC161024, 0x48FFFFFF);
        clipped_text(
            target,
            x + 10,
            y + 4,
            width - 20,
            label,
            FontWeight::Regular,
        );
    }
}

pub fn render_top_bar(target: &mut Surface, _tick: u64, active_window_id: Option<usize>, active_app: Option<&str>) {
    // The top bar is drawn by the rust-glass UI toolkit (src/ui/bar.rs).
    crate::ui::bar::render(target, active_window_id, active_app, false);
}

pub fn render_desktop_shell(
    target: &mut Surface,
    _tick: u64,
    layout: &Dock,
    lift: &[u8; DOCK_CAPACITY],
    windows: &[Option<Window>],
    cursor: &Cursor,
    active_window_id: Option<usize>,
    active_app: Option<&str>,
    panel: Panel,
) {
    // The top bar is drawn by the rust-glass UI toolkit (src/ui/bar.rs).
    crate::ui::bar::render_with_cursor(target, active_window_id, active_app, matches!(panel, Panel::QuickSettings), cursor.x, cursor.y);
    crate::ui::bar::render_dropdown(target, active_window_id, cursor.x, cursor.y);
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
const STARS: [(u16, u16, u8, u32); 28] = [
    (84, 62, 0, 0xFFE8DDFF),
    (164, 118, 3, 0xFFD0B8FF),
    (242, 48, 7, 0xFFFFFFFF),
    (318, 174, 2, 0xFFB8E6FF),
    (412, 82, 5, 0xFFF3D9FF),
    (496, 134, 9, 0xFFFFFFFF),
    (588, 54, 1, 0xFFD9C2FF),
    (674, 108, 6, 0xFFC8E4FF),
    (768, 66, 4, 0xFFFFFFFF),
    (852, 146, 8, 0xFFEAD4FF),
    (944, 72, 11, 0xFFFFFFFF),
    (1038, 128, 2, 0xFFC5DCFF),
    (1126, 68, 5, 0xFFF0D0FF),
    (1214, 142, 10, 0xFFFFFFFF),
    (92, 310, 4, 0xFFD7C6FF),
    (148, 490, 8, 0xFFFFFFFF),
    (78, 628, 1, 0xFFC6DFFF),
    (188, 684, 6, 0xFFEBD2FF),
    (1112, 340, 3, 0xFFFFFFFF),
    (1188, 464, 7, 0xFFDCC8FF),
    (1142, 592, 9, 0xFFC6E2FF),
    (1224, 664, 2, 0xFFFFFFFF),
    (320, 690, 5, 0xFFE6D4FF),
    (960, 680, 11, 0xFFFFFFFF),
    (54, 198, 7, 0xFFE2C9FF),
    (1232, 240, 4, 0xFFD2E8FF),
    (268, 560, 10, 0xFFFFFFFF),
    (1042, 512, 6, 0xFFF0D4FF),
];

/// Scale a star's reference coordinate to the display, or `None` when it
/// would fall outside the drawable desktop area.
fn star_position(sx: u16, sy: u16, width: usize, height: usize) -> Option<(i32, i32)> {
    let w = width as i32;
    let h = height as i32;
    let px = ((sx as i32) * w) / 1280;
    let py = ((sy as i32) * h) / 800;
    if px < 2 || py < BAR_HEIGHT as i32 + 4 || px + 2 >= w || py + 2 >= h {
        None
    } else {
        Some((px, py))
    }
}

fn stars_enabled() -> bool {
    crate::kernel::preferences::glassy_enabled()
        && !crate::kernel::preferences::desktop_minimal_theme()
        && !crate::kernel::preferences::desktop_light_theme()
}

/// Regions the twinkling starfield can change this frame. The star centers
/// are fixed, so each entry is the center pixel plus its glow arms.
pub fn star_damage(width: usize, height: usize, damage: &mut super::surface::DamageList) {
    if !stars_enabled() {
        return;
    }
    for &(sx, sy, _, _) in &STARS {
        if let Some((px, py)) = star_position(sx, sy, width, height) {
            damage.push(star_rect(px, py));
        }
    }
}

fn star_rect(px: i32, py: i32) -> Rect {
    // Center pixel plus the four glow arms.
    Rect::new(px - 1, py - 1, 3, 3)
}

fn draw_star(
    target: &mut Surface,
    px: i32,
    py: i32,
    phase: u8,
    col: u32,
    anim_tick: u64,
    clip: &[Rect],
) {
    let inside = |x: i32, y: i32| clip.iter().any(|region| region.contains(x, y));
    let mut put = |x: i32, y: i32, color: u32| {
        if inside(x, y) {
            target.blend_pixel(x as usize, y as usize, color);
        }
    };
    let cycle = ((anim_tick as usize / 2 + phase as usize) % 16) as i32;
    let tri = if cycle < 8 { cycle } else { 15 - cycle };
    let alpha = (60 + tri * 26).min(255) as u8;
    put(px, py, scale_alpha(col, alpha));
    if tri >= 5 {
        let arm_a = ((tri - 4) * 52).min(170) as u8;
        let arm = scale_alpha(col, arm_a);
        put(px - 1, py, arm);
        put(px + 1, py, arm);
        put(px, py - 1, arm);
        put(px, py + 1, arm);
    }
}

/// Render the stars that intersect any of `regions`. Used when only part of
/// the desktop was restored from the wallpaper cache, so untouched stars are
/// not blended twice.
pub fn render_live_aurora_stars_region(target: &mut Surface, anim_tick: u64, regions: &[Rect]) {
    if !target.is_valid() || !stars_enabled() {
        return;
    }
    for &(sx, sy, phase, col) in &STARS {
        let Some((px, py)) = star_position(sx, sy, target.width, target.height) else {
            continue;
        };
        let rect = star_rect(px, py);
        if regions.iter().any(|region| rect.intersects(region)) {
            draw_star(target, px, py, phase, col, anim_tick, regions);
        }
    }
}

/// Render a crisp live twinkling starfield over the nebula wallpaper.
pub fn render_live_aurora_stars(target: &mut Surface, anim_tick: u64) {
    let screen = Rect::new(0, 0, target.width, target.height);
    render_live_aurora_stars_region(target, anim_tick, &[screen]);
}

/// Optional compact desktop information card, drawn under windows so it never
/// steals focus or obscures application content.
pub fn render_desktop_widgets(target: &mut Surface) {
    // The card is drawn by the rust-glass UI toolkit (src/ui/card.rs).
    if crate::ui::card::render(target) {
        return;
    }
    if !crate::kernel::preferences::desktop_widgets_enabled()
        || target.width < 240
        || target.height < 150
    {
        return;
    }
    let rect = Rect::new(18, BAR_HEIGHT as i32 + 16, 224, 92);
    frost_backdrop(target, rect, 14);
    let light = crate::kernel::preferences::desktop_light_theme();
    render_rounded_glass_rect(
        target,
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        14,
        if light { 0xDDF7F2FF } else { 0xC9191127 },
        if light { 0x806D51A2 } else { 0x568C67C8 },
    );
    let primary = if light {
        0xFF231A31
    } else {
        COLOR_TEXT_PRIMARY
    };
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
        text(
            target,
            rect.x + 12,
            rect.y + 71,
            gtext,
            COLOR_NEON_VIOLET,
            false,
        );
    }
}

/// Decode pointer input using the geometry shown in the last presented frame.
pub fn hit_test(
    x: i32,
    y: i32,
    width: usize,
    height: usize,
    layout: &Dock,
    lift: &[u8; DOCK_CAPACITY],
) -> DesktopAction {
    let bar = bar_rect(width);
    if logo_rect(bar).contains(x, y) {
        return DesktopAction::PurpleLogoClick;
    }
    if tray_rect(bar).contains(x, y) {
        return DesktopAction::TrayClick;
    }
    if let Some(dock) = dock_rect(width, height, layout.len) {
        for (index, offset) in lift[..layout.len].iter().copied().enumerate() {
            if dock_icon(dock, index, offset).contains(x, y) {
                return DesktopAction::DockIconClick(layout.items[index]);
            }
        }
        let bot_top = dock.bottom() - 116;
        if bot_top > dock.y + 180 {
            if Rect::new(dock.x + 8, bot_top + 9, dock.w - 16, 28).contains(x, y) {
                return DesktopAction::DockTileWindows;
            }
            if Rect::new(dock.x + 8, bot_top + 41, dock.w - 16, 28).contains(x, y) {
                return DesktopAction::DockOverview;
            }
            if Rect::new(dock.x + 8, bot_top + 73, dock.w - 16, 28).contains(x, y) {
                return DesktopAction::DockAppMenu;
            }
        }
    }

    DesktopAction::None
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
    /// Right-click context menu for a dock icon: the item and its anchor rect.
    DockMenu(DockItem, Rect),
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
    let profile = super::app_catalog::profile(id);
    (super::app_catalog::label(id), profile.icon, profile.accent)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Launcher {
    query: [u8; 32],
    len: usize,
    page: usize,
    selection: usize,
    category: u8,
}

fn app_category(id: &str) -> u8 {
    match id {
        "purple.settings" | "purple.monitor" => 1, // System
        "terminal" | "purple.files" => 2,          // Tools
        _ => 0,
    }
}

impl Launcher {
    pub const NEW: Self = Self {
        query: [0; 32],
        len: 0,
        page: 0,
        selection: 0,
        category: 0,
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
            .filter(|id| (self.category == 0 || app_category(id.as_str()) == self.category) && (contains(id.as_str()) || contains(app_appearance(id.as_str()).0)))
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
    // Matches the right floating telemetry + tray island drawn by src/ui/bar.rs.
    Rect::new(bar.right() - 128, 10, 116, 34)
}

static PANEL_ANIM_STEP: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(12);
static PANEL_ANIM_CLOSING: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Frames the panel spring takes to settle after opening.
pub const PANEL_OPEN_STEPS: u8 = 12;
/// Frames the panel takes to slide away after closing.
pub const PANEL_CLOSE_STEPS: u8 = 6;

pub fn set_panel_anim(step: u8, closing: bool) {
    PANEL_ANIM_STEP.store(step, core::sync::atomic::Ordering::Relaxed);
    PANEL_ANIM_CLOSING.store(closing, core::sync::atomic::Ordering::Relaxed);
}

#[inline]
fn panel_glide_offset() -> i32 {
    // Full-liquid underdamped spring: glides in 26 px with crisp 5 px overshoot
    // and elastic settle; closing anticipates slightly then slides away cleanly.
    const OPEN: [i32; 13] = [26, 16, 8, 1, -4, -5, -3, -1, 1, 1, 0, 0, 0];
    const CLOSE: [i32; 7] = [0, -3, 4, 12, 20, 28, 34];
    let step = PANEL_ANIM_STEP.load(core::sync::atomic::Ordering::Relaxed) as usize;
    if PANEL_ANIM_CLOSING.load(core::sync::atomic::Ordering::Relaxed) {
        CLOSE[step.min(CLOSE.len() - 1)]
    } else {
        OPEN[step.min(OPEN.len() - 1)]
    }
}

#[inline]
fn panel_liquid_inset() -> i32 {
    // Subtle liquid compression -> elastic bloom on panel open/close.
    const OPEN: [i32; 13] = [10, 6, 2, -1, -2, -2, -1, 0, 0, 0, 0, 0, 0];
    const CLOSE: [i32; 7] = [0, -1, 2, 5, 8, 11, 14];
    let step = PANEL_ANIM_STEP.load(core::sync::atomic::Ordering::Relaxed) as usize;
    if PANEL_ANIM_CLOSING.load(core::sync::atomic::Ordering::Relaxed) {
        CLOSE[step.min(CLOSE.len() - 1)]
    } else {
        OPEN[step.min(OPEN.len() - 1)]
    }
}

/// Screen area the notification toast can touch while sliding in.
pub fn toast_region(width: usize, height: usize) -> Option<Rect> {
    let w = 376usize.min(width.saturating_sub(32));
    let h = 66usize;
    if w < 180 || height < BAR_HEIGHT + h + 24 {
        return None;
    }
    // The toast slides in from the right edge, so cover the whole travel.
    Some(Rect::new(
        (width.saturating_sub(w + 16)) as i32,
        (BAR_HEIGHT + 12) as i32,
        w + 16,
        h,
    ))
}

pub fn render_toast_overlay(target: &mut Surface, now_ticks: u64) {
    let Some(toast) = crate::kernel::desktop_services::latest_toast(now_ticks) else {
        return;
    };
    let w = 376usize.min(target.width.saturating_sub(32));
    let h = 66usize;
    if w < 180 || target.height < BAR_HEIGHT + h + 24 {
        return;
    }
    let elapsed_ms =
        crate::drivers::pit::ticks_to_millis(now_ticks.saturating_sub(toast.tick)) as i32;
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
    let (accent, badge_fill, badge_border, icon) = match toast.level {
        crate::kernel::desktop_services::NotificationLevel::Warning => (
            0xFFF59E0B,
            0x2CF59E0B,
            0x66F59E0B,
            super::icons::ToastIcon::Warning,
        ),
        crate::kernel::desktop_services::NotificationLevel::Error => (
            0xFFF43F5E,
            0x2CF43F5E,
            0x66F43F5E,
            super::icons::ToastIcon::Error,
        ),
        crate::kernel::desktop_services::NotificationLevel::Success => (
            0xFF34D399,
            0x2C34D399,
            0x6634D399,
            super::icons::ToastIcon::Success,
        ),
        crate::kernel::desktop_services::NotificationLevel::Info => (
            COLOR_AMETHYST_ACCENT,
            0x2CA855F7,
            0x66A855F7,
            super::icons::ToastIcon::Info,
        ),
    };
    super::blend::render_drop_shadow(target, area, 14);
    render_rounded_glass_rect(target, x, y, w, h, 16, 0xC4140E22, 0x42FFFFFF);
    // Frosted tinted icon badge with Lucide (ISC) notification glyph
    let badge_x = x + 13;
    let badge_y = y + 15;
    render_rounded_glass_rect(target, badge_x, badge_y, 36, 36, 11, badge_fill, badge_border);
    super::icons::toast_icon(target, icon, badge_x + 7, badge_y + 7, 22, accent);
    let max_x = (x + w as i32 - 14).max(0) as usize;
    let text_x = (x + 60).max(0) as usize;
    target.draw_text_styled(
        text_x,
        (y + 12).max(0) as usize,
        toast.title(),
        COLOR_TEXT_PRIMARY,
        0,
        true,
        max_x,
        FontWeight::Bold,
    );
    target.draw_text_styled(
        text_x,
        (y + 36).max(0) as usize,
        toast.body(),
        COLOR_TEXT_MUTED,
        0,
        true,
        max_x,
        FontWeight::Regular,
    );
}

/// Screen area the Alt+Tab window strip covers, if it would be shown.
pub fn alt_tab_region(width: usize, height: usize, windows: &[Option<Window>]) -> Option<Rect> {
    let count = windows
        .iter()
        .flatten()
        .filter(|window| window.is_visible)
        .count()
        .min(6);
    if count == 0 {
        return None;
    }
    let card_w = 148usize;
    let card_h = 74usize;
    let gap = 12usize;
    let total_w =
        (count * card_w + count.saturating_sub(1) * gap + 28).min(width.saturating_sub(32));
    let total_h = card_h + 44;
    if height < total_h + 32 || total_w < 160 {
        return None;
    }
    Some(Rect::new(
        ((width - total_w) / 2) as i32,
        ((height - total_h) / 2) as i32,
        total_w,
        total_h,
    ))
}

pub fn render_alt_tab_strip(
    target: &mut Surface,
    windows: &[Option<Window>],
    focused_id: Option<usize>,
) {
    let mut visible_ids = [0usize; 6];
    let mut count = 0usize;
    for w in windows.iter().flatten() {
        if w.is_visible && count < visible_ids.len() {
            visible_ids[count] = w.id;
            count += 1;
        }
    }
    let Some(strip) = alt_tab_region(target.width, target.height, windows) else {
        return;
    };
    let card_w = 148usize;
    let card_h = 74usize;
    let gap = 12usize;
    let total_w = strip.w;
    let sx = strip.x;
    let sy = strip.y;
    super::blend::render_drop_shadow(target, strip, 20);
    if super::motion::blur_enabled() {
        frost_backdrop(target, strip, 20);
    }
    render_rounded_glass_rect(target, sx, sy, total_w, strip.h, 20, 0xC4140D22, 0x44FFFFFF);
    text(
        target,
        sx + 16,
        sy + 10,
        "Window Switcher (Alt+Tab)",
        COLOR_TEXT_MUTED,
        false,
    );
    let mut cx = sx + 14;
    let cy = sy + 32;
    for &wid in &visible_ids[..count] {
        if cx + card_w as i32 > sx + total_w as i32 - 10 {
            break;
        }
        if let Some(win) = windows.iter().flatten().find(|w| w.id == wid) {
            let is_active = Some(wid) == focused_id;
            let fill = if is_active { 0xD8482C73 } else { 0x991C142B };
            let border = if is_active {
                0xCCDFC4FF
            } else {
                0x2EFFFFFF
            };
            render_rounded_glass_rect(target, cx, cy, card_w, card_h, 14, fill, border);
            if is_active {
                render_rounded_glass_rect(
                    target,
                    cx + 16,
                    cy + card_h as i32 - 5,
                    card_w - 32,
                    3,
                    1,
                    COLOR_NEON_VIOLET,
                    COLOR_NEON_VIOLET,
                );
            }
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
            let sub = if win.is_minimized {
                "Minimized"
            } else if is_active {
                "Focused"
            } else {
                "Open"
            };
            text(target, cx + 10, cy + 42, sub, COLOR_TEXT_MUTED, false);
        }
        cx += (card_w + gap) as i32;
    }
}

pub fn panel_region(width: usize, height: usize, panel: Panel) -> Rect {
    let bar = bar_rect(width);
    let glide = panel_glide_offset();
    let y = bar.bottom() + 4 - glide;
    let (w, h) = match panel {
        Panel::Closed => return Rect::new(0, 0, 0, 0),
        Panel::Applications(_) => (744, 444),
        Panel::DockWindows(_, _) => (330, 326),
        Panel::AppError(_) => (376, 88),
        Panel::QuickSettings => (342, 284),
        Panel::Overview => (360, 366),
        Panel::TaskManager => (360, 326),
        Panel::Notifications | Panel::Clipboard => (360, 326),
        Panel::Detail(_) => (376, 200),
        Panel::DockMenu(_, anchor) => {
            let w = DOCK_MENU_W;
            let h = DOCK_MENU_H;
            if width < w + 8 || anchor.w == 0 {
                return Rect::new(0, 0, 0, 0);
            }
            let x = (anchor.x + (anchor.w as i32 - w as i32) / 2)
                .clamp(4, width.saturating_sub(w + 4) as i32);
            let inset = panel_liquid_inset();
            let rw = (w as i32 - inset * 2).max(120) as usize;
            let rh = (h as i32 - inset).max(48) as usize;
            let y = (anchor.y - rh as i32 - 8 + glide).max(bar.bottom() + 4);
            return Rect::new(x + inset, y, rw, rh);
        }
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
        Panel::Applications(_) => {
            let ay = height.saturating_sub(h + 28) as i32 - glide;
            Rect::new(76, ay.max(y + 8), w, h)
        }
        Panel::AppError(_) => Rect::new(76, y + 8, w, h),
        Panel::DockWindows(_, _) => {
            let bottom = DOCK_HEIGHT + REFLECTION_HEIGHT + h + 14;
            if height < y as usize + bottom {
                return Rect::new(0, 0, 0, 0);
            }
            Rect::new(
                ((width - w) / 2) as i32,
                (height - bottom) as i32 + glide,
                w,
                h,
            )
        }
        _ => Rect::new(bar.right() - w as i32 - 4, y, w, h),
    }
}

fn tile(target: &mut Surface, rect: Rect, hover: bool, fill: u32) {
    let high_contrast = crate::kernel::preferences::accessibility_flags().1;
    let glassy = crate::kernel::preferences::glassy_enabled();
    let base_fill = if high_contrast {
        0xF0181024
    } else if hover {
        if glassy { 0xCC4B346E } else { 0xE63D2A59 }
    } else if glassy && (fill >> 24) > 0xC4 {
        (0xBAu32 << 24) | (fill & 0x00FF_FFFF)
    } else {
        fill
    };
    let border = if high_contrast {
        0xFFFFFFFF
    } else if hover {
        0x88D8B8FF
    } else {
        0x34FFFFFF
    };
    render_rounded_glass_rect(target, rect.x, rect.y, rect.w, rect.h, 12, base_fill, border);
    if !high_contrast && rect.w > 24 && rect.y + 1 >= 0 && ((rect.y + 1) as usize) < target.height {
        let sheen = if hover { 0x44FFFFFF } else { 0x1EFFFFFF };
        let x0 = (rect.x + 10).max(0) as usize;
        let x1 = (rect.right() - 10).min(target.width as i32).max(0) as usize;
        let y = (rect.y + 1) as usize;
        for px in x0..x1 {
            target.blend_pixel(px, y, sheen);
        }
    }
}

fn text(target: &mut Surface, x: i32, y: i32, label: &str, color: u32, bold: bool) {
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

fn dock_menu_row(panel: Rect) -> Rect {
    Rect::new(panel.x + 8, panel.y + 32, panel.w - 16, 30)
}

/// Icon rectangle of a dock entry in the last laid-out dock.
pub fn dock_item_rect(
    width: usize,
    height: usize,
    layout: &Dock,
    lift: &[u8; DOCK_CAPACITY],
    item: DockItem,
) -> Option<Rect> {
    let dock = dock_rect(width, height, layout.len)?;
    for (index, offset) in lift[..layout.len].iter().copied().enumerate() {
        if layout.items[index] == item {
            return Some(dock_icon(dock, index, offset));
        }
    }
    None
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

#[allow(dead_code)]
const BRAND_MARK_24: &[u8; 24 * 24 * 4] =
    include_bytes!("../../assets/branding/purple-os-mark-24.rgba");

#[allow(dead_code)]
fn blit_brand_mark(target: &mut Surface, x: i32, y: i32) {
    if let Some((_, _, swell, p_int, _)) = crate::compositor::motion::liquid_press_sample(x - 4, y - 4, 32, 32) {
        let s = (swell / 2).clamp(0, 4);
        let a = (p_int >> 1).min(160);
        render_rounded_glass_rect(target, x - 3 - s, y - 3 - s, 30 + (s as usize) * 2, 30 + (s as usize) * 2, 9, (a << 24) | 0xA855F7, (a << 24) | 0xF0E0FF);
    }
    for sy in 0..24usize {
        let dy = y + sy as i32;
        if dy < 0 || dy as usize >= target.height {
            continue;
        }
        for sx in 0..24usize {
            let dx = x + sx as i32;
            if dx < 0 || dx as usize >= target.width {
                continue;
            }
            let i = (sy * 24 + sx) * 4;
            let a = u32::from(BRAND_MARK_24[i + 3]);
            if a == 0 {
                continue;
            }
            let argb = (a << 24)
                | (u32::from(BRAND_MARK_24[i]) << 16)
                | (u32::from(BRAND_MARK_24[i + 1]) << 8)
                | u32::from(BRAND_MARK_24[i + 2]);
            target.blend_pixel(dx as usize, dy as usize, argb);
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
    let glassy_on = crate::kernel::preferences::glassy_enabled();
    if !saver && glassy_on {
        super::blend::render_drop_shadow(target, area, 16);
        frost_backdrop(target, area, if profile == 2 { 26 } else { 18 });
    }
    render_rounded_glass_rect(
        target,
        area.x,
        area.y,
        area.w,
        area.h,
        20,
        if saver { 0xF51A1126 } else { 0x92161124 },
        0x3EFFFFFF,
    );
    if area.w > 48 && area.y + 1 >= 0 && ((area.y + 1) as usize) < target.height {
        let sy = (area.y + 1) as usize;
        let x0 = (area.x + 20).max(0) as usize;
        let x1 = (area.right() - 20).min(target.width as i32).max(0) as usize;
        for px in x0..x1 {
            target.blend_pixel(px, sy, 0x2AFFFFFF);
        }
    }
    let x = area.x + 16;
    let y = area.y + 14;
    match panel {
        Panel::Closed => {}
        Panel::Applications(launcher) => {
            let pad = 22i32;
            let px = area.x + pad;
            let py = area.y + 18;
            let inner_w = area.w.saturating_sub((pad * 2) as usize);

            // ── Top Universal Search Bar ──
            let search = Rect::new(px, py, inner_w, 40);
            render_rounded_glass_rect(target, search.x, search.y, search.w, search.h, 12, 0x52120C20, 0x3AFFFFFF);
            // Magnifier glyph
            render_rounded_glass_rect(target, search.x + 14, search.y + 13, 11, 11, 5, 0x00000000, COLOR_TEXT_MUTED);
            target.fill_rect(Rect::new(search.x + 24, search.y + 23, 4, 2), COLOR_TEXT_MUTED);
            let query = core::str::from_utf8(&launcher.query[..launcher.len]).unwrap_or("");
            if query.is_empty() {
                text(target, search.x + 38, search.y + 12, "Search apps, files, commands...", COLOR_TEXT_MUTED, false);
            } else {
                clipped_text(target, search.x + 38, search.y + 12, search.w.saturating_sub(110), query, FontWeight::Regular);
            }
            // Right-aligned Ctrl+K keycap badge
            let kbd = "Ctrl+K";
            let kbd_w = font::text_width(kbd, FontWeight::Regular) + 16;
            let kbd_x = search.right() - kbd_w as i32 - 8;
            render_rounded_glass_rect(target, kbd_x, search.y + 9, kbd_w, 22, 6, 0x26FFFFFF, 0x3CFFFFFF);
            text(target, kbd_x + 8, search.y + 12, kbd, 0xFFD4CAE8, false);

            // Horizontal divider under search bar
            target.fill_rect(Rect::new(area.x + 1, py + 52, area.w - 2, 1), 0x22FFFFFF);

            // ── Left Pane: Category Pills + Spacious Rounded Glass App Icon Grid ──
            let body_top = py + 66;
            let div_x = area.x + 448;
            let chip_y = body_top;
            let mut chip_x = px;
            for (cat_idx, label) in [(0u8, "Pinned"), (1u8, "System"), (2u8, "Tools")] {
                let active = launcher.category == cat_idx;
                let weight = if active { FontWeight::Bold } else { FontWeight::Regular };
                let tw = font::text_width(label, weight);
                let pill_w = tw + 26;
                let (bg, border, fg) = if active {
                    (0xCC9333EA, 0xE8E9D5FF, 0xFFFFFFFF)
                } else {
                    (0x20FFFFFF, 0x34FFFFFF, 0xFFD2C8E6)
                };
                render_rounded_glass_rect(target, chip_x, chip_y, pill_w, 26, 13, bg, border);
                text(target, chip_x + 13, chip_y + 5, label, fg, active);
                chip_x += pill_w as i32 + 10;
            }

            let (entries, _more) = launcher.results();
            if entries[0].is_none() {
                let msg = if query.is_empty() { "No installed applications" } else { "No matching applications" };
                text(target, px + 6, chip_y + 46, msg, COLOR_TEXT_MUTED, false);
            }

            // 4-column App Icon Grid
            let grid_top = chip_y + 44;
            let col_w = 104i32;
            let row_h = 104i32;
            for (index, entry) in entries.iter().enumerate() {
                if let Some(entry) = entry {
                    let col = (index % 4) as i32;
                    let row = (index / 4) as i32;
                    let cell = Rect::new(px + col * col_w, grid_top + row * row_h, 96, 94);
                    let is_sel = index == launcher.selection;
                    let is_hov = hovered(cell);
                    let (label, icon, accent) = app_appearance(entry.as_str());

                    let sq_x = cell.x + 18;
                    let sq_y = cell.y + 4;
                    let sq_sz = 60usize;
                    if is_sel || is_hov {
                        render_rounded_glass_rect(
                            target,
                            sq_x - 3,
                            sq_y - 3,
                            sq_sz + 6,
                            sq_sz + 6,
                            18,
                            0x38A855F7,
                            0xC8D8B4FE,
                        );
                    }
                    let icon_bg = interpolate_color(0xCC221938, accent, 1, 5);
                    let icon_border = if is_sel { 0xE0E9D5FF } else { 0x48FFFFFF };
                    render_rounded_glass_rect(target, sq_x, sq_y, sq_sz, sq_sz, 16, icon_bg, icon_border);
                    super::icons::tabler_app_icon(target, icon, sq_x + 14, sq_y + 14, 32, accent);

                    // Centered app label under squircle
                    let short_label = match entry.as_str() {
                        "terminal" => "Terminal",
                        "purple.files" => "Purple Files",
                        "purple.monitor" => "Monitor",
                        "purple.settings" => "Settings",
                        _ => label,
                    };
                    let lw = font::text_width(short_label, FontWeight::Regular) as i32;
                    let lx = cell.x + (cell.w as i32 - lw).max(0) / 2;
                    target.draw_text_styled(
                        lx.max(0) as usize,
                        (sq_y + sq_sz as i32 + 10) as usize,
                        short_label,
                        if is_sel { 0xFFFFFFFF } else { 0xFFE2DAF4 },
                        0,
                        true,
                        cell.right().max(0) as usize,
                        FontWeight::Regular,
                    );
                }
            }

            // ── Vertical Divider ──
            let footer_y = area.bottom() - 54;
            target.fill_rect(Rect::new(div_x, py + 58, 1, (footer_y - (py + 64)).max(1) as usize), 0x22FFFFFF);

            // ── Right Pane: Recent Files + Quick System Actions ──
            let rx = div_x + 18;
            let rw = (area.right() - rx - 18).max(160) as usize;
            text(target, rx, body_top + 2, "Recent Files", COLOR_TEXT_PRIMARY, true);
            let mut real_files: alloc::vec::Vec<alloc::string::String> = alloc::vec::Vec::new();
            let _ = crate::fs::vfs::list_directory("/Users/default", |name, _sz, is_dir| {
                if !is_dir && real_files.len() < 3 {
                    real_files.push(alloc::string::String::from(name));
                }
            });
            if real_files.is_empty() {
                real_files.push(alloc::string::String::from("No files in /Users/default"));
            }
            for (fi, fname) in real_files.iter().enumerate() {
                let fy = body_top + 30 + (fi as i32) * 28;
                // Tiny document glyph
                render_rounded_glass_rect(target, rx, fy + 1, 13, 15, 3, 0x30C084FC, 0x60D8B4FE);
                target.fill_rect(Rect::new(rx + 3, fy + 5, 7, 1), 0xFFE9D5FF);
                target.fill_rect(Rect::new(rx + 3, fy + 9, 5, 1), 0xFFE9D5FF);
                target.draw_text_styled(
                    (rx + 21) as usize,
                    fy as usize,
                    fname.as_str(),
                    0xFFD4CAE8,
                    0,
                    true,
                    (rx + rw as i32) as usize,
                    FontWeight::Regular,
                );
            }

            let qa_top = body_top + 132;
            text(target, rx, qa_top, "Quick System Actions", COLOR_TEXT_PRIMARY, true);
            let btn_w = (rw.saturating_sub(10)) / 2;
            let btn_h = 34usize;
            for (qi, qlabel) in ["Tile Windows", "Cascade", "Focus Mode", "Dark Glass"].iter().enumerate() {
                let bx = rx + ((qi % 2) * (btn_w + 10)) as i32;
                let by = qa_top + 28 + ((qi / 2) * (btn_h + 10)) as i32;
                let brect = Rect::new(bx, by, btn_w, btn_h);
                let bhov = hovered(brect);
                let fill = if bhov { 0x48A855F7 } else { 0x24FFFFFF };
                let border = if bhov { 0xB8D8B4FE } else { 0x34FFFFFF };
                render_rounded_glass_rect(target, bx, by, btn_w, btn_h, 10, fill, border);
                let tw = font::text_width(qlabel, FontWeight::Regular) as i32;
                text(target, bx + (btn_w as i32 - tw).max(6) / 2, by + 9, qlabel, 0xFFEAE2FA, false);
            }

            // ── Bottom Footer: User Avatar + Uptime + Lock / Restart / Power Pills ──
            target.fill_rect(Rect::new(area.x + 1, footer_y, area.w - 2, 1), 0x22FFFFFF);
            let fy_center = footer_y + 12;
            // Circular user avatar badge
            render_rounded_glass_rect(target, px, fy_center, 28, 28, 14, 0xCC7E22CE, 0xE0E9D5FF);
            text(target, px + 9, fy_center + 6, "U", 0xFFFFFFFF, true);

            let up_mins = crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks()) / 60_000;
            let mut up_buf = [0u8; 32];
            let up_str = {
                use core::fmt::Write;
                let mut cur = 0usize;
                struct SliceWriter<'a>(&'a mut [u8], &'a mut usize);
                impl<'a> Write for SliceWriter<'a> {
                    fn write_str(&mut self, s: &str) -> core::fmt::Result {
                        let b = s.as_bytes();
                        let n = b.len().min(self.0.len() - *self.1);
                        self.0[*self.1..*self.1 + n].copy_from_slice(&b[..n]);
                        *self.1 += n;
                        Ok(())
                    }
                }
                let _ = write!(SliceWriter(&mut up_buf, &mut cur), "User  |  Uptime {}m", up_mins);
                core::str::from_utf8(&up_buf[..cur]).unwrap_or("User")
            };
            text(target, px + 38, fy_center + 6, up_str, 0xFFD4CAE8, false);

            // Footer Power Action Pills (Lock, Restart, Power)
            let pill_w = 78usize;
            let pill_h = 30usize;
            let mut fx = area.right() - pad - (pill_w as i32 * 3 + 16);
            for plabel in ["Lock", "Restart", "Power"] {
                let prect = Rect::new(fx, fy_center - 1, pill_w, pill_h);
                let phov = hovered(prect);
                let fill = if phov { 0x52A855F7 } else { 0x24FFFFFF };
                let border = if phov { 0xC8D8B4FE } else { 0x38FFFFFF };
                render_rounded_glass_rect(target, prect.x, prect.y, prect.w, prect.h, 10, fill, border);
                let tw = font::text_width(plabel, FontWeight::Regular) as i32;
                text(target, prect.x + (prect.w as i32 - tw) / 2, prect.y + 7, plabel, 0xFFF2ECFC, false);
                fx += pill_w as i32 + 8;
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
            // Total lookup: QuickItem::Resources is a valid detail page but
            // is not one of the Quick Settings tiles, so it has no entry in
            // QUICK_ITEMS. Never unwrap here.
            let (_, title, icon, _, accent) = QUICK_ITEMS
                .iter()
                .copied()
                .find(|entry| entry.0 == item)
                .unwrap_or_else(|| match item {
                    QuickItem::Resources => (
                        QuickItem::Resources,
                        "Resources",
                        ShellIcon::Resources,
                        "System",
                        0xFFCBB0FF,
                    ),
                    _ => (item, "Details", ShellIcon::Settings, "", 0xFFCBB0FF),
                });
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
                    text(
                        target,
                        x,
                        y + 34,
                        if crate::kernel::cpu_power::available() {
                            "CPU energy/performance policy"
                        } else {
                            "CPU power policy unavailable"
                        },
                        COLOR_TEXT_MUTED,
                        false,
                    );
                    let labels = ["Saver", "Balanced", "Performance"];
                    for (index, label) in labels.iter().enumerate() {
                        let button = power_profile_button(area, index);
                        let active = crate::kernel::preferences::power_profile() as usize == index;
                        tile(
                            target,
                            button,
                            hovered(button),
                            if active { accent } else { 0xFF312342 },
                        );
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
            text(target, x, y, "Workspaces & Overview", COLOR_TEXT_PRIMARY, true);
            let cur_ws = active_workspace();
            let pill_w = (area.w.saturating_sub(48)) / 3;
            for (ws_idx, label) in [(0u8, "Workspace 1"), (1u8, "Workspace 2"), (2u8, "Workspace 3")] {
                let px = area.x + 16 + (ws_idx as i32) * (pill_w as i32 + 8);
                let py = area.y + 42;
                let pill = Rect::new(px, py, pill_w, 30);
                let active = ws_idx == cur_ws;
                let (bg, border, fg) = if active {
                    (0xDD9333EA, 0xE8E9D5FF, 0xFFFFFFFF)
                } else if hovered(pill) {
                    (0x40A855F7, 0x80C084FC, 0xFFFFFFFF)
                } else {
                    (0x28261B36, 0x40FFFFFF, 0xFFC8BEE0)
                };
                render_rounded_glass_rect(target, pill.x, pill.y, pill.w, pill.h, 8, bg, border);
                let tw = font::text_width(label, FontWeight::Regular) as i32;
                text(target, pill.x + ((pill.w as i32 - tw) / 2).max(4), pill.y + 7, label, fg, active);
            }
            let mut row = 0;
            for window in windows
                .iter()
                .flatten()
                .filter(|w| w.is_visible && !w.is_minimized)
            {
                if row == PANEL_ROWS {
                    break;
                }
                let item = list_row(area, row, 82);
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
        Panel::DockMenu(item, _) => {
            clipped_text(
                target,
                x,
                y,
                area.w - 32,
                item.appearance().0,
                FontWeight::Bold,
            );
            let row = dock_menu_row(area);
            tile(target, row, hovered(row), 0xFF261B36);
            text(
                target,
                row.x + 10,
                row.y + 5,
                "Remove from Dock",
                COLOR_TEXT_PRIMARY,
                false,
            );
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
        target, area.x, area.y, area.w, area.h, 20, 0xEA1B1028, 0xC09366DC,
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
        crate::kernel::power::Action::Suspend => (
            "Suspending Purple OS...",
            "Syncing filesystems and entering low-power state",
            ShellIcon::Power,
            0xFFC084FC,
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

fn clipped_text(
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
    secondary: bool,
) -> DesktopAction {
    match panel {
        Panel::Applications(mut launcher) => {
            let pad = 22i32;
            let px = area.x + pad;
            let chip_y = area.y + 84;
            let mut chip_x = px;
            for (cat_idx, label) in [(0u8, "Pinned"), (1u8, "System"), (2u8, "Tools")] {
                let weight = if launcher.category == cat_idx { FontWeight::Bold } else { FontWeight::Regular };
                let pill_w = font::text_width(label, weight) + 26;
                if Rect::new(chip_x, chip_y, pill_w, 26).contains(x, y) {
                    launcher.category = cat_idx;
                    launcher.page = 0;
                    launcher.selection = 0;
                    return DesktopAction::ShowPanel(Panel::Applications(launcher));
                }
                chip_x += pill_w as i32 + 10;
            }
            let (entries, _more) = launcher.results();
            let grid_top = chip_y + 44;
            for (index, entry) in entries.into_iter().enumerate() {
                let col = (index % 4) as i32;
                let row = (index / 4) as i32;
                let cell = Rect::new(px + col * 104, grid_top + row * 104, 96, 94);
                if let Some(entry) = entry.filter(|_| cell.contains(x, y)) {
                    return if secondary {
                        DesktopAction::PinApp(entry)
                    } else {
                        DesktopAction::LaunchApp(entry)
                    };
                }
            }
            // Footer Lock / Restart / Power pills perform distinct actions
            let footer_y = area.bottom() - 54;
            let pill_w = 78usize;
            let fx = area.right() - pad - (pill_w as i32 * 3 + 16);
            let lock_rect = Rect::new(fx, footer_y + 10, pill_w, 32);
            let restart_rect = Rect::new(fx + (pill_w as i32 + 8), footer_y + 10, pill_w, 32);
            let power_rect = Rect::new(fx + (pill_w as i32 + 8) * 2, footer_y + 10, pill_w, 32);
            if lock_rect.contains(x, y) {
                return DesktopAction::Power(crate::kernel::power::Action::Suspend);
            }
            if restart_rect.contains(x, y) {
                return DesktopAction::Power(crate::kernel::power::Action::Restart);
            }
            if power_rect.contains(x, y) {
                return DesktopAction::Power(crate::kernel::power::Action::Shutdown);
            }
        }
        Panel::DockMenu(item, _) => {
            if dock_menu_row(area).contains(x, y) {
                return DesktopAction::UnpinApp(item);
            }
            return DesktopAction::ShowPanel(Panel::Closed);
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
                let track = Rect::new(area.x + 16, area.y + 82, area.w - 32, 8);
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
            let pill_w = (area.w.saturating_sub(48)) / 3;
            for ws_idx in 0u8..3 {
                let px = area.x + 16 + (ws_idx as i32) * (pill_w as i32 + 8);
                let pill = Rect::new(px, area.y + 42, pill_w, 30);
                if pill.contains(x, y) {
                    set_active_workspace(ws_idx);
                    let msg = match ws_idx {
                        0 => "Active workspace: Workspace 1",
                        1 => "Active workspace: Workspace 2",
                        _ => "Active workspace: Workspace 3",
                    };
                    let _ = crate::kernel::desktop_services::notify(
                        "Workspace switched",
                        msg,
                        crate::kernel::desktop_services::NotificationLevel::Info,
                    );
                    return DesktopAction::ShowPanel(Panel::Overview);
                }
            }
            for (index, window) in windows
                .iter()
                .flatten()
                .filter(|w| w.is_visible && !w.is_minimized)
                .enumerate()
            {
                if index < PANEL_ROWS && list_row(area, index, 82).contains(x, y) {
                    return DesktopAction::FocusWindow(window.id);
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

/// Render a frosted liquid-glass snap-zone preview while dragging a window
/// near a screen edge or corner.
pub fn render_snap_preview(target: &mut Surface, zone: Rect, tick: u64) {
    if zone.w < 24 || zone.h < 24 {
        return;
    }
    let inset = Rect::new(zone.x + 6, zone.y + 6, zone.w - 12, zone.h - 12);
    frost_backdrop(target, inset, 14);
    let accent = crate::kernel::preferences::desktop_accent();
    let fill = super::blend::scale_alpha(accent, 42);
    let rim = super::blend::scale_alpha(
        super::blend::interpolate_color(accent, 0xFFFFFFFF, 1, 2),
        195,
    );
    render_rounded_glass_rect(target, inset.x, inset.y, inset.w, inset.h, 14, fill, rim);

    // Traveling liquid specular highlight along the top edge of the snap preview.
    if inset.w > 48 {
        let span = inset.w - 32;
        let phase = ((tick.wrapping_mul(5)) as usize) % span.max(1);
        let shimmer_w = 48usize.min(inset.w.saturating_sub(phase + 16));
        if shimmer_w > 4 {
            target.fill_rect(
                Rect::new(inset.x + 16 + phase as i32, inset.y + 1, shimmer_w, 2),
                0x88FFFFFF,
            );
        }
    }
}

/// Render an interactive frosted liquid-glass Open/Save File Picker modal
/// with category filter pills (`All`, `Documents`, `Images`, `Files`).
pub fn render_file_picker_modal(
    target: &mut Surface,
    title: &str,
    dir_path: &str,
    filter_idx: usize,
    entries: &[&str],
    selected: usize,
) {
    let mw = 520usize.min(target.width.saturating_sub(40));
    let mh = 360usize.min(target.height.saturating_sub(80));
    let mx = ((target.width - mw) / 2) as i32;
    let my = ((target.height - mh) / 2) as i32;
    let rect = Rect::new(mx, my, mw, mh);

    if crate::kernel::preferences::glassy_enabled() {
        crate::compositor::blend::render_drop_shadow(target, rect, 18);
        crate::compositor::blend::frost_backdrop(target, rect, 20);
    }
    crate::ui::glass::rounded_glass(target, mx, my, mw, mh, 14, 0xCC161026, 0x48E9D5FF);

    target.draw_text_styled(
        (mx + 18) as usize,
        (my + 14) as usize,
        title,
        0xFFF8FAFC,
        0,
        true,
        (mx + mw as i32 - 18) as usize,
        FontWeight::Bold,
    );
    target.draw_text_styled(
        (mx + 18) as usize,
        (my + 36) as usize,
        dir_path,
        0xFFB5AACB,
        0,
        true,
        (mx + mw as i32 - 18) as usize,
        FontWeight::Regular,
    );

    let filters = ["All", "Documents", "Images", "Files"];
    let mut fx = mx + 18;
    for (i, label) in filters.iter().enumerate() {
        let fw = 76usize;
        let fill = if i == filter_idx { 0x88A855F7 } else { 0x331E1434 };
        crate::ui::glass::rounded_glass(target, fx, my + 60, fw, 24, 8, fill, 0x40FFFFFF);
        target.draw_text_styled(
            (fx + 10) as usize,
            (my + 64) as usize,
            label,
            0xFFF8FAFC,
            0,
            true,
            (fx + fw as i32 - 4) as usize,
            FontWeight::Regular,
        );
        fx += fw as i32 + 8;
    }

    for (i, name) in entries.iter().take(8).enumerate() {
        let ry = my + 96 + (i as i32) * 28;
        if i == selected {
            crate::ui::glass::rounded_glass(target, mx + 14, ry, mw - 28, 24, 7, 0x58A855F7, 0x66E9D5FF);
        }
        target.draw_text_styled(
            (mx + 24) as usize,
            (ry + 4) as usize,
            name,
            0xFFF4F1FA,
            0,
            true,
            (mx + mw as i32 - 20) as usize,
            FontWeight::Regular,
        );
    }
}

/// Render the frosted OS Clipboard Manager panel (`Super+V`) with separate tabs
/// for `Text`, `Files`, `Documents`, and `Images`.
pub fn render_clipboard_manager_panel(target: &mut Surface, active_tab: usize) {
    use crate::kernel::desktop_services::{clipboard_get_typed, clipboard_kinds_mask, ClipboardKind};
    let pw = 472usize.min(target.width.saturating_sub(32));
    let ph = 280usize.min(target.height.saturating_sub(80));
    let px = (target.width.saturating_sub(pw + 16)) as i32;
    let py = (BAR_HEIGHT + 12) as i32;
    let rect = Rect::new(px, py, pw, ph);

    if crate::kernel::preferences::glassy_enabled() {
        crate::compositor::blend::render_drop_shadow(target, rect, 16);
        crate::compositor::blend::frost_backdrop(target, rect, 20);
    }
    crate::ui::glass::rounded_glass(target, px, py, pw, ph, 14, 0xCC161026, 0x48E9D5FF);

    target.draw_text_styled(
        (px + 16) as usize,
        (py + 12) as usize,
        "Clipboard Manager",
        0xFFF8FAFC,
        0,
        true,
        (px + pw as i32 - 16) as usize,
        FontWeight::Bold,
    );

    let (mask, _latest) = clipboard_kinds_mask();
    let tabs = [
        ("Text", ClipboardKind::Text),
        ("Files", ClipboardKind::File),
        ("Docs", ClipboardKind::Document),
        ("Images", ClipboardKind::Image),
        ("Media", ClipboardKind::Media),
    ];
    let mut tx = px + 16;
    for (i, (label, _)) in tabs.iter().enumerate() {
        let tw = 80usize;
        let selected = i == (active_tab % 5);
        let has_data = (mask & (1 << i)) != 0;
        let fill = if selected {
            0x88A855F7
        } else if has_data {
            0x443B2264
        } else {
            0x281E1434
        };
        crate::ui::glass::rounded_glass(target, tx, py + 40, tw, 24, 8, fill, 0x42FFFFFF);
        target.draw_text_styled(
            (tx + 12) as usize,
            (py + 44) as usize,
            label,
            0xFFF8FAFC,
            0,
            true,
            (tx + tw as i32 - 6) as usize,
            FontWeight::Regular,
        );
        tx += tw as i32 + 8;
    }

    let kind = tabs[active_tab % 5].1;
    let (_k, data) = clipboard_get_typed(Some(kind));
    let preview = if data.is_empty() {
        "(Empty)"
    } else if let Ok(s) = core::str::from_utf8(&data) {
        s
    } else {
        "[Binary Image / Media Payload]"
    };
    crate::ui::glass::rounded_glass(target, px + 16, py + 76, pw - 32, ph - 96, 10, 0x66100A1C, 0x30FFFFFF);
    target.draw_text_styled(
        (px + 26) as usize,
        (py + 88) as usize,
        preview,
        0xFFE9D5FF,
        0,
        true,
        (px + pw as i32 - 26) as usize,
        FontWeight::Regular,
    );
}


/// Compute the centered geometry and button rects `(allow_once, always_allow, deny)`
/// for the interactive VoidGate firewall prompt modal.
fn voidgate_prompt_layout(screen_w: usize, screen_h: usize) -> (Rect, Rect, Rect, Rect) {
    let mw = 460usize.min(screen_w.saturating_sub(32));
    let mh = 204usize.min(screen_h.saturating_sub(64));
    let mx = ((screen_w.saturating_sub(mw)) / 2) as i32;
    let my = ((screen_h.saturating_sub(mh)) / 2) as i32;
    let modal = Rect::new(mx, my, mw, mh);
    let bw = ((mw.saturating_sub(56)) / 3).max(96);
    let bh = 32usize;
    let by = my + mh as i32 - bh as i32 - 16;
    let b1 = Rect::new(mx + 18, by, bw, bh);
    let b2 = Rect::new(mx + 28 + bw as i32, by, bw, bh);
    let b3 = Rect::new(mx + 38 + (bw * 2) as i32, by, bw, bh);
    (modal, b1, b2, b3)
}

/// Render the frosted liquid-glass VoidGate firewall prompt modal when an
/// outbound connection triggers `VERDICT_PROMPT`.
pub fn render_voidgate_prompt_modal(target: &mut Surface, mouse_x: i32, mouse_y: i32) {
    let Some(prompt) = crate::net::voidgate_builtin::pending_prompt() else {
        return;
    };
    let (rect, b_once, b_always, b_deny) = voidgate_prompt_layout(target.width, target.height);

    if crate::kernel::preferences::glassy_enabled() {
        crate::compositor::blend::render_drop_shadow(target, rect, 20);
        crate::compositor::blend::frost_backdrop(target, rect, 22);
    }
    crate::ui::glass::rounded_glass(
        target,
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        14,
        0xD8150F24,
        0x66C084FC,
    );

    // Shield accent pill
    crate::ui::glass::rounded_glass(
        target,
        rect.x + 18,
        rect.y + 16,
        92,
        22,
        10,
        0x78A855F7,
        0x66E9D5FF,
    );
    target.draw_text_styled(
        (rect.x + 28) as usize,
        (rect.y + 20) as usize,
        "VOIDGATE",
        0xFFF8FAFC,
        0,
        true,
        (rect.x + 106) as usize,
        FontWeight::Bold,
    );

    target.draw_text_styled(
        (rect.x + 120) as usize,
        (rect.y + 19) as usize,
        "Connection Request",
        0xFFF8FAFC,
        0,
        true,
        (rect.x + rect.w as i32 - 18) as usize,
        FontWeight::Bold,
    );

    let app_line = alloc::format!("Application: {}", prompt.app_name);
    let proto_name = match prompt.proto {
        6 => "TCP",
        17 => "UDP",
        1 => "ICMP",
        _ => "IP",
    };
    let dst_line = alloc::format!(
        "Destination: {}.{}.{}.{}:{} ({})",
        prompt.dst_ip[0],
        prompt.dst_ip[1],
        prompt.dst_ip[2],
        prompt.dst_ip[3],
        prompt.dst_port,
        proto_name
    );

    target.draw_text_styled(
        (rect.x + 20) as usize,
        (rect.y + 56) as usize,
        &app_line,
        0xFFF4F1FA,
        0,
        true,
        (rect.x + rect.w as i32 - 20) as usize,
        FontWeight::Regular,
    );
    target.draw_text_styled(
        (rect.x + 20) as usize,
        (rect.y + 82) as usize,
        &dst_line,
        0xFFC4B5FD,
        0,
        true,
        (rect.x + rect.w as i32 - 20) as usize,
        FontWeight::Regular,
    );
    target.draw_text_styled(
        (rect.x + 20) as usize,
        (rect.y + 110) as usize,
        "Choose whether to allow this connection or block the app.",
        0xFFA79BBF,
        0,
        true,
        (rect.x + rect.w as i32 - 20) as usize,
        FontWeight::Regular,
    );

    let buttons = [
        (b_once, "Allow Once", 0x663B82F6, 0x9960A5FA),
        (b_always, "Always Allow", 0x7822C55E, 0xAA4ADE80),
        (b_deny, "Deny", 0x78EF4444, 0xAAF87171),
    ];
    for (btn, label, base_fill, hover_fill) in buttons {
        let hovered = btn.contains(mouse_x, mouse_y);
        let fill = if hovered { hover_fill } else { base_fill };
        crate::ui::glass::rounded_glass(
            target,
            btn.x,
            btn.y,
            btn.w,
            btn.h,
            9,
            fill,
            0x55FFFFFF,
        );
        target.draw_text_styled(
            (btn.x + 12) as usize,
            (btn.y + 8) as usize,
            label,
            0xFFF8FAFC,
            0,
            true,
            (btn.x + btn.w as i32 - 8) as usize,
            FontWeight::Bold,
        );
    }
}

/// Handle a left mouse click on the active VoidGate firewall prompt modal.
/// Returns `true` if a prompt was active and the click was consumed.
pub fn handle_voidgate_prompt_click(x: i32, y: i32, screen_w: usize, screen_h: usize) -> bool {
    let Some(prompt) = crate::net::voidgate_builtin::pending_prompt() else {
        return false;
    };
    let (modal, b_once, b_always, b_deny) = voidgate_prompt_layout(screen_w, screen_h);
    if b_once.contains(x, y) {
        crate::net::voidgate_builtin::resolve_prompt(prompt.id, true, false);
        return true;
    }
    if b_always.contains(x, y) {
        crate::net::voidgate_builtin::resolve_prompt(prompt.id, true, true);
        return true;
    }
    if b_deny.contains(x, y) {
        crate::net::voidgate_builtin::resolve_prompt(prompt.id, false, true);
        return true;
    }
    modal.contains(x, y)
}
