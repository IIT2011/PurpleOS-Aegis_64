//! Liquid Window-Snapping & Alt+Tab Switcher Sub-Engine (`GlassyEngine`).
//!
//! Drives critically-damped spring interpolation for:
//! - Window edge snapping (left-half, right-half, maximized) so windows glide
//!   with soft elastic settle instead of teleporting.
//! - Frosted snap-preview ghost expansion when dragging near screen edges.
//! - Alt+Tab liquid focus-switcher selection pill glide.

use crate::sync::Spinlock;

#[derive(Clone, Copy)]
pub struct SnapSpring {
    pub active: bool,
    pub window_id: usize,
    pub snap_state: u8,
    // Current position & size in Q4 fixed-point (pixels * 16)
    pub x_q4: i32,
    pub y_q4: i32,
    pub w_q4: i32,
    pub h_q4: i32,
    // Velocities in Q4
    pub vx_q4: i32,
    pub vy_q4: i32,
    pub vw_q4: i32,
    pub vh_q4: i32,
    // Target position & size in Q4
    pub tx_q4: i32,
    pub ty_q4: i32,
    pub tw_q4: i32,
    pub th_q4: i32,
}

impl SnapSpring {
    pub const EMPTY: Self = Self {
        active: false,
        window_id: 0,
        snap_state: 0,
        x_q4: 0,
        y_q4: 0,
        w_q4: 0,
        h_q4: 0,
        vx_q4: 0,
        vy_q4: 0,
        vw_q4: 0,
        vh_q4: 0,
        tx_q4: 0,
        ty_q4: 0,
        tw_q4: 0,
        th_q4: 0,
    };
}

#[derive(Clone, Copy)]
pub struct SnapPreview {
    pub visible: bool,
    pub edge: i8, // -1 left, 0 top/max, 1 right
    pub alpha_q8: i32,
    pub expand_q8: i32,
}

impl SnapPreview {
    pub const EMPTY: Self = Self {
        visible: false,
        edge: 0,
        alpha_q8: 0,
        expand_q8: 0,
    };
}

pub struct SnapFluidEngine {
    pub snap: SnapSpring,
    pub preview: SnapPreview,
    pub switcher_open_q8: i32,
    pub switcher_pill_q4: i32,
    pub switcher_vel_q4: i32,
    pub switcher_target_q4: i32,
}

impl SnapFluidEngine {
    pub const fn new() -> Self {
        Self {
            snap: SnapSpring::EMPTY,
            preview: SnapPreview::EMPTY,
            switcher_open_q8: 0,
            switcher_pill_q4: 0,
            switcher_vel_q4: 0,
            switcher_target_q4: 0,
        }
    }
}

static SNAP_FLUID: Spinlock<SnapFluidEngine> = Spinlock::new(SnapFluidEngine::new());

/// Start a fluid spring-damped window snap from current geometry to target geometry.
pub fn begin_snap(
    window_id: usize,
    cur_x: i32,
    cur_y: i32,
    cur_w: usize,
    cur_h: usize,
    target_x: i32,
    target_y: i32,
    target_w: usize,
    target_h: usize,
    snap_state: u8,
) {
    let mut eng = SNAP_FLUID.lock();
    eng.snap = SnapSpring {
        active: true,
        window_id,
        snap_state,
        x_q4: cur_x << 4,
        y_q4: cur_y << 4,
        w_q4: (cur_w as i32) << 4,
        h_q4: (cur_h as i32) << 4,
        vx_q4: 0,
        vy_q4: 0,
        vw_q4: 0,
        vh_q4: 0,
        tx_q4: target_x << 4,
        ty_q4: target_y << 4,
        tw_q4: (target_w as i32) << 4,
        th_q4: (target_h as i32) << 4,
    };
    eng.preview.visible = false;
}

/// Update live drag-to-edge snap preview ghost.
pub fn set_snap_preview(edge: Option<i8>) {
    let mut eng = SNAP_FLUID.lock();
    match edge {
        Some(e) => {
            eng.preview.visible = true;
            eng.preview.edge = e;
        }
        None => {
            eng.preview.visible = false;
        }
    }
}

/// Trigger Alt+Tab switcher liquid pill glide to `index`.
pub fn trigger_switcher_glide(index: usize) {
    let mut eng = SNAP_FLUID.lock();
    eng.switcher_open_q8 = 256;
    eng.switcher_target_q4 = (index as i32 * 96) << 4;
}

/// Step spring physics one compositor tick.
/// Returns `Some((window_id, x, y, w, h, snap_state, finished))` while a snap is active.
pub fn step_snap_spring() -> Option<(usize, i32, i32, usize, usize, u8, bool)> {
    let mut eng = SNAP_FLUID.lock();

    // Advance snap preview fade/expansion
    if eng.preview.visible {
        eng.preview.alpha_q8 = (eng.preview.alpha_q8 + 36).min(256);
        eng.preview.expand_q8 = (eng.preview.expand_q8 + ((256 - eng.preview.expand_q8) >> 2).max(12)).min(256);
    } else if eng.preview.alpha_q8 > 0 {
        eng.preview.alpha_q8 = (eng.preview.alpha_q8 - 40).max(0);
        eng.preview.expand_q8 = (eng.preview.expand_q8 * 180) >> 8;
    }

    // Advance Alt+Tab switcher pill spring + fade
    if eng.switcher_open_q8 > 0 {
        let diff = eng.switcher_target_q4 - eng.switcher_pill_q4;
        eng.switcher_vel_q4 = (eng.switcher_vel_q4 * 140 + diff * 112) >> 8;
        eng.switcher_pill_q4 += eng.switcher_vel_q4;
        eng.switcher_open_q8 = (eng.switcher_open_q8 - 6).max(0);
    }

    if !eng.snap.active {
        return None;
    }

    let s = &mut eng.snap;
    let step_axis = |pos: &mut i32, vel: &mut i32, target: i32| -> bool {
        let diff = target - *pos;
        *vel = (*vel * 144 + diff * 108) >> 8;
        *pos += *vel;
        diff.abs() < 12 && vel.abs() < 8
    };

    let dx_ok = step_axis(&mut s.x_q4, &mut s.vx_q4, s.tx_q4);
    let dy_ok = step_axis(&mut s.y_q4, &mut s.vy_q4, s.ty_q4);
    let dw_ok = step_axis(&mut s.w_q4, &mut s.vw_q4, s.tw_q4);
    let dh_ok = step_axis(&mut s.h_q4, &mut s.vh_q4, s.th_q4);

    let finished = dx_ok && dy_ok && dw_ok && dh_ok;
    if finished {
        s.x_q4 = s.tx_q4;
        s.y_q4 = s.ty_q4;
        s.w_q4 = s.tw_q4;
        s.h_q4 = s.th_q4;
        s.active = false;
    }

    Some((
        s.window_id,
        s.x_q4 >> 4,
        s.y_q4 >> 4,
        (s.w_q4 >> 4).max(320) as usize,
        (s.h_q4 >> 4).max(240) as usize,
        s.snap_state,
        finished,
    ))
}

pub fn has_active_animation() -> bool {
    let eng = SNAP_FLUID.lock();
    eng.snap.active
        || eng.preview.visible
        || eng.preview.alpha_q8 > 4
        || eng.switcher_open_q8 > 4
}
