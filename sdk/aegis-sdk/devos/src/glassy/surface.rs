//! Glass surfaces: the reusable visual objects applications attach to
//! windows, panels, toolbars, dock backgrounds, menus, dialogs, notification
//! cards, controls and overlays.
//!
//! A surface owns identity, geometry, material attachment, interaction and
//! focus state, animation state and parent/child relationships. The store
//! enforces ownership rules (no cycles, bounded depth, bounded count,
//! validated geometry) so a bad application request can never corrupt the
//! compositor's scene.

use super::limits::{MAX_SURFACE_DEPTH, MAX_SURFACE_DIMENSION, MAX_COORDINATE};
use super::material::GlassMaterial;
use super::math::{clamp, Rect, Vec2};
use super::render::MaterialSample;
use super::types::{MaterialId, SurfaceId};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// What a surface represents. The kind drives sensible defaults and the
/// accessibility policy for text-bearing surfaces.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum SurfaceKind {
    Desktop,
    #[default]
    Window,
    Panel,
    Toolbar,
    Dock,
    Menu,
    Dialog,
    Notification,
    Control,
    Overlay,
}

impl SurfaceKind {
    pub const ALL: [Self; 10] = [
        Self::Desktop,
        Self::Window,
        Self::Panel,
        Self::Toolbar,
        Self::Dock,
        Self::Menu,
        Self::Dialog,
        Self::Notification,
        Self::Control,
        Self::Overlay,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Window => "window",
            Self::Panel => "panel",
            Self::Toolbar => "toolbar",
            Self::Dock => "dock",
            Self::Menu => "menu",
            Self::Dialog => "dialog",
            Self::Notification => "notification",
            Self::Control => "control",
            Self::Overlay => "overlay",
        }
    }

    pub const fn default_radius(self) -> f32 {
        match self {
            Self::Desktop => 0.0,
            Self::Window => 10.0,
            Self::Panel => 14.0,
            Self::Toolbar => 8.0,
            Self::Dock => 18.0,
            Self::Menu => 12.0,
            Self::Dialog => 14.0,
            Self::Notification => 12.0,
            Self::Control => 8.0,
            Self::Overlay => 16.0,
        }
    }

    /// Surfaces whose contents are text: refraction is capped so glyphs stay
    /// readable.
    pub const fn carries_text(self) -> bool {
        matches!(
            self,
            Self::Window
                | Self::Panel
                | Self::Toolbar
                | Self::Menu
                | Self::Dialog
                | Self::Notification
                | Self::Control
                | Self::Overlay
        )
    }

    /// Whether a surface of this kind may sample the backdrop by default.
    pub const fn samples_backdrop(self) -> bool {
        !matches!(self, Self::Desktop)
    }

    /// Whether idle ambience is appropriate by default.
    pub const fn idles_by_default(self) -> bool {
        matches!(
            self,
            Self::Window | Self::Panel | Self::Toolbar | Self::Dock | Self::Overlay
        )
    }

    /// Whether the pointer should light the surface by default.
    pub const fn responds_to_pointer(self) -> bool {
        !matches!(self, Self::Desktop)
    }

    /// Whether focus feedback applies by default.
    pub const fn receives_focus(self) -> bool {
        matches!(self, Self::Window | Self::Panel | Self::Dialog | Self::Menu | Self::Control)
    }
}

/// Behavioral switches for a surface.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SurfaceFlags {
    pub visible: bool,
    pub interactive: bool,
    pub idle_effects: bool,
    pub pointer_response: bool,
    pub focus_feedback: bool,
    pub decorative: bool,
    pub clip_children: bool,
    pub follows_parent_material: bool,
}

impl SurfaceFlags {
    pub const fn for_kind(kind: SurfaceKind) -> Self {
        Self {
            visible: true,
            interactive: kind.responds_to_pointer(),
            idle_effects: kind.idles_by_default(),
            pointer_response: kind.responds_to_pointer(),
            focus_feedback: kind.receives_focus(),
            decorative: matches!(kind, SurfaceKind::Desktop),
            clip_children: true,
            follows_parent_material: matches!(
                kind,
                SurfaceKind::Toolbar | SurfaceKind::Control | SurfaceKind::Notification
            ),
        }
    }
}

impl Default for SurfaceFlags {
    fn default() -> Self {
        Self::for_kind(SurfaceKind::Window)
    }
}

/// Pointer relationship with one surface.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct InteractionState {
    pub hovered: bool,
    pub pressed: bool,
    /// Smoothed proximity in `0..=1` (1 = pointer inside).
    pub proximity: f32,
    /// Smoothed interaction intensity in `0..=1`.
    pub intensity: f32,
    /// Pointer offset from the surface center, normalized to `-1..=1`.
    pub pointer_offset: Vec2,
    pub pressed_button: u8,
}

/// Focus relationship with one surface.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SurfaceFocusState {
    pub focused: bool,
    /// Smoothed emphasis in `0..=1`.
    pub progress: f32,
    /// Width of the non-color focus indicator in pixels.
    pub indicator: f32,
}

impl SurfaceFocusState {
    pub const fn new() -> Self {
        Self { focused: false, progress: 0.0, indicator: 1.0 }
    }
}

impl Default for SurfaceFocusState {
    fn default() -> Self {
        Self::new()
    }
}

/// A material change in flight. The starting material is snapshotted so a
/// retarget mid-transition continues from the currently visible blend instead
/// of jumping back to the original material.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MaterialTransitionState {
    pub active: bool,
    pub from: GlassMaterial,
    pub to: MaterialId,
    pub elapsed_ms: f32,
    pub duration_ms: f32,
    /// Last resolved material, kept for the renderer and for retargeting.
    pub resolved: GlassMaterial,
    /// Whether the start event for this transition has been emitted.
    pub notified: bool,
}

impl MaterialTransitionState {
    pub fn settled(material: GlassMaterial, id: MaterialId) -> Self {
        Self {
            active: false,
            from: material,
            to: id,
            elapsed_ms: 0.0,
            duration_ms: 0.0,
            resolved: material,
            notified: true,
        }
    }

    /// Progress in `0..=1`.
    pub fn progress(&self) -> f32 {
        if !self.active || self.duration_ms <= 0.0 {
            1.0
        } else {
            clamp(self.elapsed_ms / self.duration_ms, 0.0, 1.0)
        }
    }

    /// Starts (or retargets) a transition from the current resolved material.
    pub fn retarget(&mut self, target: MaterialId, duration_ms: f32) {
        if self.to == target {
            // Already heading there (or already there); keep the existing curve.
            return;
        }
        self.from = self.resolved;
        self.to = target;
        self.elapsed_ms = 0.0;
        self.duration_ms = clamp(duration_ms, 0.0, 5000.0);
        self.active = self.duration_ms > 0.0;
        self.notified = !self.active;
    }

    /// Advances by `dt_ms`; returns true when the transition finished.
    pub fn advance(&mut self, dt_ms: f32, target_material: GlassMaterial) -> bool {
        if !self.active {
            self.resolved = target_material;
            self.from = target_material;
            return false;
        }
        self.elapsed_ms = clamp(self.elapsed_ms + dt_ms.max(0.0), 0.0, self.duration_ms);
        let t = self.progress();
        self.resolved = GlassMaterial::lerp(self.from, target_material, t);
        if self.elapsed_ms >= self.duration_ms {
            self.active = false;
            self.resolved = target_material;
            self.from = target_material;
            true
        } else {
            false
        }
    }
}

/// Per-surface ambient state driven by the idle subengine.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct IdleSurfaceState {
    /// Stable phase offset derived from the surface id.
    pub phase_offset: f32,
    /// Smoothed ambience weight in `0..=1`.
    pub ambience: f32,
    /// Current breathing value in `0..=1`.
    pub breath: f32,
    /// Current gradient drift in `-1..=1`.
    pub gradient_shift: f32,
    /// Current reflection drift in `-1..=1`.
    pub reflection_shift: f32,
    /// Current ambient warp in `0..=1`.
    pub warp: f32,
    pub last_interaction_ms: u64,
    pub idle: bool,
}

impl IdleSurfaceState {
    pub fn new(id: SurfaceId) -> Self {
        Self {
            phase_offset: super::math::hash_unit(id.raw() ^ 0x1D1E_5EED),
            ambience: 0.0,
            breath: 0.0,
            gradient_shift: 0.0,
            reflection_shift: 0.0,
            warp: 0.0,
            last_interaction_ms: 0,
            idle: true,
        }
    }
}

impl Default for IdleSurfaceState {
    fn default() -> Self {
        Self::new(SurfaceId::INVALID)
    }
}

/// Per-frame visual values resolved from the material and all effect
/// subengines. The renderer reads only this, never the subengine internals.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SurfaceVisual {
    pub sample: MaterialSample,
    pub opacity: f32,
    pub scale: f32,
    pub offset: Vec2,
    pub rotation: f32,
    pub refraction_offset: Vec2,
    pub highlight_dir: Vec2,
    pub highlight: f32,
    pub reflection: f32,
    pub edge_light: f32,
    pub focus_border: f32,
    pub focus_clarity: f32,
    pub shadow: f32,
    pub idle_breath: f32,
    pub idle_gradient: f32,
    pub idle_reflection: f32,
    pub content_scale: f32,
    pub content_inset: f32,
    pub border_width: f32,
    pub indicator_width: f32,
}

impl SurfaceVisual {
    pub const fn new() -> Self {
        Self {
            sample: MaterialSample::NEUTRAL,
            opacity: 1.0,
            scale: 1.0,
            offset: Vec2::ZERO,
            rotation: 0.0,
            refraction_offset: Vec2::ZERO,
            highlight_dir: Vec2::ZERO,
            highlight: 0.0,
            reflection: 0.0,
            edge_light: 0.0,
            focus_border: 0.0,
            focus_clarity: 0.0,
            shadow: 0.0,
            idle_breath: 0.0,
            idle_gradient: 0.0,
            idle_reflection: 0.0,
            content_scale: 1.0,
            content_inset: 0.0,
            border_width: 1.0,
            indicator_width: 1.0,
        }
    }

    /// Resets all per-frame computed values while keeping the material
    /// sample, which the material subengine writes first.
    pub fn reset_effects(&mut self) {
        self.scale = 1.0;
        self.offset = Vec2::ZERO;
        self.rotation = 0.0;
        self.refraction_offset = Vec2::ZERO;
        self.highlight_dir = Vec2::ZERO;
        self.highlight = 0.0;
        self.reflection = 0.0;
        self.edge_light = 0.0;
        self.focus_border = 0.0;
        self.focus_clarity = 0.0;
        self.shadow = self.sample.shadow;
        self.idle_breath = 0.0;
        self.idle_gradient = 0.0;
        self.idle_reflection = 0.0;
        self.content_scale = 1.0;
        self.content_inset = 0.0;
        self.border_width = 1.0;
        self.indicator_width = 1.0;
    }
}

impl Default for SurfaceVisual {
    fn default() -> Self {
        Self::new()
    }
}

/// One reusable glass object in the scene.
#[derive(Clone, Debug)]
pub struct GlassSurface {
    pub id: SurfaceId,
    pub kind: SurfaceKind,
    pub geometry: Rect,
    /// Corner radii in order top-left, top-right, bottom-right, bottom-left.
    pub corner_radii: [f32; 4],
    pub material: MaterialId,
    pub material_target: MaterialId,
    pub parent: Option<SurfaceId>,
    pub z_index: i32,
    pub opacity: f32,
    pub flags: SurfaceFlags,
    pub interaction: InteractionState,
    pub focus: SurfaceFocusState,
    pub transition: MaterialTransitionState,
    pub idle: IdleSurfaceState,
    pub visual: SurfaceVisual,
    /// Cached nesting depth (0 = root).
    pub layer: u8,
    pub created_frame: u64,
    /// Set by any subengine that changed the surface this frame.
    pub dirty: bool,
    /// Content opacity, animated by transitions and morphs.
    pub content_opacity: f32,
}

impl GlassSurface {
    /// Builds a surface, validating geometry. `id` must come from the store.
    pub fn new(
        id: SurfaceId,
        kind: SurfaceKind,
        geometry: Rect,
        material: MaterialId,
        material_value: GlassMaterial,
        frame: u64,
    ) -> Option<Self> {
        if !valid_geometry(geometry) {
            return None;
        }
        let radius = kind.default_radius();
        Some(Self {
            id,
            kind,
            geometry,
            corner_radii: [radius; 4],
            material,
            material_target: material,
            parent: None,
            z_index: 0,
            opacity: 1.0,
            flags: SurfaceFlags::for_kind(kind),
            interaction: InteractionState::default(),
            focus: SurfaceFocusState::new(),
            transition: MaterialTransitionState::settled(material_value, material),
            idle: IdleSurfaceState::new(id),
            visual: SurfaceVisual::new(),
            layer: 0,
            created_frame: frame,
            dirty: true,
            content_opacity: 1.0,
        })
    }

    #[inline]
    pub fn radius(&self) -> f32 {
        (self.corner_radii[0]
            + self.corner_radii[1]
            + self.corner_radii[2]
            + self.corner_radii[3])
            / 4.0
    }

    pub fn set_radius(&mut self, radius: f32) {
        let max = self.geometry.w.min(self.geometry.h) * 0.5;
        let radius = clamp(radius, 0.0, max.max(0.0));
        self.corner_radii = [radius; 4];
    }

    pub fn set_geometry(&mut self, geometry: Rect) -> bool {
        if !valid_geometry(geometry) {
            return false;
        }
        self.geometry = geometry;
        let max = geometry.w.min(geometry.h) * 0.5;
        for radius in &mut self.corner_radii {
            *radius = radius.min(max);
        }
        true
    }

    /// Requests a material change. The Material Engine interpolates from the
    /// currently resolved material, never from a stale preset.
    pub fn request_material(&mut self, material: MaterialId, duration_ms: f32) {
        if self.material_target == material {
            return;
        }
        self.material_target = material;
        self.transition.retarget(material, duration_ms);
    }

    pub fn enable_idle_effects(&mut self, enabled: bool) {
        self.flags.idle_effects = enabled;
    }

    pub fn enable_pointer_response(&mut self, enabled: bool) {
        self.flags.pointer_response = enabled;
    }

    pub fn enable_focus_feedback(&mut self, enabled: bool) {
        self.flags.focus_feedback = enabled;
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.flags.visible = visible;
    }

    #[inline]
    pub fn is_visible(&self) -> bool {
        self.flags.visible && self.opacity > 0.001 && !self.geometry.is_empty()
    }

    #[inline]
    pub fn contains(&self, point: Vec2) -> bool {
        self.geometry.contains(point)
    }

    /// Effective opacity after focus and material effects.
    #[inline]
    pub fn effective_opacity(&self) -> f32 {
        clamp(self.opacity * self.visual.opacity, 0.0, 1.0)
    }

    /// Validates and repairs local parameters.
    pub fn validate(&mut self) {
        if !valid_geometry(self.geometry) {
            self.geometry = Rect::new(
                clamp(self.geometry.x, -MAX_COORDINATE, MAX_COORDINATE),
                clamp(self.geometry.y, -MAX_COORDINATE, MAX_COORDINATE),
                1.0,
                1.0,
            );
        }
        let max = self.geometry.w.min(self.geometry.h) * 0.5;
        for radius in &mut self.corner_radii {
            *radius = clamp(*radius, 0.0, max.max(0.0));
        }
        self.opacity = clamp(self.opacity, 0.0, 1.0);
        self.content_opacity = clamp(self.content_opacity, 0.0, 1.0);
        self.interaction.proximity = clamp(self.interaction.proximity, 0.0, 1.0);
        self.interaction.intensity = clamp(self.interaction.intensity, 0.0, 1.0);
        self.focus.progress = clamp(self.focus.progress, 0.0, 1.0);
        self.transition.resolved.validate();
    }
}

/// True when a rectangle is finite, non-empty and within the engine bounds.
pub fn valid_geometry(rect: Rect) -> bool {
    rect.is_finite()
        && rect.w > 0.0
        && rect.h > 0.0
        && rect.w <= MAX_SURFACE_DIMENSION
        && rect.h <= MAX_SURFACE_DIMENSION
        && rect.x.abs() <= MAX_COORDINATE
        && rect.y.abs() <= MAX_COORDINATE
}

/// Errors from the surface store.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SurfaceError {
    LimitReached,
    InvalidGeometry,
    NotFound,
    InvalidParent,
    Cycle,
    DepthExceeded,
    InvalidId,
}

impl SurfaceError {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LimitReached => "surface limit reached",
            Self::InvalidGeometry => "invalid surface geometry",
            Self::NotFound => "surface not found",
            Self::InvalidParent => "invalid parent surface",
            Self::Cycle => "surface parent cycle rejected",
            Self::DepthExceeded => "surface nesting depth exceeded",
            Self::InvalidId => "invalid surface id",
        }
    }
}

/// Result of a store-wide integrity check.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct SurfaceAudit {
    pub count: usize,
    pub invalid_geometry: usize,
    pub cycles: usize,
    pub depth_exceeded: usize,
    pub orphaned: usize,
    pub max_depth: usize,
}

impl SurfaceAudit {
    pub fn is_healthy(&self) -> bool {
        self.invalid_geometry == 0 && self.cycles == 0 && self.depth_exceeded == 0 && self.orphaned == 0
    }
}

/// Counter snapshot for diagnostics.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct SurfaceCounters {
    pub created: u64,
    pub destroyed: u64,
    pub rejected: u64,
}

/// Bounded, validated collection of surfaces.
pub struct SurfaceStore {
    surfaces: BTreeMap<SurfaceId, GlassSurface>,
    next_id: u64,
    max_surfaces: usize,
    counters: SurfaceCounters,
}

impl SurfaceStore {
    pub fn new(max_surfaces: usize) -> Self {
        Self {
            surfaces: BTreeMap::new(),
            next_id: 1,
            max_surfaces: max_surfaces.clamp(1, super::limits::MAX_SURFACES),
            counters: SurfaceCounters::default(),
        }
    }

    pub fn len(&self) -> usize {
        self.surfaces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.surfaces.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.max_surfaces
    }

    pub fn counters(&self) -> SurfaceCounters {
        self.counters
    }

    pub fn set_capacity(&mut self, max_surfaces: usize) {
        self.max_surfaces = max_surfaces.clamp(1, super::limits::MAX_SURFACES);
    }

    /// Creates a surface and returns its stable id.
    pub fn create(
        &mut self,
        kind: SurfaceKind,
        geometry: Rect,
        material: MaterialId,
        material_value: GlassMaterial,
        frame: u64,
    ) -> Result<SurfaceId, SurfaceError> {
        if self.surfaces.len() >= self.max_surfaces {
            self.counters.rejected += 1;
            return Err(SurfaceError::LimitReached);
        }
        if !valid_geometry(geometry) {
            self.counters.rejected += 1;
            return Err(SurfaceError::InvalidGeometry);
        }
        // An exhausted id space must fail rather than reuse the last id and
        // overwrite an existing surface.
        let Some(next_id) = self.next_id.checked_add(1) else {
            self.counters.rejected += 1;
            return Err(SurfaceError::LimitReached);
        };
        let id = SurfaceId(self.next_id);
        self.next_id = next_id;
        let Some(surface) =
            GlassSurface::new(id, kind, geometry, material, material_value, frame)
        else {
            self.counters.rejected += 1;
            return Err(SurfaceError::InvalidGeometry);
        };
        self.surfaces.insert(id, surface);
        self.counters.created += 1;
        Ok(id)
    }

    /// Destroys a surface and all of its descendants, appending removed ids
    /// to `removed` (the caller owns the sink). A childless surface takes the
    /// allocation-free path; only a real subtree builds a work list.
    pub fn destroy(&mut self, id: SurfaceId, removed: &mut Vec<SurfaceId>) -> Result<usize, SurfaceError> {
        if !self.surfaces.contains_key(&id) {
            return Err(SurfaceError::NotFound);
        }
        let has_children = self.surfaces.values().any(|surface| surface.parent == Some(id));
        if !has_children {
            self.surfaces.remove(&id);
            removed.push(id);
            self.counters.destroyed += 1;
            return Ok(1);
        }
        let mut pending: Vec<SurfaceId> = Vec::new();
        pending.push(id);
        let mut index = 0;
        // Breadth-first collection of the subtree.
        while index < pending.len() {
            let current = pending[index];
            index += 1;
            for (child_id, surface) in self.surfaces.iter() {
                if surface.parent == Some(current) {
                    pending.push(*child_id);
                }
            }
        }
        let count = pending.len();
        for surface_id in pending {
            if self.surfaces.remove(&surface_id).is_some() {
                removed.push(surface_id);
                self.counters.destroyed += 1;
            }
        }
        Ok(count)
    }

    pub fn get(&self, id: SurfaceId) -> Option<&GlassSurface> {
        self.surfaces.get(&id)
    }

    pub fn get_mut(&mut self, id: SurfaceId) -> Option<&mut GlassSurface> {
        self.surfaces.get_mut(&id)
    }

    pub fn contains(&self, id: SurfaceId) -> bool {
        self.surfaces.contains_key(&id)
    }

    /// Attaches `child` under `parent`, rejecting cycles and excessive depth.
    pub fn attach_parent(&mut self, child: SurfaceId, parent: SurfaceId) -> Result<(), SurfaceError> {
        if child == parent {
            return Err(SurfaceError::Cycle);
        }
        if !self.surfaces.contains_key(&child) || !self.surfaces.contains_key(&parent) {
            return Err(SurfaceError::NotFound);
        }
        // Walk up from the prospective parent: meeting the child means a cycle.
        let mut current = Some(parent);
        let mut depth = 0usize;
        while let Some(id) = current {
            if id == child {
                return Err(SurfaceError::Cycle);
            }
            depth += 1;
            if depth > MAX_SURFACE_DEPTH {
                return Err(SurfaceError::DepthExceeded);
            }
            current = self.surfaces.get(&id).and_then(|surface| surface.parent);
        }
        // The child may already carry a subtree; the deepest descendant ends
        // up `subtree_depth` levels below the child's new layer.
        if depth + self.subtree_depth(child) > MAX_SURFACE_DEPTH {
            return Err(SurfaceError::DepthExceeded);
        }
        if let Some(surface) = self.surfaces.get_mut(&child) {
            surface.parent = Some(parent);
            surface.layer = (depth.min(MAX_SURFACE_DEPTH)) as u8;
            surface.dirty = true;
            return Ok(());
        }
        Err(SurfaceError::NotFound)
    }

    /// Longest chain of descendants below `root`, in edges, capped at
    /// `MAX_SURFACE_DEPTH` so the walk stays bounded even on corrupt data.
    fn subtree_depth(&self, root: SurfaceId) -> usize {
        let mut frontier: Vec<SurfaceId> = Vec::new();
        let mut next: Vec<SurfaceId> = Vec::new();
        frontier.push(root);
        let mut depth = 0usize;
        while depth < MAX_SURFACE_DEPTH {
            next.clear();
            for id in frontier.iter() {
                for (candidate, surface) in self.surfaces.iter() {
                    if surface.parent == Some(*id) {
                        next.push(*candidate);
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            core::mem::swap(&mut frontier, &mut next);
            depth += 1;
        }
        depth
    }

    /// Detaches a surface from its parent.
    pub fn detach(&mut self, child: SurfaceId) -> Result<(), SurfaceError> {
        match self.surfaces.get_mut(&child) {
            Some(surface) => {
                surface.parent = None;
                surface.layer = 0;
                surface.dirty = true;
                Ok(())
            }
            None => Err(SurfaceError::NotFound),
        }
    }

    pub fn children_of(&self, parent: SurfaceId) -> impl Iterator<Item = SurfaceId> + '_ {
        self.surfaces
            .iter()
            .filter(move |(_, surface)| surface.parent == Some(parent))
            .map(|(id, _)| *id)
    }

    /// Effective material for a surface: its resolved blend when a transition
    /// is active, otherwise the target material.
    pub fn resolved_material(&self, id: SurfaceId) -> Option<GlassMaterial> {
        self.surfaces.get(&id).map(|surface| surface.transition.resolved)
    }

    pub fn iter(&self) -> impl Iterator<Item = &GlassSurface> {
        self.surfaces.values()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut GlassSurface> {
        self.surfaces.values_mut()
    }

    pub fn ids(&self) -> impl Iterator<Item = SurfaceId> + '_ {
        self.surfaces.keys().copied()
    }

    /// Fills `buffer` with surface ids sorted back-to-front by z index and
    /// then by id. Returns the number written; the caller supplies storage so
    /// no allocation happens per frame.
    pub fn z_sorted_ids(&self, buffer: &mut [SurfaceId]) -> usize {
        let mut count = 0;
        for (id, surface) in self.surfaces.iter() {
            if count >= buffer.len() {
                break;
            }
            // Insertion sort keeps this allocation-free and surfaces are few.
            let mut slot = count;
            while slot > 0 {
                let previous = buffer[slot - 1];
                let previous_key = self
                    .surfaces
                    .get(&previous)
                    .map(|s| (s.z_index, s.id))
                    .unwrap_or((0, previous));
                if previous_key <= (surface.z_index, *id) {
                    break;
                }
                buffer[slot] = buffer[slot - 1];
                slot -= 1;
            }
            buffer[slot] = *id;
            count += 1;
        }
        count
    }

    /// Checks the whole store for corrupt state.
    pub fn audit(&self) -> SurfaceAudit {
        let mut audit = SurfaceAudit { count: self.surfaces.len(), ..SurfaceAudit::default() };
        for (id, surface) in self.surfaces.iter() {
            if !valid_geometry(surface.geometry) {
                audit.invalid_geometry += 1;
            }
            let mut current = surface.parent;
            let mut depth = 0usize;
            let mut cycle = false;
            while let Some(parent) = current {
                if parent == *id {
                    cycle = true;
                    break;
                }
                depth += 1;
                if depth > MAX_SURFACE_DEPTH {
                    break;
                }
                current = self.surfaces.get(&parent).and_then(|p| p.parent);
                if parent == *id {
                    cycle = true;
                    break;
                }
            }
            if cycle {
                audit.cycles += 1;
            }
            if depth > MAX_SURFACE_DEPTH {
                audit.depth_exceeded += 1;
            }
            audit.max_depth = audit.max_depth.max(depth);
            if let Some(parent) = surface.parent {
                if !self.surfaces.contains_key(&parent) {
                    audit.orphaned += 1;
                }
            }
        }
        audit
    }

    /// Removes every surface (engine shutdown).
    pub fn clear(&mut self) {
        self.counters.destroyed += self.surfaces.len() as u64;
        self.surfaces.clear();
    }
}

impl Default for SurfaceStore {
    fn default() -> Self {
        Self::new(192)
    }
}
