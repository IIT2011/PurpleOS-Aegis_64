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
    let rb = (((src & 0x00FF_00FF) * src_a + (dst & 0x00FF_00FF) * inv + 0x0080_0080) >> 8) & 0x00FF_00FF;
    let g = (((src & 0x0000_FF00) * src_a + (dst & 0x0000_FF00) * inv + 0x0000_8000) >> 8) & 0x0000_FF00;
    let dst_a = (dst >> 24) & 0xFF;
    let out_a = (src_a + ((dst_a * inv) >> 8)).min(255);
    (out_a << 24) | rb | g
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
        let rb = ((s_rb + (d & 0x00FF_00FF) * inv + 0x0080_0080) >> 8) & 0x00FF_00FF;
        let g = ((s_g + (d & 0x0000_FF00) * inv + 0x0000_8000) >> 8) & 0x0000_FF00;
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

/// Soft rounded drop shadow — delegated to `crate::glassy::subengines::surface_glass`.
#[inline]
pub fn render_drop_shadow(dst: &mut Surface, window_rect: Rect, shadow_margin: usize) {
    crate::glassy::subengines::surface_glass::render_drop_shadow(dst, window_rect, shadow_margin);
}

pub fn gray_level(color: u32) -> u32 {
    let red = (color >> 16) & 0xff;
    let green = (color >> 8) & 0xff;
    let blue = color & 0xff;
    (red * 77 + green * 150 + blue * 29 + 128) >> 8
}

/// Blur the already composited pixels beneath a glass panel — delegated to Glassy Engine.
#[inline]
pub fn frost_backdrop(target: &mut Surface, area: Rect, radius: usize) {
    crate::glassy::subengines::surface_glass::frost_backdrop(target, area, radius);
}

/// Blur the backdrop beneath a glass panel and fuse a constant ARGB tint overlay —
/// delegated to `crate::glassy::subengines::surface_glass`.
#[inline]
pub fn frost_backdrop_tinted(target: &mut Surface, area: Rect, radius: usize, tint_overlay: u32) {
    crate::glassy::subengines::surface_glass::frost_backdrop_tinted(target, area, radius, tint_overlay);
}
