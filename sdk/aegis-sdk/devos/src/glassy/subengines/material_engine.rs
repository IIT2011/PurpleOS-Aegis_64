//! Material resolution subengine.
//!
//! Every surface owns a material target plus a transition that blends from the
//! previously resolved material. This subengine advances those transitions and
//! flattens the result - scaled by the active quality profile and adjusted for
//! accessibility - into [`SurfaceVisual::sample`](crate::glassy::surface::SurfaceVisual).
//! It is the only writer of the sample; the visual subengines that run after it
//! layer lighting, reflection and refraction on top through the other visual
//! fields.

use crate::glassy::context::EngineContext;
use crate::glassy::events::EngineEvent;
use crate::glassy::frame::FrameContext;
use crate::glassy::material::GlassMaterial;
use crate::glassy::math::{nearly_equal, clamp};
use crate::glassy::render::MaterialSample;
use crate::glassy::types::SurfaceId;
use crate::glassy::{EngineError, Subengine, SubengineId, SubengineRequirements};

/// Per-frame material resolver for every surface in the store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterialEngine {
    /// Transitions still in flight after the last frame.
    active: u16,
    /// Transitions completed since the engine was created.
    completed: u32,
    /// Set when the registry has no usable fallback material.
    degraded: bool,
    /// Reused surface-order snapshot so the update loop can read a parent's
    /// resolved material before mutating a child.
    order: alloc::vec::Vec<SurfaceId>,
}

impl MaterialEngine {
    /// Creates an idle resolver.
    pub const fn new() -> Self {
        Self { active: 0, completed: 0, degraded: false, order: alloc::vec::Vec::new() }
    }

    /// Number of material transitions still in flight after the last frame.
    pub fn active_count(&self) -> usize {
        self.active as usize
    }

    /// Total number of material transitions completed so far.
    pub fn completed_count(&self) -> u32 {
        self.completed
    }
}

impl Default for MaterialEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Subengine for MaterialEngine {
    fn id(&self) -> SubengineId {
        SubengineId::Material
    }

    fn requirements(&self) -> SubengineRequirements {
        SubengineRequirements {
            surfaces: true,
            materials: true,
            render: false,
            shared_state: false,
            optional: false,
        }
    }

    fn init(&mut self, ctx: &mut EngineContext<'_>) -> Result<(), EngineError> {
        let fallback = ctx.materials.fallback();
        if fallback.is_valid() && ctx.materials.get(fallback).is_some() {
            self.degraded = false;
        } else {
            // Keep running: surfaces still resolve through `unwrap_or_default`,
            // but the host should know the registry has no fallback.
            self.degraded = true;
            ctx.diagnostics
                .warn("material", "fallback material is not registered");
        }
        Ok(())
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        // Split the context into the services this subengine needs so the
        // surface loop can mutate surfaces while reading materials and pushing
        // events without any per-frame allocation.
        let config = ctx.config;
        let materials = &mut *ctx.materials;
        let surfaces = &mut *ctx.surfaces;
        let events = &mut *ctx.events;
        let diagnostics = &mut *ctx.diagnostics;

        if self.degraded {
            let fallback = materials.fallback();
            if fallback.is_valid() && materials.get(fallback).is_some() {
                self.degraded = false;
                diagnostics.info("material", "fallback material recovered");
            }
        }

        let quality = config.quality;
        let text_safe_limit = config.refraction.text_safe_limit;
        let text_safe_limit = clamp(text_safe_limit, 0.0, 1.0);
        let shadow_quality = quality.material.factor();
        let delta_ms = if frame.delta_ms.is_finite() {
            frame.delta_ms.max(0.0)
        } else {
            0.0
        };
        let reduced_motion = frame.reduced_motion;
        let high_contrast = frame.high_contrast;
        let reduced_transparency = frame.reduced_transparency;
        let background = frame.background || frame.settings.background;

        self.active = 0;

        // Snapshot the ids so each child can read its parent's resolved
        // material before the child itself is mutably borrowed. The buffer is
        // reused across frames.
        let mut order = core::mem::take(&mut self.order);
        order.clear();
        order.extend(surfaces.ids());

        for id in &order {
            let parent_resolved = surfaces
                .get(*id)
                .and_then(|surface| surface.parent)
                .and_then(|parent| surfaces.get(parent))
                .map(|parent| parent.transition.resolved);
            let Some(surface) = surfaces.get_mut(*id) else {
                continue;
            };
            let fallback = materials
                .get(materials.fallback())
                .copied()
                .unwrap_or_default();
            let target = materials
                .get(surface.material_target)
                .copied()
                .unwrap_or(fallback);

            if surface.transition.active {
                // A background frame keeps the transition frozen: no
                // interpolation, no events, just the already resolved value.
                if !background {
                    if !surface.transition.notified {
                        events.push(EngineEvent::MaterialTransitionStarted {
                            surface: surface.id,
                            from: surface.material,
                            to: surface.material_target,
                        });
                        surface.transition.notified = true;
                    }
                    // Reduced motion completes the transition immediately
                    // instead of animating it.
                    let step_ms = if reduced_motion {
                        surface.transition.duration_ms
                    } else {
                        delta_ms
                    };
                    if surface.transition.advance(step_ms, target) {
                        surface.material = surface.material_target;
                        self.completed = self.completed.saturating_add(1);
                        events.push(EngineEvent::MaterialTransitionCompleted {
                            surface: surface.id,
                            material: surface.material_target,
                        });
                    }
                }
                if surface.transition.active {
                    self.active = self.active.saturating_add(1);
                }
            } else {
                // Idle surfaces always show their target material.
                surface.transition.resolved = target;
                surface.transition.from = target;
                surface.transition.to = surface.material_target;
                surface.material = surface.material_target;
            }

            let mut resolved = surface.transition.resolved.quality_scaled(&quality);

            // A nested toolbar/control stays optically coherent with the
            // surface it lives in instead of inventing a contradictory look.
            if surface.flags.follows_parent_material {
                if let Some(parent) = parent_resolved {
                    resolved = GlassMaterial::lerp(resolved, parent, 0.35);
                }
            }

            if high_contrast {
                resolved.opacity = resolved.opacity.max(0.9);
                resolved.blur *= 0.2;
                resolved.refraction = 0.0;
                resolved.edge_thickness = resolved.edge_thickness.max(0.8);
                resolved.highlight *= 0.5;
            }

            if reduced_transparency {
                resolved.opacity = resolved.opacity.max(0.92);
                resolved.blur = 0.0;
                resolved.reflection *= 0.2;
            }

            if surface.kind.carries_text() {
                resolved.refraction = resolved.refraction.min(text_safe_limit);
                resolved.blur = resolved.blur.min(0.75);
                resolved.opacity = resolved.opacity.max(0.5);
            }

            resolved.validate();

            let sample = resolved.to_sample();
            if sample_changed(&surface.visual.sample, &sample) {
                surface.dirty = true;
            }
            surface.visual.sample = sample;
            surface.visual.opacity = 1.0;
            surface.visual.shadow = resolved.shadow.opacity * shadow_quality;
        }
        self.order = order;
    }
}

/// Compares two resolved samples field by field so a surface is only marked
/// dirty when the material visibly changed.
fn sample_changed(previous: &MaterialSample, next: &MaterialSample) -> bool {
    !nearly_equal(previous.opacity, next.opacity)
        || !nearly_equal(previous.blur, next.blur)
        || !nearly_equal(previous.refraction, next.refraction)
        || !nearly_equal(previous.curvature, next.curvature)
        || !nearly_equal(previous.highlight, next.highlight)
        || !nearly_equal(previous.reflection, next.reflection)
        || !nearly_equal(previous.specular, next.specular)
        || !nearly_equal(previous.saturation, next.saturation)
        || !nearly_equal(previous.brightness, next.brightness)
        || !nearly_equal(previous.edge, next.edge)
        || !nearly_equal(previous.fresnel, next.fresnel)
        || !nearly_equal(previous.shadow, next.shadow)
        || !nearly_equal(previous.tint.r, next.tint.r)
        || !nearly_equal(previous.tint.g, next.tint.g)
        || !nearly_equal(previous.tint.b, next.tint.b)
        || !nearly_equal(previous.tint.a, next.tint.a)
}
