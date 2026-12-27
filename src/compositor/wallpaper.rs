//! Background-only Purple nebula wallpaper with dynamic display scaling.

use super::surface::{Rect, Surface};
use crate::sync::Spinlock;
use core::sync::atomic::{AtomicU8, Ordering};

const RAW_MAGIC: &[u8; 8] = b"PWRAW001";
const RAW_HEADER_SIZE: usize = 16;
const BYTES_PER_PIXEL: usize = 3;

static WALLPAPER_ASSET: &[u8] = include_bytes!("../../assets/wallpapers/purple_nebula.pwraw");
static WALLPAPER_CACHE: Spinlock<Option<Surface>> = Spinlock::new(None);
static CACHED_VARIANT: AtomicU8 = AtomicU8::new(u8::MAX);

pub struct Wallpaper;

impl Wallpaper {
    /// Render the wallpaper at the target surface's active display dimensions.
    pub fn render_to_surface(target: &mut Surface) {
        if !target.is_valid() {
            return;
        }

        let screen = Rect::new(0, 0, target.width, target.height);
        Self::restore_regions(target, &[screen]);
    }

    /// Restore the wallpaper beneath damaged desktop regions.
    pub fn restore_regions(target: &mut Surface, regions: &[Rect]) {
        let variant = Self::selected_variant();
        let mut cache = WALLPAPER_CACHE.lock();
        let needs_redraw = match *cache {
            Some(ref surface) => {
                surface.width != target.width
                    || surface.height != target.height
                    || CACHED_VARIANT.load(Ordering::Relaxed) != variant
            }
            None => true,
        };

        if needs_redraw {
            if let Some(mut old_surface) = cache.take() {
                old_surface.destroy();
            }

            if let Some(mut surface) = Surface::new(target.width, target.height) {
                if Self::render_variant(&mut surface, variant) {
                    *cache = Some(surface);
                    CACHED_VARIANT.store(variant, Ordering::Relaxed);
                } else {
                    surface.destroy();
                }
            }
        }

        if let Some(ref cached_surface) = *cache {
            let screen = Rect::new(0, 0, target.width, target.height);
            for rect in regions {
                if let Some(rect) = rect.intersection(&screen) {
                    let x = rect.x as usize;
                    for y in rect.y as usize..rect.bottom() as usize {
                        unsafe {
                            let src = cached_surface.pixels.add(y * cached_surface.stride + x);
                            let dst = target.pixels.add(y * target.stride + x);
                            core::ptr::copy_nonoverlapping(src, dst, rect.w);
                        }
                    }
                }
            }
        } else if !Self::render_variant(target, variant) {
            target.clear(super::pipeline::COLOR_ROOT_CANVAS);
        }
    }

    /// Scale with a center crop, preserving the wallpaper's aspect ratio.
    /// The target dimensions come from the active framebuffer, never a preset mode.
    pub fn render_scaled(target: &mut Surface) -> bool {
        Self::render_variant(target, Self::selected_variant())
    }

    fn selected_variant() -> u8 {
        let mut value = [0u8; 4];
        let Ok(Some(length)) = crate::kernel::preferences::get(b"desktop.wallpaper", &mut value)
        else {
            return 0;
        };
        if length == 1 && (b'0'..=b'2').contains(&value[0]) {
            value[0] - b'0'
        } else {
            0
        }
    }

    fn render_variant(target: &mut Surface, variant: u8) -> bool {
        if !target.is_valid() {
            return false;
        }

        if variant != 0 {
            // Smooth multi-orb organic mesh gradient (flagship Aurora / Velvet Obsidian look).
            let (base_top, base_bot, orb1_c, orb2_c, orb3_c) = if variant == 1 {
                // Midnight Sapphire & Aurora Cyan-Violet
                (0xFF05060A, 0xFF0E1018, 0xFF334155, 0xFF475569, 0xFF1E293B)
            } else {
                // Obsidian Amethyst & Rose-Magenta Nebula
                (0xFF0B0616, 0xFF1E0B2E, 0xFF8B5CF6, 0xFFEC4899, 0xFF3B82F6)
            };
            let w = target.width.max(1);
            let h = target.height.max(1);
            let denom = h.saturating_sub(1).max(1);
            let (o1x, o1y) = (w / 4, h / 3);
            let (o2x, o2y) = (w * 3 / 4, h / 4);
            let (o3x, o3y) = (w / 2, h * 4 / 5);
            let r2 = ((w * w + h * h) / 5).max(1) as u64;

            for y in 0..h {
                let t = y * 255 / denom;
                let dy1 = y.abs_diff(o1y) as u64;
                let dy2 = y.abs_diff(o2y) as u64;
                let dy3 = y.abs_diff(o3y) as u64;
                let dy1_sq = dy1 * dy1;
                let dy2_sq = dy2 * dy2;
                let dy3_sq = dy3 * dy3;
                let row_base = Self::mix(base_top, base_bot, t);
                for x in 0..w {
                    let mut color = row_base;
                    let dx1 = x.abs_diff(o1x) as u64;
                    let d1 = dx1 * dx1 + dy1_sq;
                    if d1 < r2 {
                        let s = ((r2 - d1) * 140 / r2) as usize;
                        color = Self::mix(color, orb1_c, s);
                    }
                    let dx2 = x.abs_diff(o2x) as u64;
                    let d2 = dx2 * dx2 + dy2_sq;
                    if d2 < r2 {
                        let s = ((r2 - d2) * 125 / r2) as usize;
                        color = Self::mix(color, orb2_c, s);
                    }
                    let dx3 = x.abs_diff(o3x) as u64;
                    let d3 = dx3 * dx3 + dy3_sq;
                    if d3 < r2 {
                        let s = ((r2 - d3) * 110 / r2) as usize;
                        color = Self::mix(color, orb3_c, s);
                    }
                    target.set_pixel(x, y, color);
                }
            }
            return true;
        }

        let Some((source_width, source_height, pixels)) = Self::asset() else {
            return false;
        };
        if source_width == 0 || source_height == 0 {
            return false;
        }

        let target_width = target.width;
        let target_height = target.height;

        // Exact 1:1 native fast-path: zero resampling blur when framebuffer matches asset size.
        if target_width == source_width && target_height == source_height {
            for y in 0..target_height {
                for x in 0..target_width {
                    let i = (y * source_width + x) * BYTES_PER_PIXEL;
                    let color = 0xFF00_0000
                        | ((pixels[i] as u32) << 16)
                        | ((pixels[i + 1] as u32) << 8)
                        | (pixels[i + 2] as u32);
                    target.set_pixel(x, y, color);
                }
            }
            return true;
        }

        let (crop_x, crop_y, crop_width, crop_height) =
            Self::center_crop(source_width, source_height, target_width, target_height);
        let max_x = source_width - 1;
        let max_y = source_height - 1;
        let upscaling = target_width > source_width || target_height > source_height;

        // Catmull-Rom bicubic weights (fixed-point x256) for razor-sharp upscaling up to 8K.
        #[inline]
        fn cr_weights(t: i32) -> [i32; 4] {
            let t2 = (t * t) >> 8;
            let t3 = (t2 * t) >> 8;
            [
                (-t + 2 * t2 - t3) >> 1,
                (512 - 5 * t2 + 3 * t3) >> 1,
                (t + 4 * t2 - 3 * t3) >> 1,
                (-t2 + t3) >> 1,
            ]
        }

        if upscaling {
            for y in 0..target_height {
                let sy_fp = Self::map_axis(y, target_height, crop_y, crop_height);
                let y1 = ((sy_fp >> 16) as isize).clamp(0, max_y as isize);
                let wy = cr_weights(((sy_fp & 0xFFFF) >> 8) as i32);
                let ys = [
                    (y1 - 1).clamp(0, max_y as isize) as usize,
                    y1 as usize,
                    (y1 + 1).clamp(0, max_y as isize) as usize,
                    (y1 + 2).clamp(0, max_y as isize) as usize,
                ];
                for x in 0..target_width {
                    let sx_fp = Self::map_axis(x, target_width, crop_x, crop_width);
                    let x1 = ((sx_fp >> 16) as isize).clamp(0, max_x as isize);
                    let wx = cr_weights(((sx_fp & 0xFFFF) >> 8) as i32);
                    let xs = [
                        (x1 - 1).clamp(0, max_x as isize) as usize,
                        x1 as usize,
                        (x1 + 1).clamp(0, max_x as isize) as usize,
                        (x1 + 2).clamp(0, max_x as isize) as usize,
                    ];
                    let mut rgb = [0i32; 3];
                    for ry in 0..4 {
                        let row_off = ys[ry] * source_width;
                        let wy_r = wy[ry];
                        for rx in 0..4 {
                            let idx = (row_off + xs[rx]) * BYTES_PER_PIXEL;
                            let w = (wx[rx] * wy_r) >> 8;
                            rgb[0] += (pixels[idx] as i32) * w;
                            rgb[1] += (pixels[idx + 1] as i32) * w;
                            rgb[2] += (pixels[idx + 2] as i32) * w;
                        }
                    }
                    let r = (rgb[0] >> 8).clamp(0, 255) as u32;
                    let g = (rgb[1] >> 8).clamp(0, 255) as u32;
                    let b = (rgb[2] >> 8).clamp(0, 255) as u32;
                    target.set_pixel(x, y, 0xFF00_0000 | (r << 16) | (g << 8) | b);
                }
            }
            return true;
        }

        for y in 0..target_height {
            let source_y_fp = Self::map_axis(y, target_height, crop_y, crop_height);
            let y0 = ((source_y_fp >> 16) as usize).min(max_y);
            let y1 = (y0 + 1).min(max_y);
            let fy = ((source_y_fp & 0xFFFF) >> 8) as u32;
            let inv_fy = 256 - fy;

            for x in 0..target_width {
                let source_x_fp = Self::map_axis(x, target_width, crop_x, crop_width);
                let x0 = ((source_x_fp >> 16) as usize).min(max_x);
                let x1 = (x0 + 1).min(max_x);
                let fx = ((source_x_fp & 0xFFFF) >> 8) as u32;
                let inv_fx = 256 - fx;

                let w00 = inv_fx * inv_fy;
                let w10 = fx * inv_fy;
                let w01 = inv_fx * fy;
                let w11 = fx * fy;
                let i00 = (y0 * source_width + x0) * BYTES_PER_PIXEL;
                let i10 = (y0 * source_width + x1) * BYTES_PER_PIXEL;
                let i01 = (y1 * source_width + x0) * BYTES_PER_PIXEL;
                let i11 = (y1 * source_width + x1) * BYTES_PER_PIXEL;

                let mut color = 0xFF00_0000;
                for channel in 0..BYTES_PER_PIXEL {
                    let value = (pixels[i00 + channel] as u32 * w00
                        + pixels[i10 + channel] as u32 * w10
                        + pixels[i01 + channel] as u32 * w01
                        + pixels[i11 + channel] as u32 * w11)
                        >> 16;
                    let shift = match channel {
                        0 => 16,
                        1 => 8,
                        _ => 0,
                    };
                    color |= value << shift;
                }
                target.set_pixel(x, y, color);
            }
        }

        true
    }

    fn mix(a: u32, b: u32, t: usize) -> u32 {
        let t = t.min(255) as u32;
        let mut out = 0xFF00_0000;
        for shift in [16, 8, 0] {
            let av = (a >> shift) & 255;
            let bv = (b >> shift) & 255;
            out |= (av * (255 - t) + bv * t) / 255 << shift;
        }
        out
    }

    fn asset() -> Option<(usize, usize, &'static [u8])> {
        if WALLPAPER_ASSET.len() < RAW_HEADER_SIZE
            || &WALLPAPER_ASSET[..RAW_MAGIC.len()] != RAW_MAGIC
        {
            return None;
        }

        let width = u32::from_le_bytes(WALLPAPER_ASSET[8..12].try_into().ok()?) as usize;
        let height = u32::from_le_bytes(WALLPAPER_ASSET[12..16].try_into().ok()?) as usize;
        let pixel_bytes = width.checked_mul(height)?.checked_mul(BYTES_PER_PIXEL)?;
        if width == 0 || height == 0 || WALLPAPER_ASSET.len() != RAW_HEADER_SIZE + pixel_bytes {
            return None;
        }

        Some((width, height, &WALLPAPER_ASSET[RAW_HEADER_SIZE..]))
    }

    fn center_crop(
        source_width: usize,
        source_height: usize,
        target_width: usize,
        target_height: usize,
    ) -> (usize, usize, usize, usize) {
        let source_wide = (source_width as u128) * (target_height as u128);
        let target_wide = (target_width as u128) * (source_height as u128);

        if target_wide > source_wide {
            let crop_height = ((source_width as u128) * (target_height as u128)
                / (target_width as u128)) as usize;
            let crop_height = crop_height.clamp(1, source_height);
            (
                0,
                (source_height - crop_height) / 2,
                source_width,
                crop_height,
            )
        } else {
            let crop_width = ((source_height as u128) * (target_width as u128)
                / (target_height as u128)) as usize;
            let crop_width = crop_width.clamp(1, source_width);
            (
                (source_width - crop_width) / 2,
                0,
                crop_width,
                source_height,
            )
        }
    }

    fn map_axis(
        position: usize,
        target_length: usize,
        crop_start: usize,
        crop_length: usize,
    ) -> u64 {
        if target_length <= 1 || crop_length <= 1 {
            return ((crop_start + crop_length / 2) as u64) << 16;
        }

        let offset_fp = (position as u128) * ((crop_length - 1) as u128) * 65536
            / ((target_length - 1) as u128);
        ((crop_start as u128 * 65536 + offset_fp).min(u64::MAX as u128)) as u64
    }
}
