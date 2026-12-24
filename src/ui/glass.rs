//! High-speed fixed-point Liquid Glass primitive for Purple OS.
//!
//! Renders every rounded glass surface (dock, icons, App Menu, panels, cards,
//! pills, keycaps) with analytical corner SDF anti-aliasing, a translucent
//! vertical specular face sheen, and a crisp traveling rim caustic highlight
//! driven by an integer lookup table — zero floating-point math, zero heap
//! allocations, and zero resize thrashing.

use crate::compositor::surface::Surface;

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
fn blend_swar(dst: u32, r: u32, g: u32, b: u32, a: u32) -> u32 {
    if a == 0 {
        return dst;
    }
    if a >= 255 {
        return 0xFF00_0000 | (r << 16) | (g << 8) | b;
    }
    let inv = 256 - a;
    let s_rb = (r << 16) | b;
    let rb = ((s_rb * a + (dst & 0x00FF_00FF) * inv) >> 8) & 0x00FF_00FF;
    let gg = (((g << 8) * a + (dst & 0x0000_FF00) * inv) >> 8) & 0x0000_FF00;
    0xFF00_0000 | rb | gg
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

/// Draws a rounded translucent liquid glass rectangle at (`x`, `y`), clipped to
/// the target, with pure fixed-point SDF AA, specular sheen, and rim caustic.
pub(crate) fn rounded_glass(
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
        crate::compositor::motion::liquid_press_sample(x, y, w, h)
    } else {
        None
    };
    let (px, py, pw, ph, p_cx, p_cy, p_int, p_rip_sq) = if let Some((cx, cy, swell, int, rip_p)) = press {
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

        // Subtle luminous vertical glass sheen on top half (catches overhead nebula light)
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
            // Fast interior scanline: zero corner SDF math!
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
                    crate::compositor::blend::blend_row_const(slice, overlay);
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
                                    let fall = (((p_rip_sq - d2) as u32) * boost_a) / (p_rip_sq as u32);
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
