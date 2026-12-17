//! Modern, responsive Purple OS lock screen renderer & interaction state.
//!
//! Renders an atmospheric dark-violet/indigo backdrop, large geometric clock,
//! date display, frosted translucent glass authentication card, user avatar,
//! masked PIN dot indicators, error/lockout feedback, and reduced-motion-aware
//! entrance and error-shake transitions using Purple OS native graphics primitives.

use super::blend::{blend_pixels, frost_backdrop};
use super::desktop::{render_rounded_glass_rect, COLOR_TEXT_MUTED, COLOR_TEXT_PRIMARY};
use super::surface::{Rect, Surface};
use super::Wallpaper;
use crate::drivers::font::FontWeight;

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

/// Computes the interactive "Unlock" pill button bounds for hit-testing.
pub fn unlock_button_rect(width: usize, height: usize) -> Rect {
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

fn format_two(v: u8, out: &mut [u8; 2]) {
    out[0] = b'0' + (v / 10) % 10;
    out[1] = b'0' + (v % 10);
}

fn draw_circle_filled(target: &mut Surface, cx: i32, cy: i32, r: i32, color: u32) {
    if r <= 0 || !target.is_valid() {
        return;
    }
    let r2 = r * r;
    for dy in -r..=r {
        let py = cy + dy;
        if py < 0 || py as usize >= target.height {
            continue;
        }
        let dy2 = dy * dy;
        for dx in -r..=r {
            let px = cx + dx;
            if px < 0 || px as usize >= target.width {
                continue;
            }
            if dx * dx + dy2 <= r2 {
                let offset = (py as usize) * target.stride + (px as usize);
                unsafe {
                    let dst = target.pixels.add(offset);
                    *dst = blend_pixels(color, *dst);
                }
            }
        }
    }
}

fn draw_circle_ring(target: &mut Surface, cx: i32, cy: i32, r: i32, color: u32) {
    if r <= 1 || !target.is_valid() {
        return;
    }
    let outer = r * r;
    let inner = (r - 2) * (r - 2);
    for dy in -r..=r {
        let py = cy + dy;
        if py < 0 || py as usize >= target.height {
            continue;
        }
        let dy2 = dy * dy;
        for dx in -r..=r {
            let px = cx + dx;
            if px < 0 || px as usize >= target.width {
                continue;
            }
            let d2 = dx * dx + dy2;
            if d2 <= outer && d2 >= inner {
                let offset = (py as usize) * target.stride + (px as usize);
                unsafe {
                    let dst = target.pixels.add(offset);
                    *dst = blend_pixels(color, *dst);
                }
            }
        }
    }
}

/// Full weekday name for the date line.
pub(crate) fn weekday_name(year: u16, month: u8, day: u8) -> &'static str {
    WEEKDAYS[weekday_index(year, month, day)]
}

/// Short month name for the date line.
pub(crate) fn month_name(month: u8) -> &'static str {
    MONTHS[(month.saturating_sub(1) as usize).min(11)]
}

/// Draws a sleek, clean 7-segment geometric hero digit (scaled cleanly to `scale` px thickness).
fn draw_hero_digit(
    target: &mut Surface,
    x: i32,
    y: i32,
    digit: u8,
    w: i32,
    h: i32,
    t: i32,
    color: u32,
) {
    // Segments: a(top), b(tr), c(br), d(bot), e(bl), f(tl), g(mid)
    let mask: u8 = match digit {
        0 => 0b0111_111,
        1 => 0b0000_110,
        2 => 0b1011_011,
        3 => 0b1001_111,
        4 => 0b1100_110,
        5 => 0b1101_101,
        6 => 0b1111_101,
        7 => 0b0000_111,
        8 => 0b1111_111,
        9 => 0b1101_111,
        _ => 0,
    };
    let half_h = h / 2;
    let r = (t / 2).max(1) as usize;
    if (mask & 0b0000_001) != 0 {
        render_rounded_glass_rect(
            target,
            x + t,
            y,
            (w - 2 * t) as usize,
            t as usize,
            r,
            color,
            color,
        );
    }
    if (mask & 0b0000_010) != 0 {
        render_rounded_glass_rect(
            target,
            x + w - t,
            y + t,
            t as usize,
            (half_h - t) as usize,
            r,
            color,
            color,
        );
    }
    if (mask & 0b0000_100) != 0 {
        render_rounded_glass_rect(
            target,
            x + w - t,
            y + half_h,
            t as usize,
            (half_h - t) as usize,
            r,
            color,
            color,
        );
    }
    if (mask & 0b0001_000) != 0 {
        render_rounded_glass_rect(
            target,
            x + t,
            y + h - t,
            (w - 2 * t) as usize,
            t as usize,
            r,
            color,
            color,
        );
    }
    if (mask & 0b0010_000) != 0 {
        render_rounded_glass_rect(
            target,
            x,
            y + half_h,
            t as usize,
            (half_h - t) as usize,
            r,
            color,
            color,
        );
    }
    if (mask & 0b0100_000) != 0 {
        render_rounded_glass_rect(
            target,
            x,
            y + t,
            t as usize,
            (half_h - t) as usize,
            r,
            color,
            color,
        );
    }
    if (mask & 0b1000_000) != 0 {
        render_rounded_glass_rect(
            target,
            x + t,
            y + half_h - t / 2,
            (w - 2 * t) as usize,
            t as usize,
            r,
            color,
            color,
        );
    }
}

pub(crate) fn draw_atmospheric_backdrop(target: &mut Surface, entrance_pct: u32) {
    let bounds = Rect::new(0, 0, target.width, target.height);
    Wallpaper::restore_regions(target, &[bounds]);
    if !target.is_valid() || target.height == 0 {
        return;
    }

    let h = target.height;
    let w = target.width;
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
            let line = target.pixels.add(row * target.stride);
            for col in 0..w {
                let p = line.add(col);
                *p = blend_pixels(overlay, *p);
            }
        }
    }
}

fn draw_text_centered(
    target: &mut Surface,
    cx: i32,
    y: i32,
    label: &str,
    color: u32,
    weight: FontWeight,
) {
    let tw = crate::drivers::font::text_width(label, weight) as i32;
    let x = (cx - tw / 2).max(0) as usize;
    target.draw_text_styled(
        x,
        y.max(0) as usize,
        label,
        color,
        0,
        true,
        target.width,
        weight,
    );
}

pub(crate) fn render(target: &mut Surface, mouse_x: i32, mouse_y: i32) {
    let snap = crate::kernel::desktop_lock::ui_snapshot();
    let (reduce_motion, high_contrast) = crate::kernel::preferences::accessibility_flags();
    let now = crate::drivers::pit::get_ticks();

    let (entrance_pct, slide_y) = if reduce_motion {
        (100u32, 0i32)
    } else {
        let elapsed = now.saturating_sub(snap.lock_tick).min(35) as u32;
        let t = (elapsed * 100) / 35;
        let inv = 100 - t;
        let ease = 100 - (inv * inv * inv) / 10_000;
        (ease.min(100), ((18 * inv) / 100) as i32)
    };

    let shake_x = if reduce_motion || snap.error_tick == 0 {
        0
    } else {
        let e = now.saturating_sub(snap.error_tick);
        if e < 36 {
            let phase = (e / 4) as i32;
            let amp = (7 - (e as i32 / 5)).max(1);
            if phase % 2 == 0 {
                amp
            } else {
                -amp
            }
        } else {
            0
        }
    };

    draw_atmospheric_backdrop(target, entrance_pct);

    // Top status strip
    let bar_fg = if high_contrast {
        0xFFFFFFFF
    } else {
        0xFFD9C9F8
    };
    let muted_fg = if high_contrast {
        0xFFEDE6FF
    } else {
        COLOR_TEXT_MUTED
    };
    target.draw_text_styled(
        24,
        16,
        "PurpleOS / Aegis64",
        bar_fg,
        0,
        true,
        target.width,
        FontWeight::Bold,
    );
    let hint = "Ctrl+Alt+L  Lock";
    let hw = crate::drivers::font::text_width(hint, FontWeight::Regular) as i32;
    target.draw_text_styled(
        (target.width as i32 - hw - 24).max(0) as usize,
        16,
        hint,
        muted_fg,
        0,
        true,
        target.width,
        FontWeight::Regular,
    );

    // Hero Clock & Date
    let rtc = crate::drivers::rtc::get_time();
    let cx = (target.width / 2) as i32;
    let clock_y = ((target.height / 10).clamp(44, 92)) as i32 + (slide_y / 2);
    let dw = 28i32;
    let dh = 52i32;
    let dt = 6i32;
    let gap = 10i32;
    let colon_w = 14i32;
    let total_clock_w = dw * 4 + gap * 3 + colon_w;
    let mut dx = cx - total_clock_w / 2;
    let clock_color = if high_contrast {
        0xFFFFFFFF
    } else {
        0xFFF3ECFF
    };

    draw_hero_digit(target, dx, clock_y, rtc.hour / 10, dw, dh, dt, clock_color);
    dx += dw + gap;
    draw_hero_digit(target, dx, clock_y, rtc.hour % 10, dw, dh, dt, clock_color);
    dx += dw + gap / 2;
    draw_circle_filled(target, dx + colon_w / 2, clock_y + dh / 3, 3, 0xFFBA8CFF);
    draw_circle_filled(
        target,
        dx + colon_w / 2,
        clock_y + (dh * 2) / 3,
        3,
        0xFFBA8CFF,
    );
    dx += colon_w + gap / 2;
    draw_hero_digit(
        target,
        dx,
        clock_y,
        rtc.minute / 10,
        dw,
        dh,
        dt,
        clock_color,
    );
    dx += dw + gap;
    draw_hero_digit(
        target,
        dx,
        clock_y,
        rtc.minute % 10,
        dw,
        dh,
        dt,
        clock_color,
    );

    // Formatted Date
    let wd = WEEKDAYS[weekday_index(rtc.year, rtc.month, rtc.day)];
    let mo = MONTHS[(rtc.month.saturating_sub(1) as usize).min(11)];
    let mut date_buf = [0u8; 40];
    let mut pos = 0usize;
    for part in [wd.as_bytes(), b", ", mo.as_bytes(), b" "] {
        let take = part.len().min(date_buf.len() - pos);
        date_buf[pos..pos + take].copy_from_slice(&part[..take]);
        pos += take;
    }
    let mut d2 = [0u8; 2];
    format_two(rtc.day, &mut d2);
    date_buf[pos..pos + 2].copy_from_slice(&d2);
    pos += 2;
    let comma = b", ";
    date_buf[pos..pos + 2].copy_from_slice(comma);
    pos += 2;
    let mut y = rtc.year;
    let mut ydigits = [b'0'; 4];
    for i in (0..4).rev() {
        ydigits[i] = b'0' + (y % 10) as u8;
        y /= 10;
    }
    date_buf[pos..pos + 4].copy_from_slice(&ydigits);
    pos += 4;
    let date_str = core::str::from_utf8(&date_buf[..pos]).unwrap_or("");
    draw_text_centered(
        target,
        cx,
        clock_y + dh + 16,
        date_str,
        bar_fg,
        FontWeight::Regular,
    );

    // Frosted Glass Authentication Card
    let card = card_rect(target.width, target.height, shake_x, slide_y);
    if !reduce_motion {
        frost_backdrop(target, card, 20);
    }
    let border_color = if snap.blocked_secs > 0
        || (snap.error_tick != 0 && now.saturating_sub(snap.error_tick) < 150)
    {
        0xFFE86488
    } else if high_contrast {
        0xFFFFFFFF
    } else {
        0xC8A072FF
    };
    render_rounded_glass_rect(
        target,
        card.x,
        card.y,
        card.w,
        card.h,
        20,
        0xDF1B112E,
        border_color,
    );

    // User Avatar & Identity
    let card_cx = card.x + (card.w as i32) / 2;
    let avatar_cy = card.y + 42;
    draw_circle_filled(target, card_cx, avatar_cy, 22, 0xFF6B3FD6);
    draw_circle_ring(target, card_cx, avatar_cy, 23, 0xFFB894FF);

    let user = crate::kernel::accounts::local();
    let uname = user.name();
    let initial = uname
        .as_bytes()
        .first()
        .copied()
        .unwrap_or(b'U')
        .to_ascii_uppercase();
    let init_buf = [initial];
    let init_str = core::str::from_utf8(&init_buf).unwrap_or("U");
    draw_text_centered(
        target,
        card_cx,
        avatar_cy - 8,
        init_str,
        0xFFFFFFFF,
        FontWeight::Bold,
    );
    draw_text_centered(
        target,
        card_cx,
        card.y + 72,
        uname,
        COLOR_TEXT_PRIMARY,
        FontWeight::Bold,
    );
    let subtitle = match snap.mode {
        crate::kernel::desktop_lock::AuthMode::EnrollingNew => {
            "First-Run Setup - Create Session PIN"
        }
        crate::kernel::desktop_lock::AuthMode::EnrollingConfirm => {
            "First-Run Setup - Confirm Session PIN"
        }
        crate::kernel::desktop_lock::AuthMode::StorageRecovery => {
            "Storage Read-Only - Enrollment Blocked"
        }
        crate::kernel::desktop_lock::AuthMode::Enrolled => "Local Session - PIN Required",
    };
    draw_text_centered(
        target,
        card_cx,
        card.y + 96,
        subtitle,
        muted_fg,
        FontWeight::Regular,
    );

    // PIN Pill Track (masked dots only, never plaintext)
    let pill_w = 248usize.min(card.w.saturating_sub(48));
    let pill_h = 38usize;
    let pill_x = card_cx - (pill_w as i32) / 2;
    let pill_y = card.y + 126;
    render_rounded_glass_rect(
        target, pill_x, pill_y, pill_w, pill_h, 19, 0xA8110A20, 0x888B68CC,
    );

    let slots = snap.input_len.max(4).min(12);
    let spacing = 18i32;
    let dots_w = (slots as i32 - 1) * spacing;
    let start_dot_x = card_cx - dots_w / 2;
    let dot_y = pill_y + (pill_h as i32) / 2;
    for i in 0..slots {
        let dot_x = start_dot_x + (i as i32) * spacing;
        if i < snap.input_len {
            draw_circle_filled(target, dot_x, dot_y, 5, 0xFFF4ECFF);
        } else {
            draw_circle_ring(target, dot_x, dot_y, 4, 0x88997EC4);
        }
    }

    // Status / Error / Lockout Feedback
    if snap.mode == crate::kernel::desktop_lock::AuthMode::StorageRecovery {
        draw_text_centered(
            target,
            card_cx,
            card.y + 178,
            "Mount writable storage and reboot to enroll",
            0xFFFF9DB2,
            FontWeight::Bold,
        );
    } else if snap.blocked_secs > 0 {
        let mut msg = [0u8; 40];
        let prefix = b"Too many attempts - wait ";
        msg[..prefix.len()].copy_from_slice(prefix);
        let mut p = prefix.len();
        let secs = snap.blocked_secs.min(99);
        if secs >= 10 {
            msg[p] = b'0' + (secs / 10) as u8;
            p += 1;
        }
        msg[p] = b'0' + (secs % 10) as u8;
        p += 1;
        msg[p] = b's';
        p += 1;
        let s = core::str::from_utf8(&msg[..p]).unwrap_or("Locked out");
        draw_text_centered(
            target,
            card_cx,
            card.y + 178,
            s,
            0xFFFF9DB2,
            FontWeight::Bold,
        );
    } else if snap.failures > 0 && snap.error_tick != 0 {
        let err_msg = match snap.mode {
            crate::kernel::desktop_lock::AuthMode::EnrollingNew => {
                "PINs did not match or invalid (4-12 digits)"
            }
            _ => "Incorrect PIN - try again",
        };
        draw_text_centered(
            target,
            card_cx,
            card.y + 178,
            err_msg,
            0xFFFF9DB2,
            FontWeight::Bold,
        );
    } else {
        let prompt_msg = match snap.mode {
            crate::kernel::desktop_lock::AuthMode::EnrollingNew => {
                "Choose 4-12 digits, then press Enter"
            }
            crate::kernel::desktop_lock::AuthMode::EnrollingConfirm => {
                "Re-enter PIN and press Enter (Esc to reset)"
            }
            crate::kernel::desktop_lock::AuthMode::StorageRecovery => "Writable storage required",
            crate::kernel::desktop_lock::AuthMode::Enrolled => "Type PIN and press Enter",
        };
        draw_text_centered(
            target,
            card_cx,
            card.y + 178,
            prompt_msg,
            muted_fg,
            FontWeight::Regular,
        );
    }

    // Interactive Unlock / Enrollment Pill Button
    let btn_w = 112usize.min(card.w.saturating_sub(48));
    let btn = Rect::new(
        card.x + ((card.w.saturating_sub(btn_w)) / 2) as i32,
        card.bottom() - 48,
        btn_w,
        34,
    );
    let hovered = btn.contains(mouse_x, mouse_y);
    let btn_fill = if snap.mode == crate::kernel::desktop_lock::AuthMode::StorageRecovery {
        0xFF3A2B52
    } else if hovered {
        0xFF7D50E8
    } else {
        0xFF6139BF
    };
    let btn_border = if hovered { 0xFFD9C2FF } else { 0xFF9B72F2 };
    let btn_label = match snap.mode {
        crate::kernel::desktop_lock::AuthMode::EnrollingNew => "Next",
        crate::kernel::desktop_lock::AuthMode::EnrollingConfirm => "Save",
        crate::kernel::desktop_lock::AuthMode::StorageRecovery => "Locked",
        crate::kernel::desktop_lock::AuthMode::Enrolled => "Unlock",
    };
    render_rounded_glass_rect(target, btn.x, btn.y, btn.w, btn.h, 17, btn_fill, btn_border);
    draw_text_centered(
        target,
        card_cx,
        btn.y + 8,
        btn_label,
        0xFFFFFFFF,
        FontWeight::Bold,
    );
}
