//! Systemwide Font Engine and Manager for PurpleOS / Aegis64.
//!
//! Provides typography rendering, dynamic font face selection (Inter default,
//! Classic VGA fallback), weights (Regular, Bold), and subpixel anti-aliased
//! alpha blending.

use super::font8x16::FONT8X16;
use super::inter_font::{
    FONT_INTER_BOLD_8X16, FONT_INTER_BOLD_ALPHA, FONT_INTER_REGULAR_8X16, FONT_INTER_REGULAR_ALPHA,
};
use core::sync::atomic::{AtomicU8, Ordering};

#[path = "../../sdk/gui/inter.rs"]
pub mod inter;

pub const DESKTOP_HEIGHT: usize = inter::HEIGHT;
static INTER_READY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static mut DESKTOP_REGULAR: inter::Inter = inter::Inter::EMPTY;
static mut DESKTOP_BOLD: inter::Inter = inter::Inter::EMPTY;

/// Runs once on the boot CPU before the desktop or framebuffer console start.
pub fn init_desktop() {
    const REGULAR: &[u8] = include_bytes!("../../assets/fonts/Inter/Inter-Regular.ttf");
    const BOLD: &[u8] = include_bytes!("../../assets/fonts/Inter/Inter-Bold.ttf");
    let ready = unsafe {
        (&mut *(&raw mut DESKTOP_REGULAR)).load(REGULAR).is_some()
            && (&mut *(&raw mut DESKTOP_BOLD)).load(BOLD).is_some()
    };
    INTER_READY.store(ready, Ordering::Release);
    if ready {
        crate::drivers::serial::println("Typeface: Inter Regular and Bold outlines loaded");
    }
}

pub fn desktop_face(weight: FontWeight) -> Option<&'static inter::Inter> {
    if get_active_font() != FontFace::Inter || !INTER_READY.load(Ordering::Acquire) {
        return None;
    }
    let face = match weight {
        FontWeight::Regular => &raw const DESKTOP_REGULAR,
        FontWeight::Bold => &raw const DESKTOP_BOLD,
    };
    Some(unsafe { &*face })
}

pub fn text_width(text: &str, weight: FontWeight) -> usize {
    desktop_face(weight).map_or_else(
        || text.chars().take_while(|&c| c != '\0' && c != '\n').count() * FONT_WIDTH,
        |face| {
            text.chars()
                .take_while(|&c| c != '\0' && c != '\n')
                .map(|c| face.glyph(u8::try_from(c as u32).unwrap_or(b'?')).advance)
                .sum::<usize>()
                .div_ceil(inter::SUBPIXELS)
        },
    )
}

pub const FONT_WIDTH: usize = 8;
pub const FONT_HEIGHT: usize = 16;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FontFace {
    Inter,
    ClassicVga,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FontWeight {
    Regular,
    Bold,
}

pub static CURRENT_FONT: AtomicU8 = AtomicU8::new(0); // 0 = Inter, 1 = ClassicVga

#[inline(always)]
pub fn get_active_font() -> FontFace {
    match CURRENT_FONT.load(Ordering::Relaxed) {
        0 => FontFace::Inter,
        _ => FontFace::ClassicVga,
    }
}

pub fn set_active_font(face: FontFace) {
    let val = match face {
        FontFace::Inter => 0,
        FontFace::ClassicVga => 1,
    };
    CURRENT_FONT.store(val, Ordering::Relaxed);
}

#[inline(always)]
pub fn get_glyph_row(c: u8, row: usize, weight: FontWeight) -> u8 {
    if row >= FONT_HEIGHT {
        return 0;
    }
    let face = get_active_font();
    match face {
        FontFace::Inter => match weight {
            FontWeight::Regular => FONT_INTER_REGULAR_8X16[c as usize][row],
            FontWeight::Bold => FONT_INTER_BOLD_8X16[c as usize][row],
        },
        FontFace::ClassicVga => FONT8X16[c as usize][row],
    }
}

#[inline(always)]
pub fn get_glyph_alpha(c: u8, row: usize, col: usize, weight: FontWeight) -> u8 {
    if row >= FONT_HEIGHT || col >= FONT_WIDTH {
        return 0;
    }
    if c.is_ascii_graphic() || c == b' ' {
        if let Some(face) = desktop_face(weight) {
            let glyph = face.glyph(c);
            let advance = glyph.advance.div_ceil(inter::SUBPIXELS).max(1);
            let projected = advance.min(FONT_WIDTH);
            let left = (FONT_WIDTH - projected) / 2;
            if col < left || col >= left + projected {
                return 0;
            }
            // Integrate coverage over the console pixel so shrinking an outline
            // cannot drop a thin stroke between two point samples.
            let x0 = (col - left) * advance;
            let x1 = x0 + advance;
            let y0 = row * DESKTOP_HEIGHT;
            let y1 = y0 + DESKTOP_HEIGHT;
            let mut coverage = 0;
            for y in y0 / FONT_HEIGHT..y1.div_ceil(FONT_HEIGHT) {
                let dy = y1.min((y + 1) * FONT_HEIGHT) - y0.max(y * FONT_HEIGHT);
                for x in x0 / projected..x1.div_ceil(projected) {
                    let dx = x1.min((x + 1) * projected) - x0.max(x * projected);
                    let column = (x as isize - inter::Glyph::x_offset(0)) as usize;
                    let alpha = glyph.coverage[y].get(column).copied().unwrap_or(0);
                    coverage += usize::from(alpha) * dx * dy;
                }
            }
            let area = advance * DESKTOP_HEIGHT;
            return ((coverage + area / 2) / area) as u8;
        }
    }
    let face = get_active_font();
    match face {
        FontFace::Inter => match weight {
            FontWeight::Regular => FONT_INTER_REGULAR_ALPHA[c as usize][row][col],
            FontWeight::Bold => FONT_INTER_BOLD_ALPHA[c as usize][row][col],
        },
        FontFace::ClassicVga => {
            let bits = FONT8X16[c as usize][row];
            if (bits & (0x80 >> col)) != 0 {
                255
            } else {
                0
            }
        }
    }
}

/// Anti-alias alpha blend foreground pixel onto destination pixel
#[inline(always)]
pub fn blend_alpha(fg: u32, bg: u32, alpha: u8) -> u32 {
    let fg_a = (fg >> 24) & 0xFF;
    let a = if fg_a == 255 {
        alpha as u32
    } else {
        let m = alpha as u32 * fg_a + 127;
        (m + 1 + (m >> 8)) >> 8
    };
    if a == 255 {
        return fg | 0xFF00_0000;
    }
    if a == 0 {
        return bg;
    }

    let inv_a = 255 - a;
    let vr = ((fg >> 16) & 0xFF) * a + ((bg >> 16) & 0xFF) * inv_a + 127;
    let vg = ((fg >> 8) & 0xFF) * a + ((bg >> 8) & 0xFF) * inv_a + 127;
    let vb = (fg & 0xFF) * a + (bg & 0xFF) * inv_a + 127;

    let out_r = (vr + 1 + (vr >> 8)) >> 8;
    let out_g = (vg + 1 + (vg >> 8)) >> 8;
    let out_b = (vb + 1 + (vb >> 8)) >> 8;

    0xFF000000 | (out_r << 16) | (out_g << 8) | out_b
}

/// Standard draw_char for kernel framebuffers with anti-aliasing
pub fn draw_char(
    fb: &mut [u32],
    fb_width: usize,
    fb_height: usize,
    x: usize,
    y: usize,
    c: u8,
    fg: u32,
    bg: u32,
) {
    draw_char_antialiased(
        fb,
        fb_width,
        fb_height,
        x,
        y,
        c,
        fg,
        bg,
        bg == 0,
        FontWeight::Regular,
    );
}

/// High-fidelity anti-aliased character rasterizer with subpixel alpha blending
pub fn draw_char_antialiased(
    fb: &mut [u32],
    fb_width: usize,
    fb_height: usize,
    x: usize,
    y: usize,
    c: u8,
    fg: u32,
    bg: u32,
    transparent_bg: bool,
    weight: FontWeight,
) {
    if x + FONT_WIDTH > fb_width || y + FONT_HEIGHT > fb_height {
        return;
    }

    let face = get_active_font();
    match face {
        FontFace::Inter => {
            for row in 0..16 {
                let py = y + row;
                let fb_row_offset = py * fb_width + x;
                for col in 0..8 {
                    let a = get_glyph_alpha(c, row, col, weight);
                    let px_idx = fb_row_offset + col;
                    if a > 0 {
                        let dst = if transparent_bg { fb[px_idx] } else { bg };
                        fb[px_idx] = blend_alpha(fg, dst, a);
                    } else if !transparent_bg {
                        fb[px_idx] = bg;
                    }
                }
            }
        }
        FontFace::ClassicVga => {
            let glyph = FONT8X16[c as usize];
            for row in 0..16 {
                let bits = glyph[row];
                let py = y + row;
                let fb_row_offset = py * fb_width + x;
                for col in 0..8 {
                    let is_fg = (bits & (0x80 >> col)) != 0;
                    let px_idx = fb_row_offset + col;
                    if is_fg {
                        fb[px_idx] = fg;
                    } else if !transparent_bg {
                        fb[px_idx] = bg;
                    }
                }
            }
        }
    }
}
