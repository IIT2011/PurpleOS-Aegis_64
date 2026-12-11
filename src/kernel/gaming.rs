//! Purple OS Gaming Mode, Controller Registry & Per-Game Profiles.
//!
//! Provides reversible low-latency optimizations (scheduler policy, motion
//! quality tier, toast suppression) and HID gamepad/controller state tracking.

use crate::sync::Spinlock;
use core::sync::atomic::{AtomicBool, Ordering};

pub const MAX_CONTROLLERS: usize = 4;
pub const MAX_GAME_PROFILES: usize = 8;

static GAMING_ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Copy, Clone, Debug, Default)]
pub struct ControllerState {
    pub connected: bool,
    pub vendor_id: u16,
    pub product_id: u16,
    pub left_x: i16,
    pub left_y: i16,
    pub right_x: i16,
    pub right_y: i16,
    pub buttons: u32,
    pub deadzone: i16,
}

impl ControllerState {
    pub const EMPTY: Self = Self {
        connected: false,
        vendor_id: 0,
        product_id: 0,
        left_x: 0,
        left_y: 0,
        right_x: 0,
        right_y: 0,
        buttons: 0,
        deadzone: 2048,
    };
}

#[derive(Copy, Clone)]
pub struct GameProfile {
    pub active: bool,
    pub app_id: [u8; 32],
    pub app_len: u8,
    pub target_hz: u16,
    pub low_latency: bool,
}

impl GameProfile {
    pub const EMPTY: Self = Self {
        active: false,
        app_id: [0; 32],
        app_len: 0,
        target_hz: 60,
        low_latency: true,
    };
}

struct GamingSubsystem {
    prev_sched_policy: u8,
    prev_motion_tier: u8,
    activations: u64,
    controllers: [ControllerState; MAX_CONTROLLERS],
    profiles: [GameProfile; MAX_GAME_PROFILES],
}

impl GamingSubsystem {
    const fn new() -> Self {
        Self {
            prev_sched_policy: 0,
            prev_motion_tier: 0,
            activations: 0,
            controllers: [ControllerState::EMPTY; MAX_CONTROLLERS],
            profiles: [GameProfile::EMPTY; MAX_GAME_PROFILES],
        }
    }
}

static GAMING: Spinlock<GamingSubsystem> = Spinlock::new(GamingSubsystem::new());

pub fn is_active() -> bool {
    GAMING_ACTIVE.load(Ordering::Acquire)
}

pub fn set_enabled(enable: bool) -> bool {
    let mut g = GAMING.lock();
    let was = GAMING_ACTIVE.load(Ordering::Acquire);
    if enable == was {
        return was;
    }
    if enable {
        let (_, cur_policy) = crate::kernel::topology_sched::snapshot();
        g.prev_sched_policy = cur_policy as u8;
        g.prev_motion_tier = crate::compositor::motion::configured_tier() as u8;
        g.activations = g.activations.saturating_add(1);
        crate::kernel::topology_sched::set_policy(
            crate::kernel::topology_sched::SchedPolicy::GamingLowLatency,
        );
        crate::compositor::motion::set_quality_tier(
            crate::compositor::motion::QualityTier::Gaming,
        );
        GAMING_ACTIVE.store(true, Ordering::Release);
    } else {
        let prev_pol = crate::kernel::topology_sched::SchedPolicy::from_u8(g.prev_sched_policy);
        let prev_tier = crate::compositor::motion::QualityTier::from_u8(g.prev_motion_tier);
        crate::kernel::topology_sched::set_policy(prev_pol);
        crate::compositor::motion::set_quality_tier(prev_tier);
        GAMING_ACTIVE.store(false, Ordering::Release);
    }
    enable
}

#[inline]
pub fn apply_deadzone(raw: i16, deadzone: i16) -> i16 {
    let dz = deadzone.max(0);
    if raw.saturating_abs() <= dz {
        0
    } else {
        raw
    }
}

pub fn register_controller(vendor_id: u16, product_id: u16, deadzone: i16) -> Option<usize> {
    let mut g = GAMING.lock();
    for (idx, c) in g.controllers.iter_mut().enumerate() {
        if !c.connected {
            *c = ControllerState {
                connected: true,
                vendor_id,
                product_id,
                left_x: 0,
                left_y: 0,
                right_x: 0,
                right_y: 0,
                buttons: 0,
                deadzone: deadzone.clamp(0, 16384),
            };
            return Some(idx);
        }
    }
    None
}

pub fn update_controller(
    idx: usize,
    lx: i16,
    ly: i16,
    rx: i16,
    ry: i16,
    buttons: u32,
) -> bool {
    let mut g = GAMING.lock();
    if idx >= MAX_CONTROLLERS || !g.controllers[idx].connected {
        return false;
    }
    let dz = g.controllers[idx].deadzone;
    g.controllers[idx].left_x = apply_deadzone(lx, dz);
    g.controllers[idx].left_y = apply_deadzone(ly, dz);
    g.controllers[idx].right_x = apply_deadzone(rx, dz);
    g.controllers[idx].right_y = apply_deadzone(ry, dz);
    g.controllers[idx].buttons = buttons;
    true
}

pub fn unregister_controller(idx: usize) -> bool {
    let mut g = GAMING.lock();
    if idx >= MAX_CONTROLLERS || !g.controllers[idx].connected {
        return false;
    }
    g.controllers[idx] = ControllerState::EMPTY;
    true
}

pub fn get_controller(idx: usize) -> Option<ControllerState> {
    let g = GAMING.lock();
    (idx < MAX_CONTROLLERS && g.controllers[idx].connected).then_some(g.controllers[idx])
}

pub fn set_game_profile(app_id: &str, target_hz: u16, low_latency: bool) -> bool {
    let b = app_id.as_bytes();
    if b.is_empty() || b.len() > 32 {
        return false;
    }
    let mut g = GAMING.lock();
    let mut free = None;
    for (idx, p) in g.profiles.iter_mut().enumerate() {
        if p.active && p.app_len as usize == b.len() && &p.app_id[..b.len()] == b {
            p.target_hz = target_hz.clamp(30, 240);
            p.low_latency = low_latency;
            return true;
        }
        if !p.active && free.is_none() {
            free = Some(idx);
        }
    }
    if let Some(idx) = free {
        let mut p = GameProfile::EMPTY;
        p.active = true;
        p.app_id[..b.len()].copy_from_slice(b);
        p.app_len = b.len() as u8;
        p.target_hz = target_hz.clamp(30, 240);
        p.low_latency = low_latency;
        g.profiles[idx] = p;
        return true;
    }
    false
}

pub fn stats() -> (bool, u64, usize, usize) {
    let g = GAMING.lock();
    let ctrls = g.controllers.iter().filter(|c| c.connected).count();
    let profs = g.profiles.iter().filter(|p| p.active).count();
    (is_active(), g.activations, ctrls, profs)
}
