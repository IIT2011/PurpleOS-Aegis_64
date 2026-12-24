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

    let inv_a = 255 - src_a;
    let src_r = (src >> 16) & 0xFF;
    let src_g = (src >> 8) & 0xFF;
    let src_b = src & 0xFF;

    let dst_r = (dst >> 16) & 0xFF;
    let dst_g = (dst >> 8) & 0xFF;
    let dst_b = dst & 0xFF;
    let dst_a = (dst >> 24) & 0xFF;

    let rr = src_r * src_a + dst_r * inv_a;
    let gg = src_g * src_a + dst_g * inv_a;
    let bb = src_b * src_a + dst_b * inv_a;
    let aa = dst_a * inv_a;

    let out_r = (rr + 1 + (rr >> 8)) >> 8;
    let out_g = (gg + 1 + (gg >> 8)) >> 8;
    let out_b = (bb + 1 + (bb >> 8)) >> 8;
    let out_a = (src_a + ((aa + 1 + (aa >> 8)) >> 8)).min(255);

    (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b
}

#[inline(always)]
fn interpolate_256(c1: u32, c2: u32, weight: u32) -> u32 {
    let inv = 256 - weight;
    let r = (((c1 >> 16) & 0xFF) * inv + ((c2 >> 16) & 0xFF) * weight) >> 8;
    let g = (((c1 >> 8) & 0xFF) * inv + ((c2 >> 8) & 0xFF) * weight) >> 8;
    let b = ((c1 & 0xFF) * inv + (c2 & 0xFF) * weight) >> 8;
    let a = (((c1 >> 24) & 0xFF) * inv + ((c2 >> 24) & 0xFF) * weight) >> 8;
    (a << 24) | (r << 16) | (g << 8) | b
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
                    let remain = (m_sq - d_sq) as u64;
                    let alpha = ((remain * 64) / m_sq as u64) as u32;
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
    let mut backdrop = BACKDROP.lock();
    for row in 0..rows {
        let y = (top + row * step).min(bottom - 1);
        for col in 0..cols {
            let x = (left + col * step).min(right - 1);
            let delta = step / 2;
            let point = |px: usize, py: usize| {
                target.get_pixel(px.min(target.width - 1), py.min(target.height - 1))
            };
            let h = interpolate_color(point(x.saturating_sub(delta), y), point(x + delta, y), 1, 2);
            let v = interpolate_color(point(x, y.saturating_sub(delta)), point(x, y + delta), 1, 2);
            backdrop[row * GRID_W + col] = interpolate_color(h, v, 1, 2);
        }
    }
    let mut x_weights = [0u32; 512];
    let mut cached_fx = false;
    let vis_w = right - left;
    if vis_w <= x_weights.len() {
        for x in left..right {
            let fx = (x - left) % step;
            x_weights[x - left] = ((fx * 256) / step) as u32;
        }
        cached_fx = true;
    }

    let radius = radius.min(area.w / 2).min(area.h / 2);
    let r_sq = radius * radius;
    for y in top..bottom {
        let row = (y - top) / step;
        let next_row = (row + 1).min(rows - 1);
        let fy = (y - top) % step;
        let fy_w = ((fy * 256) / step) as u32;
        let rel_y = (y as i32 - area.y) as usize;
        let dy = radius.saturating_sub(rel_y.min(area.h - 1 - rel_y) + 1);
        let dy_sq = dy * dy;
        unsafe {
            let dst_row = target.pixels.add(y * target.stride);
            for x in left..right {
                let rel_x = (x as i32 - area.x) as usize;
                let dx = radius.saturating_sub(rel_x.min(area.w - 1 - rel_x) + 1);
                if dx * dx + dy_sq > r_sq {
                    continue;
                }
                let col = (x - left) / step;
                let next_col = (col + 1).min(cols - 1);
                let fx_w = if cached_fx {
                    x_weights[x - left]
                } else {
                    (((x - left) % step) * 256 / step) as u32
                };
                let a = interpolate_256(
                    backdrop[row * GRID_W + col],
                    backdrop[row * GRID_W + next_col],
                    fx_w,
                );
                let b = interpolate_256(
                    backdrop[next_row * GRID_W + col],
                    backdrop[next_row * GRID_W + next_col],
                    fx_w,
                );
                *dst_row.add(x) = interpolate_256(a, b, fy_w);
            }
        }
    }
}
