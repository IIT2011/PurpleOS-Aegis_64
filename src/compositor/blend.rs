//! High-Performance Porter-Duff Alpha Blending and Gradient Engine.
//!
//! Implements SourceOver composite equations, smooth vertical linear gradients,
//! soft alpha window drop shadows, and window border highlights for Aegis64.

use super::surface::{Rect, Surface};

/// Fast SourceOver Porter-Duff alpha blending without hardware division:
/// `out = src * alpha + dst * (1 - alpha)`
#[inline(always)]
pub fn blend_pixels(src: u32, dst: u32) -> u32 {
    blend_pixels_coverage(src, dst)
}

/// SourceOver blend for mask coverage and image edges. Coverage alpha is
/// antialiasing, not a translucent surface, so preserve it in software mode.
#[inline(always)]
pub fn blend_pixels_coverage(src: u32, dst: u32) -> u32 {
    let src_a = (src >> 24) & 0xFF;
    if src_a == 255 {
        return src;
    }
    if src_a == 0 {
        return dst;
    }

    // SWAR packed RB and AG SourceOver blend (cuts shifts/masks/multiplies in half).
    let inv = 256 - src_a;
    let rb = (((src & 0x00FF_00FF) * src_a + (dst & 0x00FF_00FF) * inv) >> 8) & 0x00FF_00FF;
    let g = (((src & 0x0000_FF00) * src_a + (dst & 0x0000_FF00) * inv) >> 8) & 0x0000_FF00;
    let dst_a = (dst >> 24) & 0xFF;
    let out_a = (src_a + ((dst_a * inv) >> 8)).min(255);
    (out_a << 24) | rb | g
}

#[inline(always)]
fn avg_pixel(c1: u32, c2: u32) -> u32 {
    // Branchless SWAR 50/50 average of two pixels (opaque output).
    ((c1 & c2) + (((c1 ^ c2) & 0xFEFE_FEFE) >> 1)) | 0xFF00_0000
}

#[inline(always)]
fn interpolate_rgb_256(c1: u32, c2: u32, weight: u32) -> u32 {
    // Fast SWAR RGB interpolation for opaque backdrops (no alpha channel math).
    let inv = 256 - weight;
    let rb = (((c1 & 0x00FF_00FF) * inv + (c2 & 0x00FF_00FF) * weight) >> 8) & 0x00FF_00FF;
    let g = (((c1 & 0x0000_FF00) * inv + (c2 & 0x0000_FF00) * weight) >> 8) & 0x0000_FF00;
    0xFF00_0000 | rb | g
}

/// Fast SWAR Porter-Duff SourceOver blend of a constant ARGB overlay over a row.
#[inline(always)]
pub fn blend_row_const(dst: &mut [u32], overlay: u32) {
    let a = (overlay >> 24) & 0xFF;
    if a == 0 {
        return;
    }
    if a == 255 {
        dst.fill(overlay);
        return;
    }
    let inv = 256 - a;
    let s_rb = (overlay & 0x00FF_00FF) * a;
    let s_g = (overlay & 0x0000_FF00) * a;
    for p in dst.iter_mut() {
        let d = *p;
        let rb = ((s_rb + (d & 0x00FF_00FF) * inv) >> 8) & 0x00FF_00FF;
        let g = ((s_g + (d & 0x0000_FF00) * inv) >> 8) & 0x0000_FF00;
        *p = 0xFF00_0000 | rb | g;
    }
}

/// Linear color interpolation between c1 (factor = 0) and c2 (factor = max)
#[inline(always)]
pub fn interpolate_color(c1: u32, c2: u32, factor: usize, max: usize) -> u32 {
    if max == 0 {
        return c1;
    }
    let t = factor.min(max) as u32;
    let inv = (max - factor.min(max)) as u32;
    let max_u32 = max as u32;

    let r1 = (c1 >> 16) & 0xFF;
    let g1 = (c1 >> 8) & 0xFF;
    let b1 = c1 & 0xFF;
    let a1 = (c1 >> 24) & 0xFF;

    let r2 = (c2 >> 16) & 0xFF;
    let g2 = (c2 >> 8) & 0xFF;
    let b2 = c2 & 0xFF;
    let a2 = (c2 >> 24) & 0xFF;

    let r = (r1 * inv + r2 * t) / max_u32;
    let g = (g1 * inv + g2 * t) / max_u32;
    let b = (b1 * inv + b2 * t) / max_u32;
    let a = (a1 * inv + a2 * t) / max_u32;

    (a << 24) | (r << 16) | (g << 8) | b
}

/// Scale existing pixel's alpha channel
#[inline(always)]
pub fn scale_alpha(color: u32, alpha_scale: u8) -> u32 {
    let a = ((color >> 24) & 0xFF) * (alpha_scale as u32) / 255;
    (a << 24) | (color & 0x00FFFFFF)
}

/// Render a smooth vertical color gradient across a rectangular area
pub fn render_vertical_gradient(dst: &mut Surface, rect: Rect, top_color: u32, bottom_color: u32) {
    if !dst.is_valid() || rect.w == 0 || rect.h == 0 {
        return;
    }

    let y1 = rect.y.max(0) as usize;
    let y2 = (rect.bottom().max(0) as usize).min(dst.height);
    let x1 = rect.x.max(0) as usize;
    let x2 = (rect.right().max(0) as usize).min(dst.width);

    if y1 >= y2 || x1 >= x2 {
        return;
    }

    let total_h = rect.h.max(1);
    let width = x2 - x1;

    for y in y1..y2 {
        let factor = (y as i32 - rect.y).max(0) as usize;
        let color = interpolate_color(top_color, bottom_color, factor, total_h);

        unsafe {
            let row_ptr = dst.pixels.add(y * dst.stride + x1);
            for x in 0..width {
                *row_ptr.add(x) = color;
            }
        }
    }
}

/// Render a soft rounded alpha drop shadow around a surface.
/// Skipped in Glassy OFF mode so panels/dock stay purely rounded with zero black box.
pub fn render_drop_shadow(dst: &mut Surface, window_rect: Rect, shadow_margin: usize) {
    if !dst.is_valid() || shadow_margin == 0 || !crate::kernel::preferences::glassy_enabled() {
        return;
    }

    let m = shadow_margin as i32;
    // Outer bounding box including shadows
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
    let inv_m_sq = (64u32 << 16) / (m_sq as u32);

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
                    // Smooth rounded falloff (no square corners).
                    let remain = (m_sq - d_sq) as u32;
                    let alpha = (remain * inv_m_sq) >> 16;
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
pub fn gray_level(color: u32) -> u32 {
    let red = (color >> 16) & 0xff;
    let green = (color >> 8) & 0xff;
    let blue = color & 0xff;
    (red * 77 + green * 150 + blue * 29 + 128) >> 8
}

/// Blur the already composited pixels beneath a glass panel. The scratch grid
/// is bounded independently of screen resolution and captured before drawing.
pub fn frost_backdrop(target: &mut Surface, area: Rect, radius: usize) {
    frost_backdrop_tinted(target, area, radius, 0);
}

/// Blur the backdrop beneath a glass panel and fuse a constant ARGB tint overlay
/// directly onto the coarse backdrop grid (eliminating a full-screen tint pass).
pub fn frost_backdrop_tinted(target: &mut Surface, area: Rect, radius: usize, tint_overlay: u32) {
    if !crate::kernel::preferences::glassy_enabled() {
        return;
    }
    // Capability comes from the selected Aegis3D backend; a backend without
    // blur-chain support must not pretend to frost.
    if !super::aegis3d::blur_available() {
        return;
    }
    const GRID_W: usize = 80;
    const GRID_H: usize = 36;
    const MIN_STEP: usize = 6;
    static BACKDROP: crate::sync::Spinlock<[u32; GRID_W * GRID_H]> =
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
                let rb = ((t_rb + (px & 0x00FF_00FF) * t_inv) >> 8) & 0x00FF_00FF;
                let g = ((t_g + (px & 0x0000_FF00) * t_inv) >> 8) & 0x0000_FF00;
                px = 0xFF00_0000 | rb | g;
            }
            backdrop[row * GRID_W + col] = px;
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
                // Interior fast path: 1 vertical lerp per `step` px, 1 horizontal lerp per px,
                // zero Spinlock, zero bounds checks, zero divisions.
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
