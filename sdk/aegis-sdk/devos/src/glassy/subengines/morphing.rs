//! Morphing subengine.
//!
//! A morph is a controlled transformation between two complete UI shapes -
//! a pill becoming a panel, a dock icon becoming a window, a search field
//! expanding into a launcher - that keeps a stable [`MorphIdentity`] across
//! the change. Retargeting an identity never destroys the in-flight morph:
//! the new leg starts from the currently interpolated shape, so the element
//! keeps visual continuity no matter how often the application changes its
//! mind.
//!
//! Like transitions, morphs interpolate geometry, the four corner radii,
//! material, opacity and content layout together. Concurrency is bounded by
//! `morphing.max_active` and the hard [`MAX_MORPHS`] limit.

use crate::glassy::{
    config::QualityLevel,
    context::EngineContext,
    events::EngineEvent,
    frame::FrameContext,
    limits::{MAX_COORDINATE, MAX_MORPHS, MAX_SURFACE_DIMENSION},
    math::{clamp, clamp01, finite_or, lerp, Rect},
    surface::valid_geometry,
    types::{MaterialId, MorphId, MorphIdentity, SurfaceId},
    EngineError, Subengine, SubengineId, SubengineRequirements,
};
use alloc::vec::Vec;

/// Duration used until the configuration is available.
const DEFAULT_MORPH_MS: f32 = 260.0;
/// A retargeted morph never gets shorter than this, so the continuation
/// stays legible.
const MIN_RETARGET_MS: f32 = 80.0;

/// Complete visual state of a morphing shape.
///
/// One shape carries everything the glass renderer needs for the surface:
/// geometry, four independent corner radii, material, opacity and the content
/// layout that scales and insets with the shape.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MorphShape {
    pub geometry: Rect,
    /// Corner radii in order top-left, top-right, bottom-right, bottom-left.
    pub corner_radii: [f32; 4],
    pub material: MaterialId,
    pub opacity: f32,
    pub content_scale: f32,
    pub content_inset: f32,
}

impl MorphShape {
    /// Interpolates every field between two shapes.
    ///
    /// `t` is clamped to the unit interval. The material is a discrete handle,
    /// so it switches at the midpoint; the actual optical blend is performed
    /// by the surface's material transition, which is retargeted once when
    /// the morph starts.
    pub fn lerp(from: Self, to: Self, t: f32) -> Self {
        let t = clamp01(t);
        Self {
            geometry: from.geometry.lerp(to.geometry, t),
            corner_radii: [
                lerp(from.corner_radii[0], to.corner_radii[0], t),
                lerp(from.corner_radii[1], to.corner_radii[1], t),
                lerp(from.corner_radii[2], to.corner_radii[2], t),
                lerp(from.corner_radii[3], to.corner_radii[3], t),
            ],
            material: if t < 0.5 { from.material } else { to.material },
            opacity: lerp(from.opacity, to.opacity, t),
            content_scale: lerp(from.content_scale, to.content_scale, t),
            content_inset: lerp(from.content_inset, to.content_inset, t),
        }
    }

    /// Clamps every field into its valid range. Non-finite values fall back
    /// to neutral values and geometry stays inside the engine's hard bounds.
    pub fn sanitized(mut self) -> Self {
        self.geometry.x =
            clamp(finite_or(self.geometry.x, 0.0), -MAX_COORDINATE, MAX_COORDINATE);
        self.geometry.y =
            clamp(finite_or(self.geometry.y, 0.0), -MAX_COORDINATE, MAX_COORDINATE);
        self.geometry.w = clamp(finite_or(self.geometry.w, 0.0), 0.0, MAX_SURFACE_DIMENSION);
        self.geometry.h = clamp(finite_or(self.geometry.h, 0.0), 0.0, MAX_SURFACE_DIMENSION);
        let max_radius = MAX_SURFACE_DIMENSION * 0.5;
        for radius in &mut self.corner_radii {
            *radius = clamp(finite_or(*radius, 0.0), 0.0, max_radius);
        }
        self.opacity = clamp01(finite_or(self.opacity, 0.0));
        self.content_scale = clamp(finite_or(self.content_scale, 1.0), 0.0, 4.0);
        self.content_inset =
            clamp(finite_or(self.content_inset, 0.0), 0.0, MAX_SURFACE_DIMENSION);
        self
    }
}

/// Lifecycle of one morph.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum MorphStatus {
    /// Created but not applied yet; the material change still has to be
    /// requested and the start event emitted.
    #[default]
    Pending,
    /// Being applied to the surface every frame.
    Running,
    /// Reached the target; removed from the active list this frame.
    Completed,
    /// Cancelled or lost its surface; removed without an event.
    Cancelled,
}

impl MorphStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Whether the morph still owns the surface.
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Pending | Self::Running)
    }
}

/// One morph pair in flight.
#[derive(Clone, Debug)]
pub struct Morph {
    id: MorphId,
    identity: MorphIdentity,
    surface: SurfaceId,
    from: MorphShape,
    to: MorphShape,
    elapsed_ms: f32,
    duration_ms: f32,
    /// The duration was already fixed (by configuration or a retarget), so
    /// the first update must not replace it.
    duration_set: bool,
    state: MorphStatus,
    /// The surface's material transition has been pointed at `to.material`.
    material_requested: bool,
}

impl Morph {
    pub fn id(&self) -> MorphId {
        self.id
    }

    pub fn identity(&self) -> MorphIdentity {
        self.identity
    }

    pub fn surface(&self) -> SurfaceId {
        self.surface
    }

    pub fn from(&self) -> MorphShape {
        self.from
    }

    pub fn to(&self) -> MorphShape {
        self.to
    }

    pub fn elapsed_ms(&self) -> f32 {
        self.elapsed_ms
    }

    pub fn duration_ms(&self) -> f32 {
        self.duration_ms
    }

    pub fn state(&self) -> MorphStatus {
        self.state
    }

    /// Normalized progress in `0..=1`.
    pub fn progress(&self) -> f32 {
        if self.duration_ms <= 0.0 {
            1.0
        } else {
            clamp01(self.elapsed_ms / self.duration_ms)
        }
    }

    /// Current interpolated shape.
    pub fn current(&self) -> MorphShape {
        MorphShape::lerp(self.from, self.to, self.progress()).sanitized()
    }

    pub fn is_finished(&self) -> bool {
        matches!(self.state, MorphStatus::Completed | MorphStatus::Cancelled)
    }
}

/// Drives all shape morphs of the desktop.
#[derive(Clone, Debug)]
pub struct MorphingEngine {
    active: Vec<Morph>,
    next_id: u32,
    completed: u32,
    max_active: usize,
}

impl MorphingEngine {
    pub fn new() -> Self {
        Self {
            active: Vec::new(),
            next_id: 1,
            completed: 0,
            max_active: MAX_MORPHS,
        }
    }

    /// Morphs completed since the engine was created.
    pub fn completed(&self) -> u32 {
        self.completed
    }

    /// Current concurrency bound (configuration lowered by the hard limit).
    pub fn max_active(&self) -> usize {
        self.max_active
    }

    /// Morphs currently in flight, oldest first.
    pub fn active(&self) -> &[Morph] {
        &self.active
    }

    /// Starts (or retargets) a morph for a stable identity.
    ///
    /// When `identity` already owns an active morph, that morph is kept and
    /// retargeted: it starts from its current interpolated shape, targets the
    /// new shape and gets the remaining duration (at least 80 ms). This is
    /// what preserves visual continuity across rapid state changes.
    ///
    /// Returns the morph id, or `None` when the surface is invalid or the
    /// concurrency bound is reached.
    pub fn begin(
        &mut self,
        identity: MorphIdentity,
        surface: SurfaceId,
        from: MorphShape,
        to: MorphShape,
    ) -> Option<MorphId> {
        if !surface.is_valid() {
            return None;
        }
        let from = from.sanitized();
        let to = to.sanitized();
        if let Some(existing) = self
            .active
            .iter_mut()
            .find(|m| m.identity == identity && m.state.is_active())
        {
            let remaining = (existing.duration_ms - existing.elapsed_ms).max(0.0);
            let current = existing.current();
            let material_changed = existing.to.material != to.material;
            existing.from = current;
            existing.to = to;
            existing.elapsed_ms = 0.0;
            existing.duration_ms = remaining.max(MIN_RETARGET_MS);
            existing.duration_set = true;
            if material_changed {
                existing.material_requested = false;
            }
            // A pending morph stays pending: the first update still emits its
            // start event exactly once. A running one keeps running.
            return Some(existing.id);
        }
        if self.active.len() >= self.max_active {
            return None;
        }
        // Probe for a free id: among active.len() + 1 consecutive candidates
        // at least one is unused, even after the counter wraps.
        let mut raw = self.next_id.max(1);
        let mut attempts = 0usize;
        while self.active.iter().any(|morph| morph.id.0 == raw)
            && attempts <= self.active.len()
        {
            raw = raw.wrapping_add(1).max(1);
            attempts += 1;
        }
        self.next_id = raw.wrapping_add(1).max(1);
        let id = MorphId(raw);
        self.active.push(Morph {
            id,
            identity,
            surface,
            from,
            to,
            elapsed_ms: 0.0,
            duration_ms: DEFAULT_MORPH_MS,
            duration_set: false,
            state: MorphStatus::Pending,
            material_requested: false,
        });
        Some(id)
    }

    /// Plays a morph backwards, starting from its current shape.
    pub fn reverse(&mut self, id: MorphId) -> bool {
        let Some(morph) = self.active.iter_mut().find(|m| m.id == id && m.state.is_active())
        else {
            return false;
        };
        let remaining = (morph.duration_ms - morph.elapsed_ms).max(0.0);
        let current = morph.current();
        let target = morph.from;
        let material_changed = morph.to.material != target.material;
        morph.from = current;
        morph.to = target;
        morph.elapsed_ms = 0.0;
        morph.duration_ms = remaining.max(MIN_RETARGET_MS);
        morph.duration_set = true;
        if material_changed {
            morph.material_requested = false;
        }
        // Like a retarget, a reversal of a pending morph keeps it pending so
        // its start is still announced once.
        true
    }

    /// Drops a morph. Returns false when the id is not active.
    pub fn cancel(&mut self, id: MorphId) -> bool {
        match self.active.iter().position(|m| m.id == id) {
            Some(index) => {
                self.active.remove(index);
                true
            }
            None => false,
        }
    }

    /// Progress of a morph in `0..=1`, if it is active.
    pub fn progress(&self, id: MorphId) -> Option<f32> {
        self.active.iter().find(|m| m.id == id).map(Morph::progress)
    }

    /// Number of morphs in flight.
    pub fn active_count(&self) -> usize {
        self.active.len()
    }
}

impl Default for MorphingEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Subengine for MorphingEngine {
    fn id(&self) -> SubengineId {
        SubengineId::Morphing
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

    fn init(&mut self, ctx: &mut EngineContext<'_>) -> Result<(), EngineError> {
        self.max_active = ctx.config.morphing.max_active.min(MAX_MORPHS);
        Ok(())
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        let settings = ctx.config.morphing;
        let limit = settings.max_active.min(MAX_MORPHS);
        self.max_active = limit;

        let reduced = frame.reduced_motion || frame.settings.reduced_motion;
        let background = frame.background || frame.settings.background;
        let enabled = settings.enabled && ctx.config.enabled;
        let motion = if reduced {
            0.0
        } else {
            clamp(frame.settings.motion_scale, 0.0, 2.0)
        };
        let instant = !enabled
            || reduced
            || background
            || motion <= 0.0
            || ctx.config.quality.animation == QualityLevel::Off;
        let dt = if frame.delta_ms.is_finite() { frame.delta_ms.max(0.0) } else { 0.0 };
        // Configuration may shrink the bound below the number already in
        // flight; the oldest excess morphs finish immediately.
        let overflow = self.active.len().saturating_sub(limit);

        let mut finished = [MorphId::INVALID; MAX_MORPHS];
        let mut finished_count = 0usize;

        for (index, morph) in self.active.iter_mut().enumerate() {
            let id = morph.id;
            if !ctx.surfaces.contains(morph.surface) {
                morph.state = MorphStatus::Cancelled;
                continue;
            }
            if morph.state == MorphStatus::Pending {
                // A freshly created morph adopts the configured duration on
                // its first frame; a retargeted one keeps the duration it
                // computed from the remaining time.
                if !morph.duration_set {
                    morph.duration_ms = clamp(settings.duration_ms, 0.0, 2000.0);
                    morph.duration_set = true;
                }
                morph.state = MorphStatus::Running;
                ctx.events.push(EngineEvent::MorphStarted(id));
            }

            let force = instant || index < overflow;
            if force {
                morph.elapsed_ms = morph.duration_ms;
            } else if morph.duration_ms > 0.0 {
                let advanced = morph.elapsed_ms + dt / motion;
                morph.elapsed_ms = clamp(advanced, 0.0, morph.duration_ms);
            }

            let progress = morph.progress();
            let shape = MorphShape::lerp(morph.from, morph.to, progress).sanitized();
            let material_ms = if force {
                0.0
            } else {
                (morph.duration_ms - morph.elapsed_ms).max(0.0) * motion
            };

            let Some(surface) = ctx.surfaces.get_mut(morph.surface) else {
                morph.state = MorphStatus::Cancelled;
                continue;
            };

            if !morph.material_requested {
                if morph.to.material.is_valid() {
                    surface.request_material(morph.to.material, material_ms);
                }
                morph.material_requested = true;
            }

            // Geometry is validated with the surface store's own rules; an
            // invalid sample keeps the previous valid rectangle.
            if valid_geometry(shape.geometry) {
                let _ = surface.set_geometry(shape.geometry);
            }
            let max_radius = surface.geometry.w.min(surface.geometry.h).max(0.0) * 0.5;
            for (slot, value) in
                surface.corner_radii.iter_mut().zip(shape.corner_radii.iter().copied())
            {
                *slot = clamp(value, 0.0, max_radius);
            }
            surface.opacity = clamp01(shape.opacity);
            surface.content_opacity = clamp01(shape.opacity);
            surface.visual.content_scale = clamp(shape.content_scale, 0.0, 4.0);
            surface.visual.content_inset = clamp(shape.content_inset, 0.0, 1024.0);
            surface.dirty = true;

            if progress >= 1.0 {
                morph.state = MorphStatus::Completed;
                if finished_count < finished.len() {
                    finished[finished_count] = id;
                    finished_count += 1;
                }
            }
        }

        self.active.retain(|morph| !morph.is_finished());
        for id in &finished[..finished_count] {
            ctx.events.push(EngineEvent::MorphCompleted(*id));
            self.completed = self.completed.saturating_add(1);
        }
    }

    fn shutdown(&mut self, _ctx: &mut EngineContext<'_>) {
        self.active.clear();
        self.next_id = 1;
        self.completed = 0;
        self.max_active = MAX_MORPHS;
    }
}
