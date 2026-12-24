//! Idle ambience subengine.
//!
//! Keeps non-interacting surfaces subtly alive: breathing illumination,
//! gradient drift, reflection drift and a shading-only warp. The engine never
//! moves geometry here, so content stays where the layout put it; every output
//! is a bounded shading value written into the surface's visual state.
//!
//! Motion is suppressed (and existing ambience decays instead of snapping) when
//! idle effects are disabled by configuration, quality settings, reduced
//! motion or a background desktop. Each surface carries a stable phase offset
//! derived from its id, so no two surfaces breathe in lockstep.

use crate::glassy::context::EngineContext;
use crate::glassy::frame::FrameContext;
use crate::glassy::math::{clamp, hash_unit, sin, smoothing_alpha, wrap01, TAU};
use crate::glassy::{Subengine, SubengineId, SubengineRequirements};

/// Smallest ambience weight that still produces visible motion.
const ACTIVE_THRESHOLD: f32 = 0.001;
/// Cap on the per-second smoothing rate derived from the fade time.
const MAX_FADE_RATE: f32 = 60.0;

/// Ambient animation subengine for non-interacting surfaces.
pub struct IdleEngine {
    /// Wrapped master phase, advanced once per active frame. Used as a stable
    /// fallback phase when a surface carries a non-finite offset.
    global_phase: f32,
    /// Number of surfaces that produced ambient motion in the last update.
    active_surfaces: u16,
    /// Host timestamp of the previous update, used to derive a stable delta.
    last_time_ms: u64,
}

impl IdleEngine {
    /// Creates an idle engine with no accumulated phase.
    pub const fn new() -> Self {
        Self {
            global_phase: 0.0,
            active_surfaces: 0,
            last_time_ms: 0,
        }
    }

    /// Number of surfaces that produced ambient motion in the last update.
    pub fn active_surfaces(&self) -> u16 {
        self.active_surfaces
    }

    /// Clears the per-frame shading contribution of one surface while its
    /// ambience decays with `fade_alpha`.
    fn settle(surface: &mut crate::glassy::surface::GlassSurface, fade_alpha: f32) {
        let ambience = clamp(surface.idle.ambience, 0.0, 1.0) * (1.0 - fade_alpha);
        surface.idle.ambience = if ambience < ACTIVE_THRESHOLD {
            0.0
        } else {
            ambience
        };
        surface.idle.breath = 0.0;
        surface.idle.gradient_shift = 0.0;
        surface.idle.reflection_shift = 0.0;
        surface.idle.warp = 0.0;
        surface.idle.idle = true;
        surface.visual.idle_breath = 0.0;
        surface.visual.idle_gradient = 0.0;
        surface.visual.idle_reflection = 0.0;
    }
}

impl Default for IdleEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Subengine for IdleEngine {
    fn id(&self) -> SubengineId {
        SubengineId::Idle
    }

    fn requirements(&self) -> SubengineRequirements {
        SubengineRequirements {
            surfaces: true,
            materials: false,
            render: false,
            shared_state: false,
            optional: true,
        }
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        let now_ms = frame.now_ms;
        // Prefer the host timestamp difference; fall back to the clock's delta
        // for the first frame or a non-monotonic host clock.
        let dt_ms = if self.last_time_ms == 0 || now_ms < self.last_time_ms {
            clamp(frame.delta_ms, 0.0, 250.0)
        } else {
            clamp((now_ms - self.last_time_ms) as f32, 0.0, 250.0)
        };
        self.last_time_ms = now_ms;
        let dt_secs = dt_ms / 1000.0;

        let time = if frame.time_secs.is_finite() {
            frame.time_secs.max(0.0)
        } else {
            now_ms as f32 / 1000.0
        };

        let idle = ctx.config.idle;
        let scale = if frame.settings.idle_scale.is_finite() {
            clamp(frame.settings.idle_scale, 0.0, 4.0)
        } else {
            0.0
        };
        let allowed = idle.enabled
            && scale > 0.0
            && !frame.settings.background
            && !frame.settings.reduced_motion
            && !frame.reduced_motion
            && !frame.background;

        let fade_alpha = if idle.interaction_fade_ms <= 0.0 {
            1.0
        } else {
            smoothing_alpha(
                clamp(1000.0 / idle.interaction_fade_ms, 0.0, MAX_FADE_RATE),
                dt_secs,
            )
        };

        if !allowed {
            // Ambient motion is off: decay the stored weight and clear every
            // shading output so nothing keeps drifting from a previous frame.
            for surface in ctx.surfaces.iter_mut() {
                Self::settle(surface, fade_alpha);
            }
            self.active_surfaces = 0;
            self.global_phase = 0.0;
            return;
        }

        let intensity = clamp(idle.intensity, 0.0, 1.0);
        let ambient_motion = clamp(idle.ambient_motion, 0.0, 1.0);
        let breathing_period =
            (clamp(idle.breathing_period_ms, 1_000.0, 600_000.0) / 1000.0).max(0.001);
        let gradient_period =
            (clamp(idle.gradient_drift_period_ms, 1_000.0, 600_000.0) / 1000.0).max(0.001);
        let reflection_period =
            (clamp(idle.reflection_drift_period_ms, 1_000.0, 600_000.0) / 1000.0).max(0.001);

        self.global_phase = wrap01(self.global_phase + dt_secs / breathing_period);

        // Reducing time to a phase before multiplying by TAU keeps the sine
        // argument small and accurate even after hours of uptime.
        let breath_phase = wrap01(time / breathing_period);
        let gradient_phase = wrap01(time / gradient_period);
        let reflection_phase = wrap01(time / reflection_period);
        let warp_phase = wrap01(time / breathing_period * 0.7);

        let mut active: u32 = 0;
        for surface in ctx.surfaces.iter_mut() {
            if !surface.flags.idle_effects || !surface.is_visible() {
                Self::settle(surface, fade_alpha);
                continue;
            }

            let interaction = clamp(surface.interaction.intensity, 0.0, 1.0);
            let target = (1.0 - interaction) * scale;
            let ambience = clamp(surface.idle.ambience, 0.0, 1.0);
            let ambience = clamp(ambience + (target - ambience) * fade_alpha, 0.0, 1.0);
            surface.idle.ambience = ambience;
            if interaction > 0.01 {
                surface.idle.last_interaction_ms = now_ms;
            }

            if ambience < ACTIVE_THRESHOLD {
                surface.idle.breath = 0.0;
                surface.idle.gradient_shift = 0.0;
                surface.idle.reflection_shift = 0.0;
                surface.idle.warp = 0.0;
                surface.idle.idle = true;
                surface.visual.idle_breath = 0.0;
                surface.visual.idle_gradient = 0.0;
                surface.visual.idle_reflection = 0.0;
                continue;
            }

            let raw_offset = surface.idle.phase_offset;
            let offset = if raw_offset.is_finite() && raw_offset >= 0.0 && raw_offset < 1.0 {
                raw_offset
            } else {
                wrap01(hash_unit(surface.id.raw() ^ 0x1D1E_5EED) + self.global_phase)
            };

            let breath = clamp(
                (0.5 + 0.5 * sin(breath_phase * TAU + offset * TAU)) * ambience * intensity,
                0.0,
                1.0,
            );
            let gradient_shift = clamp(
                sin(gradient_phase * TAU + offset * TAU * 1.7) * ambience * ambient_motion,
                -1.0,
                1.0,
            );
            let reflection_shift = clamp(
                wrap01(sin(reflection_phase * TAU + offset * TAU * 2.3) * 0.5 + 0.5) * ambience,
                0.0,
                1.0,
            );
            let warp = clamp(
                (0.5 + 0.5 * sin(warp_phase * TAU + offset * TAU * 3.1))
                    * ambience
                    * ambient_motion,
                0.0,
                1.0,
            );

            surface.idle.breath = breath;
            surface.idle.gradient_shift = gradient_shift;
            surface.idle.reflection_shift = reflection_shift;
            surface.idle.warp = warp;
            surface.idle.idle = false;

            surface.visual.idle_breath = breath;
            surface.visual.idle_gradient = gradient_shift;
            surface.visual.idle_reflection = reflection_shift;

            // Bounded shading contributions only: geometry, content and hit
            // testing are untouched by ambient motion.
            surface.visual.sample.brightness =
                clamp(surface.visual.sample.brightness + breath * 0.03, -1.0, 1.0);
            surface.visual.reflection = clamp(
                (surface.visual.reflection + reflection_shift * 0.08).min(1.0),
                0.0,
                1.0,
            );
            surface.visual.sample.highlight = clamp(
                (surface.visual.sample.highlight + breath * 0.05).min(1.0),
                0.0,
                1.0,
            );

            active = active.saturating_add(1);
        }

        self.active_surfaces = active.min(u16::MAX as u32) as u16;
    }
}
