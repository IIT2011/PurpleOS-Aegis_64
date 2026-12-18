//! The engine context handed to each subengine during a frame.
//!
//! It exposes only the shared services a subengine is allowed to touch:
//! configuration (read-only), the material registry, the surface store, the
//! render list, shared cross-subengine frame state, the event queue and
//! diagnostics. Subengines never receive a handle to each other.

use super::config::GlassyConfig;
use super::diagnostics::Diagnostics;
use super::events::{EngineEvent, EventQueue};
use super::frame::SharedFrameState;
use super::material::{GlassMaterial, MaterialRegistry};
use super::render::{RenderCapabilities, RenderList};
use super::surface::{GlassSurface, SurfaceStore};
use super::types::{MaterialId, SurfaceId};

pub struct EngineContext<'a> {
    pub config: &'a GlassyConfig,
    pub capabilities: RenderCapabilities,
    pub materials: &'a mut MaterialRegistry,
    pub surfaces: &'a mut SurfaceStore,
    pub render: &'a mut RenderList,
    pub shared: &'a mut SharedFrameState,
    pub events: &'a mut EventQueue,
    pub diagnostics: &'a mut Diagnostics,
}

impl<'a> EngineContext<'a> {
    /// Emits an event (bounded; drops are counted by the queue).
    pub fn emit(&mut self, event: EngineEvent) {
        self.events.push(event);
    }

    pub fn material(&self, id: MaterialId) -> Option<&GlassMaterial> {
        self.materials.get(id)
    }

    /// Resolves a material for a surface, falling back to the registry's
    /// fallback material when the requested one is gone.
    pub fn material_or_fallback(&self, id: MaterialId) -> GlassMaterial {
        self.materials
            .get(id)
            .copied()
            .or_else(|| self.materials.get(self.materials.fallback()).copied())
            .unwrap_or_default()
    }

    pub fn surface(&self, id: SurfaceId) -> Option<&GlassSurface> {
        self.surfaces.get(id)
    }

    pub fn surface_mut(&mut self, id: SurfaceId) -> Option<&mut GlassSurface> {
        self.surfaces.get_mut(id)
    }

    pub fn surface_exists(&self, id: SurfaceId) -> bool {
        self.surfaces.contains(id)
    }
}
