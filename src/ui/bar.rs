//! The top bar, drawn with rust-glass widgets and the software renderer.

use purple_glass::PurpleGlass;
use rust_glass::color::Color;
use rust_glass::context::Context;
use rust_glass::geometry::{vec2, Rect as GRect};
use rust_glass::material::{Corner, Glass, Material};
use rust_glass::prelude::*;
use rust_glass::soft::SoftTarget;
use rust_glass::text::{TextStyle, Weight};

use crate::compositor::desktop::BAR_HEIGHT;
use crate::compositor::surface::Surface;
use crate::sync::Spinlock;

struct BarHost {
    host: PurpleGlass,
}

// The UI host is only touched from the compositor path, which holds the
// compositor lock with interrupts disabled; it is never shared across CPUs.
unsafe impl Send for BarHost {}

static BAR_HOST: Spinlock<Option<BarHost>> = Spinlock::new(None);

fn clock_string() -> [u8; 5] {
    let t = crate::drivers::rtc::get_time();
    [
        b'0' + (t.hour / 10) % 10,
        b'0' + t.hour % 10,
        b':',
        b'0' + (t.minute / 10) % 10,
        b'0' + t.minute % 10,
    ]
}

/// A small glass chip for bar items (the clock, the status icons). It uses
/// the toolkit's material so it inherits the rim caustic: the liquid wobble
/// that runs over the rest of the UI runs over these too.
fn liquid_chip(p: &mut rust_glass::paint::Painter<'_>, x0: f32, x1: f32, y0: f32, y1: f32) {
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let rect = GRect::from_min_size(vec2(x0, y0), vec2(x1 - x0, y1 - y0));
    let mut m = Material::REGULAR;
    // The bar is already frosted; the chip only adds shading and the rim.
    m.blur = 0.0;
    // Light touch: mostly backdrop showing through, with a wide, bright rim
    // so the traveling caustic is what you actually notice.
    m.tint_follow = 0.35;
    m.rim = 1.0;
    m.rim_width = 1.6;
    m.tint = Some(Color { r: 0.62, g: 0.47, b: 0.92, a: 0.14 });
    p.glass(&Glass::new(rect, Corner::Capsule, m));
}

fn draw_bar(ctx: &mut Context, title: &str, clock: &str, quick_open: bool, seconds: f32) {
    let screen = ctx.screen;
    // Lay out text before borrowing the painter (the painter borrows the
    // text engine for the rest of the frame).
    let name = ctx.text.layout("Purple OS", &TextStyle::new(11.0).weight(Weight::Semibold));
    let app = ctx.text.layout(title, &TextStyle::new(10.0));
    let time = ctx.text.layout(clock, &TextStyle::new(10.0));
    let text = Color::rgb(0.94, 0.93, 0.96);
    let dim = Color::rgb(0.66, 0.62, 0.74);
    let accent = ctx.theme.accent;

    // The painter must draw into a registered layer, or end_frame drops it.
    let layer = ctx.layer(Id::new("purple bar"), Order::Content);
    let mut p = ctx.painter(layer, screen);
    // Frosted acrylic bar over whatever is behind it.
    p.blur(screen, Corner::Radius(0.0), 8.0);
    p.fill(
        screen,
        Corner::Radius(0.0),
        Color { r: 0.10, g: 0.07, b: 0.14, a: 0.88 },
    );
    // Specular top sheen and bottom separator.
    p.line(vec2(0.0, 0.5), vec2(screen.max.x, 0.5), 1.0, Color { r: 1.0, g: 1.0, b: 1.0, a: 0.10 });
    // A slow highlight drifting along the top edge: the liquid part of the
    // acrylic. It wraps around the strip, with a softer trailing band.
    let span = screen.max.x + 240.0;
    let head = (seconds * 52.0) % span - 120.0;
    for i in 0..3 {
        let x = head - i as f32 * 28.0;
        let a = 0.14 - i as f32 * 0.04;
        p.line(vec2(x, 0.5), vec2(x + 96.0, 0.5), 1.5, Color { r: 1.0, g: 1.0, b: 1.0, a });
    }
    p.line(
        vec2(0.0, screen.max.y - 0.5),
        vec2(screen.max.x, screen.max.y - 0.5),
        1.0,
        Color { r: 0.55, g: 0.40, b: 0.78, a: 0.45 },
    );
    // Left: brand mark (drawn by the caller), system name, then the focused
    // app. Painter::text takes the layout's top-left corner, so center the
    // line boxes in the strip.
    p.text(vec2(38.0, 7.0), &name, text);
    if !title.is_empty() {
        p.text(vec2(38.0 + name.size.x + 14.0, 8.0), &app, dim);
    }
    // Right: status icons at fixed slots, then the clock. Both sit on small
    // glass chips, so they carry the liquid rim like every other surface.
    let clock_x = (screen.max.x - 100.0 - time.size.x).max(0.0);
    liquid_chip(&mut p, screen.max.x - 86.0, screen.max.x - 10.0, 2.0, 26.0);
    liquid_chip(&mut p, clock_x - 7.0, clock_x + time.size.x + 7.0, 3.0, 25.0);
    let icon_color = dim;
    // Status icons mirror the real device state instead of always looking
    // active: Wi-Fi lights up only when an adapter is ready, and the volume
    // icon dims at zero volume.
    let wifi_color = if crate::net::nic_ready() {
        Color::rgb(0.22, 0.74, 0.97)
    } else {
        icon_color
    };
    let volume_color = if crate::drivers::audio::get_volume() == 0 {
        icon_color
    } else {
        text
    };
    p.icon(vec2(screen.max.x - 74.0, 14.0), 12.0, Icon::Wifi, wifi_color);
    p.icon(vec2(screen.max.x - 48.0, 14.0), 12.0, Icon::Volume, volume_color);
    let gear_color = if quick_open { accent } else { icon_color };
    p.icon(vec2(screen.max.x - 22.0, 14.0), 12.0, Icon::Gear, gear_color);
    p.text(vec2(clock_x, 8.0), &time, text);
}

/// Draws the top bar into `target`. Called from the compositor pipeline
/// after windows so the glass blurs the real backdrop.
pub fn render(target: &mut Surface, active_app: Option<&str>, quick_open: bool) {
    if !target.is_valid() || target.width < 160 || target.height < BAR_HEIGHT {
        return;
    }
    let width = target.width;
    let stride = target.stride;
    let time = crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks()) as f64
        / 1000.0;
    let clock_buf = clock_string();
    let clock = core::str::from_utf8(&clock_buf).unwrap_or("--:--");
    let title = active_app.unwrap_or("");

    let mut guard = BAR_HOST.lock();
    let entry = guard.get_or_insert_with(|| {
        let mut host = PurpleGlass::new(width, BAR_HEIGHT);
        // The bar sits on a live backdrop, so its strip is redrawn fully.
        // Overlay mode preserves that backdrop for the blur; a full redraw
        // without it would clear the strip first and lose the blur.
        host.renderer_mut().set_overlay(true);
        host.renderer_mut().set_full_redraw(true);
        host.context_mut().clear_color = Color { r: 0.055, g: 0.039, b: 0.078, a: 1.0 };
        BarHost { host }
    });
    let pixels = unsafe { core::slice::from_raw_parts_mut(target.pixels, stride * BAR_HEIGHT) };
    let mut soft = SoftTarget { pixels, width, height: BAR_HEIGHT, stride };
    entry.host.frame(&mut soft, time, |ctx| draw_bar(ctx, title, clock, quick_open, time as f32));
    // Brand mark on top of the toolkit frame; the text layout starts after it.
    crate::compositor::icons::render_purple_mark(target, 8, 3);
}
