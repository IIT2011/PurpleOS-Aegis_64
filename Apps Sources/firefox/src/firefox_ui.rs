/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

//! Official Firefox Desktop Proton UI + Rounded Geometry + Vector Icons +
//! Hover States + Live Scrollbar + Context Menu + DevTools Drawer.

use crate::about_pages::{BookmarkEntry, DownloadEntry, FirefoxPrefs, HistoryEntry};
use crate::extensions::ExtensionManager;
use crate::html_render::{
    argb_to_colorf_pub, draw_text_pub, fill_rect_pub, wrap_words_pub, HitAction, HitBox, NodeKind,
    ParsedDocument,
};
use crate::inter::Inter;
use crate::nserror::nsresult;
use crate::real_engine::RealPage;
use crate::themes::find_theme;
use app_units::Au;
use crate::wr::units::{LayoutPoint, LayoutRect, LayoutSize};
use crate::wr::{CommonItemProperties, DisplayItem, DisplayListBuilder, PipelineId, SpaceAndClipInfo};

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum ActivePopover {
    None,
    AppMenu,
    Extensions,
    Downloads,
    TrackingShield,
    ContextMenu(i32, i32),
}

pub struct TabViewInfo<'a> {
    pub title: &'a str,
    pub loading: bool,
    pub private_mode: bool,
}

pub struct FirefoxFrameState<'a> {
    pub tabs: &'a [TabViewInfo<'a>],
    pub active_tab: usize,
    pub url: &'a str,
    pub url_input: &'a str,
    pub editing_url: bool,
    pub editing_input: bool,
    pub active_input: &'a str,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub is_bookmarked: bool,
    pub zoom_pct: i32,
    pub private_mode: bool,
    pub ip: [u8; 4],
    pub http_status: u16,
    pub total_bytes: usize,
    pub was_gzip: bool,
    pub status: nsresult,
    pub doc: &'a ParsedDocument,
    pub real_page: Option<&'a RealPage>,
    pub real_font: Option<&'a ab_glyph::FontVec>,
    pub scroll_y: i32,
    pub max_scroll_y: i32,
    pub hover_x: i32,
    pub hover_y: i32,
    pub prefs: &'a FirefoxPrefs,
    pub ext_mgr: &'a ExtensionManager,
    pub bookmarks: &'a [BookmarkEntry],
    pub history: &'a [HistoryEntry],
    pub downloads: &'a [DownloadEntry],
    pub popover: ActivePopover,
    pub find_open: bool,
    pub find_query: &'a str,
    pub find_match_idx: usize,
    pub devtools_open: bool,
}

struct ProtonPalette {
    tab_strip_bg: u32,
    tab_active_bg: u32,
    tab_inactive_bg: u32,
    tab_border: u32,
    toolbar_bg: u32,
    urlbar_bg: u32,
    urlbar_border: u32,
    urlbar_focus: u32,
    btn_bg: u32,
    btn_hover: u32,
    btn_disabled: u32,
    text: u32,
    muted: u32,
    accent: u32,
    popover_bg: u32,
    popover_border: u32,
    divider: u32,
}

impl ProtonPalette {
    fn from_state(theme_id: &str, private_mode: bool) -> Self {
        if private_mode {
            Self {
                tab_strip_bg: 0xFF1A_0030,
                tab_active_bg: 0xFF39_1463,
                tab_inactive_bg: 0xFF25_003E,
                tab_border: 0xFF6B_21A8,
                toolbar_bg: 0xFF2B_094A,
                urlbar_bg: 0xFF1C_0033,
                urlbar_border: 0xFF6B_21A8,
                urlbar_focus: 0xFFC0_84FC,
                btn_bg: 0xFF3D_1766,
                btn_hover: 0xFF53_2387,
                btn_disabled: 0xFF25_0A40,
                text: 0xFFFB_FBFE,
                muted: 0xFFC8_B2E8,
                accent: 0xFFC0_84FC,
                popover_bg: 0xFF2B_094A,
                popover_border: 0xFF7E_22CE,
                divider: 0xFF4C_1D95,
            }
        } else {
            let th = find_theme(theme_id);
            let hover = if th.is_dark {
                lighten(th.btn_bg, 18)
            } else {
                darken(th.btn_bg, 16)
            };
            Self {
                tab_strip_bg: th.tab_strip_bg,
                tab_active_bg: th.tab_active_bg,
                tab_inactive_bg: th.tab_inactive_bg,
                tab_border: th.popover_border,
                toolbar_bg: th.toolbar_bg,
                urlbar_bg: th.urlbar_bg,
                urlbar_border: th.urlbar_border,
                urlbar_focus: th.urlbar_focus,
                btn_bg: th.btn_bg,
                btn_hover: hover,
                btn_disabled: th.btn_disabled,
                text: th.text,
                muted: th.muted,
                accent: th.accent,
                popover_bg: th.popover_bg,
                popover_border: th.popover_border,
                divider: th.divider,
            }
        }
    }
}

#[inline]
fn lighten(col: u32, amt: u8) -> u32 {
    let a = col & 0xFF00_0000;
    let r = (((col >> 16) & 0xFF) as u16 + amt as u16).min(255) as u32;
    let g = (((col >> 8) & 0xFF) as u16 + amt as u16).min(255) as u32;
    let b = ((col & 0xFF) as u16 + amt as u16).min(255) as u32;
    a | (r << 16) | (g << 8) | b
}

#[inline]
fn darken(col: u32, amt: u8) -> u32 {
    let a = col & 0xFF00_0000;
    let r = ((col >> 16) & 0xFF).saturating_sub(amt as u32);
    let g = ((col >> 8) & 0xFF).saturating_sub(amt as u32);
    let b = (col & 0xFF).saturating_sub(amt as u32);
    a | (r << 16) | (g << 8) | b
}

#[inline]
fn lerp_color(c0: u32, c1: u32, t_num: i32, t_den: i32) -> u32 {
    if t_den <= 0 {
        return c0;
    }
    let t = t_num.clamp(0, t_den);
    let r0 = ((c0 >> 16) & 0xFF) as i32;
    let g0 = ((c0 >> 8) & 0xFF) as i32;
    let b0 = (c0 & 0xFF) as i32;
    let r1 = ((c1 >> 16) & 0xFF) as i32;
    let g1 = ((c1 >> 8) & 0xFF) as i32;
    let b1 = (c1 & 0xFF) as i32;
    let r = (r0 + (r1 - r0) * t / t_den) as u32;
    let g = (g0 + (g1 - g0) * t / t_den) as u32;
    let b = (b0 + (b1 - b0) * t / t_den) as u32;
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

#[inline]
fn put_px(pixels: &mut [u32], w: usize, h: usize, x: i32, y: i32, col: u32) {
    if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
        pixels[(y as usize) * w + (x as usize)] = col;
    }
}

fn fill_hgrad_rect(pixels: &mut [u32], w: usize, h: usize, x: i32, y: i32, rw: i32, rh: i32, c0: u32, c1: u32) {
    if rw <= 0 || rh <= 0 {
        return;
    }
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + rw).min(w as i32);
    let y1 = (y + rh).min(h as i32);
    for px in x0..x1 {
        let col = lerp_color(c0, c1, px - x, rw);
        for py in y0..y1 {
            pixels[(py as usize) * w + (px as usize)] = col;
        }
    }
}

fn fill_rounded_rect(pixels: &mut [u32], w: usize, h: usize, x: i32, y: i32, rw: i32, rh: i32, rad: i32, col: u32) {
    if rw <= 0 || rh <= 0 {
        return;
    }
    let r = rad.min(rw / 2).min(rh / 2).max(0);
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + rw).min(w as i32);
    let y1 = (y + rh).min(h as i32);
    let r2 = r * r;
    for py in y0..y1 {
        let dy = if py < y + r {
            (y + r) - py
        } else if py >= y + rh - r {
            py - (y + rh - r - 1)
        } else {
            0
        };
        for px in x0..x1 {
            let dx = if px < x + r {
                (x + r) - px
            } else if px >= x + rw - r {
                px - (x + rw - r - 1)
            } else {
                0
            };
            if dx == 0 || dy == 0 || dx * dx + dy * dy <= r2 {
                pixels[(py as usize) * w + (px as usize)] = col;
            }
        }
    }
}

fn stroke_rounded_rect(
    pixels: &mut [u32],
    w: usize,
    h: usize,
    x: i32,
    y: i32,
    rw: i32,
    rh: i32,
    rad: i32,
    border_col: u32,
    fill_col: u32,
) {
    fill_rounded_rect(pixels, w, h, x, y, rw, rh, rad, border_col);
    if rw > 2 && rh > 2 {
        fill_rounded_rect(pixels, w, h, x + 1, y + 1, rw - 2, rh - 2, (rad - 1).max(0), fill_col);
    }
}

// --- Native Firefox Proton Vector Icons (drawn crisp at 14x14 / 16x16) ---

fn draw_icon_back(pixels: &mut [u32], w: usize, h: usize, cx: i32, cy: i32, col: u32) {
    for i in 0..5 {
        put_px(pixels, w, h, cx - 4 + i, cy - i, col);
        put_px(pixels, w, h, cx - 4 + i, cy + i, col);
        put_px(pixels, w, h, cx - 3 + i, cy - i, col);
        put_px(pixels, w, h, cx - 3 + i, cy + i, col);
    }
    fill_rect_pub(pixels, w, h, cx - 3, cy, 8, 2, col);
}

fn draw_icon_forward(pixels: &mut [u32], w: usize, h: usize, cx: i32, cy: i32, col: u32) {
    for i in 0..5 {
        put_px(pixels, w, h, cx + 4 - i, cy - i, col);
        put_px(pixels, w, h, cx + 4 - i, cy + i, col);
        put_px(pixels, w, h, cx + 3 - i, cy - i, col);
        put_px(pixels, w, h, cx + 3 - i, cy + i, col);
    }
    fill_rect_pub(pixels, w, h, cx - 5, cy, 8, 2, col);
}

fn draw_icon_reload(pixels: &mut [u32], w: usize, h: usize, cx: i32, cy: i32, col: u32) {
    for dy in -5..=5 {
        for dx in -5..=5 {
            let d2 = dx * dx + dy * dy;
            if (14..=28).contains(&d2) && !(dx > 1 && dy > 0 && dy < 4) {
                put_px(pixels, w, h, cx + dx, cy + dy, col);
            }
        }
    }
    // Arrow head top-right
    fill_rect_pub(pixels, w, h, cx + 2, cy - 5, 4, 2, col);
    fill_rect_pub(pixels, w, h, cx + 4, cy - 5, 2, 4, col);
}

fn draw_icon_stop(pixels: &mut [u32], w: usize, h: usize, cx: i32, cy: i32, col: u32) {
    for i in -4..=4 {
        put_px(pixels, w, h, cx + i, cy + i, col);
        put_px(pixels, w, h, cx + i + 1, cy + i, col);
        put_px(pixels, w, h, cx + i, cy - i, col);
        put_px(pixels, w, h, cx + i + 1, cy - i, col);
    }
}

fn draw_icon_home(pixels: &mut [u32], w: usize, h: usize, cx: i32, cy: i32, col: u32) {
    for i in 0..6 {
        put_px(pixels, w, h, cx - i, cy - 5 + i, col);
        put_px(pixels, w, h, cx + i, cy - 5 + i, col);
        put_px(pixels, w, h, cx - i, cy - 4 + i, col);
        put_px(pixels, w, h, cx + i, cy - 4 + i, col);
    }
    fill_rect_pub(pixels, w, h, cx - 4, cy, 2, 5, col);
    fill_rect_pub(pixels, w, h, cx + 3, cy, 2, 5, col);
    fill_rect_pub(pixels, w, h, cx - 4, cy + 4, 9, 2, col);
}

fn draw_icon_shield(pixels: &mut [u32], w: usize, h: usize, cx: i32, cy: i32, col: u32) {
    fill_rect_pub(pixels, w, h, cx - 4, cy - 5, 9, 2, col);
    fill_rect_pub(pixels, w, h, cx - 4, cy - 3, 2, 4, col);
    fill_rect_pub(pixels, w, h, cx + 3, cy - 3, 2, 4, col);
    fill_rect_pub(pixels, w, h, cx - 3, cy + 1, 7, 2, col);
    fill_rect_pub(pixels, w, h, cx - 2, cy + 3, 5, 2, col);
    put_px(pixels, w, h, cx, cy + 5, col);
}

fn draw_icon_lock(pixels: &mut [u32], w: usize, h: usize, cx: i32, cy: i32, col: u32) {
    // Shackle
    fill_rect_pub(pixels, w, h, cx - 2, cy - 5, 5, 1, col);
    fill_rect_pub(pixels, w, h, cx - 3, cy - 4, 1, 3, col);
    fill_rect_pub(pixels, w, h, cx + 3, cy - 4, 1, 3, col);
    // Body
    fill_rect_pub(pixels, w, h, cx - 4, cy - 1, 9, 6, col);
}

fn draw_icon_star(pixels: &mut [u32], w: usize, h: usize, cx: i32, cy: i32, col: u32, filled: bool) {
    let pts = [
        (0, -5), (-1, -2), (-5, -2), (-2, 1), (-3, 5),
        (0, 3), (3, 5), (2, 1), (5, -2), (1, -2),
    ];
    for &(dx, dy) in &pts {
        put_px(pixels, w, h, cx + dx, cy + dy, col);
    }
    if filled {
        fill_rect_pub(pixels, w, h, cx - 2, cy - 2, 5, 4, col);
        fill_rect_pub(pixels, w, h, cx - 4, cy - 1, 9, 2, col);
        put_px(pixels, w, h, cx, cy - 4, col);
        put_px(pixels, w, h, cx, cy - 3, col);
        put_px(pixels, w, h, cx - 2, cy + 3, col);
        put_px(pixels, w, h, cx + 2, cy + 3, col);
    } else {
        put_px(pixels, w, h, cx - 4, cy - 1, col);
        put_px(pixels, w, h, cx + 4, cy - 1, col);
        put_px(pixels, w, h, cx, cy - 4, col);
        put_px(pixels, w, h, cx - 2, cy + 3, col);
        put_px(pixels, w, h, cx + 2, cy + 3, col);
    }
}

fn draw_icon_puzzle(pixels: &mut [u32], w: usize, h: usize, cx: i32, cy: i32, col: u32) {
    fill_rect_pub(pixels, w, h, cx - 4, cy - 2, 8, 7, col);
    fill_rect_pub(pixels, w, h, cx - 2, cy - 5, 4, 3, col);
    fill_rect_pub(pixels, w, h, cx + 4, cy, 2, 3, col);
}

fn draw_icon_download(pixels: &mut [u32], w: usize, h: usize, cx: i32, cy: i32, col: u32) {
    fill_rect_pub(pixels, w, h, cx - 1, cy - 5, 2, 6, col);
    for i in 0..4 {
        put_px(pixels, w, h, cx - i, cy + 2 - i, col);
        put_px(pixels, w, h, cx + i, cy + 2 - i, col);
    }
    fill_rect_pub(pixels, w, h, cx - 5, cy + 4, 11, 2, col);
}

fn draw_icon_menu(pixels: &mut [u32], w: usize, h: usize, cx: i32, cy: i32, col: u32) {
    fill_rect_pub(pixels, w, h, cx - 5, cy - 4, 11, 2, col);
    fill_rect_pub(pixels, w, h, cx - 5, cy, 11, 2, col);
    fill_rect_pub(pixels, w, h, cx - 5, cy + 4, 11, 2, col);
}

fn draw_icon_plus(pixels: &mut [u32], w: usize, h: usize, cx: i32, cy: i32, col: u32) {
    fill_rect_pub(pixels, w, h, cx - 4, cy, 9, 2, col);
    fill_rect_pub(pixels, w, h, cx, cy - 4, 2, 9, col);
}

fn draw_icon_close(pixels: &mut [u32], w: usize, h: usize, cx: i32, cy: i32, col: u32) {
    for i in -3..=3 {
        put_px(pixels, w, h, cx + i, cy + i, col);
        put_px(pixels, w, h, cx + i, cy - i, col);
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else if max_chars <= 3 {
        s.chars().take(max_chars).collect()
    } else {
        let mut out: String = s.chars().take(max_chars - 2).collect();
        out.push_str("..");
        out
    }
}

#[inline]
fn hovered(hx: i32, hy: i32, x: i32, y: i32, w: i32, h: i32) -> bool {
    hx >= x && hx < x + w && hy >= y && hy < y + h
}

pub fn render_firefox_frame(
    pixels: &mut [u32],
    w: usize,
    h: usize,
    font: Option<&Inter>,
    st: &FirefoxFrameState<'_>,
    hit_boxes: &mut Vec<HitBox>,
) -> i32 {
    hit_boxes.clear();
    let pal = ProtonPalette::from_state(&st.prefs.theme_id, st.private_mode);
    let pipeline = PipelineId(1, 1);
    let space_and_clip = SpaceAndClipInfo::root_scroll(pipeline);
    let mut dl = DisplayListBuilder::new(pipeline);
    dl.begin(60.0);

    let mut wr_rects: Vec<(LayoutRect, u32)> = Vec::new();
    let mut push_rect = |builder: &mut DisplayListBuilder, x: f32, y: f32, rw: f32, rh: f32, col: u32| {
        if rw <= 0.0 || rh <= 0.0 {
            return;
        }
        let bounds = LayoutRect::from_origin_and_size(LayoutPoint::new(x, y), LayoutSize::new(rw, rh));
        builder.push_rect(
            &CommonItemProperties::new(bounds, space_and_clip),
            bounds,
            argb_to_colorf_pub(col),
        );
        wr_rects.push((bounds, col));
    };

    let mut doc_text: Vec<(i32, i32, String, u32)> = Vec::new();
    let mut ui_text: Vec<(i32, i32, String, u32)> = Vec::new();
    let mut chrome_rounded: Vec<(i32, i32, i32, i32, i32, u32, Option<u32>)> = Vec::new();
    let mut icon_draws: Vec<(&'static str, i32, i32, u32)> = Vec::new();
    let mut overlay_rounded: Vec<(i32, i32, i32, i32, i32, u32, u32)> = Vec::new();
    let mut overlay_text: Vec<(i32, i32, String, u32)> = Vec::new();

    // 1. TAB STRIP (y = 0..38) with subtle Proton theme gradient
    push_rect(&mut dl, 0.0, 0.0, w as f32, 38.0, pal.tab_strip_bg);

    let max_tabs = st.tabs.len().max(1);
    let reserved_right = if st.private_mode { 130 } else { 52 };
    let avail_tab_w = (w as i32 - reserved_right - 12).max(120);
    let tab_w = (avail_tab_w / max_tabs as i32).clamp(84, 210);
    let mut tx_cursor = 8;
    for (idx, t) in st.tabs.iter().enumerate() {
        let active = idx == st.active_tab;
        let is_hov = hovered(st.hover_x, st.hover_y, tx_cursor, 4, tab_w, 30);
        let bg = if active {
            pal.tab_active_bg
        } else if is_hov {
            pal.btn_hover
        } else {
            pal.tab_inactive_bg
        };
        let border = if active { Some(pal.tab_border) } else { None };
        chrome_rounded.push((tx_cursor, 4, tab_w, 30, 8, bg, border));
        if active {
            chrome_rounded.push((tx_cursor + 8, 4, (tab_w - 16).max(8), 2, 1, pal.accent, None));
        }

        let label = if t.loading {
            format!("* {}", truncate(t.title, ((tab_w - 36) / 7).max(4) as usize))
        } else {
            truncate(t.title, ((tab_w - 34) / 7).max(4) as usize)
        };
        ui_text.push((
            tx_cursor + 10,
            13,
            label,
            if active { pal.text } else { pal.muted },
        ));

        let close_x = tx_cursor + tab_w - 20;
        if hovered(st.hover_x, st.hover_y, close_x - 2, 10, 16, 16) {
            chrome_rounded.push((close_x - 2, 10, 16, 16, 4, pal.btn_hover, None));
        }
        icon_draws.push(("close", close_x + 6, 18, pal.muted));
        hit_boxes.push(HitBox {
            x: close_x - 2,
            y: 8,
            w: 18,
            h: 22,
            action: HitAction::CloseTab(idx),
        });
        hit_boxes.push(HitBox {
            x: tx_cursor,
            y: 4,
            w: (tab_w - 22).max(24),
            h: 30,
            action: HitAction::SwitchTab(idx),
        });
        tx_cursor += tab_w + 4;
    }

    // New Tab (+) button
    let plus_hov = hovered(st.hover_x, st.hover_y, tx_cursor, 6, 26, 26);
    chrome_rounded.push((
        tx_cursor,
        6,
        26,
        26,
        6,
        if plus_hov { pal.btn_hover } else { pal.tab_strip_bg },
        None,
    ));
    icon_draws.push(("plus", tx_cursor + 12, 18, pal.text));
    hit_boxes.push(HitBox {
        x: tx_cursor,
        y: 6,
        w: 26,
        h: 26,
        action: HitAction::NewTab,
    });

    if st.private_mode {
        let px = (w as i32 - 96).max(tx_cursor + 32);
        chrome_rounded.push((px, 6, 88, 26, 8, 0xFF6B_21A8, Some(0xFFC0_84FC)));
        ui_text.push((px + 12, 13, String::from("PRIVATE"), 0xFFFB_FBFE));
    }

    // 2. NAVIGATION TOOLBAR (y = 38..78)
    push_rect(&mut dl, 0.0, 38.0, w as f32, 40.0, pal.toolbar_bg);
    push_rect(&mut dl, 0.0, 77.0, w as f32, 1.0, pal.divider);

    let nav_btns: [(i32, &str, bool, HitAction); 4] = [
        (8, "back", st.can_back, HitAction::Back),
        (38, "forward", st.can_forward, HitAction::Forward),
        (68, if st.loading { "stop" } else { "reload" }, true, HitAction::Reload),
        (98, "home", true, HitAction::Home),
    ];
    for (bx, icon, enabled, act) in nav_btns {
        let is_hov = enabled && hovered(st.hover_x, st.hover_y, bx, 44, 28, 28);
        let bg = if !enabled {
            pal.btn_disabled
        } else if is_hov {
            pal.btn_hover
        } else {
            pal.toolbar_bg
        };
        chrome_rounded.push((bx, 44, 28, 28, 6, bg, None));
        icon_draws.push((icon, bx + 14, 58, if enabled { pal.text } else { pal.muted }));
        hit_boxes.push(HitBox { x: bx, y: 44, w: 28, h: 28, action: act });
    }

    // Right toolbar cluster: [Extensions] [Downloads] [AppMenu]
    let menu_x = (w as i32 - 36).max(200);
    let dl_x = menu_x - 34;
    let ext_x = dl_x - 34;
    let right_cluster_w = w as i32 - ext_x + 12;

    for (bx, icon, act) in [
        (ext_x, "puzzle", HitAction::ToggleExtensionsMenu),
        (dl_x, "download", HitAction::ToggleDownloadsMenu),
        (menu_x, "menu", HitAction::ToggleAppMenu),
    ] {
        let is_hov = hovered(st.hover_x, st.hover_y, bx, 44, 28, 28);
        chrome_rounded.push((bx, 44, 28, 28, 6, if is_hov { pal.btn_hover } else { pal.toolbar_bg }, None));
        icon_draws.push((icon, bx + 14, 58, pal.text));
        hit_boxes.push(HitBox { x: bx, y: 44, w: 28, h: 28, action: act });
    }

    // AwesomeBar (Proton pill URL bar)
    let url_x = 134;
    let url_w = (w as i32 - url_x - right_cluster_w).max(140);
    let border_col = if st.editing_url { pal.urlbar_focus } else { pal.urlbar_border };
    chrome_rounded.push((url_x, 43, url_w, 30, 8, pal.urlbar_bg, Some(border_col)));

    // Shield button inside AwesomeBar
    let shield_hov = hovered(st.hover_x, st.hover_y, url_x + 4, 46, 24, 24);
    let shield_bg = if shield_hov {
        pal.btn_hover
    } else if st.prefs.tracking_protection {
        pal.btn_bg
    } else {
        pal.urlbar_bg
    };
    chrome_rounded.push((url_x + 4, 46, 24, 24, 6, shield_bg, None));
    icon_draws.push((
        "shield",
        url_x + 16,
        58,
        if st.prefs.tracking_protection { pal.accent } else { pal.muted },
    ));
    hit_boxes.push(HitBox {
        x: url_x + 4,
        y: 46,
        w: 24,
        h: 24,
        action: HitAction::ToggleTrackingShield,
    });

    // Lock / Scheme indicator
    if st.url.starts_with("https://") {
        icon_draws.push(("lock", url_x + 38, 58, 0xFF34_D399));
    } else if st.url.starts_with("about:") {
        ui_text.push((url_x + 32, 51, String::from("FFX"), pal.accent));
    } else {
        icon_draws.push(("lock", url_x + 38, 58, 0xFFF5_9E0B));
    }

    // Bookmark Star
    let star_x = url_x + url_w - 28;
    let star_hov = hovered(st.hover_x, st.hover_y, star_x, 46, 24, 24);
    if star_hov {
        chrome_rounded.push((star_x, 46, 24, 24, 6, pal.btn_hover, None));
    }
    icon_draws.push((
        if st.is_bookmarked { "star_filled" } else { "star" },
        star_x + 12,
        58,
        if st.is_bookmarked { 0xFFFB_BF24 } else { pal.muted },
    ));
    hit_boxes.push(HitBox {
        x: star_x,
        y: 46,
        w: 24,
        h: 24,
        action: HitAction::ToggleBookmark,
    });

    // Clickable URL text area
    let url_text_x = url_x + 56;
    let url_text_w = (url_w - 92).max(40);
    hit_boxes.push(HitBox {
        x: url_text_x,
        y: 43,
        w: url_text_w,
        h: 30,
        action: HitAction::FocusUrl,
    });
    let max_url_chars = (url_text_w / 7).max(10) as usize;
    let shown_url = if st.editing_url {
        format!("{}|", truncate(st.url_input, max_url_chars.saturating_sub(1)))
    } else {
        truncate(st.url, max_url_chars)
    };
    ui_text.push((url_text_x + 2, 51, shown_url, pal.text));

    let mut content_top = 78;

    // 3. BOOKMARKS TOOLBAR (28px)
    if st.prefs.show_bookmarks_bar {
        push_rect(&mut dl, 0.0, content_top as f32, w as f32, 28.0, pal.toolbar_bg);
        push_rect(&mut dl, 0.0, (content_top + 27) as f32, w as f32, 1.0, pal.divider);
        let mut bx = 10;
        let mut quick_items = Vec::new();
        for b in st.bookmarks.iter().take(6) {
            quick_items.push((b.title.clone(), b.url.clone()));
        }
        quick_items.push((String::from("Themes"), String::from("about:addons")));
        quick_items.push((String::from("Settings"), String::from("about:preferences")));
        quick_items.push((String::from("Cache"), String::from("about:cache")));

        for (title, target_url) in quick_items {
            let short = truncate(&title, 14);
            let pill_w = (short.len() as i32 * 7 + 16).max(48);
            if bx + pill_w > w as i32 - 12 {
                break;
            }
            let is_hov = hovered(st.hover_x, st.hover_y, bx, content_top + 3, pill_w, 22);
            chrome_rounded.push((
                bx,
                content_top + 3,
                pill_w,
                22,
                6,
                if is_hov { pal.btn_hover } else { pal.btn_bg },
                None,
            ));
            ui_text.push((bx + 8, content_top + 7, short, pal.text));
            hit_boxes.push(HitBox {
                x: bx,
                y: content_top + 3,
                w: pill_w,
                h: 22,
                action: HitAction::Navigate(target_url),
            });
            bx += pill_w + 6;
        }
        content_top += 28;
    }

    // 4. FIND IN PAGE BAR (34px)
    let mut find_matches = 0usize;
    if !st.find_query.is_empty() {
        let q_low = st.find_query.to_ascii_lowercase();
        for n in &st.doc.nodes {
            if n.text.to_ascii_lowercase().contains(&q_low) {
                find_matches += 1;
            }
        }
    }
    if st.find_open {
        push_rect(&mut dl, 0.0, content_top as f32, w as f32, 34.0, pal.toolbar_bg);
        push_rect(&mut dl, 0.0, (content_top + 33) as f32, w as f32, 1.0, pal.divider);
        ui_text.push((12, content_top + 10, String::from("Find:"), pal.muted));
        chrome_rounded.push((56, content_top + 4, 220, 26, 6, pal.urlbar_bg, Some(pal.urlbar_border)));
        ui_text.push((64, content_top + 10, format!("{}|", truncate(st.find_query, 26)), pal.text));
        hit_boxes.push(HitBox {
            x: 56,
            y: content_top + 4,
            w: 220,
            h: 26,
            action: HitAction::FocusFind,
        });
        let count_lbl = if st.find_query.is_empty() {
            String::from("0 matches")
        } else if find_matches == 0 {
            String::from("0 of 0")
        } else {
            format!("{} of {}", (st.find_match_idx % find_matches) + 1, find_matches)
        };
        ui_text.push((286, content_top + 10, count_lbl, pal.muted));
        chrome_rounded.push((368, content_top + 4, 46, 26, 6, pal.btn_bg, None));
        ui_text.push((377, content_top + 10, String::from("Prev"), pal.text));
        hit_boxes.push(HitBox { x: 368, y: content_top + 4, w: 46, h: 26, action: HitAction::FindPrev });

        chrome_rounded.push((420, content_top + 4, 46, 26, 6, pal.btn_bg, None));
        ui_text.push((429, content_top + 10, String::from("Next"), pal.text));
        hit_boxes.push(HitBox { x: 420, y: content_top + 4, w: 46, h: 26, action: HitAction::FindNext });

        chrome_rounded.push((472, content_top + 4, 26, 26, 6, pal.btn_bg, None));
        icon_draws.push(("close", 485, content_top + 17, pal.text));
        hit_boxes.push(HitBox { x: 472, y: content_top + 4, w: 26, h: 26, action: HitAction::ToggleFindBar });
        content_top += 34;
    }

    // 5. BOTTOM LAYOUT
    let status_h = 24;
    let devtools_h = if st.devtools_open { 148 } else { 0 };
    let content_bottom = (h as i32 - status_h - devtools_h).max(content_top + 60);

    push_rect(
        &mut dl,
        0.0,
        content_top as f32,
        w as f32,
        (content_bottom - content_top).max(1) as f32,
        st.doc.styles.body_bg,
    );

    // 6. POPOVERS & CONTEXT MENU (hitboxes registered before page content)
    if st.editing_url {
        let mut active_suggestions: Vec<(String, String)> = Vec::new();
        let q = st.url_input.to_ascii_lowercase();
        for b in st.bookmarks {
            if q.is_empty() || b.title.to_ascii_lowercase().contains(&q) || b.url.to_ascii_lowercase().contains(&q) {
                active_suggestions.push((b.title.clone(), b.url.clone()));
            }
            if active_suggestions.len() >= 5 {
                break;
            }
        }
        if active_suggestions.len() < 5 {
            for h_ent in st.history.iter().rev() {
                if q.is_empty() || h_ent.url.to_ascii_lowercase().contains(&q) {
                    if !active_suggestions.iter().any(|(_, u)| u == &h_ent.url) {
                        active_suggestions.push((h_ent.title.clone(), h_ent.url.clone()));
                    }
                }
                if active_suggestions.len() >= 5 {
                    break;
                }
            }
        }
        if !active_suggestions.is_empty() {
            let pop_h = (active_suggestions.len() as i32) * 26 + 10;
            overlay_rounded.push((url_x, 75, url_w, pop_h, 8, pal.popover_border, pal.popover_bg));
            for (i, (title, target)) in active_suggestions.iter().enumerate() {
                let ry = 80 + (i as i32) * 26;
                if hovered(st.hover_x, st.hover_y, url_x + 4, ry, url_w - 8, 24) {
                    overlay_rounded.push((url_x + 4, ry, url_w - 8, 24, 5, pal.btn_hover, pal.btn_hover));
                }
                overlay_text.push((
                    url_x + 12,
                    ry + 5,
                    format!("{} — {}", truncate(title, 20), truncate(target, 38)),
                    pal.text,
                ));
                hit_boxes.push(HitBox {
                    x: url_x + 4,
                    y: ry,
                    w: url_w - 8,
                    h: 24,
                    action: HitAction::Navigate(target.clone()),
                });
            }
        }
    }

    match st.popover {
        ActivePopover::AppMenu => {
            let pw = 248;
            let px = (w as i32 - pw - 8).max(8);
            let py = 78;
            let rows: Vec<(&str, HitAction)> = vec![
                ("New Tab (Ctrl+T)", HitAction::NewTab),
                ("New Private Tab (Ctrl+Shift+P)", HitAction::NewPrivateTab),
                ("Bookmarks (about:bookmarks)", HitAction::Navigate(String::from("about:bookmarks"))),
                ("History (about:history)", HitAction::Navigate(String::from("about:history"))),
                ("Downloads (about:downloads)", HitAction::Navigate(String::from("about:downloads"))),
                ("Add-ons & Themes (about:addons)", HitAction::Navigate(String::from("about:addons"))),
                ("Settings (about:preferences)", HitAction::Navigate(String::from("about:preferences"))),
                ("Necko Cache (about:cache)", HitAction::Navigate(String::from("about:cache"))),
                ("Find in Page (Ctrl+F)", HitAction::ToggleFindBar),
                ("Developer Inspector (F12)", HitAction::ToggleDevTools),
                ("Toggle Bookmarks Bar", HitAction::ToggleBookmarksBar),
                ("Zoom In (+)", HitAction::ZoomIn),
                ("Zoom Out (-)", HitAction::ZoomOut),
            ];
            let ph = (rows.len() as i32) * 24 + 12;
            overlay_rounded.push((px, py, pw, ph, 8, pal.popover_border, pal.popover_bg));
            for (i, (lbl, act)) in rows.into_iter().enumerate() {
                let ry = py + 6 + (i as i32) * 24;
                if hovered(st.hover_x, st.hover_y, px + 4, ry, pw - 8, 22) {
                    overlay_rounded.push((px + 4, ry, pw - 8, 22, 5, pal.btn_hover, pal.btn_hover));
                }
                overlay_text.push((px + 12, ry + 5, String::from(lbl), pal.text));
                hit_boxes.push(HitBox { x: px + 4, y: ry, w: pw - 8, h: 22, action: act });
            }
        }
        ActivePopover::Extensions => {
            let pw = 296;
            let px = (ext_x - 160).max(8);
            let py = 78;
            let ph = (st.ext_mgr.extensions.len() as i32) * 28 + 46;
            overlay_rounded.push((px, py, pw, ph, 8, pal.popover_border, pal.popover_bg));
            overlay_text.push((px + 12, py + 10, String::from("Extensions (WebExtensions)"), pal.accent));
            for (i, ext) in st.ext_mgr.extensions.iter().enumerate() {
                let ry = py + 34 + (i as i32) * 28;
                if hovered(st.hover_x, st.hover_y, px + 4, ry, pw - 8, 24) {
                    overlay_rounded.push((px + 4, ry, pw - 8, 24, 5, pal.btn_hover, pal.btn_hover));
                }
                let state = if ext.enabled { "[ON]" } else { "[OFF]" };
                overlay_text.push((
                    px + 12,
                    ry + 5,
                    format!("{} {}", state, truncate(&ext.name, 28)),
                    if ext.enabled { pal.text } else { pal.muted },
                ));
                hit_boxes.push(HitBox {
                    x: px + 4,
                    y: ry,
                    w: pw - 8,
                    h: 24,
                    action: HitAction::ToggleExt(ext.id.clone()),
                });
            }
        }
        ActivePopover::Downloads => {
            let pw = 286;
            let px = (dl_x - 180).max(8);
            let py = 78;
            let count = st.downloads.len().min(5).max(1);
            let ph = (count as i32) * 24 + 48;
            overlay_rounded.push((px, py, pw, ph, 8, pal.popover_border, pal.popover_bg));
            overlay_text.push((px + 12, py + 10, String::from("Recent Downloads"), pal.accent));
            if st.downloads.is_empty() {
                overlay_text.push((px + 12, py + 36, String::from("No downloads yet"), pal.muted));
            } else {
                for (i, d) in st.downloads.iter().rev().take(5).enumerate() {
                    let ry = py + 34 + (i as i32) * 24;
                    overlay_text.push((
                        px + 12,
                        ry + 4,
                        format!("{} ({}B)", truncate(&d.filename, 20), d.bytes),
                        pal.text,
                    ));
                }
            }
            hit_boxes.push(HitBox {
                x: px + 4,
                y: py + ph - 26,
                w: pw - 8,
                h: 22,
                action: HitAction::Navigate(String::from("about:downloads")),
            });
        }
        ActivePopover::TrackingShield => {
            let pw = 268;
            let px = url_x;
            let py = 78;
            let ph = 88;
            overlay_rounded.push((px, py, pw, ph, 8, pal.popover_border, pal.popover_bg));
            overlay_text.push((px + 12, py + 10, String::from("Enhanced Tracking Protection"), pal.accent));
            overlay_text.push((
                px + 12,
                py + 34,
                format!(
                    "Status: {} | Blocked: {}",
                    if st.prefs.tracking_protection { "Strict ON" } else { "OFF" },
                    st.ext_mgr.total_trackers_blocked
                ),
                pal.text,
            ));
            overlay_text.push((px + 12, py + 58, String::from("[Open Privacy Settings]"), pal.accent));
            hit_boxes.push(HitBox {
                x: px + 8,
                y: py + 52,
                w: 200,
                h: 24,
                action: HitAction::Navigate(String::from("about:preferences")),
            });
        }
        ActivePopover::ContextMenu(cx, cy) => {
            let pw = 196;
            let rows: Vec<(&str, HitAction)> = vec![
                ("Back", HitAction::Back),
                ("Forward", HitAction::Forward),
                ("Reload", HitAction::Reload),
                ("Bookmark This Page", HitAction::ToggleBookmark),
                ("New Tab", HitAction::NewTab),
                ("New Private Tab", HitAction::NewPrivateTab),
                ("Inspect (F12)", HitAction::ToggleDevTools),
                ("Troubleshooting", HitAction::Navigate(String::from("about:support"))),
            ];
            let ph = (rows.len() as i32) * 24 + 12;
            let px = cx.min((w as i32 - pw - 6).max(6)).max(6);
            let py = cy.min((h as i32 - ph - 28).max(40)).max(40);
            overlay_rounded.push((px, py, pw, ph, 8, pal.popover_border, pal.popover_bg));
            for (i, (lbl, act)) in rows.into_iter().enumerate() {
                let ry = py + 6 + (i as i32) * 24;
                if hovered(st.hover_x, st.hover_y, px + 4, ry, pw - 8, 22) {
                    overlay_rounded.push((px + 4, ry, pw - 8, 22, 5, pal.btn_hover, pal.btn_hover));
                }
                overlay_text.push((px + 12, ry + 5, String::from(lbl), pal.text));
                hit_boxes.push(HitBox { x: px + 4, y: ry, w: pw - 8, h: 22, action: act });
            }
        }
        ActivePopover::None => {}
    }

    // 7. DOCUMENT CONTENT LAYOUT (WebRender + Au + Bidi)
    let mut y_au = Au::from_px(content_top + 18 - st.scroll_y);
    let max_chars = ((w.saturating_sub(92)) / 7).max(24);
    let q_low = st.find_query.to_ascii_lowercase();

    if st.real_page.is_none() {
    for node in &st.doc.nodes {
        y_au += Au::from_px(node.margin_top);
        let y = y_au.to_px();
        if y > content_bottom {
            break;
        }
        let bidi = unicode_bidi::BidiInfo::new(&node.text, None);
        let _rtl = bidi
            .paragraphs
            .first()
            .map(|p| p.level.is_rtl())
            .unwrap_or(false);
        let is_find_hit = !q_low.is_empty() && node.text.to_ascii_lowercase().contains(&q_low);

        match node.kind {
            NodeKind::Rule => {
                if y >= content_top && y < content_bottom {
                    push_rect(&mut dl, 32.0, y as f32 + 4.0, (w as f32 - 76.0).max(40.0), 1.0, 0xFFCB_D5E1);
                }
                y_au += Au::from_px(12 + node.margin_bottom);
            }
            NodeKind::InputBox => {
                if y >= content_top && y + 30 <= content_bottom {
                    let bw = ((w as i32) - 240).max(160);
                    let border_col = if st.editing_input { pal.accent } else { 0xFFD0_D7DE };
                    push_rect(&mut dl, 120.0, y as f32 - 4.0, bw as f32, 30.0, border_col);
                    push_rect(&mut dl, 121.0, y as f32 - 3.0, (bw - 2) as f32, 28.0, 0xFFFF_FFFF);
                    hit_boxes.push(HitBox {
                        x: 120,
                        y: y - 4,
                        w: bw,
                        h: 30,
                        action: HitAction::FocusInput,
                    });
                    let shown = if st.editing_input {
                        format!("{}|", st.active_input)
                    } else if !st.active_input.is_empty() {
                        st.active_input.to_string()
                    } else {
                        node.text.clone()
                    };
                    let txt_col = if st.editing_input || !st.active_input.is_empty() {
                        0xFF1F_2328
                    } else {
                        0xFF5F_6368
                    };
                    doc_text.push((132, y + 2, shown, txt_col));
                }
                y_au += Au::from_px(40);
            }
            NodeKind::Button => {
                if y >= content_top && y + 28 <= content_bottom {
                    let bx = (w as i32) / 2 - 80;
                    push_rect(&mut dl, bx as f32, y as f32 - 2.0, 160.0, 28.0, node.bg_color.unwrap_or(0xFF00_60DF));
                    hit_boxes.push(HitBox {
                        x: bx,
                        y: y - 2,
                        w: 160,
                        h: 28,
                        action: HitAction::SubmitForm,
                    });
                    doc_text.push((bx + 20, y + 4, node.text.clone(), 0xFFFF_FFFF));
                }
                y_au += Au::from_px(40);
            }
            _ => {
                let zoom_step = if node.kind == NodeKind::Heading { 28 } else { 22 };
                let line_step = ((zoom_step * st.zoom_pct) / 100).max(16);
                let lines = wrap_words_pub(&node.text, max_chars);
                let pad = node.padding.max(if node.bg_color.is_some() { 6 } else { 0 });
                let start_y = y_au.to_px();
                let block_h = (lines.len() as i32) * line_step + pad * 2;
                let block_x = 32.0;
                let block_w = (w as f32 - 76.0).max(80.0);

                if start_y + block_h > content_top && start_y < content_bottom {
                    if is_find_hit {
                        push_rect(&mut dl, block_x - 4.0, (start_y - pad) as f32, block_w + 8.0, block_h as f32, 0xFF42_3811);
                    }
                    if let Some(bdc) = node.border_color {
                        if node.border_width > 0 {
                            push_rect(&mut dl, block_x, (start_y - pad) as f32, block_w, block_h as f32, bdc);
                        }
                    }
                    if let Some(bgc) = node.bg_color {
                        let bw = if node.border_color.is_some() { node.border_width.max(1) } else { 0 };
                        push_rect(
                            &mut dl,
                            block_x + bw as f32,
                            (start_y - pad + bw) as f32,
                            (block_w - (bw * 2) as f32).max(1.0),
                            (block_h - bw * 2).max(1) as f32,
                            bgc,
                        );
                    }
                }

                for line in lines {
                    let ly = y_au.to_px();
                    if ly >= content_top && ly <= content_bottom - 18 {
                        let tx = if node.text_center {
                            let est_w = (line.len() as i32) * 8;
                            ((w as i32 - est_w) / 2).max(36 + pad)
                        } else {
                            36 + pad
                        };
                        doc_text.push((tx, ly, line, node.fg_color));
                    }
                    y_au += Au::from_px(line_step);
                }
                if node.kind == NodeKind::Link {
                    if let Some(ref href) = node.href {
                        let end_y = y_au.to_px();
                        if end_y > content_top && start_y < content_bottom {
                            hit_boxes.push(HitBox {
                                x: 32,
                                y: start_y.max(content_top),
                                w: (w as i32 - 76).max(80),
                                h: (end_y - start_y.max(content_top)).max(20),
                                action: HitAction::Navigate(href.clone()),
                            });
                        }
                    }
                }
                y_au += Au::from_px(4 + pad + node.margin_bottom);
            }
        }
    }
    }

    // 8. LIVE PROTON SCROLLBAR (on right edge of viewport)
    let vp_h = (content_bottom - content_top).max(1);
    if st.max_scroll_y > 0 && vp_h > 24 {
        let sb_x = (w as i32 - 12).max(0);
        chrome_rounded.push((sb_x, content_top + 4, 8, vp_h - 8, 4, pal.btn_disabled, None));
        let thumb_h = ((vp_h * vp_h) / (vp_h + st.max_scroll_y)).clamp(24, vp_h - 8);
        let track_span = (vp_h - 8 - thumb_h).max(1);
        let thumb_y = content_top + 4 + (st.scroll_y.clamp(0, st.max_scroll_y) * track_span) / st.max_scroll_y.max(1);
        let sb_hov = hovered(st.hover_x, st.hover_y, sb_x - 2, content_top, 14, vp_h);
        chrome_rounded.push((
            sb_x + 1,
            thumb_y,
            6,
            thumb_h,
            3,
            if sb_hov { pal.accent } else { pal.muted },
            None,
        ));
        // Clicking track jumps scroll position proportionally
        let click_target = if st.hover_y > content_top + 4 {
            ((st.hover_y - (content_top + 4)) * st.max_scroll_y) / (vp_h - 8).max(1)
        } else {
            0
        };
        hit_boxes.push(HitBox {
            x: sb_x - 4,
            y: content_top,
            w: 16,
            h: vp_h,
            action: HitAction::ScrollTo(click_target.clamp(0, st.max_scroll_y)),
        });
    }

    // 9. DEVTOOLS DRAWER
    if st.devtools_open {
        let dy = content_bottom;
        push_rect(&mut dl, 0.0, dy as f32, w as f32, devtools_h as f32, 0xFF18_181B);
        push_rect(&mut dl, 0.0, dy as f32, w as f32, 2.0, pal.accent);
        ui_text.push((
            12,
            dy + 8,
            format!(
                "Firefox DevTools | Inspector: {} DOM nodes | {} CSS rules | HTTP {} ({}B{})",
                st.doc.nodes.len(),
                st.doc.css_rules.len(),
                st.http_status,
                st.total_bytes,
                if st.was_gzip { "+gzip" } else { "" }
            ),
            pal.accent,
        ));
        chrome_rounded.push(((w as i32 - 32).max(100), dy + 4, 22, 20, 4, pal.btn_bg, None));
        icon_draws.push(("close", (w as i32 - 21).max(108), dy + 14, pal.text));
        hit_boxes.push(HitBox {
            x: (w as i32 - 32).max(100),
            y: dy + 4,
            w: 22,
            h: 20,
            action: HitAction::ToggleDevTools,
        });

        let mut cy = dy + 32;
        if st.doc.console_logs.is_empty() {
            ui_text.push((14, cy, String::from("[Console] No console.log output on this page."), pal.muted));
        } else {
            for msg in st.doc.console_logs.iter().rev().take(5).rev() {
                ui_text.push((14, cy, format!("> {}", truncate(msg, ((w - 28) / 7).max(20))), 0xFF34_D399));
                cy += 20;
            }
        }
    }

    // 10. STATUS BAR
    let sy = (h as i32 - status_h).max(0);
    push_rect(&mut dl, 0.0, sy as f32, w as f32, status_h as f32, pal.tab_strip_bg);

    let (_pid, built_dl) = dl.end();
    let mut dl_items = 0usize;
    let mut iter = built_dl.iter();
    while let Some(item) = iter.next() {
        if matches!(item.item(), DisplayItem::Rectangle(_)) {
            dl_items += 1;
        }
    }

    // Flush WebRender display list rects
    for (b, col) in wr_rects {
        fill_rect_pub(pixels, w, h, b.min.x as i32, b.min.y as i32, b.width() as i32, b.height() as i32, col);
    }
    // Real engine viewport (html5ever -> taffy -> tiny-skia/ab_glyph)
    if let Some(page) = st.real_page {
        let vp_h = (content_bottom - content_top).max(1);
        page.render(
            pixels,
            w,
            h,
            0,
            content_top,
            w as i32,
            vp_h,
            st.scroll_y,
            st.real_font,
        );
        // Clickable link regions from the real engine.
        for link in &page.links {
            let ly = content_top + link.y.round() as i32 - st.scroll_y;
            let lh = link.h.round() as i32;
            if ly + lh > content_top && ly < content_bottom {
                hit_boxes.push(HitBox {
                    x: link.x as i32,
                    y: ly,
                    w: link.w.ceil() as i32,
                    h: lh.max(8),
                    action: HitAction::Navigate(link.href.clone()),
                });
            }
        }
    }
    // Subtle Alpenglow/Nova gradient in Tab Strip
    if st.prefs.theme_id.contains("alpenglow") || st.prefs.theme_id.contains("nova") {
        fill_hgrad_rect(pixels, w, h, 0, 0, w as i32, 3, pal.tab_strip_bg, pal.accent);
    }
    // Draw document text first (clipped under chrome)
    if let Some(f) = font {
        for (tx, ty, txt, col) in &doc_text {
            draw_text_pub(pixels, w, h, f, *tx, *ty, txt, *col);
        }
    }
    // Draw rounded Proton chrome shapes + vector icons + UI text
    for (rx, ry, rw, rh, rad, bg, border) in chrome_rounded {
        if let Some(bcol) = border {
            stroke_rounded_rect(pixels, w, h, rx, ry, rw, rh, rad, bcol, bg);
        } else {
            fill_rounded_rect(pixels, w, h, rx, ry, rw, rh, rad, bg);
        }
    }
    for (kind, cx, cy, col) in icon_draws {
        match kind {
            "back" => draw_icon_back(pixels, w, h, cx, cy, col),
            "forward" => draw_icon_forward(pixels, w, h, cx, cy, col),
            "reload" => draw_icon_reload(pixels, w, h, cx, cy, col),
            "stop" => draw_icon_stop(pixels, w, h, cx, cy, col),
            "home" => draw_icon_home(pixels, w, h, cx, cy, col),
            "shield" => draw_icon_shield(pixels, w, h, cx, cy, col),
            "lock" => draw_icon_lock(pixels, w, h, cx, cy, col),
            "star" => draw_icon_star(pixels, w, h, cx, cy, col, false),
            "star_filled" => draw_icon_star(pixels, w, h, cx, cy, col, true),
            "puzzle" => draw_icon_puzzle(pixels, w, h, cx, cy, col),
            "download" => draw_icon_download(pixels, w, h, cx, cy, col),
            "menu" => draw_icon_menu(pixels, w, h, cx, cy, col),
            "plus" => draw_icon_plus(pixels, w, h, cx, cy, col),
            "close" => draw_icon_close(pixels, w, h, cx, cy, col),
            _ => {}
        }
    }
    if let Some(f) = font {
        for (tx, ty, txt, col) in &ui_text {
            draw_text_pub(pixels, w, h, f, *tx, *ty, txt, *col);
        }
        let footer = format!(
            "Firefox 140 (WebRender {} items) | {}% | {}.{}.{}.{} | Ctrl+T Tab | Ctrl+F Find | F12 DevTools",
            dl_items, st.zoom_pct, st.ip[0], st.ip[1], st.ip[2], st.ip[3]
        );
        draw_text_pub(pixels, w, h, f, 10, sy + 5, &footer, pal.muted);
    }

    // Draw popovers/context menu on top
    for (rx, ry, rw, rh, rad, bcol, bg) in overlay_rounded {
        stroke_rounded_rect(pixels, w, h, rx, ry, rw, rh, rad, bcol, bg);
    }
    if let Some(f) = font {
        for (tx, ty, txt, col) in &overlay_text {
            draw_text_pub(pixels, w, h, f, *tx, *ty, txt, *col);
        }
    }

    if let Some(page) = st.real_page {
        let vp_h = (content_bottom - content_top).max(1);
        return (page.content_height() as i32 - vp_h).max(0);
    }
    let content_bottom_px = y_au.to_px() + st.scroll_y;
    (content_bottom_px - (content_bottom - 20)).max(0)
}
