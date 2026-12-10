//! Heavyweight pure-integer 3-pass separable Gaussian/box blur engine,
//! animated aurora backdrop generator, frosted glass grain, and Night Light filter.

use crate::abi::FrameBuffer;
use crate::gfx::{argb, blend_pixel, rgb, with_alpha};

pub struct BlurEngine {
    pub bg: FrameBuffer,
    pub scratch: FrameBuffer,
}

impl BlurEngine {
    pub fn new(w: u32, h: u32) -> Option<Self> {
        let bg = FrameBuffer::new(w, h)?;
        let scratch = FrameBuffer::new(w, h)?;
        Some(Self { bg, scratch })
    }

    pub fn resize(&mut self, w: u32, h: u32) -> bool {
        self.bg.resize(w, h) && self.scratch.resize(w, h)
    }

    /// Generates an animated multi-orb aurora backdrop and applies 3-pass separable blur.
    pub fn render_and_blur(&mut self, tick: u32, theme: u8, blur_radius: i32, aero_alpha: u8) {
        let w = self.bg.width as i32;
        let h = self.bg.height as i32;
        if w <= 0 || h <= 0 {
            return;
        }

        let (base_r, base_g, base_b, orb1, orb2, orb3) = match theme {
            0 => (0x12, 0x0C, 0x20, (0x93, 0x33, 0xEA), (0x4F, 0x46, 0xE5), (0xDB, 0x27, 0x77)), // Obsidian Plum
            1 => (0x16, 0x0E, 0x29, (0xA8, 0x55, 0xF7), (0x7C, 0x3A, 0xED), (0x38, 0xBD, 0xF8)), // Royal Amethyst
            2 => (0x0B, 0x10, 0x26, (0x63, 0x66, 0xF1), (0x3B, 0x82, 0xF6), (0xA8, 0x55, 0xF7)), // Midnight Indigo
            _ => (0x1B, 0x0A, 0x26, (0xC0, 0x26, 0xD3), (0x93, 0x33, 0xEA), (0xF4, 0x3F, 0x5E)), // Neon Violet
        };

        // Animated orb centers using integer triangle waves
        let t1 = tri_wave((tick as i32) * 2, 240);
        let t2 = tri_wave((tick as i32) * 3 + 70, 240);
        let t3 = tri_wave((tick as i32) + 140, 240);

        let o1x = (w * (20 + (t1 * 30) / 240)) / 100;
        let o1y = (h * (22 + (t2 * 25) / 240)) / 100;
        let o2x = (w * (78 - (t2 * 26) / 240)) / 100;
        let o2y = (h * (30 + (t3 * 30) / 240)) / 100;
        let o3x = (w * (48 + (t3 * 22) / 240)) / 100;
        let o3y = (h * (82 - (t1 * 24) / 240)) / 100;

        let r1_sq = ((w.min(h) * 48) / 100).max(40);
        let r1_sq = r1_sq * r1_sq;
        let r2_sq = ((w.min(h) * 44) / 100).max(40);
        let r2_sq = r2_sq * r2_sq;
        let r3_sq = ((w.min(h) * 40) / 100).max(40);
        let r3_sq = r3_sq * r3_sq;
        let recip1 = ((140i64) << 16) / (r1_sq as i64);
        let recip2 = ((120i64) << 16) / (r2_sq as i64);
        let recip3 = ((110i64) << 16) / (r3_sq as i64);

        let bg_slice = self.bg.as_mut_slice();
        for py in 0..h {
            let dy1 = py - o1y;
            let dy2 = py - o2y;
            let dy3 = py - o3y;
            let dy1_sq = dy1 * dy1;
            let dy2_sq = dy2 * dy2;
            let dy3_sq = dy3 * dy3;
            let row = (py as usize) * (w as usize);
            for px in 0..w {
                let dx1 = px - o1x;
                let dx2 = px - o2x;
                let dx3 = px - o3x;

                let d1 = dx1 * dx1 + dy1_sq;
                let d2 = dx2 * dx2 + dy2_sq;
                let d3 = dx3 * dx3 + dy3_sq;

                let mut r = base_r as i32;
                let mut g = base_g as i32;
                let mut b = base_b as i32;

                if d1 < r1_sq {
                    let w1 = (((r1_sq - d1) as i64 * recip1) >> 16) as i32;
                    r += (orb1.0 as i32 * w1) >> 8;
                    g += (orb1.1 as i32 * w1) >> 8;
                    b += (orb1.2 as i32 * w1) >> 8;
                }
                if d2 < r2_sq {
                    let w2 = (((r2_sq - d2) as i64 * recip2) >> 16) as i32;
                    r += (orb2.0 as i32 * w2) >> 8;
                    g += (orb2.1 as i32 * w2) >> 8;
                    b += (orb2.2 as i32 * w2) >> 8;
                }
                if d3 < r3_sq {
                    let w3 = (((r3_sq - d3) as i64 * recip3) >> 16) as i32;
                    r += (orb3.0 as i32 * w3) >> 8;
                    g += (orb3.1 as i32 * w3) >> 8;
                    b += (orb3.2 as i32 * w3) >> 8;
                }

                bg_slice[row + (px as usize)] = argb(
                    aero_alpha,
                    r.clamp(0, 255) as u8,
                    g.clamp(0, 255) as u8,
                    b.clamp(0, 255) as u8,
                );
            }
        }

        // 3-pass separable box blur (converges to smooth Gaussian blur)
        let rad = blur_radius.clamp(0, 24);
        if rad > 0 {
            let pass_rad = (rad / 2).max(1);
            for _ in 0..3 {
                box_blur_h(self.bg.as_slice(), self.scratch.as_mut_slice(), w, h, pass_rad, aero_alpha);
                box_blur_v(self.scratch.as_slice(), self.bg.as_mut_slice(), w, h, pass_rad, aero_alpha);
            }
        }
    }

    /// Runs an isolated heavy blur stress pass for the Developer Benchmark tool.
    pub fn run_stress_passes(&mut self, passes: usize, radius: i32) {
        let w = self.bg.width as i32;
        let h = self.bg.height as i32;
        if w <= 0 || h <= 0 {
            return;
        }
        let rad = radius.clamp(2, 20);
        for _ in 0..passes {
            box_blur_h(self.bg.as_slice(), self.scratch.as_mut_slice(), w, h, rad, 0xE6);
            box_blur_v(self.scratch.as_slice(), self.bg.as_mut_slice(), w, h, rad, 0xE6);
        }
    }
}

#[inline]
fn tri_wave(x: i32, period: i32) -> i32 {
    let m = x.rem_euclid(period * 2);
    if m < period {
        m
    } else {
        period * 2 - m
    }
}

/// O(W * H) horizontal sliding-window box blur using fixed-point reciprocal.
fn box_blur_h(src: &[u32], dst: &mut [u32], w: i32, h: i32, r: i32, alpha: u8) {
    let win = (r * 2 + 1) as u32;
    let recip = (1u32 << 16) / win + 1;
    let alpha_bits = (alpha as u32) << 24;
    for y in 0..h {
        let row = (y as usize) * (w as usize);
        let mut sr = 0i32;
        let mut sg = 0i32;
        let mut sb = 0i32;

        for k in -r..=r {
            let sx = k.clamp(0, w - 1) as usize;
            let p = src[row + sx];
            sr += ((p >> 16) & 0xFF) as i32;
            sg += ((p >> 8) & 0xFF) as i32;
            sb += (p & 0xFF) as i32;
        }

        for x in 0..w {
            let rv = (((sr as u32) * recip) >> 16).min(255);
            let gv = (((sg as u32) * recip) >> 16).min(255);
            let bv = (((sb as u32) * recip) >> 16).min(255);
            dst[row + (x as usize)] = alpha_bits | (rv << 16) | (gv << 8) | bv;

            let add_x = (x + r + 1).clamp(0, w - 1) as usize;
            let sub_x = (x - r).clamp(0, w - 1) as usize;
            let pa = src[row + add_x];
            let ps = src[row + sub_x];
            sr += ((pa >> 16) & 0xFF) as i32 - ((ps >> 16) & 0xFF) as i32;
            sg += ((pa >> 8) & 0xFF) as i32 - ((ps >> 8) & 0xFF) as i32;
            sb += (pa & 0xFF) as i32 - (ps & 0xFF) as i32;
        }
    }
}

/// O(W * H) vertical sliding-window box blur using fixed-point reciprocal.
fn box_blur_v(src: &[u32], dst: &mut [u32], w: i32, h: i32, r: i32, alpha: u8) {
    let win = (r * 2 + 1) as u32;
    let recip = (1u32 << 16) / win + 1;
    let alpha_bits = (alpha as u32) << 24;
    let wu = w as usize;
    for x in 0..w {
        let xu = x as usize;
        let mut sr = 0i32;
        let mut sg = 0i32;
        let mut sb = 0i32;

        for k in -r..=r {
            let sy = (k.clamp(0, h - 1) as usize) * wu;
            let p = src[sy + xu];
            sr += ((p >> 16) & 0xFF) as i32;
            sg += ((p >> 8) & 0xFF) as i32;
            sb += (p & 0xFF) as i32;
        }

        for y in 0..h {
            let rv = (((sr as u32) * recip) >> 16).min(255);
            let gv = (((sg as u32) * recip) >> 16).min(255);
            let bv = (((sb as u32) * recip) >> 16).min(255);
            dst[(y as usize) * wu + xu] = alpha_bits | (rv << 16) | (gv << 8) | bv;

            let add_y = ((y + r + 1).clamp(0, h - 1) as usize) * wu;
            let sub_y = ((y - r).clamp(0, h - 1) as usize) * wu;
            let pa = src[add_y + xu];
            let ps = src[sub_y + xu];
            sr += ((pa >> 16) & 0xFF) as i32 - ((ps >> 16) & 0xFF) as i32;
            sg += ((pa >> 8) & 0xFF) as i32 - ((ps >> 8) & 0xFF) as i32;
            sb += (pa & 0xFF) as i32 - (ps & 0xFF) as i32;
        }
    }
}

/// Blits the blurred backdrop with subtle frosted micro-grain onto the main framebuffer.
pub fn blit_frosted_backdrop(dst: &mut [u32], blur_src: &[u32], w: i32, h: i32, grain: bool) {
    let len = ((w as usize).saturating_mul(h as usize)).min(dst.len()).min(blur_src.len());
    if !grain {
        dst[..len].copy_from_slice(&blur_src[..len]);
        return;
    }
    for i in 0..len {
        let p = blur_src[i];
        let a = (p >> 24) & 0xFF;
        // Fast deterministic hash noise (-4..+3) for frosted glass texture
        let hash = ((i as u32).wrapping_mul(2654435761)) >> 29;
        let delta = (hash as i32) - 4;
        let r = (((p >> 16) & 0xFF) as i32 + delta).clamp(0, 255) as u8;
        let g = (((p >> 8) & 0xFF) as i32 + delta).clamp(0, 255) as u8;
        let b = ((p & 0xFF) as i32 + delta).clamp(0, 255) as u8;
        dst[i] = argb(a as u8, r, g, b);
    }
}

/// Applies Night Light warm color temperature shift across the framebuffer.
pub fn apply_night_light(buf: &mut [u32], warmth: i32) {
    if warmth <= 0 {
        return;
    }
    let blue_cut = (warmth * 75) / 100;
    let green_cut = (warmth * 22) / 100;
    for px in buf.iter_mut() {
        let p = *px;
        let a = (p >> 24) & 0xFF;
        if a == 0 {
            continue;
        }
        let r = (p >> 16) & 0xFF;
        let g = (((p >> 8) & 0xFF) as i32 * (255 - green_cut)) >> 8;
        let b = ((p & 0xFF) as i32 * (255 - blue_cut)) >> 8;
        *px = argb(a as u8, r as u8, g as u8, b as u8);
    }
}

/// Helper to draw a frosted card with subtle specular top edge.
pub fn draw_frosted_card(
    buf: &mut [u32],
    bw: i32,
    bh: i32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    r: i32,
    tint: u32,
    border: u32,
) {
    crate::gfx::fill_rounded_rect(buf, bw, bh, x, y, w, h, r, tint);
    crate::gfx::stroke_rounded_rect(buf, bw, bh, x, y, w, h, r, border);
    // Specular highlight along top inner rim
    let rim = with_alpha(rgb(0xFF, 0xFF, 0xFF), 0x24);
    for px in (x + r).max(0)..(x + w - r).min(bw) {
        if y + 1 >= 0 && y + 1 < bh {
            blend_pixel(buf, bw, px, y + 1, rim);
        }
    }
}
