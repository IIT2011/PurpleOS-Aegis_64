//! Shared lock screen geometry, state, and atmospheric backdrop.
//!
//! The foreground (clock, authentication card, PIN dots, status line, unlock
//! button) is drawn by the rust-glass toolkit in `src/ui/lock.rs`; this module
//! keeps the pieces both sides depend on: the lock animation predicate, the
//! unlock button bounds used for hit-testing, the responsive card rectangle,
//! calendar helpers, and the violet backdrop under the glass.

use super::surface::{Rect, Surface};
use super::Wallpaper;

const CARD_BASE_W: usize = 432;
const CARD_BASE_H: usize = 286;

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Returns `true` when the lock screen currently has an active entrance/error
/// animation or live lockout countdown that warrants another compositor frame.
pub fn needs_animation_frame() -> bool {
    let snap = crate::kernel::desktop_lock::ui_snapshot();
    if !snap.locked {
        return false;
    }
    let (reduce_motion, _) = crate::kernel::preferences::accessibility_flags();
    if reduce_motion {
        return snap.blocked_secs > 0;
    }
    let now = crate::drivers::pit::get_ticks();
    let entering = now.saturating_sub(snap.lock_tick) < 35;
    let shaking = snap.error_tick != 0 && now.saturating_sub(snap.error_tick) < 36;
    entering || shaking || snap.blocked_secs > 0
}

/// Unlock button bounds for the compact layout used on small displays.
pub fn compact_unlock_button_rect(width: usize, height: usize) -> Rect {
    let btn_w = 100usize.min(width.saturating_sub(24));
    Rect::new(
        ((width - btn_w) / 2) as i32,
        (height as i32 - 38).max(0),
        btn_w,
        28,
    )
}

/// Computes the interactive "Unlock" pill button bounds for hit-testing.
pub fn unlock_button_rect(width: usize, height: usize) -> Rect {
    if width < 480 || height < 360 {
        return compact_unlock_button_rect(width, height);
    }
    let card = card_rect(width, height, 0, 0);
    let btn_w = 112usize.min(card.w.saturating_sub(48));
    let btn_h = 34usize;
    Rect::new(
        card.x + ((card.w.saturating_sub(btn_w)) / 2) as i32,
        card.bottom() - 48,
        btn_w,
        btn_h,
    )
}

/// Bounds for the "Enable Glassy (1)" button shown after first-run PIN enrollment.
pub fn glassy_on_button_rect(width: usize, height: usize) -> Rect {
    let card = card_rect(width, height, 0, 0);
    let gap = 16usize;
    let btn_w = 148usize.min((card.w.saturating_sub(48 + gap)) / 2);
    let btn_h = 36usize;
    let total_w = btn_w * 2 + gap;
    let x = card.x + ((card.w.saturating_sub(total_w)) / 2) as i32;
    Rect::new(x, card.bottom() - 56, btn_w, btn_h)
}

/// Bounds for the "Disable Glassy (2)" button shown after first-run PIN enrollment.
pub fn glassy_off_button_rect(width: usize, height: usize) -> Rect {
    let on = glassy_on_button_rect(width, height);
    let gap = 16i32;
    Rect::new(on.right() + gap, on.y, on.w, on.h)
}

pub(crate) fn card_rect(width: usize, height: usize, dx: i32, dy: i32) -> Rect {
    let w = CARD_BASE_W.min(width.saturating_sub(32));
    let h = CARD_BASE_H
        .min(height.saturating_sub(140))
        .max(220.min(height.saturating_sub(32)));
    let x = ((width.saturating_sub(w)) / 2) as i32 + dx;
    let clock_reserve = (height / 4).clamp(96, 176);
    let y = (clock_reserve + (height.saturating_sub(clock_reserve + h)) / 3) as i32 + dy;
    Rect::new(x, y, w, h)
}

pub(crate) fn weekday_index(year: u16, month: u8, day: u8) -> usize {
    let mut y = year as i32;
    let mut m = month as i32;
    let d = day as i32;
    if m < 3 {
        m += 12;
        y -= 1;
    }
    let k = y % 100;
    let j = y / 100;
    let h = (d + (13 * (m + 1)) / 5 + k + k / 4 + j / 4 + 5 * j) % 7;
    ((h + 6) % 7) as usize
}

/// Full weekday name for the date line.
pub(crate) fn weekday_name(year: u16, month: u8, day: u8) -> &'static str {
    WEEKDAYS[weekday_index(year, month, day)]
}

/// Short month name for the date line.
pub(crate) fn month_name(month: u8) -> &'static str {
    MONTHS[(month.saturating_sub(1) as usize).min(11)]
}

struct BackdropCache {
    width: usize,
    height: usize,
    pixels: alloc::vec::Vec<u32>,
}

static LOCK_BACKDROP_CACHE: crate::sync::Spinlock<Option<BackdropCache>> =
    crate::sync::Spinlock::new(None);

pub(crate) fn draw_atmospheric_backdrop(target: &mut Surface, entrance_pct: u32) {
    if !target.is_valid() || target.height == 0 || target.width == 0 {
        return;
    }
    let h = target.height;
    let w = target.width;
    let settled = entrance_pct >= 100;

    if settled {
        let cache = LOCK_BACKDROP_CACHE.lock();
        if let Some(c) = cache.as_ref() {
            if c.width == w && c.height == h && c.pixels.len() == w * h {
                unsafe {
                    for row in 0..h {
                        let dst = core::slice::from_raw_parts_mut(target.pixels.add(row * target.stride), w);
                        dst.copy_from_slice(&c.pixels[row * w..(row + 1) * w]);
                    }
                }
                return;
            }
        }
    }

    let bounds = Rect::new(0, 0, w, h);
    Wallpaper::restore_regions(target, &[bounds]);

    let base_alpha = (150 + (40 * entrance_pct) / 100).min(210);
    for row in 0..h {
        let t = (row * 255) / h.max(1);
        // Deep cosmic indigo-violet gradient from top to bottom
        let r = 0x0A + (t * 0x0B) / 255;
        let g = 0x05 + (t * 0x05) / 255;
        let b = 0x18 + (t * 0x16) / 255;
        let overlay =
            ((base_alpha as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
        unsafe {
            let line = core::slice::from_raw_parts_mut(target.pixels.add(row * target.stride), w);
            super::blend::blend_row_const(line, overlay);
        }
    }

    if settled {
        let mut pixels = alloc::vec::Vec::new();
        pixels.resize(w * h, 0);
        unsafe {
            for row in 0..h {
                let src = core::slice::from_raw_parts(target.pixels.add(row * target.stride), w);
                pixels[row * w..(row + 1) * w].copy_from_slice(src);
            }
        }
        *LOCK_BACKDROP_CACHE.lock() = Some(BackdropCache { width: w, height: h, pixels });
    }
}
