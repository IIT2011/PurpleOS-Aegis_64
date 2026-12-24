//! Text layout for kernel builds.
//!
//! Same public surface as the host [`text`](self) module, but shaped and
//! rasterized from outlines with `ttf-parser` and `harfrust` instead of
//! cosmic-text. Bidirectional lines are split into visual-order runs with
//! `unicode-bidi`. The interface fonts are compiled in
//! ([`TextEngine::new`]); more can be added with [`TextEngine::add_font`].
//! Vertical writing, color emoji and a monospace face are not supported.
//!
//! Layouts and rasterized glyphs are cached, so laying out and drawing the
//! same text every frame is cheap.

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::hash::{Hash, Hasher};
use core::time::Duration;
#[cfg(not(feature = "std"))]
#[allow(unused_imports)]
use core_maths::CoreFloat;

use ttf_parser::{Face, GlyphId, OutlineBuilder};

use crate::geometry::{Vec2, vec2};
use crate::icon::Icon;

/// The glyph atlas grows to this size before it is ever cleared.
pub(crate) const MAX_ATLAS_SIZE: u32 = 2048;
/// Kernel builds start small (a quarter MiB) because the kernel heap is
/// limited; the atlas doubles on demand up to [`MAX_ATLAS_SIZE`].
pub(crate) const ATLAS_SIZE: u32 = 512;
pub(crate) const SPRITE_ATLAS_SIZE: u32 = 256;

const INTER_REGULAR: &[u8] = include_bytes!("../assets/Inter-Regular.ttf");
const INTER_BOLD: &[u8] = include_bytes!("../assets/Inter-Bold.ttf");

/// Font weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Weight {
    /// 400.
    #[default]
    Regular,
    /// 500.
    Medium,
    /// 600.
    Semibold,
    /// 700.
    Bold,
}

impl Weight {
    fn value(self) -> u16 {
        match self {
            Weight::Regular => 400,
            Weight::Medium => 500,
            Weight::Semibold => 600,
            Weight::Bold => 700,
        }
    }

    /// Embedded font index for this weight: 0 regular, 1 bold.
    fn font(self) -> usize {
        if self.value() >= 600 { 1 } else { 0 }
    }
}

/// Horizontal alignment of wrapped lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum TextAlign {
    /// Lines start at the left edge.
    #[default]
    Left,
    /// Lines are centered.
    Center,
    /// Lines end at the right edge.
    Right,
}

/// How text is set: size, weight, font and wrapping.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    /// Font size in points.
    pub size: f32,
    /// Font weight.
    pub weight: Weight,
    /// Use the monospace font.
    pub mono: bool,
    /// Wrap lines at this width in points. `None` keeps one line.
    pub wrap: Option<f32>,
    /// Alignment of wrapped lines.
    pub align: TextAlign,
}

impl TextStyle {
    /// Creates a regular, unwrapped style of `size` points.
    pub fn new(size: f32) -> Self {
        Self { size, weight: Weight::Regular, mono: false, wrap: None, align: TextAlign::Left }
    }
    /// Sets the weight.
    pub fn weight(mut self, weight: Weight) -> Self {
        self.weight = weight;
        self
    }
    /// Uses the monospace font.
    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }
    /// Wraps lines at `width` points.
    pub fn wrap(mut self, width: f32) -> Self {
        self.wrap = Some(width);
        self
    }
    /// Sets the alignment of wrapped lines.
    pub fn align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Glyph {
    /// Pen position in points, relative to the layout origin. `y` is the baseline.
    pub pos: Vec2,
    font: u8,
    glyph: u16,
}

#[derive(Clone, Debug)]
pub(crate) struct Line {
    pub top: f32,
    pub height: f32,
    /// Byte range in the source text.
    pub start: usize,
    pub end: usize,
    /// (byte offset, x) for every cursor stop on the line, in order.
    pub stops: Vec<(usize, f32)>,
}

/// Text that has been shaped and laid out. Paint it with
/// [`Painter::text`](crate::Painter::text).
#[derive(Clone, Debug)]
pub struct TextLayout {
    /// Size of the laid out text in points.
    pub size: Vec2,
    /// Font size it was laid out at.
    pub font_size: f32,
    pub(crate) glyphs: Vec<Glyph>,
    pub(crate) lines: Vec<Line>,
}

impl TextLayout {
    /// Returns the caret before byte `index` as `(x, top, height)`.
    pub fn caret(&self, index: usize) -> (f32, f32, f32) {
        for (i, l) in self.lines.iter().enumerate() {
            let last = i + 1 == self.lines.len();
            if index <= l.end || last {
                let next_starts_here = !last && self.lines[i + 1].start == index && index == l.end;
                if next_starts_here {
                    continue;
                }
                let x = l.stops.iter().rev().find(|s| s.0 <= index).map_or(0.0, |s| s.1);
                return (x, l.top, l.height);
            }
        }
        (0.0, 0.0, self.font_size * 1.3)
    }

    /// Returns the byte index closest to `point`.
    pub fn hit(&self, point: Vec2) -> usize {
        let p = point;
        let Some(line) = self.lines.iter().find(|l| p.y < l.top + l.height).or(self.lines.last()) else {
            return 0;
        };
        let mut best = (f32::MAX, line.start);
        for &(i, x) in &line.stops {
            let d = (x - p.x).abs();
            if d < best.0 {
                best = (d, i);
            }
        }
        best.1
    }
}

/// Where a rasterized glyph lives in its atlas.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AtlasEntry {
    pub uv: [f32; 4],
    pub offset: Vec2,
    pub size: Vec2,
    pub color: bool,
}

pub(crate) struct AtlasUpload {
    pub color: bool,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

struct Shelf {
    size: u32,
    x: u32,
    y: u32,
    row: u32,
}

impl Shelf {
    fn new(size: u32) -> Self {
        Self { size, x: 1, y: 1, row: 0 }
    }
    fn allocate(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if self.x + w + 1 > self.size {
            self.x = 1;
            self.y += self.row + 1;
            self.row = 0;
        }
        if self.y + h + 1 > self.size || w + 2 > self.size {
            return None;
        }
        let at = (self.x, self.y);
        self.x += w + 1;
        self.row = self.row.max(h);
        Some(at)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Glyph(u8, u16, u32),
    Icon(Icon, u32),
}

/// Lays out text and keeps the fonts. Reach it through
/// [`Context::text`](crate::Context::text).
pub struct TextEngine {
    fonts: Vec<Vec<u8>>,
    layouts: BTreeMap<u64, (Rc<TextLayout>, u64, f64)>,
    retention: f64,
    time: f64,
    atlas: BTreeMap<Key, Option<AtlasEntry>>,
    shelf: Shelf,
    sprite_shelf: Shelf,
    pub(crate) uploads: Vec<AtlasUpload>,
    frame: u64,
    full: bool,
    ppp: f32,
    pub(crate) atlas_size: u32,
    pub(crate) atlas_reset: bool,
    grown: bool,
}

impl Default for TextEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(dead_code)]
impl TextEngine {
    /// Creates an engine with the interface fonts compiled in.
    pub fn new() -> Self {
        Self {
            fonts: vec![INTER_REGULAR.to_vec(), INTER_BOLD.to_vec()],
            layouts: BTreeMap::new(),
            retention: 30.0,
            time: 0.0,
            atlas: BTreeMap::new(),
            shelf: Shelf::new(ATLAS_SIZE),
            sprite_shelf: Shelf::new(SPRITE_ATLAS_SIZE),
            uploads: Vec::new(),
            frame: 0,
            full: false,
            ppp: 1.0,
            atlas_size: ATLAS_SIZE,
            atlas_reset: false,
            grown: false,
        }
    }

    /// Adds a font file. Its outline data becomes available as an extra
    /// fallback face.
    pub fn add_font(&mut self, bytes: Vec<u8>) {
        self.fonts.push(bytes);
        self.layouts.clear();
    }

    /// Keeps layouts that are not drawn for at least `keep`.
    pub fn set_retention(&mut self, keep: Duration) {
        self.retention = keep.as_secs_f64();
    }

    /// Number of laid out texts in the cache.
    pub fn cached_layouts(&self) -> usize {
        self.layouts.len()
    }

    /// Picks the face that covers most of `run`, preferring `primary`.
    fn run_font(&self, run: &str, primary: usize) -> usize {
        if let Some(face) = self.face(primary) {
            if run.chars().any(|c| face.glyph_index(c).is_some()) {
                return primary;
            }
        }
        for i in 0..self.fonts.len() {
            if i != primary {
                if let Some(face) = self.face(i) {
                    if run.chars().any(|c| face.glyph_index(c).is_some()) {
                        return i;
                    }
                }
            }
        }
        primary
    }

    /// Shapes one directional run with harfrust and appends its glyphs and
    /// caret stops. Returns the pen position after the run.
    #[allow(clippy::too_many_arguments)]
    fn shape_run(
        &self,
        run: &str,
        font_idx: usize,
        px: f32,
        rtl: bool,
        pen_start: f32,
        baseline: f32,
        byte_base: usize,
        glyphs: &mut Vec<Glyph>,
        stops: &mut Vec<(usize, f32)>,
    ) -> f32 {
        let Some(data) = self.fonts.get(font_idx) else {
            return pen_start;
        };
        let Ok(font) = harfrust::FontRef::from_index(data, 0) else {
            return pen_start;
        };
        let upem = match self.face(font_idx) {
            Some(f) => f.units_per_em() as f32,
            None => 1000.0,
        };
        let scale = px / upem;
        let shaper_data = harfrust::ShaperData::new(&font);
        let shaper = shaper_data.shaper(&font).build();
        let mut buf = harfrust::UnicodeBuffer::new();
        buf.push_str(run);
        buf.set_direction(if rtl {
            harfrust::Direction::RightToLeft
        } else {
            harfrust::Direction::LeftToRight
        });
        let out = shaper.shape(buf, &[]);
        let mut pen = pen_start;
        for (info, pos) in out.glyph_infos().iter().zip(out.glyph_positions()) {
            let gx = pen + pos.x_offset as f32 * scale;
            let gy = baseline - pos.y_offset as f32 * scale;
            glyphs.push(Glyph { pos: vec2(gx, gy), font: font_idx as u8, glyph: info.glyph_id as u16 });
            stops.push((byte_base + info.cluster as usize, pen));
            pen += pos.x_advance as f32 * scale;
        }
        pen
    }

    /// Picks the face and glyph for `c`, falling back to the other loaded
    /// fonts when the primary face has no glyph.
    fn glyph_for(&self, c: char, primary: usize) -> (usize, GlyphId) {
        if let Some(f) = self.face(primary) {
            if let Some(g) = f.glyph_index(c) {
                return (primary, g);
            }
        }
        for i in 0..self.fonts.len() {
            if i != primary {
                if let Some(f) = self.face(i) {
                    if let Some(g) = f.glyph_index(c) {
                        return (i, g);
                    }
                }
            }
        }
        (primary, GlyphId(0))
    }

    fn face(&self, font: usize) -> Option<Face<'_>> {
        let data = self.fonts.get(font)?;
        Face::parse(data, 0).ok()
    }

    pub(crate) fn begin_frame(&mut self, ppp: f32, time: f64) {
        self.frame += 1;
        self.time = time;
        if ppp != self.ppp {
            self.ppp = ppp;
            self.layouts.clear();
            self.full = true;
        }
        if self.full {
            self.full = false;
            self.atlas.clear();
            self.shelf = Shelf::new(self.atlas_size);
            self.sprite_shelf = Shelf::new(SPRITE_ATLAS_SIZE);
            self.uploads.clear();
            self.atlas_reset = true;
        }
        if self.frame % 240 == 0 {
            let (f, now, keep) = (self.frame, self.time, self.retention);
            let keep = if self.layouts.len() > 20_000 { 0.0 } else { keep };
            self.layouts.retain(|_, v| f - v.1 < 240 || now - v.2 < keep);
        }
    }

    /// Lays out `text` in `style`. Results are cached.
    pub fn layout(&mut self, text: &str, style: &TextStyle) -> Rc<TextLayout> {
        let mut h = crate::context::LocalHasher::new();
        text.hash(&mut h);
        style.size.to_bits().hash(&mut h);
        style.weight.hash(&mut h);
        style.mono.hash(&mut h);
        style.wrap.map(f32::to_bits).hash(&mut h);
        style.align.hash(&mut h);
        let key = h.finish();
        if let Some((l, used, at)) = self.layouts.get_mut(&key) {
            (*used, *at) = (self.frame, self.time);
            return l.clone();
        }
        let l = Rc::new(self.shape(text, style));
        self.layouts.insert(key, (l.clone(), self.frame, self.time));
        l
    }

    fn shape(&self, text: &str, st: &TextStyle) -> TextLayout {
        let ppp = self.ppp;
        let px = st.size * ppp;
        let line_h = (px * 1.28).round();
        let font_idx = st.weight.font();
        let face = self.face(font_idx).or_else(|| self.face(0));
        let Some(face) = face else {
            let lines =
                vec![Line { top: 0.0, height: line_h / ppp, start: 0, end: 0, stops: vec![(0, 0.0)] }];
            return TextLayout { size: Vec2::ZERO, font_size: st.size, glyphs: Vec::new(), lines };
        };
        let scale = px / face.units_per_em() as f32;
        let ascent = face.ascender() as f32 * scale;
        let wrap = st.wrap.map(|w| w * ppp);
        let measure = |c: char| -> f32 {
            let gid = face.glyph_index(c).unwrap_or(GlyphId(0));
            face.glyph_hor_advance(gid).unwrap_or(0) as f32 * scale
        };

        // Greedy word wrapping into lines of byte ranges.
        let mut rows: Vec<(usize, usize)> = Vec::new();
        for (p_start, para) in split_paragraphs(text) {
            match wrap {
                None => rows.push((p_start, p_start + para.len())),
                Some(w) => {
                    let mut line_start = p_start;
                    let mut width = 0.0f32;
                    let mut last_space: Option<usize> = None;
                    for (i, c) in para.char_indices() {
                        let adv = measure(c);
                        if width + adv > w && width > 0.0 {
                            let brk = last_space.unwrap_or(p_start + i);
                            rows.push((line_start, brk));
                            line_start = brk;
                            last_space = None;
                            // Re-measure from the break to here.
                            width = 0.0;
                            for c2 in text[line_start..p_start + i].chars() {
                                width += measure(c2);
                            }
                        }
                        if c == ' ' {
                            last_space = Some(p_start + i + 1);
                        }
                        width += adv;
                    }
                    rows.push((line_start, p_start + para.len()));
                }
            }
        }

        let mut glyphs = Vec::new();
        let mut lines: Vec<Line> = Vec::new();
        let mut max_width = 0f32;
        for (n, (start, end)) in rows.iter().copied().enumerate() {
            let top = n as f32 * line_h / ppp;
            let baseline = top + ascent / ppp;
            let g_start = glyphs.len();
            let mut stops: Vec<(usize, f32)> = Vec::new();
            let mut pen = 0.0f32;
            let line_text = &text[start..end];
            // Visual-order bidi runs for this line.
            let mut runs: Vec<(usize, usize, bool)> = Vec::new();
            if line_text.is_empty() {
                runs.push((0, 0, false));
            } else {
                let info = unicode_bidi::BidiInfo::new(line_text, None);
                if let Some(para) = info.paragraphs.first() {
                    let (levels, visual) = info.visual_runs(para, para.range.clone());
                    for run in visual {
                        let level = levels[run.start];
                        runs.push((run.start, run.end, level.is_rtl()));
                    }
                } else {
                    runs.push((0, line_text.len(), false));
                }
            }
            for (rs, re, rtl) in runs {
                let run_text = &line_text[rs..re];
                if run_text.is_empty() {
                    continue;
                }
                let fi = self.run_font(run_text, font_idx);
                pen =
                    self.shape_run(run_text, fi, px, rtl, pen, baseline, start + rs, &mut glyphs, &mut stops);
            }
            stops.sort_by_key(|s| s.0);
            if stops.is_empty() {
                stops.push((start, 0.0));
            }
            stops.push((end, pen));
            let width = pen;
            max_width = max_width.max(width);
            let mut shift = 0.0;
            if st.align != TextAlign::Left {
                let box_w = st.wrap.unwrap_or(max_width) * ppp;
                shift = match st.align {
                    TextAlign::Left => 0.0,
                    TextAlign::Center => (box_w - width) * 0.5 / ppp,
                    TextAlign::Right => (box_w - width) / ppp,
                };
            }
            if shift != 0.0 {
                for s in &mut stops {
                    s.1 += shift;
                }
                for g in &mut glyphs[g_start..] {
                    g.pos.x += shift;
                }
            }
            lines.push(Line { top, height: line_h / ppp, start, end, stops });
        }
        if lines.is_empty() {
            lines.push(Line { top: 0.0, height: line_h / ppp, start: 0, end: 0, stops: vec![(0, 0.0)] });
        }
        let height = lines.last().map_or(line_h / ppp, |l| l.top + l.height);
        let width = if st.wrap.is_some() { st.wrap.unwrap_or(max_width) } else { max_width };
        TextLayout { size: vec2(width, height), font_size: st.size, glyphs, lines }
    }

    /// Rasterize (or fetch) a glyph drawn at pixel position `pos`. Returns the
    /// entry plus the integer pixel origin.
    pub(crate) fn glyph(&mut self, g: &Glyph, px: f32, pos: Vec2) -> Option<(AtlasEntry, Vec2)> {
        let quant = (px * 4.0).round() as u32;
        let k = Key::Glyph(g.font, g.glyph, quant);
        let origin = vec2(pos.x.floor(), pos.y.floor());
        if let Some(e) = self.atlas.get(&k) {
            return e.map(|e| (e, origin));
        }
        let entry = self.raster_glyph(g.font, g.glyph, px);
        self.atlas.insert(k, entry);
        entry.map(|e| (e, origin))
    }

    fn raster_glyph(&mut self, font: u8, glyph: u16, px: f32) -> Option<AtlasEntry> {
        let face = self.face(font as usize).or_else(|| self.face(0))?;
        let scale = px / face.units_per_em() as f32;
        let mut builder = Outline::new(scale);
        face.outline_glyph(GlyphId(glyph), &mut builder);
        let (w, h, data, left, top) = builder.rasterize()?;
        // `top` is in flipped (screen-down) coordinates relative to the
        // baseline, so it is already the offset from the pen origin.
        self.insert(false, w, h, data, vec2(left, top))
    }

    /// Icon rasterized at `px` by `px` pixels.
    pub(crate) fn icon(&mut self, icon: Icon, px: u32) -> Option<AtlasEntry> {
        let k = Key::Icon(icon, px);
        if let Some(e) = self.atlas.get(&k) {
            return *e;
        }
        let (data, w, h) = icon.rasterize(px);
        let entry = self.insert(false, w, h, data, Vec2::ZERO);
        self.atlas.insert(k, entry);
        entry
    }

    fn insert(&mut self, color: bool, w: u32, h: u32, data: Vec<u8>, offset: Vec2) -> Option<AtlasEntry> {
        let mut place = if color { self.sprite_shelf.allocate(w, h) } else { self.shelf.allocate(w, h) };
        if place.is_none() && !color && self.atlas_size < MAX_ATLAS_SIZE {
            self.grow_atlas();
            place = self.shelf.allocate(w, h);
        }
        let size = if color { SPRITE_ATLAS_SIZE } else { self.atlas_size } as f32;
        let Some((x, y)) = place else {
            self.full = true;
            return None;
        };
        self.uploads.push(AtlasUpload { color, x, y, w, h, data });
        Some(AtlasEntry {
            uv: [x as f32 / size, y as f32 / size, (x + w) as f32 / size, (y + h) as f32 / size],
            offset,
            size: vec2(w as f32, h as f32),
            color,
        })
    }

    fn grow_atlas(&mut self) {
        self.grown = true;
        self.atlas_size *= 2;
        self.shelf.size = self.atlas_size;
        for e in self.atlas.values_mut().flatten() {
            if !e.color {
                e.uv = e.uv.map(|v| v * 0.5);
            }
        }
    }

    /// The atlas grew during this frame.
    pub(crate) fn take_grown(&mut self) -> bool {
        core::mem::take(&mut self.grown)
    }

    /// The atlas overflowed during this frame; it is rebuilt on the next one.
    pub(crate) fn needs_rebuild(&self) -> bool {
        self.full
    }
}

/// Horizontal kerning adjustment between two glyphs of `face`, in font units.
#[allow(dead_code)]
fn kern(face: &Face<'_>, left: GlyphId, right: GlyphId) -> f32 {
    let Some(kern) = face.tables().kern else {
        return 0.0;
    };
    for st in kern.subtables {
        if !st.horizontal || st.variable {
            continue;
        }
        if let Some(v) = st.glyphs_kerning(left, right) {
            return v as f32;
        }
    }
    0.0
}

/// Splits text into paragraphs, keeping each one's byte offset.
fn split_paragraphs(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (i, c) in text.char_indices() {
        if c == '\n' {
            out.push((start, &text[start..=i]));
            start = i + 1;
        }
    }
    out.push((start, &text[start..]));
    out
}

/// Flattens a glyph outline in pixel space and rasterizes it with 4x4
/// supersampling into an 8-bit coverage bitmap.
struct Outline {
    scale: f32,
    edges: Vec<[f32; 4]>,
    start: Vec2,
    cur: Vec2,
    min: Vec2,
    max: Vec2,
}

impl Outline {
    fn new(scale: f32) -> Self {
        Self {
            scale,
            edges: Vec::new(),
            start: Vec2::ZERO,
            cur: Vec2::ZERO,
            min: Vec2::splat(f32::MAX),
            max: Vec2::splat(f32::MIN),
        }
    }

    fn point(&mut self, x: f32, y: f32) -> Vec2 {
        let p = vec2(x * self.scale, -y * self.scale);
        self.min = self.min.min(p);
        self.max = self.max.max(p);
        p
    }

    fn line(&mut self, to: Vec2) {
        let from = self.cur;
        if (from.y - to.y).abs() > 1e-6 || (from.x - to.x).abs() > 1e-6 {
            self.edges.push([from.x, from.y, to.x, to.y]);
        }
        self.cur = to;
    }

    fn rasterize(mut self) -> Option<(u32, u32, Vec<u8>, f32, f32)> {
        if self.edges.is_empty() {
            return None;
        }
        let min = self.min;
        let max = self.max;
        let left = min.x.floor() - 1.0;
        let top = min.y.floor() - 1.0;
        let w = (max.x.ceil() + 1.0 - left).max(1.0) as u32;
        let h = (max.y.ceil() + 1.0 - top).max(1.0) as u32;
        if w == 0 || h == 0 || w > 512 || h > 512 {
            return None;
        }
        // Shift edges so the bitmap origin is (0,0).
        for e in &mut self.edges {
            e[0] -= left;
            e[1] -= top;
            e[2] -= left;
            e[3] -= top;
        }
        const SS: u32 = 4;
        let mut cov = vec![0u16; (w * h) as usize];
        let mut xs: Vec<(f32, i32)> = Vec::new();
        for row in 0..h {
            for sub in 0..SS {
                let sy = row as f32 + (sub as f32 + 0.5) / SS as f32;
                xs.clear();
                for e in &self.edges {
                    let (x0, y0, x1, y1) = (e[0], e[1], e[2], e[3]);
                    let (ylo, yhi) = if y0 < y1 { (y0, y1) } else { (y1, y0) };
                    if sy < ylo || sy >= yhi {
                        continue;
                    }
                    let t = (sy - y0) / (y1 - y0);
                    xs.push((x0 + (x1 - x0) * t, if y1 > y0 { 1 } else { -1 }));
                }
                if xs.is_empty() {
                    continue;
                }
                xs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(core::cmp::Ordering::Equal));
                let mut winding = 0i32;
                let mut span_start = 0f32;
                for &(x, dir) in &xs {
                    if winding == 0 {
                        span_start = x;
                    }
                    winding += dir;
                    if winding == 0 {
                        // Add horizontal coverage of [span_start, x] to this row.
                        let a = span_start.max(0.0);
                        let b = x.min(w as f32);
                        if b <= a {
                            continue;
                        }
                        let mut px = a.floor() as u32;
                        while px < w && (px as f32) < b {
                            let lo = a.max(px as f32);
                            let hi = b.min(px as f32 + 1.0);
                            if hi > lo {
                                cov[(row * w + px) as usize] += ((hi - lo) * (255.0 / SS as f32)) as u16;
                            }
                            px += 1;
                        }
                    }
                }
            }
        }
        let data = cov.iter().map(|&c| c.min(255) as u8).collect();
        Some((w, h, data, left, top))
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = self.point(x, y);
        self.start = p;
        self.cur = p;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.point(x, y);
        self.line(p);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let ctrl = self.point(x1, y1);
        let to = self.point(x, y);
        let from = self.cur;
        let steps = 8;
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let mt = 1.0 - t;
            let p = vec2(
                mt * mt * from.x + 2.0 * mt * t * ctrl.x + t * t * to.x,
                mt * mt * from.y + 2.0 * mt * t * ctrl.y + t * t * to.y,
            );
            self.line(p);
        }
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let c1 = self.point(x1, y1);
        let c2 = self.point(x2, y2);
        let to = self.point(x, y);
        let from = self.cur;
        let steps = 10;
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let mt = 1.0 - t;
            let p = vec2(
                mt * mt * mt * from.x + 3.0 * mt * mt * t * c1.x + 3.0 * mt * t * t * c2.x + t * t * t * to.x,
                mt * mt * mt * from.y + 3.0 * mt * mt * t * c1.y + 3.0 * mt * t * t * c2.y + t * t * t * to.y,
            );
            self.line(p);
        }
    }
    fn close(&mut self) {
        let s = self.start;
        self.line(s);
    }
}
