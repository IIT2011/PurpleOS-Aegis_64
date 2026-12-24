//! Centralized Purple OS Motion & Adaptive Quality Engine.
//!
//! Provides a shared presentation clock, fixed-point easing curves,
//! spring-damper interpolation, interruptible/reversible timelines,
//! reduced-motion compliance, and adaptive effect scaling.

use core::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum QualityTier {
    Cinematic = 0,
    Balanced = 1,
    Minimal = 2,
    Gaming = 3,
}

impl QualityTier {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Cinematic,
            1 => Self::Balanced,
            2 => Self::Minimal,
            3 => Self::Gaming,
            _ => Self::Balanced,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Cinematic => "Cinematic",
            Self::Balanced => "Balanced",
            Self::Minimal => "Minimal",
            Self::Gaming => "Gaming",
        }
    }
}

static CONFIGURED_TIER: AtomicU8 = AtomicU8::new(QualityTier::Cinematic as u8);
static ADAPTIVE_DOWNGRADE: AtomicU8 = AtomicU8::new(0);
static AVG_FRAME_US: AtomicU32 = AtomicU32::new(8_000);
static LAST_TICK: AtomicU64 = AtomicU64::new(0);

pub fn set_quality_tier(tier: QualityTier) {
    CONFIGURED_TIER.store(tier as u8, Ordering::Release);
}

pub fn configured_tier() -> QualityTier {
    QualityTier::from_u8(CONFIGURED_TIER.load(Ordering::Acquire))
}

pub fn effective_tier() -> QualityTier {
    let (reduce_motion, _) = crate::kernel::preferences::accessibility_flags();
    if reduce_motion {
        return QualityTier::Minimal;
    }
    let base = configured_tier();
    if base == QualityTier::Cinematic && ADAPTIVE_DOWNGRADE.load(Ordering::Relaxed) > 0 {
        QualityTier::Balanced
    } else {
        base
    }
}

/// Records measured compositor frame duration in microseconds and adjusts
/// adaptive effect quality when frame pacing degrades.
pub fn record_frame_time_us(frame_us: u32) {
    let prev = AVG_FRAME_US.load(Ordering::Relaxed);
    let smoothed = (prev * 7 + frame_us.min(200_000)) / 8;
    AVG_FRAME_US.store(smoothed, Ordering::Relaxed);
    if smoothed > 28_000 {
        ADAPTIVE_DOWNGRADE.store(1, Ordering::Relaxed);
    } else if smoothed < 14_000 {
        ADAPTIVE_DOWNGRADE.store(0, Ordering::Relaxed);
    }
}

pub fn average_frame_us() -> u32 {
    AVG_FRAME_US.load(Ordering::Relaxed)
}

pub fn blur_enabled() -> bool {
    !matches!(effective_tier(), QualityTier::Minimal)
}

pub fn particles_enabled() -> bool {
    matches!(effective_tier(), QualityTier::Cinematic)
}

pub fn duration_scale_pct() -> u32 {
    match effective_tier() {
        QualityTier::Cinematic => 100,
        QualityTier::Balanced => 75,
        QualityTier::Minimal => 0,
        QualityTier::Gaming => 40,
    }
}

/// Shared frame clock returning a clamped delta in milliseconds (`1..=50`).
pub fn begin_frame_dt_ms(now_ticks: u64) -> u32 {
    let prev = LAST_TICK.swap(now_ticks, Ordering::AcqRel);
    if prev == 0 || now_ticks <= prev {
        return 16;
    }
    let ms = crate::drivers::pit::ticks_to_millis(now_ticks - prev) as u32;
    ms.clamp(1, 50)
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EaseCurve {
    Linear,
    EaseOutCubic,
    EaseInOutCubic,
    EaseOutBack,
}

impl EaseCurve {
    /// Evaluates the curve at `t_permille` (`0..=1000`), returning `0..=1000` (with
    /// slight overshoot for `EaseOutBack`).
    pub fn evaluate_permille(self, t_permille: i32) -> i32 {
        let t = t_permille.clamp(0, 1000) as i64;
        match self {
            Self::Linear => t as i32,
            Self::EaseOutCubic => {
                let inv = 1000 - t;
                (1000 - (inv * inv * inv) / 1_000_000) as i32
            }
            Self::EaseInOutCubic => {
                if t < 500 {
                    ((4 * t * t * t) / 1_000_000) as i32
                } else {
                    let k = -2 * t + 2000;
                    (1000 - (k * k * k) / 2_000_000) as i32
                }
            }
            Self::EaseOutBack => {
                let inv = t - 1000;
                let c1 = 1701i64;
                let c3 = 2701i64;
                let inv2 = (inv * inv) / 1000;
                let inv3 = (inv2 * inv) / 1000;
                (1000 + (c3 * inv3 + c1 * inv2) / 1000) as i32
            }
        }
    }
}

/// Interruptible, reversible fixed-point timeline.
#[derive(Copy, Clone, Debug)]
pub struct Timeline {
    pub active: bool,
    pub from: i32,
    pub to: i32,
    pub current: i32,
    pub elapsed_ms: u32,
    pub duration_ms: u32,
    pub curve: EaseCurve,
}

impl Timeline {
    pub const fn settled(value: i32) -> Self {
        Self {
            active: false,
            from: value,
            to: value,
            current: value,
            elapsed_ms: 0,
            duration_ms: 0,
            curve: EaseCurve::EaseOutCubic,
        }
    }

    pub fn retarget(&mut self, new_to: i32, duration_ms: u32, curve: EaseCurve) {
        if self.to == new_to && (self.active || self.current == new_to) {
            return;
        }
        let scale = duration_scale_pct();
        let scaled = (duration_ms.saturating_mul(scale)) / 100;
        if scaled == 0 {
            self.from = new_to;
            self.to = new_to;
            self.current = new_to;
            self.elapsed_ms = 0;
            self.duration_ms = 0;
            self.active = false;
            return;
        }
        self.from = self.current;
        self.to = new_to;
        self.elapsed_ms = 0;
        self.duration_ms = scaled;
        self.curve = curve;
        self.active = true;
    }

    pub fn reverse(&mut self) {
        let prev_from = self.from;
        self.retarget(prev_from, self.duration_ms.max(120), self.curve);
    }

    pub fn cancel(&mut self) {
        self.from = self.current;
        self.to = self.current;
        self.active = false;
    }

    pub fn advance(&mut self, dt_ms: u32) -> bool {
        if !self.active {
            return false;
        }
        let (reduce_motion, _) = crate::kernel::preferences::accessibility_flags();
        if reduce_motion || self.duration_ms == 0 {
            self.current = self.to;
            self.from = self.to;
            self.active = false;
            return true;
        }
        self.elapsed_ms = self.elapsed_ms.saturating_add(dt_ms).min(self.duration_ms);
        let t = ((self.elapsed_ms as i64 * 1000) / self.duration_ms as i64) as i32;
        let eased = self.curve.evaluate_permille(t);
        self.current = self.from + (((self.to - self.from) as i64 * eased as i64) / 1000) as i32;
        if self.elapsed_ms >= self.duration_ms {
            self.current = self.to;
            self.from = self.to;
            self.active = false;
        }
        true
    }
}

/// Fixed-point spring-damper interpolator (values scaled by `1000`).
#[derive(Copy, Clone, Debug)]
pub struct Spring {
    pub pos_milli: i64,
    pub target_milli: i64,
    pub vel_milli: i64,
    pub stiffness: i64,
    pub damping: i64,
}

impl Spring {
    pub const fn new(initial: i32, stiffness: i64, damping: i64) -> Self {
        let m = (initial as i64) * 1000;
        Self {
            pos_milli: m,
            target_milli: m,
            vel_milli: 0,
            stiffness,
            damping,
        }
    }

    pub fn set_target(&mut self, target: i32) {
        self.target_milli = (target as i64) * 1000;
    }

    pub fn value(&self) -> i32 {
        ((self.pos_milli + 500) / 1000) as i32
    }

    pub fn is_settled(&self) -> bool {
        (self.pos_milli - self.target_milli).abs() < 250 && self.vel_milli.abs() < 250
    }

    pub fn step(&mut self, dt_ms: u32) -> bool {
        let (reduce_motion, _) = crate::kernel::preferences::accessibility_flags();
        if reduce_motion {
            let changed = self.pos_milli != self.target_milli;
            self.pos_milli = self.target_milli;
            self.vel_milli = 0;
            return changed;
        }
        if self.is_settled() {
            self.pos_milli = self.target_milli;
            self.vel_milli = 0;
            return false;
        }
        let dt = dt_ms.clamp(1, 33) as i64;
        let disp = self.target_milli - self.pos_milli;
        let force = (disp * self.stiffness) / 1000 - (self.vel_milli * self.damping) / 1000;
        self.vel_milli += (force * dt) / 16;
        self.pos_milli += (self.vel_milli * dt) / 16;
        if self.is_settled() {
            self.pos_milli = self.target_milli;
            self.vel_milli = 0;
        }
        true
    }
}

/// Tactile iOS-style Liquid Glass press state (spring swell + radial caustic ripple).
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
/// Returns `Some((press_screen_x, press_screen_y, swell_px, intensity_0_255))`.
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
        // Normalized progress 0..=256
        let t = ((elapsed * 256) / PRESS_DURATION_MS) as u32;
        // Expanded spring swell: fast surge to +8px around t=64 (~25%), elastic overshoot settle to 0
        let swell = if t < 64 {
            ((t * 8) / 64) as i32
        } else if t < 176 {
            let rem = 176 - t;
            ((rem * rem * 8) / (112 * 112)) as i32
        } else {
            // Subtle secondary liquid bounce (+2px)
            let b = t - 176;
            let rem = 256 - t;
            ((b * rem * 2) / (40 * 40)) as i32
        };
        // Smooth intensity fade 255 -> 0
        let intensity = ((256 - t) * 255) >> 8;
        // Expanding ripple radius percentage 0..=256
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
pub fn render_liquid_press_overlay(target: &mut crate::compositor::surface::Surface) {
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
        // Expanding glass shockwave ring (radius 6px -> 54px)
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
