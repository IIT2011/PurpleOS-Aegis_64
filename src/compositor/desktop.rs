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
const DOCK_MAX_LIFT: usize = 64;
pub(crate) const EDGE_MARGIN: usize = 20;
pub(crate) const REFLECTION_HEIGHT: usize = 18;
fn bar_rect(width: usize) -> Rect {
    Rect::new(0, 0, width, BAR_HEIGHT)
}

fn logo_rect(_bar: Rect) -> Rect {
    // The brand mark is drawn at x = 8..30, y = 3..25 by the bar renderer.
    Rect::new(0, 0, 36, BAR_HEIGHT)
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
fn scale_px(base: usize, height: usize) -> usize {
    (base * ui_scale_pct(height) + 50) / 100
}

pub fn dock_rect(width: usize, height: usize, count: usize) -> Option<Rect> {
    if count == 0 {
        return None;
    }
    let icon_sz = scale_px(DOCK_ICON_SIZE, height);
    let icon_sp = scale_px(DOCK_ICON_SPACING, height);
    let pad_h = scale_px(DOCK_PADDING_H, height);
    let dock_h = scale_px(DOCK_HEIGHT, height);
    let refl_h = scale_px(REFLECTION_HEIGHT, height);
    let dock_width = pad_h * 2 + count * icon_sz + (count - 1) * icon_sp;
    if width < dock_width + EDGE_MARGIN * 2
        || height < BAR_HEIGHT + dock_h + refl_h + EDGE_MARGIN * 2
    {
        return None;
    }
    Some(Rect::new(
        ((width - dock_width) / 2) as i32,
        (height - dock_h - refl_h) as i32,
        dock_width,
        dock_h,
    ))
}

fn dock_icon(dock: Rect, index: usize, lift: u8) -> Rect {
    let icon_sz = (dock.h * DOCK_ICON_SIZE + DOCK_HEIGHT / 2) / DOCK_HEIGHT;
    let pad_h = (dock.h * DOCK_PADDING_H + DOCK_HEIGHT / 2) / DOCK_HEIGHT;
    let icon_sp = (dock.h * DOCK_ICON_SPACING + DOCK_HEIGHT / 2) / DOCK_HEIGHT;
    let x = pad_h + index * (icon_sz + icon_sp);
    let y = (dock.h.saturating_sub(icon_sz)) / 2;
    Rect::new(
        dock.x + x as i32,
        dock.y + y as i32 - lift as i32,
        icon_sz,
        icon_sz,
    )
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
        let above = DESKTOP_HEIGHT + DOCK_MAX_LIFT + 12;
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
    let glassy_on = crate::kernel::preferences::glassy_enabled();
    if !minimal && glassy_on {
        super::blend::render_drop_shadow(target, dock, 18);
        frost_backdrop(target, dock, 22);
    }
    let (dock_fill, dock_border) = if light {
        (0xEAF5F0FC, 0x806D51A2)
    } else if minimal {
        (0xF0111117, 0x685A36A8)
    } else {
        // Glassy owns the dock chrome material now; the literal remains only
        // as the pre-engine fallback for the very first frames.
        crate::compositor::glassy_bridge::dock_chrome().unwrap_or((0x6E160E28, 0xB8D8B8FF))
    };
    let dock_radius = scale_px(22, target.height);
    let icon_radius = scale_px(11, target.height);
    let glyph_size = scale_px(24, target.height);
    render_rounded_glass_rect(
        target,
        dock.x,
        dock.y,
        dock.w,
        dock.h,
        dock_radius,
        dock_fill,
        dock_border,
    );
    if !minimal && dock.w > 48 {
        // Pre-blended luminous glass highlight (Surface::fill_rect overwrites pixels).
        target.fill_rect(
            Rect::new(dock.x + dock_radius as i32, dock.y + 1, dock.w - dock_radius * 2, 1),
            if light { 0xFFFFFFFF } else { 0xFF9A7ED0 },
        );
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
                icon_radius + 1,
                scale_alpha(glow, 64),
                glow,
            );
        }

        let item = layout.items[i];
        let (_, glyph, accent) = item.appearance();
        let base = interpolate_color(0xC8140E26, accent, 1, 4);
        render_rounded_glass_rect(
            target,
            ix,
            iy,
            icon.w,
            icon.h,
            icon_radius,
            base,
            scale_alpha(accent, 120),
        );
        let inset = (icon.w as i32 - glyph_size as i32) / 2;
        super::icons::tabler_app_icon(target, glyph, ix + inset, iy + inset, glyph_size, accent);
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

pub fn render_top_bar(target: &mut Surface, _tick: u64, active_app: Option<&str>) {
    // The top bar is drawn by the rust-glass UI toolkit (src/ui/bar.rs).
    crate::ui::bar::render(target, active_app, false);
}

pub fn render_desktop_shell(
    target: &mut Surface,
    _tick: u64,
    layout: &Dock,
    lift: &[u8; DOCK_CAPACITY],
    windows: &[Option<Window>],
    cursor: &Cursor,
    active_app: Option<&str>,
    panel: Panel,
) {
    // The top bar is drawn by the rust-glass UI toolkit (src/ui/bar.rs).
    crate::ui::bar::render(target, active_app, matches!(panel, Panel::QuickSettings));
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
    // Matches the Wi-Fi / volume / gear chip cluster drawn by the top bar,
    // without covering the clock chip to its left.
    Rect::new(bar.right() - 90, 0, 90, BAR_HEIGHT)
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
    // A damped spring sampled at frame rate: the panel starts 14 px below
    // its place, overshoots a pixel past it, and settles. Closing is a
    // short accelerating slide away.
    const OPEN: [i32; 13] = [14, 10, 6, 3, 1, 0, -1, -1, 0, 0, 0, 0, 0];
    const CLOSE: [i32; 7] = [0, 2, 5, 8, 12, 16, 20];
    let step = PANEL_ANIM_STEP.load(core::sync::atomic::Ordering::Relaxed) as usize;
    if PANEL_ANIM_CLOSING.load(core::sync::atomic::Ordering::Relaxed) {
        CLOSE[step.min(CLOSE.len() - 1)]
    } else {
        OPEN[step.min(OPEN.len() - 1)]
    }
}

/// Screen area the notification toast can touch while sliding in.
pub fn toast_region(width: usize, height: usize) -> Option<Rect> {
    let w = 312usize.min(width.saturating_sub(32));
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
    let w = 312usize.min(target.width.saturating_sub(32));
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
    let accent = match toast.level {
        crate::kernel::desktop_services::NotificationLevel::Warning => 0xFFF59E0B,
        crate::kernel::desktop_services::NotificationLevel::Error => 0xFFF43F5E,
        crate::kernel::desktop_services::NotificationLevel::Success => 0xFF34D399,
        crate::kernel::desktop_services::NotificationLevel::Info => COLOR_AMETHYST_ACCENT,
    };
    render_rounded_glass_rect(target, x, y, w, h, 14, 0xDB19102A, accent);
    text(
        target,
        x + 14,
        y + 12,
        toast.title(),
        COLOR_TEXT_PRIMARY,
        true,
    );
    text(
        target,
        x + 14,
        y + 36,
        toast.body(),
        COLOR_TEXT_MUTED,
        false,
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
    if super::motion::blur_enabled() {
        frost_backdrop(target, strip, 18);
    }
    render_rounded_glass_rect(target, sx, sy, total_w, strip.h, 18, 0xDF180E29, 0xB89B6CFF);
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
            let fill = if is_active { 0xFF39235C } else { 0xCC221636 };
            let border = if is_active {
                COLOR_NEON_VIOLET
            } else {
                0x667C5AA8
            };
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
        Panel::Applications(launcher) => {
            let rows = launcher.results().0.iter().flatten().count().max(1);
            (420, 174 + 54 * rows)
        }
        Panel::DockWindows(_, _) => (330, 326),
        Panel::AppError(_) => (376, 88),
        Panel::QuickSettings => (342, 284),
        Panel::Overview => (360, 326),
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
            let y = (anchor.y - h as i32 - 8 + glide).max(bar.bottom() + 4);
            return Rect::new(x, y, w, h);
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
        Panel::Applications(_) | Panel::AppError(_) => Rect::new(10, y + 4, w, h),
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

const BRAND_MARK_24: &[u8; 24 * 24 * 4] =
    include_bytes!("../../assets/branding/purple-os-mark-24.rgba");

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
        18,
        if saver { 0xF51A1126 } else { 0x7E180E2C },
        0xB8C4A0FF,
    );
    if area.w > 44 {
        target.fill_rect(
            Rect::new(area.x + 20, area.y + 1, area.w - 40, 1),
            0xFF7D66A8,
        );
    }
    let x = area.x + 16;
    let y = area.y + 14;
    match panel {
        Panel::Closed => {}
        Panel::Applications(launcher) => {
            let pad = 20i32;
            let px = area.x + pad;
            let py = area.y + 18;
            let inner_w = area.w.saturating_sub((pad * 2) as usize);

            // Header: new crystalline Purple OS brand mark + title + live app count pill
            blit_brand_mark(target, px, py - 4);
            text(target, px + 30, py, "Purple OS", COLOR_TEXT_PRIMARY, true);
            let brand_w = font::text_width("Purple OS", FontWeight::Bold) as i32;
            text(target, px + 38 + brand_w, py + 1, "Apps", COLOR_TEXT_MUTED, false);

            let (entries, more) = launcher.results();
            let app_count = entries.iter().flatten().count();
            let count_label = match app_count {
                0 => "0 apps",
                1 => "1 app",
                2 => "2 apps",
                3 => "3 apps",
                4 => "4 apps",
                _ => "5+ apps",
            };
            let count_tw = font::text_width(count_label, FontWeight::Regular);
            let cw = count_tw + 20;
            let cx = area.right() - pad - cw as i32;
            render_rounded_glass_rect(target, cx, py - 3, cw, 22, 11, 0x36A855F7, 0x80C084FC);
            text(target, cx + 10, py + 0, count_label, COLOR_NEON_VIOLET, false);

            // Spotlight search capsule
            let search = Rect::new(px, py + 28, inner_w, 36);
            render_rounded_glass_rect(target, search.x, search.y, search.w, search.h, 18, 0x42140D24, 0xA8C8A8FF);
            let query = core::str::from_utf8(&launcher.query[..launcher.len]).unwrap_or("");
            // Subtle magnifier glyph
            render_rounded_glass_rect(target, search.x + 13, search.y + 11, 10, 10, 5, 0x00000000, COLOR_TEXT_MUTED);
            target.fill_rect(Rect::new(search.x + 22, search.y + 20, 4, 2), COLOR_TEXT_MUTED);
            if query.is_empty() {
                text(
                    target,
                    search.x + 34,
                    search.y + 9,
                    "Search apps & tools...",
                    COLOR_TEXT_MUTED,
                    false,
                );
            } else {
                clipped_text(
                    target,
                    search.x + 34,
                    search.y + 9,
                    search.w.saturating_sub(48),
                    query,
                    FontWeight::Regular,
                );
            }

            // Category chip pills with measured text widths
            let chip_y = py + 74;
            let mut chip_x = px;
            for (cat_idx, label) in [(0u8, "All"), (1u8, "System"), (2u8, "Tools")] {
                let active = launcher.category == cat_idx;
                let weight = if active { FontWeight::Bold } else { FontWeight::Regular };
                let tw = font::text_width(label, weight);
                let pill_w = tw + 24;
                let (bg, border, fg) = if active {
                    (0x66A855F7, 0xB8C084FC, COLOR_TEXT_PRIMARY)
                } else {
                    (0x26FFFFFF, 0x489E78F0, COLOR_TEXT_MUTED)
                };
                render_rounded_glass_rect(target, chip_x, chip_y, pill_w, 22, 11, bg, border);
                text(target, chip_x + 12, chip_y + 2, label, fg, active);
                chip_x += pill_w as i32 + 8;
            }

            // Empty state
            if entries[0].is_none() {
                let message = if query.is_empty() {
                    "No installed applications"
                } else {
                    "No matching applications"
                };
                text(target, px + 8, chip_y + 42, message, COLOR_TEXT_MUTED, false);
            }

            // App cards
            let list_top = area.y + 126;
            for (index, entry) in entries.iter().enumerate() {
                if let Some(entry) = entry {
                    let row = Rect::new(px, list_top + index as i32 * 54, inner_w, 48);
                    let is_sel = index == launcher.selection;
                    let is_hov = hovered(row);
                    let (label, icon, accent) = app_appearance(entry.as_str());
                    let subtitle = match entry.as_str() {
                        "terminal" => "AegisShell command line",
                        "purple.files" => "Browse AegisFS v4 storage",
                        "purple.monitor" => "CPU, memory & task metrics",
                        "purple.settings" => "System & glass preferences",
                        _ => "Native Purple OS application",
                    };

                    if is_sel {
                        render_rounded_glass_rect(target, row.x, row.y, row.w, row.h, 13, 0x48A855F7, 0xD0D8B4FE);
                        target.fill_rect(Rect::new(row.x + 4, row.y + 12, 3, row.h - 24), COLOR_NEON_VIOLET);
                    } else if is_hov {
                        render_rounded_glass_rect(target, row.x, row.y, row.w, row.h, 13, 0x2EFFFFFF, 0x80B898FF);
                    } else {
                        render_rounded_glass_rect(target, row.x, row.y, row.w, row.h, 13, 0x1EFFFFFF, 0x46B898FF);
                    }

                    // Tinted icon squircle
                    let icon_bg = interpolate_color(0xCC160F26, accent, 1, 4);
                    render_rounded_glass_rect(target, row.x + 12, row.y + 7, 34, 34, 10, icon_bg, scale_alpha(accent, 145));
                    super::icons::tabler_app_icon(target, icon, row.x + 17, row.y + 12, 24, accent);

                    // Title + subtitle
                    clipped_text(target, row.x + 56, row.y + 7, row.w.saturating_sub(128), label, FontWeight::Bold);
                    target.draw_text_styled(
                        (row.x + 56).max(0) as usize,
                        (row.y + 25).max(0) as usize,
                        subtitle,
                        COLOR_TEXT_MUTED,
                        0,
                        true,
                        (row.right() - 74).max(0) as usize,
                        FontWeight::Regular,
                    );

                    // Centered right action pill on selected row
                    if is_sel {
                        let open_tw = font::text_width("Open", FontWeight::Regular);
                        let open_w = open_tw + 20;
                        let open_x = row.right() - open_w as i32 - 10;
                        render_rounded_glass_rect(target, open_x, row.y + 13, open_w, 22, 11, 0x55A855F7, 0xB8C084FC);
                        text(target, open_x + 10, row.y + 15, "Open", COLOR_TEXT_PRIMARY, false);
                    }
                }
            }

            // Footer divider + dynamically measured keycap badges
            let footer_y = area.bottom() - 34;
            target.fill_rect(Rect::new(px, footer_y - 8, inner_w, 1), 0xFF3E3056);
            if launcher.page == 0 && !more && entries[0].is_some() {
                let mut kx = px;
                for (key, desc) in [("Tab", "Select"), ("Enter", "Open"), ("Esc", "Close")] {
                    let key_tw = font::text_width(key, FontWeight::Regular);
                    let cap_w = key_tw + 14;
                    render_rounded_glass_rect(target, kx, footer_y, cap_w, 20, 5, 0x2EFFFFFF, 0x589E78F0);
                    text(target, kx + 7, footer_y + 1, key, COLOR_TEXT_PRIMARY, false);
                    kx += cap_w as i32 + 7;
                    text(target, kx, footer_y + 1, desc, COLOR_TEXT_MUTED, false);
                    kx += font::text_width(desc, FontWeight::Regular) as i32 + 18;
                }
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
            let chip_y = area.y + 92;
            let mut chip_x = area.x + 20;
            for (cat_idx, label) in [(0u8, "All"), (1u8, "System"), (2u8, "Tools")] {
                let weight = if launcher.category == cat_idx {
                    FontWeight::Bold
                } else {
                    FontWeight::Regular
                };
                let pill_w = font::text_width(label, weight) + 24;
                if Rect::new(chip_x, chip_y, pill_w, 22).contains(x, y) {
                    launcher.category = cat_idx;
                    launcher.page = 0;
                    launcher.selection = 0;
                    return DesktopAction::ShowPanel(Panel::Applications(launcher));
                }
                chip_x += pill_w as i32 + 8;
            }
            let (entries, more) = launcher.results();
            for (index, entry) in entries.into_iter().enumerate() {
                if let Some(entry) = entry.filter(|_| Rect::new(area.x + 20, area.y + 126 + index as i32 * 54, area.w.saturating_sub(40), 48).contains(x, y)) {
                    return if secondary {
                        DesktopAction::PinApp(entry)
                    } else {
                        DesktopAction::LaunchApp(entry)
                    };
                }
            }
            if let Some(page) = clicked_page(area, launcher.page, more, x, y) {
                launcher.page = page;
                launcher.selection = 0;
                return DesktopAction::ShowPanel(Panel::Applications(launcher));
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
