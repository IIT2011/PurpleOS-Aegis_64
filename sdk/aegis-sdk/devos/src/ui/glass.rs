//! The compositor's shared glass primitive, rendered by rust-glass.
//!
//! Every rounded glass surface the kernel draws - the dock, its icons, the
//! control center and other panels, window chrome, the legacy lock screen -
//! goes through [`rounded_glass`]. Running it through the rust-glass software
//! renderer gives all of them the toolkit's glass shading (rim, lens, face)
//! and its time-driven liquid motion, instead of the hand-rolled gradient.
//!
//! The host runs in overlay mode over the region being drawn: it keeps the
//! backdrop the compositor already painted (frost included) and only adds
//! the translucent glass on top.

use purple_glass::PurpleGlass;
use rust_glass::color::Color;
use rust_glass::context::Context;
use rust_glass::geometry::{vec2, Rect};
use rust_glass::material::{Corner, Glass, Material};
use rust_glass::soft::SoftTarget;

use crate::compositor::surface::Surface;
use crate::sync::Spinlock;

struct PrimHost {
    host: PurpleGlass,
}

// Only touched from the compositor path, which holds the compositor lock
// with interrupts disabled.
unsafe impl Send for PrimHost {}

static PRIM_HOST: Spinlock<Option<PrimHost>> = Spinlock::new(None);

/// A packed `0xAARRGGBB` color.
fn argb(v: u32) -> Color {
    Color::rgba(
        ((v >> 16) & 0xFF) as f32 / 255.0,
        ((v >> 8) & 0xFF) as f32 / 255.0,
        (v & 0xFF) as f32 / 255.0,
        ((v >> 24) & 0xFF) as f32 / 255.0,
    )
}

fn draw(ctx: &mut Context, radius: f32, fill: u32, border: u32) {
    let rect = Rect::from_min_size(vec2(0.0, 0.0), ctx.screen.max);
    // Blur is the caller's job (frost_backdrop); this keeps the legacy
    // translucency while adding the toolkit's shading and rim.
    let mut m = Material::REGULAR;
    m.blur = 0.0;
    m.tint = Some(argb(fill));
    let layer = ctx.layer(rust_glass::context::Id::new("glass primitive"), rust_glass::context::Order::Content);
    let mut p = ctx.painter(layer, ctx.screen);
    p.glass(&Glass::new(rect, Corner::Radius(radius), m));
    if (border >> 24) != 0 {
        p.stroke(rect, Corner::Radius(radius), 1.0, argb(border));
    }
}

/// Draws a rounded translucent glass rectangle at (`x`, `y`), clipped to the
/// target, with the same signature as the kernel's original primitive.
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
    let x0 = x.max(0) as usize;
    let y0 = y.max(0) as usize;
    let x1 = ((x + w as i32).max(0) as usize).min(target.width);
    let y1 = ((y + h as i32).max(0) as usize).min(target.height);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (cw, ch) = (x1 - x0, y1 - y0);
    let r = radius.min(cw / 2).min(ch / 2) as f32;
    let stride = target.stride;
    let time = crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks()) as f64 / 1000.0;
    let mut guard = PRIM_HOST.lock();
    let entry = guard.get_or_insert_with(|| {
        let mut host = PurpleGlass::new(cw, ch);
        host.renderer_mut().set_overlay(true);
        host.renderer_mut().set_full_redraw(true);
        PrimHost { host }
    });
    // The slice starts at x0, so the last row only has cw pixels left before
    // the end of the framebuffer: stride * ch would run x0 pixels past it.
    let length = (ch - 1) * stride + cw;
    let pixels = unsafe { core::slice::from_raw_parts_mut(target.pixels.add(y0 * stride + x0), length) };
    let mut soft = SoftTarget { pixels, width: cw, height: ch, stride };
    entry.host.frame(&mut soft, time, |ctx| draw(ctx, r, fill_color, border_color));
}
