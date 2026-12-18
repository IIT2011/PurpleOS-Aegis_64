//! Reflection subengine: soft environment reflections and drifting bands.
//!
//! Each surface gets a broad, soft reflection band whose phase is derived
//! from the surface identity plus the engine's slowly drifting phase, so
//! neighbouring surfaces are offset instead of pulsing in lockstep. The value
//! is capped by the configured band limit and never exceeds 1.
//!
//! Environment reflections need backdrop sampling. When the backend cannot
//! provide them the engine either keeps a faint static sheen
//! (`soft_fallback`) or writes nothing, and counts the fallback frame.

use crate::glassy::context::EngineContext;
use crate::glassy::frame::FrameContext;
use crate::glassy::math::{clamp, clamp01, finite_or, hash_unit, sin, wrap01, TAU};
use crate::glassy::render::RenderFeature;
use crate::glassy::{EngineError, Subengine, SubengineId, SubengineRequirements};

/// Soft environment reflections and drifting bands.
pub struct ReflectionEngine {
    /// Drift phase in `0..1`.
    phase: f32,
    /// Timestamp of the last processed frame, used to ignore duplicate ticks.
    last_time_ms: u64,
    /// Frames the backend could not provide reflections.
    fallbacks: u32,
}

impl ReflectionEngine {
    /// Creates a reflection engine at phase zero.
    pub fn new() -> Self {
        Self { phase: 0.0, last_time_ms: 0, fallbacks: 0 }
    }

    /// Current drift phase in `0..1`.
    pub fn phase(&self) -> f32 {
        self.phase
    }

    /// Number of frames reflections were unavailable.
    pub fn fallbacks(&self) -> u32 {
        self.fallbacks
    }
}

/// Faint static sheen kept when the backend cannot reflect.
fn fallback_value(base: f32, soft_fallback: bool) -> f32 {
    if soft_fallback {
        base * 0.2
    } else {
        0.0
    }
}

impl Subengine for ReflectionEngine {
    fn id(&self) -> SubengineId {
        SubengineId::Reflection
    }

    fn requirements(&self) -> SubengineRequirements {
        SubengineRequirements {
            surfaces: true,
            materials: false,
            render: false,
            shared_state: false,
            optional: false,
        }
    }

    fn init(&mut self, _ctx: &mut EngineContext<'_>) -> Result<(), EngineError> {
        self.phase = 0.0;
        self.last_time_ms = 0;
        self.fallbacks = 0;
        Ok(())
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        let reduced = frame.reduced_motion || frame.settings.reduced_motion;
        let dt = if frame.now_ms > self.last_time_ms {
            clamp(finite_or(frame.delta_secs, 0.0), 0.0, 0.25)
        } else {
            0.0
        };
        self.last_time_ms = frame.now_ms;

        let settings = ctx.config.reflection;
        let quality = ctx.config.quality.reflection.factor();

        if !settings.enabled {
            for surface in ctx.surfaces.iter_mut() {
                surface.visual.reflection = 0.0;
            }
            return;
        }

        // Reduced motion and background frames freeze the drift; the band
        // then stays at its current position instead of animating.
        let animate = !reduced && !frame.background;
        if animate {
            self.phase = wrap01(self.phase + dt * settings.drift_speed);
        }

        let intensity = clamp01(settings.intensity);
        let capability = frame.capabilities.resolve(RenderFeature::Reflections, intensity);
        if !capability.active {
            self.fallbacks = self.fallbacks.saturating_add(1);
        }

        let max_band = clamp01(settings.max_band).min(1.0);
        let time = finite_or(frame.time_secs, 0.0);

        for surface in ctx.surfaces.iter_mut() {
            if !surface.is_visible() {
                continue;
            }
            let base = clamp01(surface.visual.sample.reflection);
            if base <= 0.0 {
                surface.visual.reflection = 0.0;
                continue;
            }
            let value = if reduced {
                if capability.active {
                    // Static sheen: no band motion at all.
                    base * intensity * 0.4
                } else {
                    fallback_value(base, settings.soft_fallback)
                }
            } else if !capability.active {
                fallback_value(base, settings.soft_fallback)
            } else {
                let hash = hash_unit(surface.id.raw());
                let band = 0.5 + 0.5 * sin(self.phase * TAU + hash * TAU);
                let soft = band * band;
                let env = if animate {
                    0.75 + 0.25 * sin(time * 0.15 + self.phase)
                } else {
                    0.75
                };
                base * intensity * (0.35 + 0.65 * soft) * env * quality
            };
            surface.visual.reflection = clamp(value, 0.0, max_band);
        }
    }

    fn shutdown(&mut self, _ctx: &mut EngineContext<'_>) {
        self.phase = 0.0;
        self.last_time_ms = 0;
    }
}

impl Default for ReflectionEngine {
    fn default() -> Self {
        Self::new()
    }
}
