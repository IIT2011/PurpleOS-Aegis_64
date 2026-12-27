//! Floating top-right frosted glass RAM Usage desktop widget — dynamically
//! tracks live PMM physical memory allocation with smooth ring interpolation.

use alloc::format;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use crate::compositor::desktop::BAR_HEIGHT;
use crate::compositor::surface::{Rect, Surface};
use crate::drivers::font::FontWeight;

pub const CARD_W: usize = 228;
pub const CARD_H: usize = 76;
const CARD_R: usize = 16;

static LAST_USED_FRAMES: AtomicUsize = AtomicUsize::new(0);
static LAST_POLL_TICK: AtomicU64 = AtomicU64::new(0);
/// Smoothly interpolated ring angle in tenths of a degree (0..3600).
static RING_DEG10: AtomicUsize = AtomicUsize::new(0);

/// Returns true whenever live RAM usage changed or the ring gauge is animating
/// (checked every ~500 ms so the compositor refreshes the widget automatically).
pub fn needs_refresh() -> bool {
    if !crate::kernel::preferences::desktop_widgets_enabled() {
        return false;
    }
    let now = crate::drivers::pit::get_ticks();
    let prev_tick = LAST_POLL_TICK.load(Ordering::Relaxed);
    let total = crate::mm::pmm::total_frames_count().max(1);
    let used = total.saturating_sub(crate::mm::pmm::free_frames_count());
    let target_deg10 = (used.saturating_mul(3600) / total).min(3600);
    if RING_DEG10.load(Ordering::Relaxed) != target_deg10 {
        return true;
    }
    if now.saturating_sub(prev_tick) < 50 {
        return false;
    }
    LAST_POLL_TICK.store(now, Ordering::Relaxed);
    used != LAST_USED_FRAMES.load(Ordering::Relaxed)
}

fn draw_widget_chrome(target: &mut Surface, rect: Rect, glassy: bool) {
    if glassy {
        crate::compositor::blend::render_drop_shadow(target, rect, 12);
        crate::compositor::blend::frost_backdrop(target, rect, 18);
    }
    let fill = if glassy { 0x92161124 } else { 0xEA161124 };
    crate::ui::glass::rounded_glass(target, rect.x, rect.y, rect.w, rect.h, CARD_R, fill, 0x3CFFFFFF);
    if rect.w > 32 && rect.y + 1 >= 0 && ((rect.y + 1) as usize) < target.height {
        let x0 = (rect.x + CARD_R as i32).max(0) as usize;
        let x1 = (rect.right() - CARD_R as i32).min(target.width as i32).max(0) as usize;
        let y = (rect.y + 1) as usize;
        for px in x0..x1 {
            target.blend_pixel(px, y, 0x26FFFFFF);
        }
    }
}

/// Draws a smooth circular progress ring for live RAM Usage (angle in tenths of a degree).
fn draw_ring_gauge(target: &mut Surface, cx: i32, cy: i32, r_outer: i32, r_inner: i32, deg10: usize) {
    let ro2 = r_outer * r_outer;
    let ri2 = r_inner * r_inner;
    let target_deg = ((deg10 + 5) / 10).min(360) as i32;
    for dy in -r_outer..=r_outer {
        let py = cy + dy;
        if py < 0 || py as usize >= target.height {
            continue;
        }
        for dx in -r_outer..=r_outer {
            let px = cx + dx;
            if px < 0 || px as usize >= target.width {
                continue;
            }
            let d2 = dx * dx + dy * dy;
            if d2 > ro2 || d2 < ri2 {
                continue;
            }
            let deg = approx_cw_deg(dx, dy);
            let col = if deg < target_deg {
                0xFFA855F7
            } else {
                0x36FFFFFF
            };
            target.blend_pixel(px as usize, py as usize, col);
        }
    }
}

fn approx_cw_deg(dx: i32, dy: i32) -> i32 {
    if dx == 0 && dy == 0 {
        return 0;
    }
    let ax = dx.abs();
    let ay = dy.abs();
    let min_v = ax.min(ay);
    let max_v = ax.max(ay).max(1);
    let oct = (min_v * 45) / max_v;
    if dx >= 0 && dy < 0 {
        if ax <= ay { oct } else { 90 - oct }
    } else if dx >= 0 && dy >= 0 {
        if ay <= ax { 90 + oct } else { 180 - oct }
    } else if dx < 0 && dy >= 0 {
        if ax <= ay { 180 + oct } else { 270 - oct }
    } else {
        if ay <= ax { 270 + oct } else { 360 - oct }
    }
}

/// Draws the top-right floating live RAM Usage widget.
pub fn render(target: &mut Surface) -> bool {
    if !crate::kernel::preferences::desktop_widgets_enabled()
        || !target.is_valid()
        || target.width < CARD_W + 40
        || target.height < BAR_HEIGHT + CARD_H + 32
    {
        return false;
    }

    let glassy = crate::kernel::preferences::glassy_enabled();
    let x = (target.width - CARD_W - 14) as i32;
    let y = (BAR_HEIGHT + 12) as i32;
    let card = Rect::new(x, y, CARD_W, CARD_H);
    draw_widget_chrome(target, card, glassy);

    let total = crate::mm::pmm::total_frames_count().max(1);
    let free = crate::mm::pmm::free_frames_count();
    let used = total.saturating_sub(free);
    LAST_USED_FRAMES.store(used, Ordering::Relaxed);
    LAST_POLL_TICK.store(crate::drivers::pit::get_ticks(), Ordering::Relaxed);

    // Smoothly interpolate ring gauge angle toward live RAM ratio
    let target_deg10 = (used.saturating_mul(3600) / total).min(3600);
    let cur_deg10 = RING_DEG10.load(Ordering::Relaxed);
    let next_deg10 = if cur_deg10 == 0 {
        target_deg10
    } else if cur_deg10 < target_deg10 {
        (cur_deg10 + ((target_deg10 - cur_deg10) / 3).max(1)).min(target_deg10)
    } else if cur_deg10 > target_deg10 {
        cur_deg10.saturating_sub(((cur_deg10 - target_deg10) / 3).max(1)).max(target_deg10)
    } else {
        target_deg10
    };
    RING_DEG10.store(next_deg10, Ordering::Relaxed);

    let pct_x10 = (used.saturating_mul(1000) / total).min(1000);
    let used_mib = used / 256;
    let total_mib = total / 256;

    draw_ring_gauge(target, card.x + 32, card.y + 38, 19, 14, next_deg10);
    target.draw_text_styled(
        (card.x + 64) as usize,
        (card.y + 18) as usize,
        "RAM Usage",
        0xFFF6F3FC,
        0,
        true,
        (card.right() - 12) as usize,
        FontWeight::Bold,
    );
    let sub = format!("{}.{}%  {}/{}M", pct_x10 / 10, pct_x10 % 10, used_mib, total_mib);
    target.draw_text_styled(
        (card.x + 64) as usize,
        (card.y + 40) as usize,
        &sub,
        0xFFA89CC0,
        0,
        true,
        (card.right() - 10) as usize,
        FontWeight::Regular,
    );
    true
}
