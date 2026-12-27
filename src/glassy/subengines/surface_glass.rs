//! Surface Glass & Backdrop Frost Subengine for Purple OS Glassy Engine.
//!
//! Centralizes all live software-composited liquid glass primitives:
//! - Rounded liquid-glass SDF AA chrome, specular sheen, and traveling rim caustic
//! - Coarse-grid backdrop frost blur with fused ARGB tinting
//! - Soft rounded window drop shadows
//!
//! Keeping these inside `src/glassy/subengines/` ensures that `compositor::blend`
//! and `ui::glass` stay thin bridges interconnected with the Glassy Engine.

use crate::compositor::blend::{blend_pixels, blend_row_const};
use crate::compositor::surface::{Rect, Surface};

use super::action_fluid;

/// 64-entry sine LUT scaled 0..=255 for smooth traveling rim caustics.
const SIN_LUT: [u8; 64] = [
    128, 140, 152, 165, 176, 188, 198, 208,
    218, 226, 234, 240, 245, 249, 252, 254,
    255, 254, 252, 249, 245, 240, 234, 226,
    218, 208, 198, 188, 176, 165, 152, 140,
    128, 115, 103, 90, 79, 67, 57, 47,
    37, 29, 21, 15, 10, 6, 3, 1,
    0, 1, 3, 6, 10, 15, 21, 29,
    37, 47, 57, 67, 79, 90, 103, 115,
];

#[inline(always)]
fn avg_pixel(c1: u32, c2: u32) -> u32 {
    ((c1 & c2) + (((c1 ^ c2) & 0xFEFE_FEFE) >> 1)) | 0xFF00_0000
}

#[inline(always)]
fn interpolate_rgb_256(c1: u32, c2: u32, weight: u32) -> u32 {
    let inv = 256 - weight;
    let rb = (((c1 & 0x00FF_00FF) * inv + (c2 & 0x00FF_00FF) * weight + 0x0080_0080) >> 8) & 0x00FF_00FF;
    let g = (((c1 & 0x0000_FF00) * inv + (c2 & 0x0000_FF00) * weight + 0x0000_8000) >> 8) & 0x0000_FF00;
    0xFF00_0000 | rb | g
}

#[inline(always)]
fn blend_swar(dst: u32, r: u32, g: u32, b: u32, a: u32) -> u32 {
    if a == 0 {
        return dst;
    }
    if a >= 255 {
        return 0xFF00_0000 | (r << 16) | (g << 8) | b;
    }
    let inv = 256 - a;
    let s_rb = (r << 16) | b;
    let rb = ((s_rb * a + (dst & 0x00FF_00FF) * inv + 0x0080_0080) >> 8) & 0x00FF_00FF;
    let gg = (((g << 8) * a + (dst & 0x0000_FF00) * inv + 0x0000_8000) >> 8) & 0x0000_FF00;
    0xFF00_0000 | rb | gg
}

/// Soft rounded drop shadow owned by the Glassy Engine.
/// Skipped in Glassy OFF mode so panels/dock stay purely rounded with zero black box.
pub fn render_drop_shadow(dst: &mut Surface, window_rect: Rect, shadow_margin: usize) {
    if !dst.is_valid() || shadow_margin == 0 || !crate::kernel::preferences::glassy_enabled() {
        return;
    }

    let m = shadow_margin as i32;
    let outer = Rect::new(
        window_rect.x - m,
        window_rect.y - m,
        window_rect.w + (shadow_margin * 2),
        window_rect.h + (shadow_margin * 2),
    );

    let y_start = outer.y.max(0) as usize;
    let y_end = (outer.bottom().max(0) as usize).min(dst.height);
    let x_start = outer.x.max(0) as usize;
    let x_end = (outer.right().max(0) as usize).min(dst.width);

    if y_start >= y_end || x_start >= x_end {
        return;
    }

    let win_left = (window_rect.x.max(0) as usize).clamp(x_start, x_end);
    let win_right = (window_rect.right().max(0) as usize).clamp(x_start, x_end);
    let win_top = (window_rect.y.max(0) as usize).clamp(y_start, y_end);
    let win_bottom = (window_rect.bottom().max(0) as usize).clamp(y_start, y_end);
    let m_sq = (shadow_margin * shadow_margin) as i32;
    let inv_m_sq = (256u32 << 8) / (m_sq as u32);

    let blend_band = |row_start: usize, row_end: usize, col_start: usize, col_end: usize| {
        if row_start >= row_end || col_start >= col_end {
            return;
        }
        for y in row_start..row_end {
            let py = y as i32;
            let dy = if py < window_rect.y {
                window_rect.y - py
            } else if py >= window_rect.bottom() {
                py - window_rect.bottom() + 1
            } else {
                0
            };
            unsafe {
                let row_ptr = dst.pixels.add(y * dst.stride);
                for x in col_start..col_end {
                    let px = x as i32;
                    let dx = if px < window_rect.x {
                        window_rect.x - px
                    } else if px >= window_rect.right() {
                        px - window_rect.right() + 1
                    } else {
                        0
                    };
                    let d_sq = dx * dx + dy * dy;
                    if d_sq >= m_sq {
                        continue;
                    }
                    let remain = (m_sq - d_sq) as u32;
                    let t = (remain * inv_m_sq) >> 8;
                    let alpha = (t * t * 72) >> 16;
                    if alpha > 0 {
                        let px_ptr = row_ptr.add(x);
                        *px_ptr = blend_pixels(alpha << 24, *px_ptr);
                    }
                }
            }
        }
    };

    blend_band(y_start, win_top, x_start, x_end);
    blend_band(win_top, win_bottom, x_start, win_left);
    blend_band(win_top, win_bottom, win_right, x_end);
    blend_band(win_bottom, y_end, x_start, x_end);
}

/// Blur the already composited pixels beneath a glass panel.
pub fn frost_backdrop(target: &mut Surface, area: Rect, radius: usize) {
    frost_backdrop_tinted(target, area, radius, 0);
}

/// Blur the backdrop beneath a glass panel and fuse a constant ARGB tint overlay
/// directly onto the coarse backdrop grid.
pub fn frost_backdrop_tinted(target: &mut Surface, area: Rect, radius: usize, tint_overlay: u32) {
    if !crate::kernel::preferences::glassy_enabled() {
        return;
    }
    if !crate::compositor::aegis3d::blur_available() {
        return;
    }
    const GRID_W: usize = 160;
    const GRID_H: usize = 100;
    const MIN_STEP: usize = 4;
    static BACKDROP: crate::sync::Spinlock<[u32; GRID_W * GRID_H]> =
        crate::sync::Spinlock::new([0; GRID_W * GRID_H]);
    static BLUR_TMP: crate::sync::Spinlock<[u32; GRID_W * GRID_H]> =
        crate::sync::Spinlock::new([0; GRID_W * GRID_H]);

    let screen = Rect::new(0, 0, target.width, target.height);
    let Some(visible) = area.intersection(&screen) else {
        return;
    };
    if !target.is_valid() || visible.w == 0 || visible.h == 0 {
        return;
    }
    let step = visible
        .w
        .div_ceil(GRID_W - 1)
        .max(visible.h.div_ceil(GRID_H - 1))
        .max(MIN_STEP);
    let cols = (visible.w - 1).div_ceil(step) + 1;
    let rows = (visible.h - 1).div_ceil(step) + 1;
    let left = visible.x as usize;
    let top = visible.y as usize;
    let right = visible.right() as usize;
    let bottom = visible.bottom() as usize;
    let t_a = (tint_overlay >> 24) & 0xFF;
    let t_inv = 256 - t_a;
    let t_rb = (tint_overlay & 0x00FF_00FF) * t_a;
    let t_g = (tint_overlay & 0x0000_FF00) * t_a;

    let mut backdrop = BACKDROP.lock();
    let max_x = target.width - 1;
    let max_y = target.height - 1;
    let delta = step / 2;
    for row in 0..rows {
        let y = (top + row * step).min(bottom - 1);
        let yu = y.saturating_sub(delta);
        let yd = (y + delta).min(max_y);
        for col in 0..cols {
            let x = (left + col * step).min(right - 1);
            let xl = x.saturating_sub(delta);
            let xr = (x + delta).min(max_x);
            let h = avg_pixel(target.get_pixel(xl, y), target.get_pixel(xr, y));
            let v = avg_pixel(target.get_pixel(x, yu), target.get_pixel(x, yd));
            let mut px = avg_pixel(h, v);
            if t_a > 0 {
                let rb = ((t_rb + (px & 0x00FF_00FF) * t_inv + 0x0080_0080) >> 8) & 0x00FF_00FF;
                let g = ((t_g + (px & 0x0000_FF00) * t_inv + 0x0000_8000) >> 8) & 0x0000_FF00;
                px = 0xFF00_0000 | rb | g;
            }
            backdrop[row * GRID_W + col] = px;
        }
    }

    // Two separable [1, 2, 1]/4 Gaussian smoothing passes on the downsampled grid
    // eliminate coarse-grid aliasing and produce silky-smooth frosted glass.
    if cols >= 3 && rows >= 3 {
        let mut tmp = BLUR_TMP.lock();
        for _ in 0..3 {
            // Horizontal pass: backdrop -> tmp
            for r in 0..rows {
                let base = r * GRID_W;
                tmp[base] = avg_pixel(backdrop[base], backdrop[base + 1]);
                for c in 1..(cols - 1) {
                    let lr = avg_pixel(backdrop[base + c - 1], backdrop[base + c + 1]);
                    tmp[base + c] = avg_pixel(backdrop[base + c], lr);
                }
                tmp[base + cols - 1] = avg_pixel(backdrop[base + cols - 2], backdrop[base + cols - 1]);
            }
            // Vertical pass: tmp -> backdrop
            for c in 0..cols {
                backdrop[c] = avg_pixel(tmp[c], tmp[GRID_W + c]);
                for r in 1..(rows - 1) {
                    let ud = avg_pixel(tmp[(r - 1) * GRID_W + c], tmp[(r + 1) * GRID_W + c]);
                    backdrop[r * GRID_W + c] = avg_pixel(tmp[r * GRID_W + c], ud);
                }
                let last = (rows - 1) * GRID_W + c;
                backdrop[last] = avg_pixel(tmp[last - GRID_W], tmp[last]);
            }
        }
    }

    let fx_step = (256u32 << 8) / (step as u32);
    let fy_step = fx_step;
    let radius = radius.min(area.w / 2).min(area.h / 2);
    let r_sq = radius * radius;
    let mut row = 0usize;
    let mut fy = 0usize;
    let mut fy_acc = 0u32;

    for y in top..bottom {
        let next_row = (row + 1).min(rows - 1);
        let fy_w = fy_acc >> 8;
        let rel_y = (y as i32 - area.y) as usize;
        let dy = radius.saturating_sub(rel_y.min(area.h - 1 - rel_y) + 1);
        let dy_sq = dy * dy;
        let row_base = row * GRID_W;
        let next_base = next_row * GRID_W;
        let mut col = 0usize;
        let mut next_col = 1usize.min(cols - 1);
        let mut fx = 0usize;
        let mut fx_acc = 0u32;
        let mut l = interpolate_rgb_256(backdrop[row_base], backdrop[next_base], fy_w);
        let mut r = interpolate_rgb_256(
            backdrop[row_base + next_col],
            backdrop[next_base + next_col],
            fy_w,
        );
        unsafe {
            let dst_row = target.pixels.add(y * target.stride);
            if dy == 0 {
                for x in left..right {
                    *dst_row.add(x) = interpolate_rgb_256(l, r, fx_acc >> 8);
                    fx += 1;
                    fx_acc += fx_step;
                    if fx == step {
                        fx = 0;
                        fx_acc = 0;
                        col += 1;
                        next_col = (col + 1).min(cols - 1);
                        l = r;
                        r = interpolate_rgb_256(
                            backdrop[row_base + next_col],
                            backdrop[next_base + next_col],
                            fy_w,
                        );
                    }
                }
            } else {
                for x in left..right {
                    let rel_x = (x as i32 - area.x) as usize;
                    let dx = radius.saturating_sub(rel_x.min(area.w - 1 - rel_x) + 1);
                    if dx * dx + dy_sq <= r_sq {
                        *dst_row.add(x) = interpolate_rgb_256(l, r, fx_acc >> 8);
                    }
                    fx += 1;
                    fx_acc += fx_step;
                    if fx == step {
                        fx = 0;
                        fx_acc = 0;
                        col += 1;
                        next_col = (col + 1).min(cols - 1);
                        l = r;
                        r = interpolate_rgb_256(
                            backdrop[row_base + next_col],
                            backdrop[next_base + next_col],
                            fy_w,
                        );
                    }
                }
            }
        }
        fy += 1;
        fy_acc += fy_step;
        if fy == step {
            fy = 0;
            fy_acc = 0;
            row += 1;
        }
    }
}

/// Fast integer-only rounded rectangle for Glassy OFF mode.
fn flat_rounded_rect(
    target: &mut Surface,
    x0: usize,
    y0: usize,
    cw: usize,
    ch: usize,
    radius: usize,
    fill_color: u32,
    border_color: u32,
) {
    let stride = target.stride;
    let fa = (fill_color >> 24) & 0xFF;
    let ba = (border_color >> 24) & 0xFF;
    let r = radius.min(cw / 2).min(ch / 2) as isize;
    let r_outer_sq = r * r;
    let r_inner_sq = if r > 1 { (r - 1) * (r - 1) } else { 0 };
    let fr = (fill_color >> 16) & 0xFF;
    let fg = (fill_color >> 8) & 0xFF;
    let fb = fill_color & 0xFF;
    let br = (border_color >> 16) & 0xFF;
    let bg = (border_color >> 8) & 0xFF;
    let bb = border_color & 0xFF;

    for row in 0..ch {
        let dy_corner = if row < r as usize {
            r - 1 - row as isize
        } else if row >= ch - r as usize {
            (row - (ch - r as usize)) as isize
        } else {
            0
        };
        let row_edge = row == 0 || row + 1 == ch;
        let ptr = unsafe { target.pixels.add((y0 + row) * stride + x0) };
        for col in 0..cw {
            let dx_corner = if col < r as usize {
                r - 1 - col as isize
            } else if col >= cw - r as usize {
                (col - (cw - r as usize)) as isize
            } else {
                0
            };
            let is_border = if dx_corner != 0 && dy_corner != 0 {
                let dsq = dx_corner * dx_corner + dy_corner * dy_corner;
                if dsq > r_outer_sq {
                    continue;
                }
                dsq >= r_inner_sq
            } else {
                row_edge || col == 0 || col + 1 == cw
            };
            unsafe {
                let p = ptr.add(col);
                if is_border && ba != 0 {
                    *p = blend_swar(*p, br, bg, bb, ba);
                } else if fa != 0 {
                    *p = blend_swar(*p, fr, fg, fb, fa);
                }
            }
        }
    }
}

/// Draws a rounded translucent liquid glass rectangle at `(x, y)`, clipped to
/// the target, with pure fixed-point SDF AA, specular sheen, and rim caustic.
pub fn rounded_glass(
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
    let press = if crate::kernel::preferences::glassy_enabled() {
        action_fluid::liquid_press_sample(x, y, w, h)
    } else {
        None
    };
    let (px, py, pw, ph, p_cx, p_cy, p_int, p_rip_sq) =
        if let Some((cx, cy, swell, int, rip_p)) = press {
            let max_dim = w.max(h) as i32;
            let rip_r = ((max_dim * rip_p as i32) >> 8).max(8);
            (
                x - swell,
                y - swell,
                w + (swell as usize) * 2,
                h + (swell as usize) * 2,
                cx,
                cy,
                int,
                rip_r * rip_r,
            )
        } else {
            (x, y, w, h, 0, 0, 0, 0)
        };
    let x0 = px.max(0) as usize;
    let y0 = py.max(0) as usize;
    let x1 = ((px + pw as i32).max(0) as usize).min(target.width);
    let y1 = ((py + ph as i32).max(0) as usize).min(target.height);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (cw, ch) = (x1 - x0, y1 - y0);
    if !crate::kernel::preferences::glassy_enabled() {
        flat_rounded_rect(target, x0, y0, cw, ch, radius, fill_color, border_color);
        return;
    }

    let stride = target.stride;
    let fa = (fill_color >> 24) & 0xFF;
    let fr = (fill_color >> 16) & 0xFF;
    let fg = (fill_color >> 8) & 0xFF;
    let fb = fill_color & 0xFF;

    let ba = (border_color >> 24) & 0xFF;
    let br = (border_color >> 16) & 0xFF;
    let bg = (border_color >> 8) & 0xFF;
    let bb = border_color & 0xFF;

    let r = radius.min(cw / 2).min(ch / 2) as isize;
    let r_outer_sq = r * r;
    let r_aa_inner_sq = if r > 1 { (r - 1) * (r - 1) } else { 0 };
    let r_border_sq = if r > 2 { (r - 2) * (r - 2) } else { 0 };
    let sheen_rows = (ch / 2).max(1);
    let phase = ((crate::drivers::pit::get_ticks() / 8) as usize) & 63;

    for row in 0..ch {
        let dy_corner = if row < r as usize {
            r - 1 - row as isize
        } else if row >= ch - r as usize {
            (row - (ch - r as usize)) as isize
        } else {
            0
        };
        let is_top_rim = row == 0;
        let is_bot_rim = row + 1 == ch;
        let is_edge_row = is_top_rim || is_bot_rim;
        let dy_sq = dy_corner * dy_corner;

        let sheen = if row < sheen_rows {
            ((sheen_rows - row) * 28) / sheen_rows
        } else {
            0
        } as u32;
        let s_r = (fr + (sheen * 3) / 4).min(255);
        let s_g = (fg + sheen / 2).min(255);
        let s_b = (fb + sheen).min(255);
        let s_a = (fa + sheen / 3).min(255);

        let ptr = unsafe { target.pixels.add((y0 + row) * stride + x0) };
        if dy_corner == 0 && !is_edge_row {
            unsafe {
                if ba != 0 {
                    let caustic = SIN_LUT[(phase + (row >> 2)) & 63] as u32;
                    let rim_surge = p_int >> 1;
                    let ea = (ba + (caustic >> 3) + rim_surge).min(255);
                    *ptr = blend_swar(*ptr, br, bg, bb, ea);
                    if cw > 1 {
                        let rp = ptr.add(cw - 1);
                        *rp = blend_swar(*rp, br, bg, bb, ea);
                    }
                }
                if s_a != 0 && cw > 2 {
                    let slice = core::slice::from_raw_parts_mut(ptr.add(1), cw - 2);
                    let overlay = (s_a << 24) | (s_r << 16) | (s_g << 8) | s_b;
                    blend_row_const(slice, overlay);
                    if p_int > 0 && p_rip_sq > 0 {
                        let sy = (y0 + row) as i32;
                        let dy = sy - p_cy;
                        let dy2 = dy * dy;
                        if dy2 < p_rip_sq {
                            let boost_a = (p_int >> 1).min(132);
                            for col_i in 0..(cw - 2) {
                                let sx = (x0 + 1 + col_i) as i32;
                                let dx = sx - p_cx;
                                let d2 = dx * dx + dy2;
                                if d2 < p_rip_sq {
                                    let fall =
                                        (((p_rip_sq - d2) as u32) * boost_a) / (p_rip_sq as u32);
                                    if fall > 2 {
                                        slice[col_i] = blend_swar(slice[col_i], 216, 180, 255, fall);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            continue;
        }

        for col in 0..cw {
            let dx_corner = if col < r as usize {
                r - 1 - col as isize
            } else if col >= cw - r as usize {
                (col - (cw - r as usize)) as isize
            } else {
                0
            };
            unsafe {
                let p = ptr.add(col);
                if dx_corner != 0 && dy_corner != 0 {
                    let dsq = dx_corner * dx_corner + dy_sq;
                    if dsq > r_outer_sq {
                        continue;
                    }
                    if ba != 0 && dsq >= r_aa_inner_sq {
                        let aa_span = (r_outer_sq - r_aa_inner_sq).max(1) as u32;
                        let cov = (((r_outer_sq - dsq) as u32) * 255) / aa_span;
                        let caustic = SIN_LUT[(phase + ((col + row) >> 2)) & 63] as u32;
                        let ea = ((ba + (caustic >> 3)).min(255) * cov) >> 8;
                        *p = blend_swar(*p, br, bg, bb, ea);
                    } else if ba != 0 && dsq >= r_border_sq {
                        let caustic = SIN_LUT[(phase + ((col + row) >> 2)) & 63] as u32;
                        let rim_surge = p_int >> 1;
                        let ea = (ba + (caustic >> 3) + rim_surge).min(255);
                        *p = blend_swar(*p, br, bg, bb, ea);
                    } else if s_a != 0 {
                        *p = blend_swar(*p, s_r, s_g, s_b, s_a);
                    }
                } else {
                    let is_border = is_edge_row || col == 0 || col + 1 == cw;
                    if is_border && ba != 0 {
                        let caustic = SIN_LUT[(phase + ((col + row) >> 2)) & 63] as u32;
                        let boost = if is_top_rim { 26 } else { 0 };
                        let ea = (ba + (caustic >> 3) + boost).min(255);
                        let cr = (br + boost).min(255);
                        let cg = (bg + boost).min(255);
                        let cb = (bb + boost).min(255);
                        *p = blend_swar(*p, cr, cg, cb, ea);
                    } else if s_a != 0 {
                        *p = blend_swar(*p, s_r, s_g, s_b, s_a);
                    }
                }
            }
        }
    }
}
