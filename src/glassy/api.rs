//! Public developer API for Glassy Engine.
//!
//! Applications and system UI code use this facade instead of assembling
//! engine internals. The pattern mirrors the rest of Purple OS: a small
//! builder produces a validated description, and the engine owns the
//! resources.
//!
//! ```ignore
//! let mut api = engine.api();
//! let surface = api.spawn(
//!     GlassBuilder::new(GlassMaterial::violet_glass())
//!         .kind(SurfaceKind::Panel)
//!         .geometry(Rect::new(40.0, 40.0, 320.0, 180.0))
//!         .enable_idle_effects()
//!         .enable_pointer_response()
//!         .build(),
//! )?;
//! api.set_material_preset(surface, MaterialPreset::Crystal, 240.0);
//! ```

use super::config::GlassyConfig;
use super::material::{GlassMaterial, MaterialPreset};
use super::math::{Easing, Rect};
use super::render::{FallbackLevel, RenderCapabilities};
use super::subengines::dock::DockEngine;
use super::subengines::motion::{AnimatedValue, MotionProperty};
use super::subengines::spring::SpringSettings;
use super::surface::{GlassSurface, SurfaceKind};
use super::types::{AnimationId, MaterialId, SurfaceId};
use super::{EngineError, FrameSummary, GlassyEngine};

/// Validated description of a surface to create.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SurfaceSpec {
    pub kind: SurfaceKind,
    pub geometry: Rect,
    pub material: GlassMaterial,
    pub radius: Option<f32>,
    pub idle_effects: bool,
    pub pointer_response: bool,
    pub focus_feedback: bool,
}

impl SurfaceSpec {
    pub fn new(material: GlassMaterial) -> Self {
        Self {
            kind: SurfaceKind::Window,
            geometry: Rect::new(0.0, 0.0, 320.0, 200.0),
            material,
            radius: None,
            idle_effects: false,
            pointer_response: true,
            focus_feedback: true,
        }
    }

    pub fn sanitized(mut self) -> Self {
        self.material.validate();
        if !super::surface::valid_geometry(self.geometry) {
            self.geometry = Rect::new(0.0, 0.0, 32.0, 32.0);
        }
        if let Some(radius) = self.radius {
            let max = self.geometry.w.min(self.geometry.h) * 0.5;
            self.radius = Some(radius.clamp(0.0, max.max(0.0)));
        }
        self
    }
}

/// Ergonomic surface builder.
#[derive(Copy, Clone, Debug)]
pub struct GlassBuilder {
    spec: SurfaceSpec,
}

impl GlassBuilder {
    pub fn new(material: GlassMaterial) -> Self {
        Self { spec: SurfaceSpec::new(material) }
    }

    /// Starts from the signature amethyst material.
    pub fn violet() -> Self {
        Self::new(GlassMaterial::violet_glass())
    }

    pub fn kind(mut self, kind: SurfaceKind) -> Self {
        self.spec.kind = kind;
        self
    }

    pub fn geometry(mut self, geometry: Rect) -> Self {
        self.spec.geometry = geometry;
        self
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.spec.radius = Some(radius);
        self
    }

    pub fn enable_idle_effects(mut self) -> Self {
        self.spec.idle_effects = true;
        self
    }

    pub fn enable_pointer_response(mut self) -> Self {
        self.spec.pointer_response = true;
        self
    }

    pub fn enable_focus_feedback(mut self) -> Self {
        self.spec.focus_feedback = true;
        self
    }

    pub fn disable_pointer_response(mut self) -> Self {
        self.spec.pointer_response = false;
        self
    }

    pub fn disable_focus_feedback(mut self) -> Self {
        self.spec.focus_feedback = false;
        self
    }

    pub fn build(self) -> SurfaceSpec {
        self.spec.sanitized()
    }
}

/// Facade bound to one engine instance for one call sequence.
pub struct GlassyApi<'a> {
    engine: &'a mut GlassyEngine,
}

impl<'a> GlassyApi<'a> {
    pub fn new(engine: &'a mut GlassyEngine) -> Self {
        Self { engine }
    }

    pub fn config(&self) -> &GlassyConfig {
        self.engine.config()
    }

    pub fn capabilities(&self) -> RenderCapabilities {
        self.engine.capabilities()
    }

    pub fn fallback(&self) -> FallbackLevel {
        self.engine.capabilities().fallback_level()
    }

    /// Resolves a built-in preset to its stable material handle.
    pub fn preset(&self, preset: MaterialPreset) -> MaterialId {
        self.engine.materials().preset(preset)
    }

    /// Creates a surface from a validated spec.
    pub fn spawn(&mut self, spec: SurfaceSpec) -> Result<SurfaceId, EngineError> {
        let spec = spec.sanitized();
        let material = self
            .engine
            .materials_mut()
            .find_or_register(spec.material)
            .map_err(|_| EngineError::ResourceExhausted)?;
        let id = self
            .engine
            .create_surface(spec.kind, spec.geometry, material)
            .map_err(EngineError::from)?;
        if let Some(surface) = self.engine.surface_mut(id) {
            if let Some(radius) = spec.radius {
                surface.set_radius(radius);
            }
            surface.enable_idle_effects(spec.idle_effects);
            surface.enable_pointer_response(spec.pointer_response);
            surface.enable_focus_feedback(spec.focus_feedback);
        }
        Ok(id)
    }

    /// Destroys a surface and its descendants. Returns true when it existed.
    pub fn despawn(&mut self, surface: SurfaceId) -> bool {
        self.engine.destroy_surface(surface).is_ok()
    }

    pub fn surface(&self, surface: SurfaceId) -> Option<&GlassSurface> {
        self.engine.surface(surface)
    }

    /// Requests an animated material change.
    pub fn set_material(
        &mut self,
        surface: SurfaceId,
        material: MaterialId,
        duration_ms: f32,
    ) -> bool {
        self.engine.set_surface_material(surface, material, duration_ms).is_ok()
    }

    pub fn set_material_preset(
        &mut self,
        surface: SurfaceId,
        preset: MaterialPreset,
        duration_ms: f32,
    ) -> bool {
        let material = self.preset(preset);
        self.set_material(surface, material, duration_ms)
    }

    pub fn enable_idle_effects(&mut self, surface: SurfaceId, enabled: bool) -> bool {
        match self.engine.surface_mut(surface) {
            Some(value) => {
                value.enable_idle_effects(enabled);
                true
            }
            None => false,
        }
    }

    pub fn enable_pointer_response(&mut self, surface: SurfaceId, enabled: bool) -> bool {
        match self.engine.surface_mut(surface) {
            Some(value) => {
                value.enable_pointer_response(enabled);
                true
            }
            None => false,
        }
    }

    pub fn enable_focus_feedback(&mut self, surface: SurfaceId, enabled: bool) -> bool {
        match self.engine.surface_mut(surface) {
            Some(value) => {
                value.enable_focus_feedback(enabled);
                true
            }
            None => false,
        }
    }

    /// Starts an eased animation on a surface property.
    pub fn animate(
        &mut self,
        surface: SurfaceId,
        property: MotionProperty,
        from: AnimatedValue,
        to: AnimatedValue,
        duration_ms: f32,
        easing: Easing,
    ) -> Option<AnimationId> {
        self.engine
            .motion_mut()
            .start(Some(surface), property, from, to, duration_ms, easing)
    }

    /// Starts a spring-driven animation on a surface property.
    pub fn animate_spring(
        &mut self,
        surface: SurfaceId,
        property: MotionProperty,
        from: AnimatedValue,
        to: AnimatedValue,
        settings: SpringSettings,
    ) -> Option<AnimationId> {
        self.engine
            .motion_mut()
            .start_spring(Some(surface), property, from, to, settings)
    }

    pub fn cancel_animation(&mut self, id: AnimationId) -> bool {
        self.engine.motion_mut().cancel(id)
    }

    pub fn dock(&mut self) -> &mut DockEngine {
        self.engine.dock_mut()
    }

    /// Summary of the most recently completed frame.
    pub fn last_frame(&self) -> Option<FrameSummary> {
        if self.engine.frame_index() == 0 {
            None
        } else {
            Some(self.engine.last_summary())
        }
    }
}

impl GlassyEngine {
    /// Opens the developer-facing facade.
    pub fn api(&mut self) -> GlassyApi<'_> {
        GlassyApi::new(self)
    }
}
