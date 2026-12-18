//! Kernel-side icon rasterization.
//!
//! The host build uses `zeno`; kernel builds have no std-only crates, so this
//! module parses the same 24x24 SVG-style path data and rasterizes it with a
//! supersampled scanline filler. Fills use the nonzero rule; strokes are
//! expanded into quads plus round joins and caps.

use alloc::vec;
use alloc::vec::Vec;
#[cfg(not(feature = "std"))]
#[allow(unused_imports)]
use core_maths::CoreFloat;

use crate::icon::{Icon, Part};

type Pt = (f32, f32);

const SS: u32 = 4;

/// Coverage mask of `px` by `px` pixels.
pub(crate) fn rasterize(icon: Icon, px: u32) -> (Vec<u8>, u32, u32) {
    let n = px.clamp(1, Icon::MAX_RASTER_PX);
    let mut out = vec![0u8; (n * n) as usize];
    let scale = n as f32 / 24.0;
    for part in icon.parts() {
        let mut buf = vec![0u8; out.len()];
        match part {
            Part::Fill(d) => {
                let polys = parse_path(d, scale);
                fill_polygons(&polys, n, n, &mut buf);
            }
            Part::Line(d) => {
                let lines = parse_path(d, scale);
                let w = 1.9 * scale;
                for poly in &lines {
                    for seg in poly.windows(2) {
                        let quad = thick_segment(seg[0], seg[1], w);
                        fill_polygons(&[quad], n, n, &mut buf);
                    }
                    for p in poly {
                        let circle = disc(*p, w * 0.5);
                        fill_polygons(&[circle], n, n, &mut buf);
                    }
                }
            }
        }
        for (o, b) in out.iter_mut().zip(&buf) {
            *o = (*o).max(*b);
        }
    }
    (out, n, n)
}

fn disc(c: Pt, r: f32) -> Vec<Pt> {
    let steps = 12;
    (0..steps)
        .map(|i| {
            let a = i as f32 / steps as f32 * core::f32::consts::TAU;
            (c.0 + r * a.cos(), c.1 + r * a.sin())
        })
        .collect()
}

fn thick_segment(a: Pt, b: Pt, w: f32) -> Vec<Pt> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-6 {
        return disc(a, w * 0.5);
    }
    let (nx, ny) = (-dy / len * w * 0.5, dx / len * w * 0.5);
    vec![(a.0 + nx, a.1 + ny), (b.0 + nx, b.1 + ny), (b.0 - nx, b.1 - ny), (a.0 - nx, a.1 - ny)]
}

/// Rasterizes each polygon into `buf` (max blended) with 4x4 supersampling.
fn fill_polygons(polys: &[Vec<Pt>], w: u32, h: u32, buf: &mut [u8]) {
    let mut edges: Vec<[f32; 4]> = Vec::new();
    for poly in polys {
        for i in 0..poly.len() {
            let a = poly[i];
            let b = poly[(i + 1) % poly.len()];
            if (a.1 - b.1).abs() > 1e-6 {
                edges.push([a.0, a.1, b.0, b.1]);
            }
        }
    }
    if edges.is_empty() {
        return;
    }
    let mut xs: Vec<(f32, i32)> = Vec::new();
    let mut acc = vec![0u16; (w * h) as usize];
    for row in 0..h {
        for sub in 0..SS {
            let sy = row as f32 + (sub as f32 + 0.5) / SS as f32;
            xs.clear();
            for e in &edges {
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
                            acc[(row * w + px) as usize] += ((hi - lo) * (255.0 / SS as f32)) as u16;
                        }
                        px += 1;
                    }
                }
            }
        }
    }
    for (o, a) in buf.iter_mut().zip(&acc) {
        *o = (*o).max((*a).min(255) as u8);
    }
}

// ---- SVG-style path parsing (M, L, C, Q, A, Z, absolute and relative) ----

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn skip_sep(&mut self) {
        while self.i < self.s.len()
            && (self.s[self.i] == b' ' || self.s[self.i] == b',' || self.s[self.i] == b'\t')
        {
            self.i += 1;
        }
    }

    fn number(&mut self) -> Option<f32> {
        self.skip_sep();
        let start = self.i;
        if self.i < self.s.len() && (self.s[self.i] == b'-' || self.s[self.i] == b'+') {
            self.i += 1;
        }
        while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
            self.i += 1;
        }
        if self.i < self.s.len() && self.s[self.i] == b'.' {
            self.i += 1;
            while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                self.i += 1;
            }
        }
        let text = core::str::from_utf8(&self.s[start..self.i]).ok()?;
        text.parse::<f32>().ok()
    }

    fn flag(&mut self) -> Option<bool> {
        self.skip_sep();
        match self.s.get(self.i) {
            Some(b'0') => {
                self.i += 1;
                Some(false)
            }
            Some(b'1') => {
                self.i += 1;
                Some(true)
            }
            _ => None,
        }
    }
}

fn parse_path(d: &str, scale: f32) -> Vec<Vec<Pt>> {
    let mut p = Parser { s: d.as_bytes(), i: 0 };
    let mut polys: Vec<Vec<Pt>> = Vec::new();
    let mut cur: Vec<Pt> = Vec::new();
    let mut at: Pt = (0.0, 0.0);
    let mut start: Pt = (0.0, 0.0);
    let mut cmd = b'M';
    while p.i < p.s.len() {
        p.skip_sep();
        if p.i >= p.s.len() {
            break;
        }
        if p.s[p.i].is_ascii_alphabetic() {
            cmd = p.s[p.i];
            p.i += 1;
        }
        let rel = cmd.is_ascii_lowercase();
        let c = cmd.to_ascii_uppercase();
        let (ox, oy) = if rel { at } else { (0.0, 0.0) };
        match c {
            b'M' => {
                let (Some(x), Some(y)) = (p.number(), p.number()) else { break };
                if cur.len() > 1 {
                    polys.push(core::mem::take(&mut cur));
                }
                at = (x + ox, y + oy);
                start = at;
                cur.push(at);
                cmd = if rel { b'l' } else { b'L' };
            }
            b'L' => {
                let (Some(x), Some(y)) = (p.number(), p.number()) else { break };
                at = (x + ox, y + oy);
                cur.push(at);
            }
            b'C' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) =
                    (p.number(), p.number(), p.number(), p.number(), p.number(), p.number())
                else {
                    break;
                };
                let c1 = (x1 + ox, y1 + oy);
                let c2 = (x2 + ox, y2 + oy);
                let to = (x + ox, y + oy);
                let from = at;
                for k in 1..=10 {
                    let t = k as f32 / 10.0;
                    let mt = 1.0 - t;
                    cur.push((
                        mt * mt * mt * from.0
                            + 3.0 * mt * mt * t * c1.0
                            + 3.0 * mt * t * t * c2.0
                            + t * t * t * to.0,
                        mt * mt * mt * from.1
                            + 3.0 * mt * mt * t * c1.1
                            + 3.0 * mt * t * t * c2.1
                            + t * t * t * to.1,
                    ));
                }
                at = to;
            }
            b'Q' => {
                let (Some(x1), Some(y1), Some(x), Some(y)) = (p.number(), p.number(), p.number(), p.number())
                else {
                    break;
                };
                let c1 = (x1 + ox, y1 + oy);
                let to = (x + ox, y + oy);
                let from = at;
                for k in 1..=8 {
                    let t = k as f32 / 8.0;
                    let mt = 1.0 - t;
                    cur.push((
                        mt * mt * from.0 + 2.0 * mt * t * c1.0 + t * t * to.0,
                        mt * mt * from.1 + 2.0 * mt * t * c1.1 + t * t * to.1,
                    ));
                }
                at = to;
            }
            b'A' => {
                let (Some(rx), Some(ry), Some(rot), Some(large), Some(sweep), Some(x), Some(y)) =
                    (p.number(), p.number(), p.number(), p.flag(), p.flag(), p.number(), p.number())
                else {
                    break;
                };
                let to = (x + ox, y + oy);
                for q in arc_points(at, rx, ry, rot, large, sweep, to) {
                    cur.push(q);
                }
                at = to;
            }
            b'Z' => {
                if cur.len() > 1 {
                    cur.push(start);
                    polys.push(core::mem::take(&mut cur));
                }
                at = start;
                cur.push(at);
            }
            _ => break,
        }
    }
    if cur.len() > 1 {
        polys.push(cur);
    }
    for poly in &mut polys {
        for pt in poly {
            pt.0 *= scale;
            pt.1 *= scale;
        }
    }
    polys
}

fn arc_points(p0: Pt, rx: f32, ry: f32, rot_deg: f32, large: bool, sweep: bool, p1: Pt) -> Vec<Pt> {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx == 0.0 || ry == 0.0 {
        return vec![p1];
    }
    let phi = rot_deg.to_radians();
    let (sin_p, cos_p) = (phi.sin(), phi.cos());
    let dx = (p0.0 - p1.0) * 0.5;
    let dy = (p0.1 - p1.1) * 0.5;
    let x1 = cos_p * dx + sin_p * dy;
    let y1 = -sin_p * dx + cos_p * dy;
    let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut coef = if den > 0.0 { (num.max(0.0) / den).sqrt() } else { 0.0 };
    if large == sweep {
        coef = -coef;
    }
    let cx1 = coef * rx * y1 / ry;
    let cy1 = -coef * ry * x1 / rx;
    let cx = cos_p * cx1 - sin_p * cy1 + (p0.0 + p1.0) * 0.5;
    let cy = sin_p * cx1 + cos_p * cy1 + (p0.1 + p1.1) * 0.5;
    let angle = |ux: f32, uy: f32, vx: f32, vy: f32| -> f32 {
        let dot = ux * vx + uy * vy;
        let len = (ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt();
        let mut a = if len > 0.0 { (dot / len).clamp(-1.0, 1.0).acos() } else { 0.0 };
        if ux * vy - uy * vx < 0.0 {
            a = -a;
        }
        a
    };
    let theta1 = angle(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut dtheta = angle((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry);
    if !sweep && dtheta > 0.0 {
        dtheta -= core::f32::consts::TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += core::f32::consts::TAU;
    }
    let steps = ((dtheta.abs() * 8.0) as usize).max(8);
    let mut out = Vec::with_capacity(steps);
    for k in 1..=steps {
        let t = theta1 + dtheta * (k as f32 / steps as f32);
        let x = cx + rx * t.cos() * cos_p - ry * t.sin() * sin_p;
        let y = cy + rx * t.cos() * sin_p + ry * t.sin() * cos_p;
        out.push((x, y));
    }
    out
}
