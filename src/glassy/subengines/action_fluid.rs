//! Action-Fluid Subengine for Purple OS Glassy Engine.
//!
//! Owns all interactive liquid-glass press pulses, elastic spring swell
//! sampling, and expanding caustic shockwave overlays so that every fluid
//! interaction stays inside `src/glassy/subengines/` and connects cleanly
//! to the compositor.

use crate::compositor::motion::{effective_tier, QualityTier};
use crate::compositor::surface::Surface;

#[derive(Copy, Clone)]
struct PressPulse {
    x: i32,
    y: i32,
    start_ms: u64,
    active: bool,
}

const MAX_PRESS_PULSES: usize = 4;
const PRESS_DURATION_MS: u64 = 420;

static PRESS_PULSES: crate::sync::Spinlock<[PressPulse; MAX_PRESS_PULSES]> =
    crate::sync::Spinlock::new([PressPulse {
        x: 0,
        y: 0,
        start_ms: 0,
        active: false,
    }; MAX_PRESS_PULSES]);

/// Fires a Liquid Glass press pulse at screen coordinates `(x, y)`.
/// Automatically respects Reduced Motion (`QualityTier::Minimal`).
pub fn trigger_liquid_press(x: i32, y: i32) {
    if matches!(effective_tier(), QualityTier::Minimal) {
        return;
    }
    let now_ms = crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks());
    let mut pulses = PRESS_PULSES.lock();
    let slot = pulses
        .iter()
        .position(|p| !p.active || now_ms.saturating_sub(p.start_ms) >= PRESS_DURATION_MS)
        .unwrap_or(0);
    pulses[slot] = PressPulse {
        x,
        y,
        start_ms: now_ms,
        active: true,
    };
}

/// Returns `true` while any Liquid Glass press animation is still running.
pub fn liquid_press_active() -> bool {
    let now_ms = crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks());
    let mut pulses = PRESS_PULSES.lock();
    let mut any = false;
    for p in pulses.iter_mut() {
        if p.active {
            if now_ms.saturating_sub(p.start_ms) >= PRESS_DURATION_MS {
                p.active = false;
            } else {
                any = true;
            }
        }
    }
    any
}

/// Samples the strongest active Liquid Glass press affecting the given rect.
/// Returns `Some((press_screen_x, press_screen_y, swell_px, intensity_0_255, ripple_pct))`.
pub fn liquid_press_sample(rx: i32, ry: i32, rw: usize, rh: usize) -> Option<(i32, i32, i32, u32, u32)> {
    if matches!(effective_tier(), QualityTier::Minimal) {
        return None;
    }
    let now_ms = crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks());
    let pulses = PRESS_PULSES.lock();
    let right = rx + rw as i32;
    let bottom = ry + rh as i32;
    let mut best: Option<(i32, i32, i32, u32, u32)> = None;
    for p in pulses.iter() {
        if !p.active {
            continue;
        }
        let elapsed = now_ms.saturating_sub(p.start_ms);
        if elapsed >= PRESS_DURATION_MS {
            continue;
        }
        if p.x < rx || p.x >= right || p.y < ry || p.y >= bottom {
            continue;
        }
        let t = ((elapsed * 256) / PRESS_DURATION_MS) as u32;
        let swell = if t < 64 {
            ((t * 8) / 64) as i32
        } else if t < 176 {
            let rem = 176 - t;
            ((rem * rem * 8) / (112 * 112)) as i32
        } else {
            let b = t - 176;
            let rem = 256 - t;
            ((b * rem * 2) / (40 * 40)) as i32
        };
        let intensity = ((256 - t) * 255) >> 8;
        let ripple_p = t;
        if best.is_none_or(|b| intensity > b.3) {
            best = Some((p.x, p.y, swell, intensity, ripple_p));
        }
    }
    best
}

/// Renders a system-wide expanding Liquid Glass caustic ripple & glow bloom
/// for every active click pulse — visible on desktop, App Menu, logos, and
/// inside every native application window.
pub fn render_liquid_press_overlay(target: &mut Surface) {
    if !target.is_valid() || matches!(effective_tier(), QualityTier::Minimal) {
        return;
    }
    if !crate::kernel::preferences::glassy_enabled() {
        return;
    }
    let now_ms = crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks());
    let pulses = PRESS_PULSES.lock();
    for p in pulses.iter() {
        if !p.active {
            continue;
        }
        let elapsed = now_ms.saturating_sub(p.start_ms);
        if elapsed >= PRESS_DURATION_MS {
            continue;
        }
        let t = ((elapsed * 256) / PRESS_DURATION_MS) as i32;
        let alpha = ((256 - t) * 145) >> 8;
        if alpha <= 2 {
            continue;
        }
        let r_outer = 6 + ((t * 48) >> 8);
        let r_inner = (r_outer - 5).max(0);
        let ro2 = r_outer * r_outer;
        let ri2 = r_inner * r_inner;
        let x0 = (p.x - r_outer).max(0) as usize;
        let y0 = (p.y - r_outer).max(0) as usize;
        let x1 = (p.x + r_outer + 1).min(target.width as i32).max(0) as usize;
        let y1 = (p.y + r_outer + 1).min(target.height as i32).max(0) as usize;
        let a = alpha as u32;
        let inv = 256 - a;
        let s_rb = ((220u32 << 16) | 255u32) * a;
        let s_g = (188u32 << 8) * a;
        for y in y0..y1 {
            let dy = y as i32 - p.y;
            let dy2 = dy * dy;
            unsafe {
                let row = target.pixels.add(y * target.stride);
                for x in x0..x1 {
                    let dx = x as i32 - p.x;
                    let d2 = dx * dx + dy2;
                    if d2 <= ro2 && d2 >= ri2 {
                        let ptr = row.add(x);
                        let d = *ptr;
                        let rb = ((s_rb + (d & 0x00FF_00FF) * inv) >> 8) & 0x00FF_00FF;
                        let g = ((s_g + (d & 0x0000_FF00) * inv) >> 8) & 0x0000_FF00;
                        *ptr = 0xFF00_0000 | rb | g;
                    }
                }
            }
        }
    }
}
