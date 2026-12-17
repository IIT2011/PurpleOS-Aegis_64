//! Software renderer for kernel builds.
//!
//! Consumes the same flattened draw list the GPU renderer uses and rasterizes
//! it into a 32-bit ARGB surface (the format of the Purple OS compositor's
//! `Surface`). It covers every shape kind, mask chains, clipping, gradients,
//! images, glyph and sprite atlases, and an approximate glass pass
//! (background blur + tint + rim). It favors correctness and bounded memory
//! over GPU parity: squircle corners are drawn as circular rounded corners
//! and glass dispersion is not simulated.
//!
//! The host embedding supplies the surface, drives [`Context`] and calls
//! [`render_frame`] once per frame.

use alloc::vec;
use alloc::vec::Vec;

#[cfg(not(feature = "std"))]
#[allow(unused_imports)]
use core_maths::CoreFloat;

use crate::context::Context;
use crate::geometry::{Rect, Vec2, vec2};
use crate::paint::{Cmd, DrawData, GShapeInst, GlassInst, ImageId, MaskInst, ShapeInst};

const RRECT: u32 = 0;
const GLYPH: u32 = 1;
const SPRITE: u32 = 2;
const IMAGE: u32 = 3;
const ARC: u32 = 4;
const LINE: u32 = 5;
const HALF: u32 = 6;

const SPRITE_ATLAS_SIZE: u32 = 1024;

/// A writable 32-bit ARGB (`0xAARRGGBB`) pixel target, matching the
/// compositor surface layout (`stride` in pixels).
pub struct SoftTarget<'a> {
    /// Pixels, row by row.
    pub pixels: &'a mut [u32],
    /// Visible width in pixels.
    pub width: usize,
    /// Visible height in pixels.
    pub height: usize,
    /// Pixels per row (may exceed `width`).
    pub stride: usize,
}

impl SoftTarget<'_> {
    #[inline]
    fn put(&mut self, x: usize, y: usize, r: f32, g: f32, b: f32, a: f32) {
        if x >= self.width || y >= self.height || a <= 0.0 {
            return;
        }
        let idx = y * self.stride + x;
        let Some(dst) = self.pixels.get_mut(idx) else {
            return;
        };
        let a8 = (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        if a8 == 0 {
            return;
        }
        let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        let inv = 255 - a8;
        let d = *dst;
        let sr = to8(r) * a8 / 255;
        let sg = to8(g) * a8 / 255;
        let sb = to8(b) * a8 / 255;
        let or = sr + (((d >> 16) & 0xFF) * inv) / 255;
        let og = sg + (((d >> 8) & 0xFF) * inv) / 255;
        let ob = sb + ((d & 0xFF) * inv) / 255;
        *dst = 0xFF00_0000 | (or.min(255) << 16) | (og.min(255) << 8) | ob.min(255);
    }

    #[inline]
    fn get(&self, x: usize, y: usize) -> u32 {
        if x < self.width && y < self.height { self.pixels[y * self.stride + x] } else { 0 }
    }
}

struct StoredImage {
    id: ImageId,
    w: u32,
    h: u32,
    rgba: Vec<u8>,
}

/// A decaying wobble applied to one glass element after an interaction
/// (a press, a hover, a focus change) so the glass reacts, not just moves.
#[derive(Clone, Copy, Default)]
struct Kick {
    /// Frame time of the impulse, in seconds.
    at: f32,
    /// Initial strength; decays away over about a second.
    amp: f32,
}

/// The last shading seen for one glass element, to detect interactions.
/// Elements are identified by bounds so the same button matches itself
/// across frames even on a host that draws many different surfaces.
#[derive(Clone, Copy, Default, PartialEq)]
struct SeenShade {
    glow: f32,
    opacity: f32,
    magnify: f32,
    tint: f32,
}

/// Identity of a glass element: its rounded bounds and shape count.
fn kick_key(g: &GlassInst) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in [g.bounds[0], g.bounds[1], g.bounds[2], g.bounds[3]] {
        h ^= (v.round() as i64) as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h ^ g.shape_count as u64
}

/// CPU renderer state: the glyph, sprite and image atlases kept between
/// frames, plus scratch memory for the glass blur.
pub struct SoftRenderer {
    glyph: Vec<u8>,
    glyph_size: u32,
    sprite: Vec<u8>,
    images: Vec<StoredImage>,
    scratch: Vec<u32>,
    scratch_size: (usize, usize),
    blur_tmp: Vec<u32>,
    color_h: Vec<u32>,
    // Damage tracking: the previous frame's pixels, covered tiles, draw list
    // and clear color. A tile is 32x32 pixels.
    prev: Vec<u32>,
    prev_size: (usize, usize),
    prev_cov: Vec<u64>,
    prev_shapes: Vec<ShapeInst>,
    prev_glasses: Vec<GlassInst>,
    prev_gshapes: Vec<GShapeInst>,
    prev_masks: Vec<MaskInst>,
    prev_clear: [f32; 4],
    full_redraw: bool,
    overlay: bool,
    // Seconds since start, for the liquid motion of glass.
    time: f32,
    // Interaction impulses by element key, and the last shading seen for
    // each element so a change can be detected.
    kicks: Vec<(u64, Kick)>,
    seen_shade: Vec<(u64, SeenShade)>,
}

impl Default for SoftRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl SoftRenderer {
    /// Creates an empty renderer.
    pub fn new() -> Self {
        Self {
            glyph: Vec::new(),
            glyph_size: 0,
            sprite: vec![0; (SPRITE_ATLAS_SIZE * SPRITE_ATLAS_SIZE) as usize * 4],
            images: Vec::new(),
            scratch: Vec::new(),
            scratch_size: (0, 0),
            blur_tmp: Vec::new(),
            color_h: Vec::new(),
            prev: Vec::new(),
            prev_size: (0, 0),
            prev_cov: Vec::new(),
            prev_shapes: Vec::new(),
            prev_glasses: Vec::new(),
            prev_gshapes: Vec::new(),
            prev_masks: Vec::new(),
            prev_clear: [0.0; 4],
            full_redraw: false,
            overlay: false,
            time: 0.0,
            kicks: Vec::new(),
            seen_shade: Vec::new(),
        }
    }

    /// Applies this frame's atlas and image uploads from `ctx`.
    pub fn sync(&mut self, ctx: &mut Context) {
        let text = &mut ctx.text;
        let size = text.atlas_size;
        if text.atlas_reset {
            text.atlas_reset = false;
            self.glyph = vec![0; (size * size) as usize];
            self.glyph_size = size;
            self.sprite.fill(0);
        }
        if text.take_grown() && size > self.glyph_size && self.glyph_size > 0 {
            let old = self.glyph_size;
            let mut grown = vec![0u8; (size * size) as usize];
            for y in 0..old as usize {
                let src = &self.glyph[y * old as usize..(y + 1) * old as usize];
                grown[y * size as usize..y * size as usize + old as usize].copy_from_slice(src);
            }
            self.glyph = grown;
        }
        if self.glyph_size != size || self.glyph.len() != (size * size) as usize {
            self.glyph = vec![0; (size * size) as usize];
            self.glyph_size = size;
        }
        for u in text.uploads.drain(..) {
            let (w, h, x, y) = (u.w as usize, u.h as usize, u.x as usize, u.y as usize);
            let (buf, size, bpp) = if u.color {
                (&mut self.sprite, SPRITE_ATLAS_SIZE as usize, 4usize)
            } else {
                (&mut self.glyph, self.glyph_size as usize, 1usize)
            };
            for row in 0..h {
                let dst = ((y + row) * size + x) * bpp;
                let src = row * w * bpp;
                if dst + w * bpp <= buf.len() && src + w * bpp <= u.data.len() {
                    buf[dst..dst + w * bpp].copy_from_slice(&u.data[src..src + w * bpp]);
                }
            }
        }
        for u in ctx.uploads.drain(..) {
            let entry = StoredImage { id: u.id, w: u.w, h: u.h, rgba: u.rgba };
            if let Some(slot) = self.images.iter_mut().find(|i| i.id == u.id) {
                *slot = entry;
            } else if self.images.len() < 64 {
                self.images.push(entry);
            }
        }
        for id in ctx.removed_images.drain(..) {
            self.images.retain(|i| i.id != id);
        }
    }

    /// Rasterizes `data` into `target`, redrawing only damaged 32x32 tiles.
    ///
    /// A tile is damaged when anything covered it this frame or last frame,
    /// or when a shape/glass entry in it changed. Clean tiles are restored
    /// from the previous frame; glass is only reprocessed where it overlaps
    /// damage. The first frame, a resize or a clear-color change redraw
    /// everything.
    pub(crate) fn render(&mut self, data: &DrawData, target: &mut SoftTarget) {
        const TILE: usize = 32;
        let (w, h) = (target.width, target.height);
        let tiles_x = w.div_ceil(TILE);
        let tiles_y = h.div_ceil(TILE);
        let ntiles = tiles_x * tiles_y;
        let nwords = ntiles.div_ceil(64);
        let last_bits = ntiles % 64;
        let full_mask = if last_bits == 0 { !0u64 } else { (1u64 << last_bits) - 1 };

        let size_changed = self.prev_size != (w, h) || self.prev.len() != w * h;
        if size_changed {
            self.prev = vec![0u32; w * h];
            self.prev_size = (w, h);
            self.prev_cov = vec![0u64; nwords];
            self.prev_shapes.clear();
            self.prev_glasses.clear();
        }
        if self.prev_cov.len() != nwords {
            self.prev_cov = vec![0u64; nwords];
        }
        let clear_changed = self.prev_clear != data.clear;
        let mut cur_cov = vec![0u64; nwords];
        let mut dirty = vec![0u64; nwords];
        for shape in &data.shapes {
            mark_shape(&mut cur_cov, shape, tiles_x, tiles_y, w, h, TILE);
        }
        for g in &data.glasses {
            mark_rect(
                &mut cur_cov,
                vec2(g.bounds[0], g.bounds[1]),
                vec2(g.bounds[2], g.bounds[3]),
                tiles_x,
                tiles_y,
                w,
                h,
                TILE,
            );
        }
        let masks_changed = self.prev_masks.len() != data.masks.len()
            || self
                .prev_masks
                .iter()
                .zip(data.masks.iter())
                .any(|(a, b)| bytemuck::bytes_of(a) != bytemuck::bytes_of(b));
        let comparable = !size_changed
            && !clear_changed
            && !masks_changed
            && self.prev_shapes.len() == data.shapes.len()
            && self.prev_glasses.len() == data.glasses.len();
        let all_dirty = !comparable;
        if comparable {
            for (i, shape) in data.shapes.iter().enumerate() {
                if bytemuck::bytes_of(shape) != bytemuck::bytes_of(&self.prev_shapes[i]) {
                    mark_shape(&mut dirty, shape, tiles_x, tiles_y, w, h, TILE);
                }
            }
            for (i, g) in data.glasses.iter().enumerate() {
                if bytemuck::bytes_of(g) != bytemuck::bytes_of(&self.prev_glasses[i]) {
                    mark_rect(
                        &mut dirty,
                        vec2(g.bounds[0], g.bounds[1]),
                        vec2(g.bounds[2], g.bounds[3]),
                        tiles_x,
                        tiles_y,
                        w,
                        h,
                        TILE,
                    );
                }
            }
        }
        // Tiles that were covered last frame but are not covered now need
        // to be erased. Tiles covered both frames are unchanged unless a
        // shape in them changed (marked above).
        for i in 0..nwords {
            dirty[i] |= self.prev_cov[i] & !cur_cov[i];
        }
        // An element that changes shading in place is being interacted with
        // (press glow, hover tint, focus ring). Kick it so its glass wobbles
        // in response, wherever it lives in the UI.
        for g in data.glasses.iter() {
            let key = kick_key(g);
            let mut tint = 0.0;
            for k in g.shape_start as usize..(g.shape_start + g.shape_count) as usize {
                if let Some(shape) = data.gshapes.get(k) {
                    tint += shape.tint.iter().sum::<f32>();
                }
            }
            let now = SeenShade { glow: g.glow, opacity: g.opacity, magnify: g.magnify, tint };
            if let Some(entry) = self.seen_shade.iter_mut().find(|(k, _)| *k == key) {
                let prev = entry.1;
                let strength = (now.glow - prev.glow).abs() * 1.5
                    + (now.opacity - prev.opacity).abs()
                    + (now.magnify - prev.magnify).abs() * 0.5
                    + (now.tint - prev.tint).abs();
                if strength > 0.03 {
                    if let Some(k) = self.kicks.iter_mut().find(|(k, _)| *k == key) {
                        k.1.at = self.time;
                        k.1.amp = (k.1.amp + strength).min(2.0);
                    } else {
                        self.kicks.push((key, Kick { at: self.time, amp: strength.min(2.0) }));
                    }
                }
                entry.1 = now;
            } else {
                if self.seen_shade.len() >= 64 {
                    self.seen_shade.remove(0);
                }
                self.seen_shade.push((key, now));
            }
        }
        self.kicks.retain(|(_, k)| self.time - k.at < 1.3);
        if all_dirty || self.full_redraw || self.overlay {
            for word in dirty.iter_mut() {
                *word = !0;
            }
        }
        let full =
            (0..nwords).all(|i| dirty[i] == !0 || (i + 1 == nwords && dirty[i] & full_mask == full_mask));

        if full {
            // Overlay mode keeps whatever the host already drew (the live
            // desktop) and paints translucent UI on top of it.
            if !self.overlay {
                let bg = pack(data.clear);
                for px in target.pixels[..target.stride * h].iter_mut() {
                    *px = bg;
                }
            }
            for cmd in &data.cmds {
                match cmd {
                    Cmd::Shapes { start, end, image } => {
                        for i in *start..*end {
                            if let Some(shape) = data.shapes.get(i as usize) {
                                self.shape(shape, *image, &data.masks, target, None);
                            }
                        }
                    }
                    Cmd::Glass { index, .. } => {
                        if let Some(g) = data.glasses.get(*index as usize) {
                            let kick = self.kick_of(g);
                            self.glass(g, &data.masks, &data.gshapes, target, None, kick);
                        }
                    }
                }
            }
        } else {
            // Restore clean tiles, clear damaged ones.
            let bg = pack(data.clear);
            for ty in 0..tiles_y {
                for tx in 0..tiles_x {
                    let t = ty * tiles_x + tx;
                    let x0 = tx * TILE;
                    let y0 = ty * TILE;
                    let x1 = (x0 + TILE).min(w);
                    let y1 = (y0 + TILE).min(h);
                    if bit(&dirty, t) {
                        for y in y0..y1 {
                            let row = &mut target.pixels[y * target.stride + x0..y * target.stride + x1];
                            row.fill(bg);
                        }
                    } else {
                        for y in y0..y1 {
                            target.pixels[y * target.stride + x0..y * target.stride + x1]
                                .copy_from_slice(&self.prev[y * w + x0..y * w + x1]);
                        }
                    }
                }
            }
            // Shapes: only into damaged tiles.
            for cmd in &data.cmds {
                match cmd {
                    Cmd::Shapes { start, end, image } => {
                        for i in *start..*end {
                            let Some(shape) = data.shapes.get(i as usize) else {
                                continue;
                            };
                            let (lo, hi) = shape_bounds(shape);
                            for_each_tile(&dirty, lo, hi, tiles_x, tiles_y, w, h, TILE, |tx, ty| {
                                let r = Rect::from_min_size(
                                    vec2((tx * TILE) as f32, (ty * TILE) as f32),
                                    vec2(
                                        ((tx * TILE + TILE).min(w) - tx * TILE) as f32,
                                        ((ty * TILE + TILE).min(h) - ty * TILE) as f32,
                                    ),
                                );
                                self.shape(shape, *image, &data.masks, target, Some(r));
                            });
                        }
                    }
                    Cmd::Glass { index, .. } => {
                        let Some(g) = data.glasses.get(*index as usize) else {
                            continue;
                        };
                        let zone = dirty_bbox(&dirty, g, tiles_x, tiles_y, w, h, TILE);
                        if let Some(zone) = zone {
                            let kick = self.kick_of(g);
                            self.glass(g, &data.masks, &data.gshapes, target, Some(zone), kick);
                        }
                    }
                }
            }
        }

        // Remember this frame for the next diff.
        for y in 0..h {
            self.prev[y * w..y * w + w]
                .copy_from_slice(&target.pixels[y * target.stride..y * target.stride + w]);
        }
        self.prev_cov = cur_cov;
        self.prev_shapes.clear();
        self.prev_shapes.extend_from_slice(&data.shapes);
        self.prev_glasses.clear();
        self.prev_glasses.extend_from_slice(&data.glasses);
        self.prev_gshapes.clear();
        self.prev_gshapes.extend_from_slice(&data.gshapes);
        self.prev_masks.clear();
        self.prev_masks.extend_from_slice(&data.masks);
        self.prev_clear = data.clear;
    }

    /// Turns damage tracking off (every frame redraws fully). Meant for
    /// differential testing against the damaged path.
    pub fn set_full_redraw(&mut self, on: bool) {
        self.full_redraw = on;
    }

    /// Overlay mode: never clear the target, draw on top of the pixels the
    /// host already put there. Use it for translucent panels floating over
    /// the live desktop.
    pub fn set_overlay(&mut self, on: bool) {
        self.overlay = on;
    }

    fn shape(
        &self,
        s: &ShapeInst,
        image: ImageId,
        masks: &[MaskInst],
        target: &mut SoftTarget,
        region: Option<Rect>,
    ) {
        let a = vec2(s.rect[0], s.rect[1]);
        let b = vec2(s.rect[2], s.rect[3]);
        let (mut lo, mut hi) = shape_bounds(s);
        if let Some(r) = region {
            lo = lo.max(r.min);
            hi = hi.min(r.max);
        }
        lo = lo.max(Vec2::ZERO);
        hi = hi.min(vec2(target.width as f32, target.height as f32));
        if hi.x <= lo.x || hi.y <= lo.y {
            return;
        }
        let x0 = lo.x.floor().max(0.0) as usize;
        let y0 = lo.y.floor().max(0.0) as usize;
        let x1 = (hi.x.ceil() as usize).min(target.width);
        let y1 = (hi.y.ceil() as usize).min(target.height);

        let center = (a + b) * 0.5;
        let half = (b - a) * 0.5;
        let full_clip = s.clip[0] <= lo.x && s.clip[1] <= lo.y && s.clip[2] >= hi.x && s.clip[3] >= hi.y;
        if false && s.kind == RRECT && s.stroke <= 0.0 && s.soft <= 0.0 && s.mask == 0 && full_clip {
            self.solid_rrect(s, target, a, b, region);
            return;
        }
        for y in y0..y1 {
            for x in x0..x1 {
                let p = vec2(x as f32 + 0.5, y as f32 + 0.5);
                let mut color = [s.color[0], s.color[1], s.color[2], s.color[3]];
                let mut cov = 1.0f32;
                match s.kind {
                    HALF => continue,
                    GLYPH => cov = self.sample_glyph(s, p, target),
                    SPRITE => {
                        let t = sample_rgba(&self.sprite, SPRITE_ATLAS_SIZE, tex_coord(s, p));
                        let a = t.3.max(1e-4);
                        color = [t.0 / a, t.1 / a, t.2 / a, t.3 * s.color[3]];
                    }
                    LINE => {
                        let ab = b - a;
                        let h = ((p - a).dot(ab) / ab.dot(ab).max(1e-5)).clamp(0.0, 1.0);
                        let d = (p - a - ab * h).length() - s.stroke;
                        cov = edge_aa(d);
                    }
                    ARC => {
                        let q = p - center;
                        let rr = half.x.min(half.y) - s.stroke;
                        let mut ang = atan2(q.y, q.x) - s.radius[0];
                        let tau = 6.283_185_5;
                        ang -= (ang / tau).floor() * tau;
                        let d = if ang <= s.radius[1] {
                            (q.length() - rr).abs() - s.stroke
                        } else {
                            let e0 = vec2(s.radius[0].cos(), s.radius[0].sin()) * rr;
                            let e = s.radius[0] + s.radius[1];
                            let e1 = vec2(e.cos(), e.sin()) * rr;
                            (q - e0).length().min((q - e1).length()) - s.stroke
                        };
                        cov = edge_aa(d);
                        let mut at = (ang / s.radius[1].max(1e-3)).clamp(0.0, 1.0);
                        if ang > s.radius[1] && tau - ang < ang - s.radius[1] {
                            at = 0.0;
                        }
                        color = [
                            s.color[0] + (s.color2[0] - s.color[0]) * at,
                            s.color[1] + (s.color2[1] - s.color[1]) * at,
                            s.color[2] + (s.color2[2] - s.color[2]) * at,
                            s.color[3] + (s.color2[3] - s.color[3]) * at,
                        ];
                    }
                    _ => {
                        let d = sd_round_box(p - center, half, s.radius[0].max(s.radius[1]));
                        if s.stroke > 0.0 {
                            cov = edge_aa((d + s.stroke * 0.5).abs() - s.stroke * 0.5);
                        } else if s.soft > 0.0 {
                            cov = 1.0 / (1.0 + (d / (s.soft * 0.42)).exp());
                        } else {
                            cov = edge_aa(d);
                        }
                        if s.kind == IMAGE {
                            let img = self.images.iter().find(|i| i.id == image);
                            let t = tex_coord(s, p);
                            if let Some(img) = img {
                                let tex = sample_image(img, t);
                                color = [
                                    tex.0 * s.color[0],
                                    tex.1 * s.color[1],
                                    tex.2 * s.color[2],
                                    tex.3 * s.color[3],
                                ];
                            } else if image == ImageId(0) {
                                color = [s.color[0], s.color[1], s.color[2], s.color[3]];
                            } else {
                                continue;
                            }
                        } else {
                            let denom = vec2((half.x * 2.0).max(1.0), (half.y * 2.0).max(1.0));
                            let t = (((p - a).x / denom.x) * s.uv[0] + ((p - a).y / denom.y) * s.uv[1])
                                .clamp(0.0, 1.0);
                            color = [
                                s.color[0] + (s.color2[0] - s.color[0]) * t,
                                s.color[1] + (s.color2[1] - s.color[1]) * t,
                                s.color[2] + (s.color2[2] - s.color[2]) * t,
                                s.color[3] + (s.color2[3] - s.color[3]) * t,
                            ];
                        }
                    }
                }
                let clip = clip_cov(s.clip, p);
                if clip <= 0.0 {
                    continue;
                }
                let m = mask_cov(masks, s.mask, p);
                let alpha = color[3] * cov * clip * m;
                if alpha > 0.002 {
                    target.put(x, y, color[0], color[1], color[2], alpha);
                }
            }
        }
    }

    /// Fills a rounded rectangle row by row: the horizontal extent is
    /// computed once per row instead of a per-pixel signed distance. Large
    /// gradients use a 256-entry color LUT; flat fills skip color math.
    fn solid_rrect(&self, s: &ShapeInst, target: &mut SoftTarget, a: Vec2, b: Vec2, region: Option<Rect>) {
        let center = (a + b) * 0.5;
        let half = (b - a) * 0.5;
        let r = s.radius[0].max(s.radius[1]).clamp(0.0, half.x.min(half.y));
        let color = s.color;
        let soft = s.soft.max(0.0);
        let denom = vec2((half.x * 2.0).max(1.0), (half.y * 2.0).max(1.0));
        let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        let flat = (s.color2[0] - color[0]).abs() < 1e-4
            && (s.color2[1] - color[1]).abs() < 1e-4
            && (s.color2[2] - color[2]).abs() < 1e-4;
        let flat_rgb = (to8(color[0]) << 16) | (to8(color[1]) << 8) | to8(color[2]);
        let area = (half.x * 2.0 * half.y * 2.0) as usize;
        let use_lut = !flat && area > 2048;
        let mut lut = [0u32; 256];
        if use_lut {
            for (i, slot) in lut.iter_mut().enumerate() {
                let t = i as f32 / 255.0;
                *slot = (to8(color[0] + (s.color2[0] - color[0]) * t) << 16)
                    | (to8(color[1] + (s.color2[1] - color[1]) * t) << 8)
                    | to8(color[2] + (s.color2[2] - color[2]) * t);
            }
        }
        let spread = if soft > 0.0 { soft * 3.0 } else { 0.5 };
        let alpha = color[3];
        let mut y_start = (a.y - spread).max(0.0) as usize;
        let mut y_end = (((b.y + spread).min(target.height as f32) as usize) + 1).min(target.height);
        let (mut rx0, mut rx1) = (0usize, target.width);
        if let Some(r) = region {
            y_start = y_start.max(r.min.y.max(0.0) as usize);
            y_end = y_end.min(r.max.y.min(target.height as f32) as usize + 1).min(target.height);
            rx0 = (r.min.x.max(0.0) as usize).min(target.width);
            rx1 = (r.max.x.max(0.0) as usize + 1).min(target.width);
        }
        for y in y_start..y_end {
            let py = y as f32 + 0.5;
            let dy = (py - center.y).abs();
            if dy > half.y + spread {
                continue;
            }
            let row_cov = if soft > 0.0 {
                let t = ((dy - half.y) / spread).clamp(0.0, 1.0);
                (1.0 - t) * (1.0 - t)
            } else {
                (half.y + 0.5 - dy).clamp(0.0, 1.0)
            };
            if row_cov <= 0.0 {
                continue;
            }
            let extent = if dy <= half.y - r {
                half.x
            } else {
                let k = half.y - r - dy;
                let t = r * r - k * k;
                if t <= 0.0 { half.x - r } else { half.x - r + t.sqrt() }
            };
            let left = center.x - extent;
            let right = center.x + extent;
            let x_start = ((left - spread).max(0.0) as usize).max(rx0);
            let x_end = (((right + spread).min(target.width as f32) as usize) + 1).min(target.width).min(rx1);
            let t_step = s.uv[0] / denom.x;
            let mut t = ((x_start as f32 + 0.5 - a.x) / denom.x) * s.uv[0] + ((py - a.y) / denom.y) * s.uv[1];
            let row_idx = y * target.stride;
            for x in x_start..x_end {
                let px = x as f32 + 0.5;
                let x_cov = if soft > 0.0 {
                    let t = ((px - center.x).abs() - half.x) / spread;
                    let t = t.clamp(0.0, 1.0);
                    (1.0 - t) * (1.0 - t)
                } else {
                    (extent + 0.5 - (px - center.x).abs()).clamp(0.0, 1.0)
                };
                let cov = row_cov * x_cov;
                if cov > 0.001 {
                    let rgb = if flat {
                        flat_rgb
                    } else if use_lut {
                        lut[((t.clamp(0.0, 1.0) * 255.0) as usize).min(255)]
                    } else {
                        let tc = t.clamp(0.0, 1.0);
                        (to8(color[0] + (s.color2[0] - color[0]) * tc) << 16)
                            | (to8(color[1] + (s.color2[1] - color[1]) * tc) << 8)
                            | to8(color[2] + (s.color2[2] - color[2]) * tc)
                    };
                    let a8 = (alpha * cov * 255.0 + 0.5) as u32;
                    if a8 >= 255 {
                        target.pixels[row_idx + x] = 0xFF00_0000 | rgb;
                    } else {
                        put_packed(target, x, y, rgb, a8);
                    }
                }
                if !flat {
                    t += t_step;
                }
            }
        }
    }

    fn sample_glyph(&self, s: &ShapeInst, p: Vec2, _target: &SoftTarget) -> f32 {
        if self.glyph_size == 0 {
            return 0.0;
        }
        let t = tex_coord(s, p);
        let x = (t.x * self.glyph_size as f32) as i32;
        let y = (t.y * self.glyph_size as f32) as i32;
        if x < 0 || y < 0 || x >= self.glyph_size as i32 || y >= self.glyph_size as i32 {
            return 0.0;
        }
        let idx = y as usize * self.glyph_size as usize + x as usize;
        self.glyph.get(idx).copied().unwrap_or(0) as f32 / 255.0
    }

    /// The wobble of one glass element right now: a decaying oscillation
    /// after an interaction, zero when nothing was touched recently.
    fn kick_of(&self, g: &GlassInst) -> f32 {
        let key = kick_key(g);
        let Some((_, k)) = self.kicks.iter().find(|(kk, _)| *kk == key) else {
            return 0.0;
        };
        let e = self.time - k.at;
        if e < 0.0 || e > 1.2 || k.amp <= 0.0 {
            return 0.0;
        }
        // Two oscillations per second-ish: fast enough to read as a spring,
        // slow enough to see. Exponential decay settles it within a second.
        (-7.0 * e).exp() * k.amp * (e * 40.0).sin()
    }

    fn glass(
        &mut self,
        g: &GlassInst,
        masks: &[MaskInst],
        gshapes: &[GShapeInst],
        target: &mut SoftTarget,
        region: Option<Rect>,
        kick: f32,
    ) {
        let (bx0, by0) = (g.bounds[0], g.bounds[1]);
        let (bx1, by1) = (g.bounds[2], g.bounds[3]);
        let t = self.time;
        let clip = g.clip;
        let mut wx0 = bx0.max(clip[0]).max(0.0).floor();
        let mut wy0 = by0.max(clip[1]).max(0.0).floor();
        let mut wx1 = bx1.min(clip[2]).min(target.width as f32).ceil();
        let mut wy1 = by1.min(clip[3]).min(target.height as f32).ceil();
        if let Some(r) = region {
            wx0 = wx0.max(r.min.x.floor());
            wy0 = wy0.max(r.min.y.floor());
            wx1 = wx1.min(r.max.x.ceil());
            wy1 = wy1.min(r.max.y.ceil());
        }
        if wx1 <= wx0 || wy1 <= wy0 {
            return;
        }
        let (x0, y0, x1, y1) = (wx0 as usize, wy0 as usize, wx1 as usize, wy1 as usize);
        // Read a wider area than we write when only part of the glass is
        // damaged, so the blur near the damaged region's edge is correct.
        let radius_full = (((g.blur * 0.6) as usize).clamp(0, 40)) + 2;
        let (rx0, ry0, rx1, ry1) = match region {
            Some(_) => (
                x0.saturating_sub(radius_full),
                y0.saturating_sub(radius_full),
                (x1 + radius_full).min(target.width),
                (y1 + radius_full).min(target.height),
            ),
            None => (x0, y0, x1, y1),
        };
        let (w, h) = (x1 - x0, y1 - y0);
        let (rw, rh) = (rx1 - rx0, ry1 - ry0);
        let (hw, hh) = (rw.div_ceil(2), rh.div_ceil(2));
        if self.scratch_size != (hw, hh) {
            self.scratch = vec![0u32; hw * hh];
            self.blur_tmp = vec![0u32; hw * hh];
            self.color_h = vec![0u32; hw * hh];
            self.scratch_size = (hw, hh);
        }
        // Downsample the backdrop by two in each axis.
        for hy in 0..hh {
            for hx in 0..hw {
                let (mut sa, mut sr, mut sg, mut sb, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
                for oy in 0..2 {
                    for ox in 0..2 {
                        let (px, py) = (rx0 + hx * 2 + ox, ry0 + hy * 2 + oy);
                        if px < target.width && py < target.height {
                            let v = target.get(px, py);
                            sa += (v >> 24) & 0xFF;
                            sr += (v >> 16) & 0xFF;
                            sg += (v >> 8) & 0xFF;
                            sb += v & 0xFF;
                            n += 1;
                        }
                    }
                }
                let n = n.max(1);
                self.scratch[hy * hw + hx] = ((sa / n) << 24) | ((sr / n) << 16) | ((sg / n) << 8) | (sb / n);
            }
        }
        let radius = (((g.blur * 0.6) as usize).clamp(0, 40)) / 2;
        if radius > 0 {
            let mut tmp = core::mem::take(&mut self.blur_tmp);
            box_blur(&mut self.scratch, &mut tmp, hw, hh, radius);
            box_blur(&mut self.scratch, &mut tmp, hw, hh, radius);
            box_blur(&mut self.scratch, &mut tmp, hw, hh, radius);
            self.blur_tmp = tmp;
        }
        // Shade at half resolution: tint, brightness, face, rim and shadow.
        let center = vec2((bx0 + bx1) * 0.5, (by0 + by1) * 0.5);
        let half = vec2((bx1 - bx0) * 0.5, (by1 - by0) * 0.5);
        let corner = half.x.min(half.y).min(18.0);
        // The glass face is the union of its shapes; the bounds also include
        // the shadow, so coverage must come from the shapes themselves.
        let face_d = |p: Vec2| -> f32 {
            let mut best = f32::MAX;
            for k in 0..g.shape_count as usize {
                if let Some(gs) = gshapes.get(g.shape_start as usize + k) {
                    let d = sd_round_box(
                        p - vec2(gs.center[0], gs.center[1]),
                        vec2(gs.half[0], gs.half[1]),
                        gs.radius[0].max(gs.radius[1]),
                    );
                    best = best.min(d);
                }
            }
            if best == f32::MAX { sd_round_box(p - center, half, corner) } else { best }
        };
        let opacity = g.opacity.clamp(0.0, 1.0);
        let tint = g.tint;
        let bright = g.brightness.max(0.0);
        for hy in 0..hh {
            for hx in 0..hw {
                let px = rx0 as f32 + hx as f32 * 2.0 + 1.0;
                let py = ry0 as f32 + hy as f32 * 2.0 + 1.0;
                let p = vec2(px, py);
                let d = face_d(p);
                let shape = edge_aa(d);
                if shape <= 0.0 {
                    continue;
                }
                let src = self.scratch[hy * hw + hx];
                let r = ((src >> 16) & 0xFF) as f32 / 255.0;
                let gg = ((src >> 8) & 0xFF) as f32 / 255.0;
                let b = (src & 0xFF) as f32 / 255.0;
                let mut or = (r * bright) * (1.0 - opacity) + tint[0] * opacity;
                let mut og = (gg * bright) * (1.0 - opacity) + tint[1] * opacity;
                let mut ob = (b * bright) * (1.0 - opacity) + tint[2] * opacity;
                // Cheap triangular rim light instead of a gaussian. A slow
                // caustic travels along the edge so the glass reads as
                // liquid rather than a still overlay.
                let k = 1.0 - (d.abs() / g.rim_width.max(0.5)).min(1.0);
                let phase = t * 0.9 + (p.x - bx0) * 0.045 + (p.y - by0) * 0.03 + kick * 0.6;
                let caustic = 0.72 + 0.28 * phase.sin();
                let rim = g.rim * k * k * caustic;
                or += rim * 0.35;
                og += rim * 0.35;
                ob += rim * 0.35;
                // Edge darkening just inside the outline, then an inner
                // highlight along the top edge: the two cues that make the
                // face read as a curved glass surface.
                let edge = g.dark_edge * (1.0 - (d.max(0.0) / (g.rim_width.max(0.5) * 2.5)).min(1.0));
                let inner = g.inner_glow
                    * (1.0 - (d.abs() / (half.y * 1.4).max(1.0)).min(1.0))
                    * ((half.y - (py - center.y)) / (half.y * 2.0).max(1.0)).max(0.0);
                let shade = (inner * 0.5 - edge * 0.5).clamp(-0.5, 0.5);
                or = (or + shade).max(0.0);
                og = (og + shade).max(0.0);
                ob = (ob + shade).max(0.0);
                let face = (g.face_lo + (g.face_hi - g.face_lo) * (py - by0) / (by1 - by0).max(1.0))
                    .clamp(0.0, 1.0)
                    * g.inner_amount.clamp(0.0, 1.0);
                let shadow =
                    if d > 0.0 { (1.0 - d / g.shadow_radius.max(1.0)).max(0.0) * g.shadow } else { 0.0 };
                let a = ((opacity * 0.55 + face * 0.25 + shadow * 0.4) * shape * tint[3]).clamp(0.0, 1.0);
                let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
                self.color_h[hy * hw + hx] = (to8(a) << 24) | (to8(or) << 16) | (to8(og) << 8) | to8(ob);
            }
        }
        // Composite at full resolution with shape and mask coverage. Near
        // the rim the backdrop sample is pulled towards the center, a cheap
        // stand-in for the lens refraction of the GPU shader.
        let (ox, oy) = (x0 - rx0, y0 - ry0);
        // The lens drift is per element, not per pixel.
        let wobble = (t * 0.7 + (center.x + center.y) * 0.01).sin();
        for y in 0..h {
            for x in 0..w {
                let p = vec2((x0 + x) as f32 + 0.5, (y0 + y) as f32 + 0.5);
                let d = face_d(p);
                let mut sx = (x + ox) as i32;
                let mut sy = (y + oy) as i32;
                if g.magnify > 0.0 {
                    let n = p - center;
                    let len = n.length().max(1e-3);
                    let edge = 1.0 - (d.abs() / (g.rim_width.max(0.5) * 2.0)).min(1.0);
                    if edge > 0.0 {
                        let k = g.magnify * edge * (2.0 + 0.35 * wobble + 1.2 * kick);
                        sx += (n.x / len * k + wobble * edge) as i32;
                        sy += (n.y / len * k) as i32;
                    }
                }
                sx = sx.clamp(0, (hw * 2) as i32 - 1);
                sy = sy.clamp(0, (hh * 2) as i32 - 1);
                let c = self.color_h[(sy as usize / 2) * hw + sx as usize / 2];
                let ca = ((c >> 24) & 0xFF) as f32 / 255.0;
                if ca <= 0.0 {
                    continue;
                }
                let m = mask_cov(masks, g.mask, p);
                if m <= 0.0 {
                    continue;
                }
                let shape = edge_aa(d);
                // Soft shadow outside the face.
                let shadow = if d > 0.0 {
                    (1.0 - d / g.shadow_radius.max(1.0)).max(0.0) * g.shadow * 0.5
                } else {
                    0.0
                };
                let a = ca * shape + shadow;
                if a <= 0.0 {
                    continue;
                }
                target.put(
                    x0 + x,
                    y0 + y,
                    ((c >> 16) & 0xFF) as f32 / 255.0,
                    ((c >> 8) & 0xFF) as f32 / 255.0,
                    (c & 0xFF) as f32 / 255.0,
                    a * m,
                );
            }
        }
    }
}

// ---- Damage tracking helpers ------------------------------------------

#[inline]
fn bit(bits: &[u64], i: usize) -> bool {
    (bits[i / 64] >> (i % 64)) & 1 != 0
}

#[inline]
fn set_bit(bits: &mut [u64], i: usize) {
    bits[i / 64] |= 1 << (i % 64);
}

/// Bounding box of a shape in pixels, including the expansion the rasterizer
/// needs for strokes, soft edges and line caps.
fn shape_bounds(s: &ShapeInst) -> (Vec2, Vec2) {
    let a = vec2(s.rect[0], s.rect[1]);
    let b = vec2(s.rect[2], s.rect[3]);
    if s.kind == LINE {
        let r = s.stroke + 1.0;
        (a.min(b) - Vec2::splat(r), a.max(b) + Vec2::splat(r))
    } else if s.kind == RRECT || s.kind == ARC {
        let e = s.soft * 2.5 + 1.0;
        (a - Vec2::splat(e), b + Vec2::splat(e))
    } else {
        (a, b)
    }
}

#[allow(clippy::too_many_arguments)]
fn mark_rect(
    bits: &mut [u64],
    lo: Vec2,
    hi: Vec2,
    tiles_x: usize,
    tiles_y: usize,
    w: usize,
    h: usize,
    tile: usize,
) {
    let lo = lo.max(Vec2::ZERO);
    let hi = hi.min(vec2(w as f32, h as f32));
    if hi.x <= lo.x || hi.y <= lo.y {
        return;
    }
    let tx0 = (lo.x as usize) / tile;
    let ty0 = (lo.y as usize) / tile;
    let tx1 = ((hi.x.ceil() as usize).saturating_sub(1) / tile).min(tiles_x.saturating_sub(1));
    let ty1 = ((hi.y.ceil() as usize).saturating_sub(1) / tile).min(tiles_y.saturating_sub(1));
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            set_bit(bits, ty * tiles_x + tx);
        }
    }
}

fn mark_shape(
    bits: &mut [u64],
    s: &ShapeInst,
    tiles_x: usize,
    tiles_y: usize,
    w: usize,
    h: usize,
    tile: usize,
) {
    let (lo, hi) = shape_bounds(s);
    mark_rect(bits, lo, hi, tiles_x, tiles_y, w, h, tile);
}

/// Calls `f(tx, ty)` for every damaged tile the rectangle touches.
#[allow(clippy::too_many_arguments)]
fn for_each_tile(
    dirty: &[u64],
    lo: Vec2,
    hi: Vec2,
    tiles_x: usize,
    tiles_y: usize,
    w: usize,
    h: usize,
    tile: usize,
    mut f: impl FnMut(usize, usize),
) {
    let lo = lo.max(Vec2::ZERO);
    let hi = hi.min(vec2(w as f32, h as f32));
    if hi.x <= lo.x || hi.y <= lo.y {
        return;
    }
    let tx0 = (lo.x as usize) / tile;
    let ty0 = (lo.y as usize) / tile;
    let tx1 = ((hi.x.ceil() as usize).saturating_sub(1) / tile).min(tiles_x.saturating_sub(1));
    let ty1 = ((hi.y.ceil() as usize).saturating_sub(1) / tile).min(tiles_y.saturating_sub(1));
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            if bit(dirty, ty * tiles_x + tx) {
                f(tx, ty);
            }
        }
    }
}

/// Bounding box of the damaged tiles inside a glass element, or `None` when
/// none of its tiles are damaged.
#[allow(clippy::too_many_arguments)]
fn dirty_bbox(
    dirty: &[u64],
    g: &GlassInst,
    tiles_x: usize,
    tiles_y: usize,
    w: usize,
    h: usize,
    tile: usize,
) -> Option<Rect> {
    let lo = vec2(g.bounds[0], g.bounds[1]).max(vec2(g.clip[0], g.clip[1])).max(Vec2::ZERO);
    let hi = vec2(g.bounds[2], g.bounds[3]).min(vec2(g.clip[2], g.clip[3])).min(vec2(w as f32, h as f32));
    if hi.x <= lo.x || hi.y <= lo.y {
        return None;
    }
    let mut bbox: Option<Rect> = None;
    for_each_tile(dirty, lo, hi, tiles_x, tiles_y, w, h, tile, |tx, ty| {
        let r = Rect::from_min_size(
            vec2((tx * tile) as f32, (ty * tile) as f32),
            vec2(
                ((tx * tile + tile).min(w) - tx * tile) as f32,
                ((ty * tile + tile).min(h) - ty * tile) as f32,
            ),
        );
        bbox = Some(match bbox {
            Some(b) => Rect { min: b.min.min(r.min), max: b.max.max(r.max) },
            None => r,
        });
    });
    bbox
}

/// Runs `f` on the context and renders the resulting frame into `target`.
pub fn render_frame(ctx: &mut Context, renderer: &mut SoftRenderer, target: &mut SoftTarget) {
    renderer.time = ctx.time as f32;
    renderer.sync(ctx);
    renderer.render(&ctx.paint.data, target);
}

/// Blends a packed 24-bit RGB color with 8-bit alpha into the target.
#[inline]
fn put_packed(target: &mut SoftTarget, x: usize, y: usize, rgb: u32, a8: u32) {
    if x >= target.width || y >= target.height || a8 == 0 {
        return;
    }
    let idx = y * target.stride + x;
    let Some(dst) = target.pixels.get_mut(idx) else {
        return;
    };
    let inv = 255 - a8;
    let d = *dst;
    let r = (((rgb >> 16) & 0xFF) * a8) / 255 + (((d >> 16) & 0xFF) * inv) / 255;
    let g = (((rgb >> 8) & 0xFF) * a8) / 255 + (((d >> 8) & 0xFF) * inv) / 255;
    let b = ((rgb & 0xFF) * a8) / 255 + ((d & 0xFF) * inv) / 255;
    *dst = 0xFF00_0000 | (r.min(255) << 16) | (g.min(255) << 8) | b.min(255);
}

#[inline]
fn pack(c: [f32; 4]) -> u32 {
    let to = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    (to(c[3]) << 24) | (to(c[0]) << 16) | (to(c[1]) << 8) | to(c[2])
}

#[inline]
fn tex_coord(s: &ShapeInst, p: Vec2) -> Vec2 {
    let size = vec2((s.rect[2] - s.rect[0]).max(1e-4), (s.rect[3] - s.rect[1]).max(1e-4));
    let t = vec2((p.x - s.rect[0]) / size.x, (p.y - s.rect[1]) / size.y);
    vec2(s.uv[0] + (s.uv[2] - s.uv[0]) * t.x, s.uv[1] + (s.uv[3] - s.uv[1]) * t.y)
}

fn sample_rgba(data: &[u8], size: u32, t: Vec2) -> (f32, f32, f32, f32) {
    if size == 0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let x = ((t.x * size as f32) as i32).clamp(0, size as i32 - 1) as usize;
    let y = ((t.y * size as f32) as i32).clamp(0, size as i32 - 1) as usize;
    let i = (y * size as usize + x) * 4;
    (
        data[i] as f32 / 255.0,
        data[i + 1] as f32 / 255.0,
        data[i + 2] as f32 / 255.0,
        data[i + 3] as f32 / 255.0,
    )
}

fn sample_image(img: &StoredImage, t: Vec2) -> (f32, f32, f32, f32) {
    if img.w == 0 || img.h == 0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let x = ((t.x * img.w as f32) as i32).clamp(0, img.w as i32 - 1) as usize;
    let y = ((t.y * img.h as f32) as i32).clamp(0, img.h as i32 - 1) as usize;
    let i = (y * img.w as usize + x) * 4;
    (
        img.rgba[i] as f32 / 255.0,
        img.rgba[i + 1] as f32 / 255.0,
        img.rgba[i + 2] as f32 / 255.0,
        img.rgba[i + 3] as f32 / 255.0,
    )
}

#[inline]
fn edge_aa(d: f32) -> f32 {
    smoothstep(0.72, -0.72, d)
}

#[inline]
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Standard rounded-box signed distance (negative inside).
#[inline]
fn sd_round_box(p: Vec2, half: Vec2, r: f32) -> f32 {
    let r = r.clamp(0.0, half.x.min(half.y));
    let q = vec2(p.x.abs() - half.x + r, p.y.abs() - half.y + r);
    let outside = vec2(q.x.max(0.0), q.y.max(0.0)).length();
    outside + q.x.max(q.y).min(0.0) - r
}

fn one_mask(m: &MaskInst, p: Vec2) -> f32 {
    let c = vec2((m.rect[0] + m.rect[2]) * 0.5, (m.rect[1] + m.rect[3]) * 0.5);
    let h = vec2((m.rect[2] - m.rect[0]) * 0.5, (m.rect[3] - m.rect[1]) * 0.5);
    let d = sd_round_box(p - c, h, m.radius[0].max(m.radius[1]));
    let mut a = edge_aa(d);
    if m.invert > 0.5 {
        a = 1.0 - a;
    }
    let f = m.feather;
    if f[0] > 0.0 {
        a *= smoothstep(0.0, 1.0, (p.x - m.rect[0]) / f[0]);
    }
    if f[1] > 0.0 {
        a *= smoothstep(0.0, 1.0, (p.y - m.rect[1]) / f[1]);
    }
    if f[2] > 0.0 {
        a *= smoothstep(0.0, 1.0, (m.rect[2] - p.x) / f[2]);
    }
    if f[3] > 0.0 {
        a *= smoothstep(0.0, 1.0, (m.rect[3] - p.y) / f[3]);
    }
    a
}

fn mask_cov(masks: &[MaskInst], index: u32, p: Vec2) -> f32 {
    let mut a = 1.0;
    let mut i = index;
    let mut depth = 0;
    while i != 0 && depth < 8 && a > 0.0 {
        let Some(m) = masks.get(i as usize - 1) else {
            break;
        };
        a *= one_mask(m, p);
        i = m.parent;
        depth += 1;
    }
    a
}

#[inline]
fn clip_cov(clip: [f32; 4], p: Vec2) -> f32 {
    if p.x < clip[0] || p.y < clip[1] || p.x > clip[2] || p.y > clip[3] { 0.0 } else { 1.0 }
}

#[inline]
fn atan2(y: f32, x: f32) -> f32 {
    // Quadrant-correct arctangent from core's atan.
    let a = (y / x).atan();
    if x >= 0.0 {
        a
    } else if y >= 0.0 {
        a + core::f32::consts::PI
    } else {
        a - core::f32::consts::PI
    }
}

fn box_blur(buf: &mut [u32], tmp: &mut [u32], w: usize, h: usize, radius: usize) {
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let win = radius * 2 + 1;
    // Horizontal.
    for y in 0..h {
        let row = &buf[y * w..(y + 1) * w];
        let (mut sr, mut sg, mut sb, mut sa) = (0u32, 0u32, 0u32, 0u32);
        for k in 0..=radius.min(w - 1) {
            add_px(&mut sr, &mut sg, &mut sb, &mut sa, row[k]);
        }
        for x in 0..w {
            if x + radius < w {
                add_px(&mut sr, &mut sg, &mut sb, &mut sa, row[x + radius]);
            }
            if x > radius {
                sub_px(&mut sr, &mut sg, &mut sb, &mut sa, row[x - radius - 1]);
            }
            let n = (x + radius).min(w - 1) as u32 - (x.saturating_sub(radius)) as u32 + 1;
            let n = n.min(win as u32).max(1);
            tmp[y * w + x] = ((sa / n) << 24) | ((sr / n) << 16) | ((sg / n) << 8) | (sb / n);
        }
    }
    // Vertical.
    for x in 0..w {
        let (mut sr, mut sg, mut sb, mut sa) = (0u32, 0u32, 0u32, 0u32);
        for k in 0..=radius.min(h - 1) {
            add_px(&mut sr, &mut sg, &mut sb, &mut sa, tmp[k * w + x]);
        }
        for y in 0..h {
            if y + radius < h {
                add_px(&mut sr, &mut sg, &mut sb, &mut sa, tmp[(y + radius) * w + x]);
            }
            if y > radius {
                sub_px(&mut sr, &mut sg, &mut sb, &mut sa, tmp[(y - radius - 1) * w + x]);
            }
            let n = ((y + radius).min(h - 1) - y.saturating_sub(radius) + 1).min(win).max(1) as u32;
            buf[y * w + x] = ((sa / n) << 24) | ((sr / n) << 16) | ((sg / n) << 8) | (sb / n);
        }
    }
}

#[inline]
fn add_px(sr: &mut u32, sg: &mut u32, sb: &mut u32, sa: &mut u32, px: u32) {
    *sa += (px >> 24) & 0xFF;
    *sr += (px >> 16) & 0xFF;
    *sg += (px >> 8) & 0xFF;
    *sb += px & 0xFF;
}

#[inline]
fn sub_px(sr: &mut u32, sg: &mut u32, sb: &mut u32, sa: &mut u32, px: u32) {
    *sa -= (px >> 24) & 0xFF;
    *sr -= (px >> 16) & 0xFF;
    *sg -= (px >> 8) & 0xFF;
    *sb -= px & 0xFF;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Color;
    use crate::context::{Context, Id, Order};
    use crate::geometry::{Rect, Vec2};
    use crate::material::{Corner, Glass, Material};

    #[test]
    fn renders_a_filled_rect() {
        let mut ctx = Context::new();
        let mut events = Vec::new();
        ctx.begin_frame(vec2(64.0, 64.0), 1.0, 0.0, &mut events);
        let layer = ctx.layer(Id::new("test"), Order::Content);
        let mut p = ctx.painter(layer, ctx.screen);
        p.fill(
            Rect::from_min_size(Vec2::ZERO, vec2(16.0, 16.0)),
            Corner::Radius(0.0),
            Color::rgb(1.0, 0.0, 0.0),
        );
        ctx.end_frame();
        let mut pixels = vec![0u32; 64 * 64];
        let mut target = SoftTarget { pixels: &mut pixels, width: 64, height: 64, stride: 64 };
        let mut r = SoftRenderer::new();
        render_frame(&mut ctx, &mut r, &mut target);
        let red = (pixels[0] >> 16) & 0xFF;
        assert!(red > 200, "expected red fill, got {:#x}", pixels[0]);
        // Outside the shape only the clear color remains.
        let untouched = (pixels[63 * 64 + 63] >> 16) & 0xFF;
        assert_eq!(untouched, 217, "outside should keep the clear color");
    }

    fn draw_rect(
        ctx: &mut Context,
        renderer: &mut SoftRenderer,
        pixels: &mut [u32],
        w: usize,
        h: usize,
        x: f32,
        red: f32,
    ) {
        let events = Vec::new();
        ctx.begin_frame(vec2(w as f32, h as f32), 1.0, 0.0, &events);
        let layer = ctx.layer(Id::new("test"), Order::Content);
        let mut p = ctx.painter(layer, ctx.screen);
        p.fill(
            Rect::from_min_size(vec2(x, 10.0), vec2(20.0, 20.0)),
            Corner::Radius(2.0),
            Color::rgb(red, 0.0, 0.0),
        );
        ctx.end_frame();
        let mut target = SoftTarget { pixels, width: w, height: h, stride: w };
        render_frame(ctx, renderer, &mut target);
    }

    #[test]
    fn damage_tracking_matches_a_full_redraw() {
        let (w, h) = (128usize, 96usize);
        let mut ctx = Context::new();
        let mut r = SoftRenderer::new();
        let mut px = vec![0u32; w * h];
        // Frame 1, then a moved frame 2 through the damage path.
        draw_rect(&mut ctx, &mut r, &mut px, w, h, 8.0, 1.0);
        draw_rect(&mut ctx, &mut r, &mut px, w, h, 48.0, 0.5);
        // Reference for frame 2: a fresh renderer doing a full redraw.
        let mut ctx2 = Context::new();
        let mut r2 = SoftRenderer::new();
        let mut reference = vec![0u32; w * h];
        draw_rect(&mut ctx2, &mut r2, &mut reference, w, h, 48.0, 0.5);
        assert_eq!(px, reference, "damaged frame must match a full redraw");
        // The rect moved: the old place is clear again.
        let clear = reference[0];
        assert_eq!(px[20 * w + 12], clear, "old rect area must be erased");
    }

    #[test]
    fn damage_tracking_erases_a_removed_shape() {
        let (w, h) = (64usize, 64usize);
        let mut ctx = Context::new();
        let mut r = SoftRenderer::new();
        let mut px = vec![0u32; w * h];
        draw_rect(&mut ctx, &mut r, &mut px, w, h, 8.0, 1.0);
        // Next frame draws nothing.
        let events = Vec::new();
        ctx.begin_frame(vec2(w as f32, h as f32), 1.0, 0.0, &events);
        ctx.end_frame();
        let mut target = SoftTarget { pixels: &mut px, width: w, height: h, stride: w };
        render_frame(&mut ctx, &mut r, &mut target);
        let clear = pack(ctx.clear_color.to_array());
        assert!(px.iter().all(|p| *p == clear), "removed shape must be erased");
    }

    #[test]
    fn glass_tints_its_backdrop() {
        let (w, h) = (200usize, 200usize);
        let mut ctx = Context::new();
        let mut r = SoftRenderer::new();
        let mut px = vec![0xFF000000u32; w * h];
        let events = Vec::new();
        ctx.begin_frame(vec2(w as f32, h as f32), 1.0, 0.0, &events);
        let layer = ctx.layer(Id::new("glass"), Order::Content);
        let mut p = ctx.painter(layer, ctx.screen);
        p.fill(
            Rect::from_min_size(Vec2::ZERO, vec2(200.0, 200.0)),
            Corner::Radius(0.0),
            Color::rgb(0.0, 0.0, 0.8),
        );
        p.glass(&Glass::new(
            Rect::from_min_size(vec2(40.0, 40.0), vec2(120.0, 120.0)),
            Corner::Radius(24.0),
            Material::REGULAR,
        ));
        ctx.end_frame();
        let mut target = SoftTarget { pixels: &mut px, width: w, height: h, stride: w };
        render_frame(&mut ctx, &mut r, &mut target);
        // Inside the glass the blue backdrop is blurred and tinted, so it is
        // no longer the plain fill; outside it is unchanged.
        let inside = px[100 * w + 100];
        let outside = px[5 * w + 195];
        assert_eq!(outside, 0xFF0000CC, "outside must be untouched ({outside:#x})");
        assert!(inside != 0xFF0000CC, "glass must change the backdrop ({inside:#x})");
    }

    #[test]
    fn glass_moves_with_time() {
        fn frame_at(time: f64) -> Vec<u32> {
            let (w, h) = (200usize, 200usize);
            let mut ctx = Context::new();
            let mut r = SoftRenderer::new();
            let mut px = vec![0xFF000000u32; w * h];
            let events = Vec::new();
            ctx.begin_frame(vec2(w as f32, h as f32), 1.0, time, &events);
            let layer = ctx.layer(Id::new("glass"), Order::Content);
            let mut p = ctx.painter(layer, ctx.screen);
            p.glass(&Glass::new(
                Rect::from_min_size(vec2(40.0, 40.0), vec2(120.0, 120.0)),
                Corner::Radius(24.0),
                Material::REGULAR,
            ));
            ctx.end_frame();
            let mut target = SoftTarget { pixels: &mut px, width: w, height: h, stride: w };
            render_frame(&mut ctx, &mut r, &mut target);
            px
        }
        let a = frame_at(0.0);
        let b = frame_at(0.9);
        let changed = a.iter().zip(&b).filter(|(x, y)| x != y).count();
        assert!(changed > 100, "liquid glass must move over time (changed={changed})");
    }

    #[test]
    fn interaction_kicks_the_glass() {
        fn frame(r: &mut SoftRenderer, t: f64, glow: f32) -> Vec<u32> {
            let (w, h) = (200usize, 200usize);
            let mut ctx = Context::new();
            let mut px = vec![0xFF000000u32; w * h];
            let events = Vec::new();
            ctx.begin_frame(vec2(w as f32, h as f32), 1.0, t, &events);
            let layer = ctx.layer(Id::new("glass"), Order::Content);
            let mut p = ctx.painter(layer, ctx.screen);
            let mut g = Glass::new(
                Rect::from_min_size(vec2(40.0, 40.0), vec2(120.0, 120.0)),
                Corner::Radius(24.0),
                Material::REGULAR,
            );
            g.glow = Some((vec2(100.0, 100.0), glow));
            p.glass(&g);
            ctx.end_frame();
            let mut target = SoftTarget { pixels: &mut px, width: w, height: h, stride: w };
            render_frame(&mut ctx, r, &mut target);
            px
        }

        let mut kicked = SoftRenderer::new();
        kicked.set_full_redraw(true);
        frame(&mut kicked, 1.0, 0.0);
        // A press: the element stays put, its glow changes.
        frame(&mut kicked, 1.02, 1.0);
        let wobble = frame(&mut kicked, 1.06, 1.0);
        assert!(kicked.kicks.iter().any(|(_, k)| k.amp > 0.0), "an interaction must kick the glass");

        let mut still = SoftRenderer::new();
        still.set_full_redraw(true);
        let plain = frame(&mut still, 1.06, 1.0);
        let changed = wobble.iter().zip(&plain).filter(|(a, b)| a != b).count();
        assert!(changed > 100, "the kicked glass must differ from an untouched one (changed={changed})");

        // The wobble decays back to the plain liquid motion.
        let settled = frame(&mut kicked, 3.0, 1.0);
        let reference = frame(&mut still, 3.0, 1.0);
        assert_eq!(settled, reference, "the wobble must settle");
    }

    #[test]
    fn overlay_keeps_the_backdrop() {
        let (w, h) = (32usize, 32usize);
        let mut ctx = Context::new();
        let mut r = SoftRenderer::new();
        r.set_overlay(true);
        let mut px = vec![0xFF123456u32; w * h];
        let events = Vec::new();
        ctx.begin_frame(vec2(w as f32, h as f32), 1.0, 0.0, &events);
        let layer = ctx.layer(Id::new("test"), Order::Content);
        let mut p = ctx.painter(layer, ctx.screen);
        p.fill(
            Rect::from_min_size(vec2(8.0, 8.0), vec2(8.0, 8.0)),
            Corner::Radius(2.0),
            Color::rgb(1.0, 0.0, 0.0),
        );
        ctx.end_frame();
        let mut target = SoftTarget { pixels: &mut px, width: w, height: h, stride: w };
        render_frame(&mut ctx, &mut r, &mut target);
        // Untouched corner keeps the host's backdrop.
        assert_eq!(px[0], 0xFF123456);
        // The shape was still drawn.
        assert!(((px[12 * w + 12] >> 16) & 0xFF) > 200);
    }

    #[test]
    fn renders_a_line() {
        let mut ctx = Context::new();
        let mut events = Vec::new();
        ctx.begin_frame(vec2(32.0, 32.0), 1.0, 0.0, &mut events);
        let layer = ctx.layer(Id::new("test"), Order::Content);
        let mut p = ctx.painter(layer, ctx.screen);
        p.line(vec2(4.0, 16.0), vec2(28.0, 16.0), 2.0, Color::rgb(0.0, 1.0, 0.0));
        ctx.end_frame();
        let mut pixels = vec![0u32; 32 * 32];
        let mut target = SoftTarget { pixels: &mut pixels, width: 32, height: 32, stride: 32 };
        let mut r = SoftRenderer::new();
        render_frame(&mut ctx, &mut r, &mut target);
        let green = (pixels[16 * 32 + 16] >> 8) & 0xFF;
        assert!(green > 150, "expected green line, got {:#x}", pixels[16 * 32 + 16]);
    }
}
