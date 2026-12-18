//! Pointer subengine: exact hit testing with a smoothed visual response.
//!
//! This is the first stage of the Glassy pipeline. It owns the only read of
//! the host's [`PointerInput`](crate::glassy::frame::PointerInput) and the only
//! write of [`PointerFrame`], so every later subengine sees one consistent
//! pointer state.
//!
//! Two rules shape the implementation:
//!
//! - **Hit testing never lags.** The reported position is the exact,
//!   display-clamped host position. Smoothing only feeds the visual response
//!   (velocity, acceleration, per-surface proximity and intensity).
//! - **Everything is bounded and interpolated.** The tracked surface count is
//!   capped by configuration, every input is clamped, and per-surface targets
//!   are approached exponentially instead of jumping.

use crate::glassy::context::EngineContext;
use crate::glassy::events::EngineEvent;
use crate::glassy::frame::{FrameContext, PointerFrame};
use crate::glassy::math::{clamp, clamp01, lerp, smoothstep, smoothing_alpha, Vec2};
use crate::glassy::types::SurfaceId;
use crate::glassy::{Subengine, SubengineId, SubengineRequirements};

/// Smallest frame delta used to estimate velocity (1 kHz).
const MIN_DELTA_SECS: f32 = 0.001;
/// Visual response retained under reduced motion. Feedback stays functional
/// but much gentler; zero would disable the interaction entirely.
const REDUCED_MOTION_RESPONSE: f32 = 0.35;
/// How much pure proximity contributes to intensity when the pointer is near
/// a surface but not over it. Hover always dominates with `1.0`.
const PROXIMITY_INTENSITY: f32 = 0.6;

/// Tracks the pointer and its continuous relationship with glass surfaces.
#[derive(Clone, Debug)]
pub struct PointerEngine {
    /// Exact display-clamped position for this frame.
    position: Vec2,
    /// Exact position of the previous frame, used for velocity.
    last_position: Vec2,
    /// Exponentially smoothed velocity in pixels per second.
    velocity: Vec2,
    /// Change of the smoothed velocity, clamped.
    acceleration: Vec2,
    /// Smoothed velocity of the previous frame.
    last_velocity: Vec2,
    down: bool,
    was_down: bool,
    inside: bool,
    /// Set once the first update has anchored the position.
    initialized: bool,
    hovered: Option<SurfaceId>,
    nearest: Option<SurfaceId>,
    nearest_distance: f32,
    entered: u32,
    exited: u32,
    tracked_surfaces: u16,
}

impl PointerEngine {
    /// Creates an uninitialized tracker. The first update anchors the
    /// position without producing a velocity spike.
    pub const fn new() -> Self {
        Self {
            position: Vec2::ZERO,
            last_position: Vec2::ZERO,
            velocity: Vec2::ZERO,
            acceleration: Vec2::ZERO,
            last_velocity: Vec2::ZERO,
            down: false,
            was_down: false,
            inside: false,
            initialized: false,
            hovered: None,
            nearest: None,
            nearest_distance: 0.0,
            entered: 0,
            exited: 0,
            tracked_surfaces: 0,
        }
    }

    /// Surface directly under the pointer, if any.
    pub fn hovered(&self) -> Option<SurfaceId> {
        self.hovered
    }

    /// Smoothed pointer velocity in pixels per second.
    pub fn velocity(&self) -> Vec2 {
        self.velocity
    }

    /// Number of `PointerEntered` transitions emitted so far.
    pub fn entered_count(&self) -> u32 {
        self.entered
    }

    /// Number of `PointerExited` transitions emitted so far.
    pub fn exited_count(&self) -> u32 {
        self.exited
    }
}

impl Default for PointerEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Subengine for PointerEngine {
    fn id(&self) -> SubengineId {
        SubengineId::Pointer
    }

    fn requirements(&self) -> SubengineRequirements {
        SubengineRequirements {
            surfaces: true,
            shared_state: true,
            ..SubengineRequirements::default()
        }
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        let config = ctx.config.pointer;
        let display = frame.display_rect();
        let input = frame.pointer_input;
        let background = frame.background || frame.settings.background;
        let reduced = frame.reduced_motion || frame.settings.reduced_motion;

        // Exact pointer position: clamped into the display, never smoothed.
        let raw = Vec2::new(
            clamp(input.position.x, display.x, display.right()),
            clamp(input.position.y, display.y, display.bottom()),
        );
        let inside = input.inside;
        // Geometry is still tracked in the background (cheap and truthful),
        // but no visual response is produced there. A pointer reported
        // outside the display cannot hover anything.
        let tracking = !background && inside;
        let down = input.primary_down();
        let press_edge = down && !self.was_down;
        let release_edge = !down && self.was_down;

        // First frame: anchor instead of treating the jump from (0, 0) as
        // real velocity.
        if !self.initialized {
            self.last_position = raw;
            self.velocity = Vec2::ZERO;
            self.acceleration = Vec2::ZERO;
            self.last_velocity = Vec2::ZERO;
            self.initialized = true;
        }

        // Velocity and acceleration are purely visual response: clamped and
        // smoothed, never used for hit testing.
        let dt = frame.delta_secs.max(MIN_DELTA_SECS);
        let max_velocity = (config.max_velocity * config.velocity_scale).max(0.0);
        let instant = if config.enabled {
            ((raw - self.last_position) / dt).clamp_length(max_velocity)
        } else {
            Vec2::ZERO
        };
        let alpha = smoothing_alpha(config.smoothing, dt);
        self.velocity = self.velocity.lerp(instant, alpha);
        // Both velocity samples live in a ball of radius `max_velocity`, so
        // this bound can never cut legitimate data while keeping the value
        // finite for arbitrarily small deltas.
        let max_acceleration = (max_velocity * 2.0) / dt;
        self.acceleration =
            ((self.velocity - self.last_velocity) / dt).clamp_length(max_acceleration);
        self.last_velocity = self.velocity;
        self.last_position = raw;
        self.position = raw;

        // --- hit testing: one bounded pass over interactive surfaces ---
        let max_tracked = config.max_tracked_surfaces.min(u16::MAX as usize);
        let mut tracked: u16 = 0;
        let mut hovered: Option<(i32, SurfaceId)> = None;
        let mut nearest: Option<(f32, SurfaceId)> = None;
        for surface in ctx.surfaces.iter() {
            if tracked as usize >= max_tracked {
                break;
            }
            if !surface.is_visible() || !surface.flags.interactive {
                continue;
            }
            tracked = tracked.saturating_add(1);
            if !tracking || !surface.geometry.is_finite() {
                continue;
            }
            let distance = surface.geometry.distance_to(raw);
            if surface.geometry.contains(raw) {
                // Highest z wins; equal z keeps the lowest id because the
                // store iterates ids in ascending order.
                let candidate = (surface.z_index, surface.id);
                let better = match hovered {
                    Some((z, id)) => candidate.0 > z || (candidate.0 == z && candidate.1 < id),
                    None => true,
                };
                if better {
                    hovered = Some(candidate);
                }
            }
            if nearest.map_or(true, |(best, _)| distance < best) {
                nearest = Some((distance, surface.id));
            }
        }
        self.tracked_surfaces = tracked;
        let hovered_id = hovered.map(|(_, id)| id);
        self.nearest = nearest.map(|(_, id)| id);
        // With nothing nearby, report the proximity radius so consumers
        // deriving a strength from the distance get zero instead of one.
        self.nearest_distance = match nearest {
            Some((distance, _)) => distance,
            None => config.proximity_radius,
        };

        // --- hover transitions ---
        if hovered_id != self.hovered {
            if let Some(surface) = self.hovered {
                ctx.emit(EngineEvent::PointerExited(surface));
                self.exited = self.exited.saturating_add(1);
            }
            if let Some(surface) = hovered_id {
                ctx.emit(EngineEvent::PointerEntered(surface));
                self.entered = self.entered.saturating_add(1);
            }
            self.hovered = hovered_id;
        }

        // --- release clears every pressed flag, tracked or not ---
        if release_edge {
            for surface in ctx.surfaces.iter_mut() {
                surface.interaction.pressed = false;
                surface.interaction.pressed_button = 0;
            }
        }

        // --- per-surface interaction response ---
        let response = if !config.enabled || background {
            0.0
        } else if reduced {
            REDUCED_MOTION_RESPONSE
        } else {
            1.0
        };
        let proximity_scale = if config.enabled && !background { 1.0 } else { 0.0 };
        let mut processed: u16 = 0;
        for surface in ctx.surfaces.iter_mut() {
            if processed >= self.tracked_surfaces {
                break;
            }
            if !surface.is_visible() || !surface.flags.interactive {
                continue;
            }
            processed = processed.saturating_add(1);

            let is_hovered = hovered_id == Some(surface.id);
            surface.interaction.hovered = is_hovered;

            // Normalized offset from the center, clamped to the unit square.
            // Geometry is validated on the way into the store, but fields are
            // public: never divide by a non-finite or zero extent.
            let geometry_valid = surface.geometry.is_finite();
            if geometry_valid {
                let center = surface.geometry.center();
                let half = surface.geometry.size() * 0.5;
                let half = Vec2::new(half.x.max(1.0e-4), half.y.max(1.0e-4));
                surface.interaction.pointer_offset = Vec2::new(
                    clamp((raw.x - center.x) / half.x, -1.0, 1.0),
                    clamp((raw.y - center.y) / half.y, -1.0, 1.0),
                );
            } else {
                surface.interaction.pointer_offset = Vec2::ZERO;
            }

            let distance = if geometry_valid {
                surface.geometry.distance_to(raw)
            } else {
                config.proximity_radius
            };
            let proximity_target =
                smoothstep(config.proximity_radius, 0.0, distance) * proximity_scale;
            let hover_weight = if is_hovered { 1.0 } else { 0.0 };
            let intensity_target =
                (proximity_target * PROXIMITY_INTENSITY).max(hover_weight) * response;

            // Never jump: both values approach their targets exponentially.
            surface.interaction.proximity = lerp(
                clamp01(surface.interaction.proximity),
                clamp01(proximity_target),
                alpha,
            );
            surface.interaction.intensity = lerp(
                clamp01(surface.interaction.intensity),
                clamp01(intensity_target),
                alpha,
            );

            if press_edge && is_hovered && config.enabled && !background {
                surface.interaction.pressed = true;
                surface.interaction.pressed_button = input.buttons;
            }
        }

        // --- bookkeeping ---
        self.down = down;
        self.was_down = down;
        self.inside = inside;

        ctx.shared.pointer = PointerFrame {
            position: self.position,
            velocity: self.velocity,
            acceleration: self.acceleration,
            buttons: input.buttons,
            inside: self.inside,
            down: self.down,
            hovered_surface: self.hovered,
            nearest_surface: self.nearest,
            nearest_distance: self.nearest_distance,
        };
    }
}
