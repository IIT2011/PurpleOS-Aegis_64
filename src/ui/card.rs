//! The desktop information card, drawn with rust-glass.
//!
//! It replaces the hand-drawn card in `compositor::desktop` and shows the
//! system clock and memory use. The compositor still decides where it goes
//! and when it is enabled; this module only renders the card's pixels.

use alloc::format;

use purple_glass::PurpleGlass;
use rust_glass::color::Color;
use rust_glass::context::Context;
use rust_glass::geometry::vec2;
use rust_glass::material::Corner;
use rust_glass::prelude::*;
use rust_glass::soft::SoftTarget;
use rust_glass::text::{TextStyle, Weight};

use crate::compositor::desktop::BAR_HEIGHT;
use crate::compositor::surface::Surface;
use crate::sync::Spinlock;

/// Card size in pixels, matching the previous hand-drawn card.
pub const CARD_W: usize = 224;
/// Card height in pixels.
pub const CARD_H: usize = 92;

struct CardHost {
    host: PurpleGlass,
}

// Only touched from the compositor path, which holds the compositor lock
// with interrupts disabled.
unsafe impl Send for CardHost {}

static CARD_HOST: Spinlock<Option<CardHost>> = Spinlock::new(None);

/// Triangle wave in `0..=1` for a phase in seconds: cheap motion without
/// `sin` (the kernel has no libm).
fn triangle(phase: f32) -> f32 {
    let x = phase - (phase as i32) as f32;
    let x = if x < 0.0 { x + 1.0 } else { x };
    if x < 0.5 { x * 2.0 } else { 2.0 - x * 2.0 }
}

fn draw_card(ctx: &mut Context, clock: &str, memory: &str, used_pct: f32, seconds: f32) {
    let screen = ctx.screen;
    let title = ctx.text.layout("PurpleOS", &TextStyle::new(9.0).weight(Weight::Medium));
    let time = ctx.text.layout(clock, &TextStyle::new(22.0).weight(Weight::Bold));
    let mem = ctx.text.layout(memory, &TextStyle::new(9.0));
    let primary = Color::rgb(0.94, 0.93, 0.96);
    let dim = Color::rgb(0.66, 0.62, 0.74);
    let accent = ctx.theme.accent;

    // The painter must draw into a registered layer, or end_frame drops it.
    let layer = ctx.layer(Id::new("desktop card"), Order::Content);
    let mut p = ctx.painter(layer, screen);
    p.blur(screen, Corner::Radius(14.0), 14.0);
    p.fill(
        screen,
        Corner::Radius(14.0),
        Color { r: 0.10, g: 0.07, b: 0.15, a: 0.80 },
    );
    // The border breathes between dim and lit, so the card's glass feels
    // alive without moving its layout.
    let breath = 0.5 + 0.5 * triangle(seconds * 0.35);
    p.stroke(
        screen,
        Corner::Radius(14.0),
        1.0,
        Color { r: 0.55, g: 0.40, b: 0.78, a: 0.22 + 0.20 * breath },
    );
    p.text(vec2(12.0, 16.0), &title, dim);
    p.text(vec2(12.0, 44.0), &time, primary);
    p.text(vec2(12.0, 60.0), &mem, dim);
    // Memory bar.
    let track = Rect::from_min_size(vec2(12.0, 70.0), vec2((CARD_W - 24) as f32, 6.0));
    p.fill(track, Corner::Capsule, Color { r: 1.0, g: 1.0, b: 1.0, a: 0.10 });
    let fill = Rect::from_min_size(track.min, vec2(track.size().x * used_pct.clamp(0.0, 1.0), 6.0));
    p.fill(fill, Corner::Capsule, accent);
}

/// Draws the card at its old place if the compositor wants it. Returns
/// `false` when it decided not to draw (disabled, or the screen is too
/// small), so the caller can fall back to the legacy drawing.
pub fn render(target: &mut Surface) -> bool {
    if !crate::kernel::preferences::desktop_widgets_enabled()
        || target.width < CARD_W + 40
        || target.height < BAR_HEIGHT + CARD_H + 40
    {
        return false;
    }
    let x = 18usize;
    let y = BAR_HEIGHT + 16;
    if !target.is_valid() || y + CARD_H > target.height {
        return false;
    }
    let time = crate::drivers::rtc::get_time();
    let clock = format!("{:02}:{:02}", time.hour, time.minute);
    let total = crate::mm::pmm::total_frames_count().max(1);
    let free = crate::mm::pmm::free_frames_count();
    let used = total.saturating_sub(free);
    let used_pct = used as f32 / total as f32;
    let memory = format!("RAM {} / {} MiB", used / 256, total / 256);

    let mut guard = CARD_HOST.lock();
    let entry = guard.get_or_insert_with(|| {
        let mut host = PurpleGlass::new(CARD_W, CARD_H);
        // The card floats over an animated wallpaper, so its backdrop can
        // change without the card's own draw list changing. Overlay mode
        // keeps that backdrop: without it a full redraw clears the whole
        // stride-wide band starting at the card's x offset.
        host.renderer_mut().set_overlay(true);
        host.renderer_mut().set_full_redraw(true);
        host.context_mut().clear_color = Color { r: 0.055, g: 0.039, b: 0.078, a: 1.0 };
        CardHost { host }
    });
    let stride = target.stride;
    let offset = y * stride + x;
    let available = stride * target.height;
    if offset + stride * CARD_H > available {
        return false;
    }
    let pixels = unsafe {
        core::slice::from_raw_parts_mut(target.pixels.add(offset), stride * CARD_H)
    };
    let mut soft = SoftTarget { pixels, width: CARD_W, height: CARD_H, stride };
    let t = crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks()) as f64 / 1000.0;
    entry.host.frame(&mut soft, t, |ctx| draw_card(ctx, &clock, &memory, used_pct, t as f32));
    true
}
