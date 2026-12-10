// SPDX-License-Identifier: LGPL-2.1-or-later
//! Official VLC Media Player Desktop UI (Linux/Windows Qt layout) in Pure Rust.
//! Palette & layout follow `vlc/modules/gui/qt/style/systempalette.hpp`,
//! `vlc/modules/gui/qt/menus/menus.cpp`, and `vlc/modules/gui/qt/player/qml/`.

use alloc::boxed::Box;
use crate::inter::{load_inter, Glyph, Inter, SUBPIXELS};
use crate::logo::OfficialLogos;
use vlccore::playlist::{PlaybackOrder, Playlist, RepeatMode};

// Exact official VLC dark palette from `vlc/modules/gui/qt/style/systempalette.hpp`
const ORANGE_500: u32 = 0xFFFF_8800;
const ORANGE_800: u32 = 0xFFFF_610A;
const DARK_GREY_100: u32 = 0xFF0F_0F0F;
const DARK_GREY_200: u32 = 0xFF1E_1E1E;
const DARK_GREY_300: u32 = 0xFF21_2121;
const DARK_GREY_500: u32 = 0xFF27_2727;
const DARK_GREY_600: u32 = 0xFF2A_2A2A;
const DARK_GREY_800: u32 = 0xFF30_3030;
const STAGE_BLACK: u32 = 0xFF00_0000;
const TEXT_PRIMARY: u32 = 0xFFFF_FFFF;
const TEXT_SECONDARY: u32 = 0xFF99_9999;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum UiAction {
    None,
    TogglePause,
    Stop,
    Prev,
    Next,
    ToggleRepeat,
    ToggleRandom,
    TogglePlaylist,
    ToggleStage3D,
    CycleMesh,
    ToggleMute,
    SetVolume(f32),
    Seek(f64),
    SelectPlaylistItem(usize),
    ScanMedia,
    ToggleAbout,
}

pub struct UiState<'a> {
    pub is_playing: bool,
    pub position: f64,
    pub volume: f32,
    pub muted: bool,
    pub time_ms: i64,
    pub duration_ms: i64,
    pub stage_3d: Option<(&'a [u32], u32, u32)>,
    pub logos: &'a OfficialLogos,
    pub show_official_logo: bool,
    pub playlist: &'a Playlist,
    pub show_about: bool,
    pub status_text: &'a str,
}

pub struct VlcUi {
    pub width: u32,
    pub height: u32,
    font: Option<Box<Inter>>,
}

#[inline]
fn blend_argb(dst: u32, src: u32, alpha: u8) -> u32 {
    if alpha == 0 {
        return dst;
    }
    if alpha == 255 {
        return 0xFF00_0000 | (src & 0x00FF_FFFF);
    }
    let a = alpha as u32;
    let inv = 255 - a;
    let r = (((src >> 16) & 0xFF) * a + ((dst >> 16) & 0xFF) * inv) / 255;
    let g = (((src >> 8) & 0xFF) * a + ((dst >> 8) & 0xFF) * inv) / 255;
    let b = ((src & 0xFF) * a + (dst & 0xFF) * inv) / 255;
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

impl VlcUi {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            font: load_inter(),
        }
    }

    pub fn set_size(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
    }

    fn status_h(&self) -> u32 { 22 }
    fn ctrl_h(&self) -> u32 { 64 }
    fn bar_y(&self) -> u32 { self.height.saturating_sub(self.ctrl_h() + self.status_h()) }
    fn status_y(&self) -> u32 { self.height.saturating_sub(self.status_h()) }
    fn playlist_w(&self, show_playlist: bool) -> u32 {
        if show_playlist && self.width >= 680 { 244 } else { 0 }
    }

    pub fn blit_argb(&self, buf: &mut [u32], dst_x: u32, dst_y: u32, src: &[u32], sw: u32, sh: u32) {
        if src.len() < (sw * sh) as usize {
            return;
        }
        for sy in 0..sh {
            let dy = dst_y + sy;
            if dy >= self.height {
                break;
            }
            for sx in 0..sw {
                let dx = dst_x + sx;
                if dx >= self.width {
                    break;
                }
                let spx = src[(sy * sw + sx) as usize];
                let a = ((spx >> 24) & 0xFF) as u8;
                if a == 0 {
                    continue;
                }
                let idx = (dy * self.width + dx) as usize;
                buf[idx] = blend_argb(buf[idx], spx, a);
            }
        }
    }

    pub fn draw_rect(&self, buf: &mut [u32], x: u32, y: u32, w: u32, h: u32, color: u32) {
        let x_end = x.saturating_add(w).min(self.width);
        let y_end = y.saturating_add(h).min(self.height);
        for cy in y..y_end {
            let row = (cy * self.width) as usize;
            for cx in x..x_end {
                buf[row + cx as usize] = color;
            }
        }
    }

    pub fn draw_rect_border(&self, buf: &mut [u32], x: u32, y: u32, w: u32, h: u32, fill: u32, border: u32) {
        self.draw_rect(buf, x, y, w, h, border);
        if w > 2 && h > 2 {
            self.draw_rect(buf, x + 1, y + 1, w - 2, h - 2, fill);
        }
    }

    pub fn draw_text(&self, buf: &mut [u32], x: u32, y: u32, text: &str, color: u32) {
        let Some(font) = self.font.as_deref() else {
            return;
        };
        let bw = self.width as i32;
        let bh = self.height as i32;
        let draw_y = y as i32 - 1;
        let mut pen = (x as i32) * SUBPIXELS as i32;
        let clip_left = x as i32;

        for &b in text.as_bytes() {
            let glyph = font.glyph(b);
            let left = (pen + SUBPIXELS as i32 / 2) / SUBPIXELS as i32;
            if left >= bw {
                break;
            }
            for (row, coverage) in glyph.coverage.iter().enumerate() {
                let py = draw_y + row as i32;
                if py < 0 || py >= bh {
                    continue;
                }
                let row_off = (py * bw) as usize;
                for (column, &alpha) in coverage.iter().enumerate() {
                    if alpha == 0 {
                        continue;
                    }
                    let px = left + Glyph::x_offset(column) as i32;
                    if px < clip_left || px >= bw {
                        continue;
                    }
                    let idx = row_off + px as usize;
                    buf[idx] = blend_argb(buf[idx], color, alpha);
                }
            }
            pen += glyph.advance as i32;
        }
    }

    pub fn measure_text_px(&self, text: &str) -> u32 {
        let Some(font) = self.font.as_deref() else {
            return (text.len() * 7) as u32;
        };
        (font.measure(text.as_bytes()) / SUBPIXELS) as u32
    }

    fn format_mm_ss(time_ms: i64, out: &mut [u8; 5]) {
        let total_sec = (time_ms.max(0) / 1000) as u32;
        let mm = (total_sec / 60).min(99);
        let ss = total_sec % 60;
        out[0] = b'0' + (mm / 10) as u8;
        out[1] = b'0' + (mm % 10) as u8;
        out[2] = b':';
        out[3] = b'0' + (ss / 10) as u8;
        out[4] = b'0' + (ss % 10) as u8;
    }

    pub fn hit_test(&self, x: u32, y: u32, state: &UiState<'_>) -> UiAction {
        let bar_y = self.bar_y();
        let status_y = self.status_y();
        let pl_w = self.playlist_w(state.playlist.visible);
        let stage_w = self.width.saturating_sub(pl_w);

        if state.show_about {
            return UiAction::ToggleAbout;
        }

        if pl_w > 0 && x >= stage_w && y < bar_y {
            let list_y = 40;
            if y >= list_y && y < bar_y.saturating_sub(36) {
                let row = ((y - list_y) / 36) as usize;
                if row < state.playlist.items.len() {
                    return UiAction::SelectPlaylistItem(row);
                }
            }
            if y >= bar_y.saturating_sub(34) {
                return UiAction::ScanMedia;
            }
            return UiAction::None;
        }

        // Seekbar
        let seek_x = 58u32;
        let seek_w = self.width.saturating_sub(116);
        if y >= bar_y && y < bar_y + 24 && x >= seek_x && x <= seek_x + seek_w {
            let pos = (x - seek_x) as f64 / seek_w.max(1) as f64;
            return UiAction::Seek(pos.clamp(0.0, 1.0));
        }

        // Official VLC transport cluster
        let btn_y = bar_y + 28;
        if y >= btn_y && y < status_y {
            if (14..46).contains(&x) {
                return UiAction::TogglePause;
            }
            if (54..80).contains(&x) {
                return UiAction::Prev;
            }
            if (84..110).contains(&x) {
                return UiAction::Stop;
            }
            if (114..140).contains(&x) {
                return UiAction::Next;
            }
            if (152..178).contains(&x) {
                return UiAction::ToggleStage3D; // Fullscreen / Stage
            }
            if (182..208).contains(&x) {
                return UiAction::CycleMesh; // Extended Settings / Visual
            }
            if (212..238).contains(&x) {
                return UiAction::TogglePlaylist; // Playlist
            }
            if (248..274).contains(&x) {
                return UiAction::ToggleRepeat;
            }
            if (278..304).contains(&x) {
                return UiAction::ToggleRandom;
            }

            let vol_x = self.width.saturating_sub(148);
            if x >= vol_x.saturating_sub(26) && x < vol_x {
                return UiAction::ToggleMute;
            }
            if x >= vol_x && x <= vol_x + 88 {
                let v = ((x - vol_x) as f32 / 88.0) * 1.5;
                return UiAction::SetVolume(v.clamp(0.0, 1.5));
            }
        }

        UiAction::None
    }

    /// Classic official VLC speaker icon
    fn draw_speaker_icon(&self, buf: &mut [u32], x: u32, y: u32, muted: bool) {
        let col = if muted { ORANGE_500 } else { TEXT_PRIMARY };
        self.draw_rect(buf, x, y + 5, 4, 6, col);
        for i in 0..5 {
            self.draw_rect(buf, x + 4 + i, y + 5 - i, 1, 6 + i * 2, col);
        }
        if muted {
            for d in 0..7 {
                self.draw_rect(buf, x + 11 + d, y + 4 + d, 2, 2, ORANGE_500);
                self.draw_rect(buf, x + 17 - d, y + 4 + d, 2, 2, ORANGE_500);
            }
        } else {
            self.draw_rect(buf, x + 11, y + 5, 2, 6, TEXT_SECONDARY);
            self.draw_rect(buf, x + 15, y + 3, 2, 10, TEXT_SECONDARY);
        }
    }

    /// Classic official VLC stepped triangular volume wedge
    fn draw_volume_wedge(&self, buf: &mut [u32], x: u32, y: u32, w: u32, h: u32, level: f32) {
        let fill_x = (w as f32 * level.clamp(0.0, 1.0)) as u32;
        for dx in 0..w {
            let col_h = ((dx + 1) * h / w.max(1)).max(2);
            let top = y + h - col_h;
            let color = if dx < fill_x { ORANGE_500 } else { DARK_GREY_800 };
            self.draw_rect(buf, x + dx, top, 1, col_h, color);
        }
    }

    pub fn render_frame(&self, buf: &mut [u32], state: &UiState<'_>) {
        buf.fill(STAGE_BLACK);

        let bar_y = self.bar_y();
        let status_y = self.status_y();
        let pl_w = self.playlist_w(state.playlist.visible);
        let stage_w = self.width.saturating_sub(pl_w);

        // 1. Main Video Canvas (menu bar lives in the PurpleOS Global Application Bar)
        if !state.show_official_logo {
            if let Some((pixels, sw, sh)) = state.stage_3d {
                let dst_x = stage_w.saturating_sub(sw) / 2;
                let dst_y = bar_y.saturating_sub(sh) / 2;
                for sy in 0..sh {
                    let dy = dst_y + sy;
                    if dy >= bar_y {
                        break;
                    }
                    let src_row = (sy * sw) as usize;
                    let dst_row = (dy * self.width) as usize;
                    for sx in 0..sw {
                        let dx = dst_x + sx;
                        if dx < stage_w {
                            buf[dst_row + dx as usize] = pixels[src_row + sx as usize];
                        }
                    }
                }
            }
        } else if !state.logos.logo_128.is_empty() {
            let lx = stage_w.saturating_sub(state.logos.logo_w) / 2;
            let ly = bar_y.saturating_sub(state.logos.logo_h) / 2;
            self.blit_argb(buf, lx, ly, &state.logos.logo_128, state.logos.logo_w, state.logos.logo_h);
        }

        // 2. Docked Playlist Panel (hidden by default; toggled via Playlist button / P)
        if pl_w > 0 {
            let px = stage_w;
            self.draw_rect(buf, px, 0, pl_w, bar_y, DARK_GREY_300);
            self.draw_rect(buf, px, 0, 1, bar_y, DARK_GREY_800);

            self.draw_rect(buf, px + 1, 0, pl_w - 1, 36, DARK_GREY_200);
            self.draw_rect(buf, px + 1, 35, pl_w - 1, 1, DARK_GREY_800);
            self.blit_argb(buf, px + 8, 2, &state.logos.icon_32, 32, 32);
            self.draw_text(buf, px + 46, 8, "Playlist", TEXT_PRIMARY);

            let list_y = 40;
            let max_rows = (bar_y.saturating_sub(list_y + 40) / 36) as usize;
            for (idx, item) in state.playlist.items.iter().take(max_rows).enumerate() {
                let ry = list_y + (idx as u32) * 36;
                let active = idx == state.playlist.current_index;
                if active {
                    self.draw_rect(buf, px + 6, ry, pl_w - 12, 34, DARK_GREY_500);
                    self.draw_rect(buf, px + 6, ry, 3, 34, ORANGE_500);
                }
                self.draw_text(buf, px + 14, ry + 2, &item.title, if active { TEXT_PRIMARY } else { 0xFFD0D0D0 });
                self.draw_text(buf, px + 14, ry + 17, &item.duration_label, TEXT_SECONDARY);
            }

            let scan_y = bar_y.saturating_sub(34);
            self.draw_rect_border(buf, px + 10, scan_y, pl_w - 20, 26, DARK_GREY_600, DARK_GREY_800);
            let scan_txt = "Add File... (O)";
            let sw = self.measure_text_px(scan_txt);
            self.draw_text(buf, px + pl_w.saturating_sub(sw) / 2, scan_y + 4, scan_txt, TEXT_PRIMARY);
        }

        // 4. Official Linux/Windows VLC Bottom Control Bar
        self.draw_rect(buf, 0, bar_y, self.width, self.ctrl_h(), DARK_GREY_200);
        self.draw_rect(buf, 0, bar_y, self.width, 1, DARK_GREY_800);

        let mut cur_t = [0u8; 5];
        Self::format_mm_ss(state.time_ms, &mut cur_t);
        if let Ok(tstr) = core::str::from_utf8(&cur_t) {
            self.draw_text(buf, 12, bar_y + 3, tstr, TEXT_PRIMARY);
        }
        let mut dur_t = [0u8; 5];
        Self::format_mm_ss(state.duration_ms.max(1000), &mut dur_t);
        if let Ok(dstr) = core::str::from_utf8(&dur_t) {
            self.draw_text(buf, self.width.saturating_sub(50), bar_y + 3, dstr, TEXT_SECONDARY);
        }

        // Seekbar
        let seek_x = 58u32;
        let seek_w = self.width.saturating_sub(116);
        let seek_y = bar_y + 11;
        self.draw_rect(buf, seek_x, seek_y, seek_w, 4, DARK_GREY_800);
        let fill_w = ((seek_w as f64) * state.position.clamp(0.0, 1.0)) as u32;
        self.draw_rect(buf, seek_x, seek_y, fill_w, 4, ORANGE_500);
        let knob_x = (seek_x + fill_w).min(seek_x + seek_w.saturating_sub(8));
        self.draw_rect_border(buf, knob_x, seek_y.saturating_sub(4), 10, 12, TEXT_PRIMARY, ORANGE_800);

        // Transport Buttons row: [Play/Pause] [|<] [[]] [>|]  [Fullscreen] [Ext] [Playlist]  [Loop] [Shuffle]
        let btn_y = bar_y + 28;
        // Play/Pause
        self.draw_rect_border(buf, 14, btn_y, 32, 28, DARK_GREY_600, DARK_GREY_800);
        if state.is_playing {
            self.draw_rect(buf, 24, btn_y + 7, 4, 14, TEXT_PRIMARY);
            self.draw_rect(buf, 32, btn_y + 7, 4, 14, TEXT_PRIMARY);
        } else {
            for y in 0..14 {
                let w = if y <= 7 { y } else { 14 - y };
                self.draw_rect(buf, 25, btn_y + 7 + y, w + 1, 1, ORANGE_500);
            }
        }

        // Prev |<
        self.draw_rect_border(buf, 54, btn_y, 26, 28, DARK_GREY_300, DARK_GREY_800);
        self.draw_rect(buf, 61, btn_y + 8, 2, 12, TEXT_PRIMARY);
        for y in 0..10 {
            let w = if y <= 5 { y } else { 10 - y };
            self.draw_rect(buf, 70 - w, btn_y + 9 + y, w + 1, 1, TEXT_PRIMARY);
        }

        // Stop []
        self.draw_rect_border(buf, 84, btn_y, 26, 28, DARK_GREY_300, DARK_GREY_800);
        self.draw_rect(buf, 92, btn_y + 9, 10, 10, TEXT_PRIMARY);

        // Next >|
        self.draw_rect_border(buf, 114, btn_y, 26, 28, DARK_GREY_300, DARK_GREY_800);
        for y in 0..10 {
            let w = if y <= 5 { y } else { 10 - y };
            self.draw_rect(buf, 122, btn_y + 9 + y, w + 1, 1, TEXT_PRIMARY);
        }
        self.draw_rect(buf, 131, btn_y + 8, 2, 12, TEXT_PRIMARY);

        // Fullscreen / Stage View icon (4 corner brackets)
        self.draw_rect_border(buf, 152, btn_y, 26, 28, DARK_GREY_300, DARK_GREY_800);
        let fc = if !state.show_official_logo { ORANGE_500 } else { TEXT_PRIMARY };
        self.draw_rect(buf, 158, btn_y + 8, 5, 2, fc);
        self.draw_rect(buf, 158, btn_y + 8, 2, 5, fc);
        self.draw_rect(buf, 167, btn_y + 8, 5, 2, fc);
        self.draw_rect(buf, 170, btn_y + 8, 2, 5, fc);
        self.draw_rect(buf, 158, btn_y + 18, 5, 2, fc);
        self.draw_rect(buf, 158, btn_y + 15, 2, 5, fc);
        self.draw_rect(buf, 167, btn_y + 18, 5, 2, fc);
        self.draw_rect(buf, 170, btn_y + 15, 2, 5, fc);

        // Extended Settings / Equalizer icon (3 vertical slider bars)
        self.draw_rect_border(buf, 182, btn_y, 26, 28, DARK_GREY_300, DARK_GREY_800);
        self.draw_rect(buf, 189, btn_y + 8, 2, 12, TEXT_PRIMARY);
        self.draw_rect(buf, 188, btn_y + 11, 4, 3, ORANGE_500);
        self.draw_rect(buf, 194, btn_y + 8, 2, 12, TEXT_PRIMARY);
        self.draw_rect(buf, 193, btn_y + 15, 4, 3, ORANGE_500);
        self.draw_rect(buf, 199, btn_y + 8, 2, 12, TEXT_PRIMARY);
        self.draw_rect(buf, 198, btn_y + 10, 4, 3, ORANGE_500);

        // Playlist toggle icon (3 horizontal list lines)
        self.draw_rect_border(
            buf,
            212,
            btn_y,
            26,
            28,
            if state.playlist.visible { DARK_GREY_600 } else { DARK_GREY_300 },
            if state.playlist.visible { ORANGE_500 } else { DARK_GREY_800 },
        );
        for r in 0..3 {
            self.draw_rect(buf, 218, btn_y + 8 + r * 5, 14, 2, TEXT_PRIMARY);
        }

        // Loop / Repeat icon (rectangular loop box with gap)
        let rep = state.playlist.repeat != RepeatMode::Off;
        let rc = if rep { ORANGE_500 } else { TEXT_PRIMARY };
        self.draw_rect_border(
            buf,
            248,
            btn_y,
            26,
            28,
            if rep { DARK_GREY_600 } else { DARK_GREY_300 },
            if rep { ORANGE_500 } else { DARK_GREY_800 },
        );
        self.draw_rect(buf, 255, btn_y + 9, 12, 2, rc);
        self.draw_rect(buf, 265, btn_y + 9, 2, 9, rc);
        self.draw_rect(buf, 255, btn_y + 17, 12, 2, rc);
        self.draw_rect(buf, 255, btn_y + 10, 2, 8, rc);

        // Random / Shuffle icon (crossed arrows)
        let rnd = state.playlist.order == PlaybackOrder::Random;
        let sc = if rnd { ORANGE_500 } else { TEXT_PRIMARY };
        self.draw_rect_border(
            buf,
            278,
            btn_y,
            26,
            28,
            if rnd { DARK_GREY_600 } else { DARK_GREY_300 },
            if rnd { ORANGE_500 } else { DARK_GREY_800 },
        );
        for d in 0..10 {
            self.draw_rect(buf, 286 + d, btn_y + 9 + d, 2, 2, sc);
            self.draw_rect(buf, 286 + d, btn_y + 18 - d, 2, 2, sc);
        }

        // Right-aligned Official VLC Speaker + Stepped Volume Wedge + %
        let vol_x = self.width.saturating_sub(148);
        self.draw_speaker_icon(buf, vol_x.saturating_sub(24), btn_y + 6, state.muted);
        let vol_norm = if state.muted { 0.0 } else { (state.volume / 1.5).clamp(0.0, 1.0) };
        self.draw_volume_wedge(buf, vol_x, btn_y + 5, 88, 17, vol_norm);
        let pct = if state.muted { 0 } else { ((state.volume * 100.0) as u32).min(150) };
        let mut pbuf = [b' ', b' ', b' ', b'%'];
        if pct >= 100 {
            pbuf[0] = b'0' + (pct / 100) as u8;
            pbuf[1] = b'0' + ((pct / 10) % 10) as u8;
            pbuf[2] = b'0' + (pct % 10) as u8;
        } else if pct >= 10 {
            pbuf[1] = b'0' + (pct / 10) as u8;
            pbuf[2] = b'0' + (pct % 10) as u8;
        } else {
            pbuf[2] = b'0' + pct as u8;
        }
        if let Ok(pstr) = core::str::from_utf8(&pbuf) {
            self.draw_text(buf, vol_x + 96, btn_y + 5, pstr.trim_start(), TEXT_PRIMARY);
        }

        // 5. Official VLC Status Bar
        self.draw_rect(buf, 0, status_y, self.width, self.status_h(), DARK_GREY_100);
        self.draw_rect(buf, 0, status_y, self.width, 1, DARK_GREY_800);
        self.draw_text(buf, 12, status_y + 1, state.status_text, TEXT_SECONDARY);
        let right_info = "1.00x";
        let rw = self.measure_text_px(right_info);
        self.draw_text(buf, self.width.saturating_sub(rw + 12), status_y + 1, right_info, TEXT_SECONDARY);

        // 5. About VLC Dialog Overlay
        if state.show_about {
            let dw = 360u32;
            let dh = 150u32;
            let dx = self.width.saturating_sub(dw) / 2;
            let dy = self.height.saturating_sub(dh) / 2;
            self.draw_rect_border(buf, dx, dy, dw, dh, DARK_GREY_200, ORANGE_500);
            self.blit_argb(buf, dx + 16, dy + 18, &state.logos.icon_32, 32, 32);
            self.draw_text(buf, dx + 58, dy + 18, "VLC media player 4.0.0-dev", TEXT_PRIMARY);
            self.draw_text(buf, dx + 58, dy + 42, "VideoLAN / PurpleOS (Pure Rust)", TEXT_SECONDARY);
            self.draw_text(buf, dx + 20, dy + 78, "Demux: WAV, AU, AIFF  |  Codec: PCM, uLaw, aLaw", 0xFFD0D0D0);
            self.draw_text(buf, dx + 20, dy + 112, "Click anywhere to close", ORANGE_500);
        }
    }
}
