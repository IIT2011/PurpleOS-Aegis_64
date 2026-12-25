//! The lock screen foreground, drawn with rust-glass.
//!
//! The compositor keeps the atmospheric backdrop (wallpaper + violet
//! gradient) and the input state machine (`desktop_lock`); this module draws
//! the clock, the authentication card, the PIN dots, the status line and the
//! unlock button through the rust-glass software renderer. The renderer runs
//! in overlay mode: it paints on top of the backdrop the compositor already
//! drew, and its glass samples that real backdrop.

use alloc::format;

use purple_glass::PurpleGlass;
use rust_glass::color::Color;
use rust_glass::context::Context;
use rust_glass::geometry::{vec2, Rect as GRect};
use rust_glass::material::{Corner, Material};
use rust_glass::material::Glass;
use rust_glass::prelude::*;
use rust_glass::soft::SoftTarget;
use rust_glass::text::{TextStyle, Weight};

use crate::compositor::lock_screen;
use crate::compositor::surface::Surface;
use crate::kernel::desktop_lock::{ui_snapshot, AuthMode, SecretKind};
use crate::sync::Spinlock;

#[derive(Clone, Copy, PartialEq, Eq)]
struct LockCacheKey {
    width: usize,
    height: usize,
    minute: u8,
    hour: u8,
    input_len: usize,
    mode: u8,
    secret_kind: u8,
    failures: u8,
    blocked_secs: u64,
    error_active: bool,
    high_contrast: bool,
    slide_y: i32,
    shake_x: i32,
    entrance_pct: u32,
    glassy_on: bool,
    hover_mask: u8,
}

struct LockHost {
    host: PurpleGlass,
    cache_key: Option<LockCacheKey>,
    cache_pixels: alloc::vec::Vec<u32>,
}

// Only touched from the compositor path, which holds the compositor lock
// with interrupts disabled.
unsafe impl Send for LockHost {}

static LOCK_HOST: Spinlock<Option<LockHost>> = Spinlock::new(None);

/// A packed `0xAARRGGBB` color.
fn argb(v: u32) -> Color {
    Color::rgba(
        ((v >> 16) & 0xFF) as f32 / 255.0,
        ((v >> 8) & 0xFF) as f32 / 255.0,
        (v & 0xFF) as f32 / 255.0,
        ((v >> 24) & 0xFF) as f32 / 255.0,
    )
}

fn circle(_rect: GRect) -> Corner {
    Corner::Capsule
}

/// One 7-segment hero digit, the geometric clock face of the lock screen.
fn hero_digit(p: &mut rust_glass::paint::Painter<'_>, x: f32, y: f32, digit: u8, w: f32, h: f32, t: f32, color: Color) {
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
    let half_h = h / 2.0;
    let r = Corner::Radius((t / 2.0).max(1.0));
    let seg = |p: &mut rust_glass::paint::Painter<'_>, sx: f32, sy: f32, sw: f32, sh: f32| {
        if sw > 0.0 && sh > 0.0 {
            p.fill(GRect::from_min_size(vec2(sx, sy), vec2(sw, sh)), r, color);
        }
    };
    if mask & 0b0000_001 != 0 {
        seg(p, x + t, y, w - 2.0 * t, t);
    }
    if mask & 0b0000_010 != 0 {
        seg(p, x + w - t, y + t, t, half_h - t);
    }
    if mask & 0b0000_100 != 0 {
        seg(p, x + w - t, y + half_h, t, half_h - t);
    }
    if mask & 0b0001_000 != 0 {
        seg(p, x + t, y + h - t, w - 2.0 * t, t);
    }
    if mask & 0b0010_000 != 0 {
        seg(p, x, y + half_h, t, half_h - t);
    }
    if mask & 0b0100_000 != 0 {
        seg(p, x, y + t, t, half_h - t);
    }
    if mask & 0b1000_000 != 0 {
        seg(p, x + t, y + half_h - t / 2.0, w - 2.0 * t, t);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_lock(
    ctx: &mut Context,
    input_len: usize,
    mode: AuthMode,
    secret_kind: SecretKind,
    failures: u8,
    blocked_secs: u64,
    error_tick: u64,
    mouse_x: i32,
    mouse_y: i32,
    high_contrast: bool,
    slide_y: i32,
    shake_x: i32,
) {
    let screen = ctx.screen;
    let width = screen.max.x;
    let height = screen.max.y;
    let cx = width * 0.5;
    let bar_fg = argb(if high_contrast { 0xFFFFFFFF } else { 0xFFD9C9F8 });
    let muted_fg = argb(if high_contrast { 0xFFEDE6FF } else { 0xFFA99BC4 });
    let primary = argb(0xFFF4ECFF);

    // Layouts are built before the painter borrows the text engine.
    let brand = ctx.text.layout("PurpleOS / Aegis64", &TextStyle::new(12.0).weight(Weight::Bold));
    let hint = ctx.text.layout("Aegis64 Secure Session", &TextStyle::new(11.0));
    let clock = crate::drivers::rtc::get_time();
    let wd = lock_screen::weekday_name(clock.year, clock.month, clock.day);
    let mo = lock_screen::month_name(clock.month);
    let date = format!("{wd}, {mo} {}, {}", clock.day, clock.year);
    let date_l = ctx.text.layout(&date, &TextStyle::new(13.0));
    let user = crate::kernel::accounts::local();
    let uname = user.name();
    let initial = uname.as_bytes().first().copied().unwrap_or(b'U').to_ascii_uppercase() as char;
    let initial_s = format!("{initial}");
    let initial_l = ctx.text.layout(&initial_s, &TextStyle::new(18.0).weight(Weight::Bold));
    let user_l = ctx.text.layout(uname, &TextStyle::new(14.0).weight(Weight::Bold));
    let subtitle = match mode {
        AuthMode::ChooseType => "First-Run Setup - Choose Lock Method",
        AuthMode::EnrollingNew if secret_kind == SecretKind::Password => {
            "First-Run Setup - Create Text Password"
        }
        AuthMode::EnrollingNew => "First-Run Setup - Create Session PIN",
        AuthMode::EnrollingConfirm if secret_kind == SecretKind::Password => {
            "First-Run Setup - Confirm Text Password"
        }
        AuthMode::EnrollingConfirm => "First-Run Setup - Confirm Session PIN",
        AuthMode::GlassySetup => "First-Run Setup - Glassy Engine",
        AuthMode::StorageRecovery => "Storage Read-Only - Enrollment Blocked",
        AuthMode::Enrolled if secret_kind == SecretKind::Password => {
            "Local Session - Password Required"
        }
        AuthMode::Enrolled => "Local Session - PIN Required",
    };
    let subtitle_l = ctx.text.layout(subtitle, &TextStyle::new(11.0));
    let (status, status_color, status_bold) = status_line(mode, secret_kind, failures, blocked_secs, error_tick, muted_fg);
    let status_l = ctx.text.layout(
        &status,
        &TextStyle::new(11.0).weight(if status_bold { Weight::Bold } else { Weight::Regular }),
    );
    let btn_label = match mode {
        AuthMode::ChooseType => "PIN (1)",
        AuthMode::EnrollingNew => "Next",
        AuthMode::EnrollingConfirm => "Save",
        AuthMode::GlassySetup => "Enable",
        AuthMode::StorageRecovery => "Locked",
        AuthMode::Enrolled => "Unlock",
    };
    let btn_l = ctx.text.layout(btn_label, &TextStyle::new(12.0).weight(Weight::Bold));
    let glassy_prompt_l = ctx.text.layout(
        "Enable frosted glass & spring animations?",
        &TextStyle::new(13.0).weight(Weight::Bold),
    );
    let glassy_on_l = ctx.text.layout("Enable (1)", &TextStyle::new(12.0).weight(Weight::Bold));
    let glassy_off_l = ctx.text.layout("Disable (2)", &TextStyle::new(12.0).weight(Weight::Bold));
    let type_prompt_l = ctx.text.layout(
        "Choose a PIN or text password",
        &TextStyle::new(13.0).weight(Weight::Bold),
    );
    let type_pin_l = ctx.text.layout("PIN (1)", &TextStyle::new(12.0).weight(Weight::Bold));
    let type_pw_l = ctx.text.layout("Password (2)", &TextStyle::new(12.0).weight(Weight::Bold));

    let layer = ctx.layer(Id::new("lock screen"), Order::Content);
    let mut p = ctx.painter(layer, screen);

    // Top status strip.
    p.text(vec2(24.0, 14.0), &brand, bar_fg);
    p.text(vec2(width - 24.0 - hint.size.x, 15.0), &hint, muted_fg);

    // Hero clock and date.
    let clock_y = ((height / 10.0).clamp(44.0, 92.0)) + slide_y as f32 / 2.0;
    let (dw, dh, dt, gap, colon_w) = (28.0, 52.0, 6.0, 10.0, 14.0);
    let total = dw * 4.0 + gap * 3.0 + colon_w;
    // The clock sits on its own liquid-glass plate, so the rim caustic
    // travels around it like it does around the card and the pill.
    let plate = GRect::from_min_size(
        vec2(cx - total / 2.0 - 16.0, clock_y - 12.0),
        vec2(total + 32.0, dh + 24.0),
    );
    let mut plate_mat = Material::REGULAR;
    plate_mat.blur = 0.0;
    // A light plate: the backdrop stays visible and the wide bright rim
    // carries the caustic.
    plate_mat.tint_follow = 0.48;
    plate_mat.rim = 1.0;
    plate_mat.rim_width = 1.9;
    plate_mat.tint = Some(argb(0x28C084FC));
    p.glass(&Glass::new(plate, Corner::Radius(30.0), plate_mat));
    p.stroke(plate, Corner::Radius(30.0), 1.0, argb(0x55C4A0FF));
    let mut dx = cx - total / 2.0;
    let clock_color = argb(if high_contrast { 0xFFFFFFFF } else { 0xFFF3ECFF });
    let colon = argb(0xFFBA8CFF);
    hero_digit(&mut p, dx, clock_y, clock.hour / 10, dw, dh, dt, clock_color);
    dx += dw + gap;
    hero_digit(&mut p, dx, clock_y, clock.hour % 10, dw, dh, dt, clock_color);
    dx += dw + gap / 2.0;
    p.fill(GRect::from_min_size(vec2(dx + colon_w / 2.0 - 3.0, clock_y + dh / 3.0 - 3.0), vec2(6.0, 6.0)), circle(GRect::EVERYTHING), colon);
    p.fill(GRect::from_min_size(vec2(dx + colon_w / 2.0 - 3.0, clock_y + dh * 2.0 / 3.0 - 3.0), vec2(6.0, 6.0)), circle(GRect::EVERYTHING), colon);
    dx += colon_w + gap / 2.0;
    hero_digit(&mut p, dx, clock_y, clock.minute / 10, dw, dh, dt, clock_color);
    dx += dw + gap;
    hero_digit(&mut p, dx, clock_y, clock.minute % 10, dw, dh, dt, clock_color);

    let date_y = clock_y + dh + 16.0;
    p.text(vec2(cx - date_l.size.x / 2.0, date_y), &date_l, bar_fg);

    // Authentication card.
    let card = lock_screen::card_rect(
        width as usize,
        height as usize,
        shake_x,
        slide_y,
    );
    let card_r = GRect::from_min_size(vec2(card.x as f32, card.y as f32), vec2(card.w as f32, card.h as f32));
    let border = if blocked_secs > 0 || (error_tick != 0 && crate::drivers::pit::get_ticks().saturating_sub(error_tick) < 150) {
        argb(0xFFE86488)
    } else if high_contrast {
        Color::WHITE
    } else {
        argb(0xC8A072FF)
    };
    let _glassy_on = crate::kernel::preferences::glassy_enabled();
    let mut card_mat = Material::REGULAR;
    card_mat.tint_follow = 0.46;
    card_mat.rim = 1.0;
    card_mat.rim_width = 1.6;
    card_mat.tint = Some(argb(0xA61A1030));
    card_mat.blur = 0.0; // Frosted via fast compositor frost_backdrop instead of nested Gaussian blur
    p.glass(&Glass::new(card_r, Corner::Radius(24.0), card_mat));
    p.stroke(card_r, Corner::Radius(24.0), 1.2, border);

    // Avatar and identity.
    let card_cx = card.x as f32 + card.w as f32 / 2.0;
    let avatar_cy = card.y as f32 + 42.0;
    let av = GRect::from_min_size(vec2(card_cx - 22.0, avatar_cy - 22.0), vec2(44.0, 44.0));
    p.fill(av, circle(av), argb(0xFF6B3FD6));
    let halo = GRect::from_min_size(vec2(card_cx - 27.0, avatar_cy - 27.0), vec2(54.0, 54.0));
    p.stroke(halo, circle(halo), 1.0, argb(0x50C084FC));
    let ring = GRect::from_min_size(vec2(card_cx - 23.0, avatar_cy - 23.0), vec2(46.0, 46.0));
    p.stroke(ring, circle(ring), 1.6, argb(0xFFD0B2FF));
    p.text_centered(
        GRect::from_min_size(vec2(card_cx - 22.0, avatar_cy - 12.0), vec2(44.0, 24.0)),
        &initial_l,
        Color::WHITE,
        1.0,
    );
    p.text_centered(
        GRect::from_min_size(vec2(card.x as f32, card.y as f32 + 64.0), vec2(card.w as f32, 20.0)),
        &user_l,
        primary,
        1.0,
    );
    p.text_centered(
        GRect::from_min_size(vec2(card.x as f32, card.y as f32 + 88.0), vec2(card.w as f32, 18.0)),
        &subtitle_l,
        muted_fg,
        1.0,
    );

    if mode == AuthMode::ChooseType || mode == AuthMode::GlassySetup {
        let is_choose = mode == AuthMode::ChooseType;
        let prompt_l = if is_choose { &type_prompt_l } else { &glassy_prompt_l };
        let left_l = if is_choose { &type_pin_l } else { &glassy_on_l };
        let right_l = if is_choose { &type_pw_l } else { &glassy_off_l };
        p.text_centered(
            GRect::from_min_size(vec2(card.x as f32, card.y as f32 + 128.0), vec2(card.w as f32, 24.0)),
            prompt_l,
            primary,
            1.0,
        );
        p.text_centered(
            GRect::from_min_size(vec2(card.x as f32, card.y as f32 + 162.0), vec2(card.w as f32, 18.0)),
            &status_l,
            muted_fg,
            1.0,
        );
        let on_rect = lock_screen::glassy_on_button_rect(width as usize, height as usize);
        let off_rect = lock_screen::glassy_off_button_rect(width as usize, height as usize);
        let on_g = GRect::from_min_size(
            vec2(on_rect.x as f32 + shake_x as f32, on_rect.y as f32 + slide_y as f32),
            vec2(on_rect.w as f32, on_rect.h as f32),
        );
        let off_g = GRect::from_min_size(
            vec2(off_rect.x as f32 + shake_x as f32, off_rect.y as f32 + slide_y as f32),
            vec2(off_rect.w as f32, off_rect.h as f32),
        );
        let ptr = vec2(mouse_x as f32, mouse_y as f32);
        let on_fill = if on_g.contains(ptr) { argb(0xFF7D50E8) } else { argb(0xFF6139BF) };
        let off_fill = if off_g.contains(ptr) { argb(0xFF473766) } else { argb(0xFF2D2144) };
        let mut on_mat = Material::blur(0.0);
        on_mat.tint = Some(on_fill);
        p.glass(&Glass::new(on_g, Corner::Radius(18.0), on_mat));
        p.stroke(on_g, Corner::Radius(18.0), 1.0, argb(0xFFB894FF));
        p.text_centered(on_g, left_l, Color::WHITE, 1.0);

        let mut off_mat = Material::blur(0.0);
        off_mat.tint = Some(off_fill);
        p.glass(&Glass::new(off_g, Corner::Radius(18.0), off_mat));
        p.stroke(off_g, Corner::Radius(18.0), 1.0, argb(0x888B68CC));
        p.text_centered(off_g, right_l, primary, 1.0);
        return;
    }

    // PIN pill with masked dots.
    let pill_w = 248.0f32.min(card.w as f32 - 48.0);
    let (pill_h, pill_y) = (38.0, card.y as f32 + 126.0);
    let pill = GRect::from_min_size(vec2(card_cx - pill_w / 2.0, pill_y), vec2(pill_w, pill_h));
    let mut pill_mat = Material::blur(0.0);
    pill_mat.rim = 0.85;
    pill_mat.tint = Some(argb(0x74120A24));
    p.glass(&Glass::new(pill, Corner::Radius(19.0), pill_mat));
    p.stroke(pill, Corner::Radius(19.0), 1.0, argb(0x9CB48CFF));

    let max_slots = secret_kind.max_len();
    let slots = input_len.max(4).min(max_slots);
    let spacing = if slots > 12 {
        ((pill_w - 28.0) / (slots as f32 - 1.0)).clamp(6.5, 18.0)
    } else {
        18.0
    };
    let start = card_cx - (slots as f32 - 1.0) * spacing / 2.0;
    let dot_y = pill_y + pill_h / 2.0;
    for i in 0..slots {
        let x = start + i as f32 * spacing;
        if i < input_len {
            let d = GRect::from_min_size(vec2(x - 5.0, dot_y - 5.0), vec2(10.0, 10.0));
            p.fill(d, circle(d), primary);
        } else {
            let d = GRect::from_min_size(vec2(x - 4.0, dot_y - 4.0), vec2(8.0, 8.0));
            p.stroke(d, circle(d), 1.5, argb(0x88997EC4));
        }
    }

    // Status and error feedback.
    p.text_centered(
        GRect::from_min_size(vec2(card.x as f32, card.y as f32 + 172.0), vec2(card.w as f32, 18.0)),
        &status_l,
        status_color,
        1.0,
    );

    // Interactive unlock / enrollment pill.
    let btn_w = 112.0f32.min(card.w as f32 - 48.0);
    let btn = GRect::from_min_size(
        vec2(card_cx - btn_w / 2.0, card.y as f32 + card.h as f32 - 48.0),
        vec2(btn_w, 34.0),
    );
    let hovered = btn.contains(vec2(mouse_x as f32, mouse_y as f32));
    let (btn_fill, btn_border) = if mode == AuthMode::StorageRecovery {
        (argb(0xFF3A2B52), argb(0xFF9B72F2))
    } else if hovered {
        (argb(0xFF7D50E8), argb(0xFFD9C2FF))
    } else {
        (argb(0xFF6139BF), argb(0xFF9B72F2))
    };
    let mut btn_mat = Material::blur(0.0);
    btn_mat.tint = Some(btn_fill);
    p.glass(&Glass::new(btn, Corner::Radius(17.0), btn_mat));
    p.stroke(btn, Corner::Radius(17.0), 1.0, btn_border);
    p.text_centered(btn, &btn_l, Color::WHITE, 1.0);
}

fn status_line(
    mode: AuthMode,
    secret_kind: SecretKind,
    failures: u8,
    blocked_secs: u64,
    error_tick: u64,
    muted: Color,
) -> (alloc::string::String, Color, bool) {
    if mode == AuthMode::StorageRecovery {
        return (alloc::string::String::from("Mount writable storage and reboot to enroll"), argb(0xFFFF9DB2), true);
    }
    if blocked_secs > 0 {
        return (format!("Too many attempts - wait {blocked_secs}s"), argb(0xFFFF9DB2), true);
    }
    if failures > 0 && error_tick != 0 {
        let msg = match (mode, secret_kind) {
            (AuthMode::EnrollingNew, SecretKind::Password) => {
                "Passwords did not match or invalid (4-32 chars)"
            }
            (AuthMode::EnrollingNew, SecretKind::Pin) => {
                "PINs did not match or invalid (4-12 digits)"
            }
            (_, SecretKind::Password) => "Incorrect password - try again",
            (_, SecretKind::Pin) => "Incorrect PIN - try again",
        };
        return (alloc::string::String::from(msg), argb(0xFFFF9DB2), true);
    }
    let msg = match (mode, secret_kind) {
        (AuthMode::ChooseType, _) => "Choose how you'll unlock and run sudo",
        (AuthMode::EnrollingNew, SecretKind::Password) => {
            "Choose 4-32 characters, Enter (Esc: change type)"
        }
        (AuthMode::EnrollingNew, SecretKind::Pin) => {
            "Choose 4-12 digits, Enter (Esc: change type)"
        }
        (AuthMode::EnrollingConfirm, SecretKind::Password) => {
            "Re-enter password and press Enter (Esc to reset)"
        }
        (AuthMode::EnrollingConfirm, SecretKind::Pin) => {
            "Re-enter PIN and press Enter (Esc to reset)"
        }
        (AuthMode::GlassySetup, _) => "Change anytime in Purple Settings -> Appearance",
        (AuthMode::StorageRecovery, _) => "Writable storage required",
        (AuthMode::Enrolled, SecretKind::Password) => "Type password and press Enter",
        (AuthMode::Enrolled, SecretKind::Pin) => "Type PIN and press Enter",
    };
    (alloc::string::String::from(msg), muted, false)
}

/// Convert a rust-glass color back to the compositor's packed ARGB.
fn color_u32(color: Color) -> u32 {
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    (channel(color.a) << 24)
        | (channel(color.r) << 16)
        | (channel(color.g) << 8)
        | channel(color.b)
}

fn compact_centered(
    target: &mut Surface,
    y: usize,
    label: &str,
    color: u32,
    weight: crate::drivers::font::FontWeight,
) {
    let width = crate::drivers::font::text_width(label, weight);
    let x = target.width.saturating_sub(width) / 2;
    target.draw_text_styled(x, y, label, color, 0, true, target.width, weight);
}

/// Minimal lock screen for displays too small for the authentication card.
fn render_compact(
    target: &mut Surface,
    snap: &crate::kernel::desktop_lock::LockUiSnapshot,
    high_contrast: bool,
    mouse_x: i32,
    mouse_y: i32,
) {
    use crate::drivers::font::FontWeight;
    lock_screen::draw_atmospheric_backdrop(target, 100);
    let fg = if high_contrast { 0xFFFFFFFF } else { 0xFFF3ECFF };
    let muted = if high_contrast { 0xFFFFFFFF } else { 0xFFA99BC4 };

    target.draw_text_styled(
        10,
        8,
        "PurpleOS",
        fg,
        0,
        true,
        target.width,
        FontWeight::Regular,
    );
    let clock = crate::drivers::rtc::get_time();
    let clock_text = format!("{:02}:{:02}", clock.hour, clock.minute);
    let clock_y = (target.height / 4).max(24);
    compact_centered(target, clock_y, &clock_text, fg, FontWeight::Bold);
    let date = format!(
        "{}, {} {}",
        lock_screen::weekday_name(clock.year, clock.month, clock.day),
        lock_screen::month_name(clock.month),
        clock.day
    );
    compact_centered(target, clock_y + 24, &date, muted, FontWeight::Regular);

    let (status, status_color, status_bold) = status_line(
        snap.mode,
        snap.secret_kind,
        snap.failures,
        snap.blocked_secs,
        snap.error_tick,
        argb(0xFFA99BC4),
    );
    compact_centered(
        target,
        clock_y + 52,
        &status,
        color_u32(status_color),
        if status_bold {
            FontWeight::Bold
        } else {
            FontWeight::Regular
        },
    );

    let slots = snap.input_len.max(4).min(12);
    let spacing = 14i32;
    let cx = target.width as i32 / 2;
    let dot_y = clock_y + 84;
    for i in 0..slots {
        let x = cx - ((slots as i32 - 1) * spacing) / 2 + i as i32 * spacing;
        let color = if i < snap.input_len { fg } else { 0x60997EC4 };
        target.fill_rect(
            crate::compositor::surface::Rect::new(x - 3, dot_y as i32 - 3, 6, 6),
            color,
        );
    }

    let btn = lock_screen::unlock_button_rect(target.width, target.height);
    let hovered = btn.contains(mouse_x, mouse_y);
    crate::compositor::desktop::render_rounded_glass_rect(
        target,
        btn.x,
        btn.y,
        btn.w,
        btn.h,
        14,
        if hovered { 0xFF7D50E8 } else { 0xFF6139BF },
        0xFF9B72F2,
    );
    compact_centered(
        target,
        (btn.y + 6) as usize,
        "Unlock",
        0xFFFFFFFF,
        FontWeight::Bold,
    );
}

/// Draws the lock screen with the rust-glass toolkit, or a compact variant
/// when the display is too small for the authentication card.
pub(crate) fn render(target: &mut Surface, mouse_x: i32, mouse_y: i32) {
    if !target.is_valid() {
        return;
    }
    let snap = ui_snapshot();
    let (reduce_motion, high_contrast) = crate::kernel::preferences::accessibility_flags();
    if target.width < 480 || target.height < 360 {
        render_compact(target, &snap, high_contrast, mouse_x, mouse_y);
        return;
    }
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
            if phase % 2 == 0 { amp } else { -amp }
        } else {
            0
        }
    };

    let width = target.width;
    let height = target.height;
    let stride = target.stride;
    let rtc = crate::drivers::rtc::get_time();
    let glassy_on = crate::kernel::preferences::glassy_enabled();
    let error_active = snap.error_tick != 0 && now.saturating_sub(snap.error_tick) < 150;
    let mut hover_mask = 0u8;
    let btn_r = lock_screen::unlock_button_rect(width, height);
    if btn_r.contains(mouse_x, mouse_y) {
        hover_mask |= 1;
    }
    if snap.mode == AuthMode::ChooseType || snap.mode == AuthMode::GlassySetup {
        if lock_screen::glassy_on_button_rect(width, height).contains(mouse_x, mouse_y) {
            hover_mask |= 2;
        }
        if lock_screen::glassy_off_button_rect(width, height).contains(mouse_x, mouse_y) {
            hover_mask |= 4;
        }
    }
    let key = LockCacheKey {
        width,
        height,
        minute: rtc.minute,
        hour: rtc.hour,
        input_len: snap.input_len,
        mode: snap.mode as u8,
        secret_kind: snap.secret_kind as u8,
        failures: snap.failures as u8,
        blocked_secs: snap.blocked_secs,
        error_active,
        high_contrast,
        slide_y,
        shake_x,
        entrance_pct,
        glassy_on,
        hover_mask,
    };

    let mut guard = LOCK_HOST.lock();
    let entry = guard.get_or_insert_with(|| {
        let mut host = PurpleGlass::new(width, height);
        host.renderer_mut().set_overlay(true);
        host.renderer_mut().set_full_redraw(false);
        LockHost {
            host,
            cache_key: None,
            cache_pixels: alloc::vec::Vec::new(),
        }
    });

    // Fast path: static lock screen frame cache avoids re-running the full 1280x800
    // software backdrop + rust-glass pipeline when nothing visual changed.
    if entry.cache_key == Some(key) && entry.cache_pixels.len() == width * height {
        unsafe {
            for y in 0..height {
                let src = &entry.cache_pixels[y * width..(y + 1) * width];
                let dst = core::slice::from_raw_parts_mut(target.pixels.add(y * stride), width);
                dst.copy_from_slice(src);
            }
        }
        return;
    }

    // The backdrop stays the compositor's atmospheric drawing; the toolkit
    // paints the foreground over it in overlay mode.
    lock_screen::draw_atmospheric_backdrop(target, entrance_pct);

    let pixels = unsafe { core::slice::from_raw_parts_mut(target.pixels, stride * height) };
    let mut soft = SoftTarget { pixels, width, height, stride };
    entry.host.frame(&mut soft, now as f64 / 1000.0, |ctx| {
        draw_lock(
            ctx,
            snap.input_len,
            snap.mode,
            snap.secret_kind,
            snap.failures,
            snap.blocked_secs,
            snap.error_tick,
            mouse_x,
            mouse_y,
            high_contrast,
            slide_y,
            shake_x,
        );
    });

    if entry.cache_pixels.len() != width * height {
        entry.cache_pixels.resize(width * height, 0);
    }
    unsafe {
        for y in 0..height {
            let src = core::slice::from_raw_parts(target.pixels.add(y * stride), width);
            entry.cache_pixels[y * width..(y + 1) * width].copy_from_slice(src);
        }
    }
    entry.cache_key = Some(key);
}
