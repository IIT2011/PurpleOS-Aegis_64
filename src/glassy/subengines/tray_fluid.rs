//! Liquid Live-Tray & Workspace Transition Sub-Engine (`GlassyEngine`).
//!
//! Drives sleek spring-damped animations for the Global Application Bar's
//! right-hand live system tray and desktop workspace transitions:
//! - Gliding frosted hover capsule across Wi-Fi / Volume / Battery / Settings / Clock.
//! - Smoothly interpolated battery charge level + liquid charging shimmer wave.
//! - Smooth audio waveform energy envelope when media is playing.
//! - Spring-damped horizontal workspace slide offset.

use crate::sync::Spinlock;

pub struct TrayFluidEngine {
    // Gliding tray hover capsule (Q2 pixels)
    pub pill_x_q2: i32,
    pub pill_w_q2: i32,
    pub pill_vx_q2: i32,
    pub pill_vw_q2: i32,
    pub pill_alpha_q8: i32,
    // Smooth live battery display percentage (Q8: 0..=25600)
    pub battery_pct_q8: i32,
    pub charge_wave: u32,
    // Smooth audio waveform energy envelope (0..=256)
    pub audio_env_q8: i32,
    // Workspace transition slide (Q4 pixels)
    pub ws_offset_q4: i32,
    pub ws_vel_q4: i32,
}

impl TrayFluidEngine {
    pub const fn new() -> Self {
        Self {
            pill_x_q2: 0,
            pill_w_q2: 0,
            pill_vx_q2: 0,
            pill_vw_q2: 0,
            pill_alpha_q8: 0,
            battery_pct_q8: 100 << 8,
            charge_wave: 0,
            audio_env_q8: 0,
            ws_offset_q4: 0,
            ws_vel_q4: 0,
        }
    }
}

static TRAY_FLUID: Spinlock<TrayFluidEngine> = Spinlock::new(TrayFluidEngine::new());

/// Step the gliding frosted tray hover capsule toward `target_rect` (if hovered).
/// Returns `(x, w, alpha_q8)` for rendering.
pub fn step_tray_hover(target: Option<(i32, usize)>) -> (i32, usize, i32) {
    let mut eng = TRAY_FLUID.lock();
    if let Some((tx, tw)) = target {
        let tx_q2 = tx << 2;
        let tw_q2 = (tw as i32) << 2;
        if eng.pill_alpha_q8 < 16 {
            eng.pill_x_q2 = tx_q2;
            eng.pill_w_q2 = tw_q2;
            eng.pill_vx_q2 = 0;
            eng.pill_vw_q2 = 0;
        } else {
            eng.pill_vx_q2 = (eng.pill_vx_q2 * 136 + (tx_q2 - eng.pill_x_q2) * 118) >> 8;
            eng.pill_vw_q2 = (eng.pill_vw_q2 * 136 + (tw_q2 - eng.pill_w_q2) * 118) >> 8;
            eng.pill_x_q2 += eng.pill_vx_q2;
            eng.pill_w_q2 += eng.pill_vw_q2;
        }
        eng.pill_alpha_q8 = (eng.pill_alpha_q8 + 44).min(256);
    } else {
        eng.pill_alpha_q8 = (eng.pill_alpha_q8 - 32).max(0);
        eng.pill_vx_q2 = 0;
        eng.pill_vw_q2 = 0;
    }
    (
        eng.pill_x_q2 >> 2,
        (eng.pill_w_q2 >> 2).max(18) as usize,
        eng.pill_alpha_q8,
    )
}

/// Step live battery fill level and charging liquid shimmer phase.
/// Returns `(smooth_percent_0_to_100, shimmer_pos_0_to_11)`.
pub fn step_battery_fluid(actual_pct: u8, charging: bool) -> (u8, usize) {
    let mut eng = TRAY_FLUID.lock();
    let target_q8 = (actual_pct.min(100) as i32) << 8;
    let diff = target_q8 - eng.battery_pct_q8;
    if diff.abs() <= 16 {
        eng.battery_pct_q8 = target_q8;
    } else {
        eng.battery_pct_q8 += diff >> 3;
    }
    if charging {
        eng.charge_wave = eng.charge_wave.wrapping_add(1);
    }
    let smooth_pct = ((eng.battery_pct_q8 + 128) >> 8).clamp(0, 100) as u8;
    let shimmer = ((eng.charge_wave / 3) % 12) as usize;
    (smooth_pct, shimmer)
}

/// Step smooth audio waveform energy envelope (0..=256).
pub fn step_audio_envelope(active: bool) -> i32 {
    let mut eng = TRAY_FLUID.lock();
    if active {
        eng.audio_env_q8 = (eng.audio_env_q8 + 38).min(256);
    } else {
        eng.audio_env_q8 = (eng.audio_env_q8 - 28).max(0);
    }
    eng.audio_env_q8
}

/// Trigger a sleek spring-damped workspace slide (`dir`: -1 left, +1 right).
pub fn trigger_workspace_slide(dir: i8) {
    let mut eng = TRAY_FLUID.lock();
    eng.ws_offset_q4 = (dir as i32 * 180) << 4;
    eng.ws_vel_q4 = 0;
}

/// Step workspace slide back to 0 and return current pixel offset.
pub fn step_workspace_slide() -> i32 {
    let mut eng = TRAY_FLUID.lock();
    if eng.ws_offset_q4.abs() < 8 && eng.ws_vel_q4.abs() < 6 {
        eng.ws_offset_q4 = 0;
        eng.ws_vel_q4 = 0;
        return 0;
    }
    let diff = -eng.ws_offset_q4;
    eng.ws_vel_q4 = (eng.ws_vel_q4 * 142 + diff * 110) >> 8;
    eng.ws_offset_q4 += eng.ws_vel_q4;
    eng.ws_offset_q4 >> 4
}

pub fn has_active_animation() -> bool {
    let eng = TRAY_FLUID.lock();
    eng.pill_vx_q2.abs() > 1
        || eng.pill_vw_q2.abs() > 1
        || (eng.pill_alpha_q8 > 4 && eng.pill_alpha_q8 < 252)
        || (eng.audio_env_q8 > 4 && eng.audio_env_q8 < 252)
        || eng.ws_offset_q4.abs() > 8
}
