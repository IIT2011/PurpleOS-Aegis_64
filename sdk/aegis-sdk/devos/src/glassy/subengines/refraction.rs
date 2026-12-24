//! Refraction subengine: optical distortion through curved transparent glass.
//!
//! Refraction bends the backdrop toward the rim of a surface. The field is
//! radial: the pointer offset from the surface center is normalized to the
//! surface extents, an edge term driven by the material curvature shapes it,
//! and the result is capped by the configured maximum displacement. Surfaces
//! that carry text get a tighter cap so glyphs stay readable.
//!
//! Distortion needs a shader-capable backend. When the backend cannot distort,
//! this engine writes no offset at all and leaves the material's blur in place
//! (blur is the documented fallback), counting the fallback frame instead of
//! reporting the effect as active.

use crate::glassy::context::EngineContext;
use crate::glassy::frame::FrameContext;
use crate::glassy::math::{
    clamp, clamp01, cos, finite_or, hash_unit, powf, sin, smoothing_alpha, wrap01, Vec2, TAU,
};
use crate::glassy::render::RenderFeature;
use crate::glassy::{EngineError, Subengine, SubengineId, SubengineRequirements};

/// Smallest surface half-extent that still produces a normalized offset.
const MIN_HALF_EXTENT: f32 = 1.0e-4;

/// Fraction of the displacement a nested surface inherits from its context.
const NESTED_STRENGTH: f32 = 0.6;

/// Simulates optical distortion through curved transparent glass.
pub struct RefractionEngine {
    /// Smoothed pointer position in surface coordinates.
    last_pointer: Vec2,
    /// Phase of the subtle refraction drift, in radians.
    animated_phase: f32,
    /// Consecutive frames the backend could not provide distortion.
    fallback_frames: u32,
    /// True once [`Subengine::init`] has run.
    initialized: bool,
}

impl RefractionEngine {
    /// Creates an uninitialized refraction engine.
    pub fn new() -> Self {
        Self {
            last_pointer: Vec2::ZERO,
            animated_phase: 0.0,
            fallback_frames: 0,
            initialized: false,
        }
    }

    /// Number of consecutive frames distortion was unavailable. Zero when
    /// the last processed frame ran with distortion active.
    pub fn fallback_frames(&self) -> u32 {
        self.fallback_frames
    }

    /// Whether distortion was active on the last processed frame. This is
    /// never true while the backend is falling back.
    pub fn is_distortion_active(&self) -> bool {
        self.initialized && self.fallback_frames == 0
    }

    /// Clears every surface's refraction offset.
    fn zero_offsets(ctx: &mut EngineContext<'_>) {
        for surface in ctx.surfaces.iter_mut() {
            surface.visual.refraction_offset = Vec2::ZERO;
        }
    }
}

impl Subengine for RefractionEngine {
    fn id(&self) -> SubengineId {
        SubengineId::Refraction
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
        self.last_pointer = Vec2::ZERO;
        self.animated_phase = 0.0;
        self.fallback_frames = 0;
        self.initialized = true;
        Ok(())
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        let reduced = frame.reduced_motion || frame.settings.reduced_motion;
        let scale = clamp(finite_or(frame.settings.refraction_scale, 0.0), 0.0, 1.0);
        let settings = ctx.config.refraction;
        let quality = ctx.config.quality.refraction.factor();
        let reduced_refraction = ctx.config.accessibility.reduced_refraction.unwrap_or(false);

        // Disabled, fully reduced, opted out, or hidden: no offset survives.
        if !settings.enabled
            || reduced_refraction
            || (reduced && scale == 0.0)
            || frame.background
        {
            Self::zero_offsets(ctx);
            return;
        }

        let dt = clamp(finite_or(frame.delta_secs, 0.0), 0.0, 0.25);
        let pointer = Vec2::new(
            finite_or(frame.pointer_input.position.x, 0.0),
            finite_or(frame.pointer_input.position.y, 0.0),
        );
        if dt <= 0.0 || !self.initialized {
            self.last_pointer = pointer;
        } else {
            // Refraction follows the pointer, so it reuses the pointer
            // subengine's smoothing rate from the configuration.
            let alpha = smoothing_alpha(ctx.config.pointer.smoothing, dt);
            self.last_pointer = self.last_pointer.lerp(pointer, alpha);
        }
        self.last_pointer = Vec2::new(
            finite_or(self.last_pointer.x, 0.0),
            finite_or(self.last_pointer.y, 0.0),
        );

        if !reduced && settings.animate {
            self.animated_phase = wrap01((self.animated_phase + dt) / TAU) * TAU;
        }

        let desired = clamp01(settings.strength * scale * quality);
        let capability = frame.capabilities.resolve(RenderFeature::Distortion, desired);
        if !capability.active {
            // No distortion: keep the material's blur untouched and record
            // the fallback instead of pretending the effect is active.
            Self::zero_offsets(ctx);
            self.fallback_frames = self.fallback_frames.saturating_add(1);
            return;
        }
        self.fallback_frames = 0;

        if desired <= 0.0 || settings.max_displacement <= 0.0 {
            Self::zero_offsets(ctx);
            return;
        }

        let max_displacement = settings.max_displacement;
        let text_limit = clamp01(settings.text_safe_limit) * max_displacement;
        let alpha = if dt > 0.0 {
            smoothing_alpha(ctx.config.pointer.smoothing, dt)
        } else {
            1.0
        };
        let animate = settings.animate && !reduced;
        let phase = self.animated_phase;

        for surface in ctx.surfaces.iter_mut() {
            if !surface.is_visible() {
                continue;
            }
            let material_refraction = clamp01(surface.visual.sample.refraction);
            if material_refraction <= 0.0 {
                surface.visual.refraction_offset = Vec2::ZERO;
                continue;
            }
            let geometry = surface.geometry;
            let half = geometry.size() * 0.5;
            let delta = self.last_pointer - geometry.center();
            let n = Vec2::new(
                if half.x > MIN_HALF_EXTENT {
                    clamp(delta.x / half.x, -1.0, 1.0)
                } else {
                    0.0
                },
                if half.y > MIN_HALF_EXTENT {
                    clamp(delta.y / half.y, -1.0, 1.0)
                } else {
                    0.0
                },
            );
            let curvature = clamp01(surface.visual.sample.curvature);
            let edge = powf(n.abs().x.max(n.abs().y), 1.0 + curvature * 2.0);
            let radial = n.normalize_or_zero() * edge;
            let mut strength =
                clamp01(material_refraction * settings.strength * scale * quality);
            if surface.parent.is_some() {
                strength *= NESTED_STRENGTH;
            }
            let mut displacement = radial * (max_displacement * strength);
            displacement = displacement.clamp_length(max_displacement);
            if surface.kind.carries_text() {
                displacement = displacement.clamp_length(text_limit);
            }
            if animate {
                let offset = hash_unit(surface.id.raw()) * TAU;
                let drift =
                    Vec2::new(sin(phase + offset), cos(phase * 0.7 + offset)) * 0.5;
                displacement += drift;
                displacement = displacement.clamp_length(max_displacement);
                if surface.kind.carries_text() {
                    displacement = displacement.clamp_length(text_limit);
                }
            }
            let current = Vec2::new(
                finite_or(surface.visual.refraction_offset.x, 0.0),
                finite_or(surface.visual.refraction_offset.y, 0.0),
            );
            surface.visual.refraction_offset = current.lerp(displacement, alpha);
        }
    }

    fn shutdown(&mut self, _ctx: &mut EngineContext<'_>) {
        self.last_pointer = Vec2::ZERO;
        self.animated_phase = 0.0;
        self.fallback_frames = 0;
        self.initialized = false;
    }
}

impl Default for RefractionEngine {
    fn default() -> Self {
        Self::new()
    }
}
