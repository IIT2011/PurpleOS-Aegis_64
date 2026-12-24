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

#[derive(Clone, Copy, PartialEq, Eq)]
struct BarCacheKey {
    width: usize,
    clock: [u8; 5],
    title_hash: u64,
    quick_open: bool,
    glassy_on: bool,
    net_ready: bool,
}

struct BarHost {
    host: PurpleGlass,
    cache_key: Option<BarCacheKey>,
    cache_pixels: alloc::vec::Vec<u32>,
}

fn fnv1a_str(s: &str) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for &b in s.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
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
    if !crate::kernel::preferences::glassy_enabled() {
        return;
    }
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let rect = GRect::from_min_size(vec2(x0, y0), vec2(x1 - x0, y1 - y0));
    let mut m = Material::REGULAR;
    // The bar is already frosted; the chip only adds shading and the rim.
    m.blur = 0.0;
    // Light touch: mostly backdrop showing through, with a wide, bright rim
    // so the traveling caustic is what you actually notice.
    m.tint_follow = 0.65;
    m.rim = 1.0;
    m.rim_width = 1.7;
    m.tint = Some(Color { r: 0.72, g: 0.58, b: 1.0, a: 0.18 });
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
    let glassy_on = crate::kernel::preferences::glassy_enabled();
    let _ = glassy_on; // Frosted via fast compositor frost_backdrop in render()
    p.fill(
        screen,
        Corner::Radius(0.0),
        Color {
            r: 0.08,
            g: 0.06,
            b: 0.16,
            a: if glassy_on { 0.42 } else { 0.94 },
        },
    );
    // Specular top sheen and bottom separator.
    p.line(vec2(0.0, 0.5), vec2(screen.max.x, 0.5), 1.0, Color { r: 0.88, g: 0.80, b: 1.0, a: 0.18 });
    if glassy_on {
        // A slow highlight drifting along the top edge: the liquid part of the
        // acrylic. It wraps around the strip, with a softer trailing band.
        let span = screen.max.x + 240.0;
        let head = (seconds * 52.0) % span - 120.0;
        for i in 0..3 {
            let x = head - i as f32 * 28.0;
            let a = 0.14 - i as f32 * 0.04;
            p.line(vec2(x, 0.5), vec2(x + 96.0, 0.5), 1.5, Color { r: 1.0, g: 1.0, b: 1.0, a });
        }
    }
    p.line(
        vec2(0.0, screen.max.y - 0.5),
        vec2(screen.max.x, screen.max.y - 0.5),
        1.0,
        Color { r: 0.72, g: 0.56, b: 1.0, a: 0.34 },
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

/// Ultra-fast integer-only top bar for Glassy OFF mode: bypasses `rust-glass`
/// and `harfrust` shaping completely so full-scene repaints drop from ~44 ms to <2 ms.
fn render_flat(target: &mut Surface, active_app: Option<&str>, quick_open: bool) {
    use crate::compositor::surface::Rect;
    use crate::drivers::font::{text_width, FontWeight};
    let w = target.width;
    let h = BAR_HEIGHT.min(target.height);
    target.fill_rect(Rect::new(0, 0, w, h), 0xF51A_1224);
    target.fill_rect(Rect::new(0, 0, w, 1), 0x1AFFFFFF);
    target.fill_rect(Rect::new(0, h as i32 - 1, w, 1), 0x738C_66C7);

    let text_col = 0xFFF0_EDF5;
    let dim_col = 0xFFA8_9EBD;
    let accent_col = 0xFFA8_55F7;
    let text_y = h.saturating_sub(crate::drivers::font::DESKTOP_HEIGHT) / 2;

    target.draw_text_styled(38, text_y, "Purple OS", text_col, 0, true, w, FontWeight::Bold);
    let name_w = text_width("Purple OS", FontWeight::Bold);
    if let Some(title) = active_app {
        if !title.is_empty() {
            target.draw_text_styled(
                38 + name_w + 14,
                text_y,
                title,
                dim_col,
                0,
                true,
                w,
                FontWeight::Regular,
            );
        }
    }

    let clock_buf = clock_string();
    let clock = core::str::from_utf8(&clock_buf).unwrap_or("--:--");
    let clock_w = text_width(clock, FontWeight::Regular);
    let clock_x = w.saturating_sub(100 + clock_w);
    target.draw_text_styled(clock_x, text_y, clock, text_col, 0, true, w, FontWeight::Regular);

    let wifi_col = if crate::net::nic_ready() { 0xFF38_BDF8 } else { dim_col };
    let vol_col = if crate::drivers::audio::get_volume() == 0 { dim_col } else { text_col };
    let gear_col = if quick_open { accent_col } else { dim_col };
    if w >= 90 {
        use crate::compositor::icons::{shell_icon, ShellIcon};
        let scale = crate::compositor::desktop::ui_scale_pct(target.height);
        let icon_sz = ((14 * scale + 50) / 100).min(h.saturating_sub(6)).max(12);
        let step = (icon_sz + 12) as i32;
        let iy = (h as i32 - icon_sz as i32) / 2;
        let gear_x = w as i32 - icon_sz as i32 - 12;
        let vol_x = gear_x - step;
        let wifi_x = vol_x - step;
        shell_icon(target, ShellIcon::Wifi, wifi_x, iy, icon_sz, wifi_col);
        draw_volume_icon(target, vol_x, (h as i32 - 14) / 2, vol_col);
        shell_icon(target, ShellIcon::Settings, gear_x, iy, icon_sz, gear_col);
    }
}

/// Crisp 14x14 speaker + wave glyph drawn with integer rects (zero shader cost).
fn draw_volume_icon(target: &mut Surface, x: i32, y: i32, color: u32) {
    use crate::compositor::surface::Rect;
    // Speaker body and cone
    target.fill_rect(Rect::new(x + 2, y + 5, 2, 4), color);
    target.fill_rect(Rect::new(x + 4, y + 4, 2, 6), color);
    target.fill_rect(Rect::new(x + 6, y + 2, 1, 10), color);
    // Sound waves
    target.fill_rect(Rect::new(x + 9, y + 5, 1, 4), color);
    target.fill_rect(Rect::new(x + 11, y + 3, 1, 8), color);
}

/// Draws the top bar into `target`. Called from the compositor pipeline
/// after windows so the glass blurs the real backdrop.
pub fn render(target: &mut Surface, active_app: Option<&str>, quick_open: bool) {
    if !target.is_valid() || target.width < 160 || target.height < BAR_HEIGHT {
        return;
    }
    if !crate::kernel::preferences::glassy_enabled() {
        render_flat(target, active_app, quick_open);
        if let Some((_, _, swell, p_int, _)) = crate::compositor::motion::liquid_press_sample(0, 0, 120, BAR_HEIGHT) {
        let s = (swell / 2).clamp(0, 3);
        let a = (p_int >> 1).min(140);
        crate::ui::glass::rounded_glass(target, 6 - s, 1 - s, 26 + (s as usize) * 2, 26 + (s as usize) * 2, 8, (a << 24) | 0xA855F7, (a << 24) | 0xE8D4FF);
    }
    crate::compositor::icons::render_purple_mark(target, 8, 3);
        return;
    }
    let width = target.width;
    let stride = target.stride;
    let time = crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks()) as f64
        / 1000.0;
    let clock_buf = clock_string();
    let clock = core::str::from_utf8(&clock_buf).unwrap_or("--:--");
    let title = active_app.unwrap_or("");

    let glassy_on = crate::kernel::preferences::glassy_enabled();
    let key = BarCacheKey {
        width,
        clock: clock_buf,
        title_hash: fnv1a_str(title),
        quick_open,
        glassy_on,
        net_ready: crate::net::nic_ready(),
    };
    let mut guard = BAR_HOST.lock();
    let entry = guard.get_or_insert_with(|| {
        let mut host = PurpleGlass::new(width, BAR_HEIGHT);
        host.renderer_mut().set_overlay(true);
        host.renderer_mut().set_full_redraw(false);
        host.context_mut().clear_color = Color { r: 0.055, g: 0.039, b: 0.078, a: 1.0 };
        BarHost {
            host,
            cache_key: None,
            cache_pixels: alloc::vec::Vec::new(),
        }
    });
    let bar_pressed = crate::compositor::motion::liquid_press_sample(0, 0, width, BAR_HEIGHT).is_some();
    if !bar_pressed && entry.cache_key == Some(key) && entry.cache_pixels.len() == width * BAR_HEIGHT {
        unsafe {
            for y in 0..BAR_HEIGHT {
                let src = &entry.cache_pixels[y * width..(y + 1) * width];
                let dst = core::slice::from_raw_parts_mut(target.pixels.add(y * stride), width);
                dst.copy_from_slice(src);
            }
        }
        return;
    }
    if glassy_on {
        crate::compositor::blend::frost_backdrop(
            target,
            crate::compositor::surface::Rect::new(0, 0, width, BAR_HEIGHT),
            0,
        );
    }
    let pixels = unsafe { core::slice::from_raw_parts_mut(target.pixels, stride * BAR_HEIGHT) };
    let mut soft = SoftTarget { pixels, width, height: BAR_HEIGHT, stride };
    entry.host.frame(&mut soft, time, |ctx| draw_bar(ctx, title, clock, quick_open, time as f32));
    // Brand mark on top of the toolkit frame; the text layout starts after it.
    if let Some((_, _, swell, p_int, _)) = crate::compositor::motion::liquid_press_sample(0, 0, 120, BAR_HEIGHT) {
        let s = (swell / 2).clamp(0, 3);
        let a = (p_int >> 1).min(140);
        crate::ui::glass::rounded_glass(target, 6 - s, 1 - s, 26 + (s as usize) * 2, 26 + (s as usize) * 2, 8, (a << 24) | 0xA855F7, (a << 24) | 0xE8D4FF);
    }
    crate::compositor::icons::render_purple_mark(target, 8, 3);
    if entry.cache_pixels.len() != width * BAR_HEIGHT {
        entry.cache_pixels.resize(width * BAR_HEIGHT, 0);
    }
    unsafe {
        for y in 0..BAR_HEIGHT {
            let src = core::slice::from_raw_parts(target.pixels.add(y * stride), width);
            entry.cache_pixels[y * width..(y + 1) * width].copy_from_slice(src);
        }
    }
    entry.cache_key = Some(key);
}
