//! Unified transition subengine.
//!
//! Every short-lived interface change - a window opening, closing,
//! minimizing or restoring, a panel expanding, a launcher appearing, a
//! notification arriving, a workspace switch - is one [`Transition`]: a pair
//! of [`TransitionState`]s, a clock and an easing curve.
//!
//! The engine interpolates geometry, corner radius, opacity, scale, material
//! and content layout together. A surface therefore grows out of its logical
//! origin as real glass instead of being scaled like a flat image. The
//! material change is delegated once to the surface's own material
//! transition, which blends from whatever is currently resolved.
//!
//! Concurrency is bounded by `transition.max_active` from the configuration
//! and by the hard [`MAX_TRANSITIONS`] limit. Reduced motion, a hidden
//! desktop, a disabled transition setting or animation quality `off` jump
//! straight to the final state instead of playing the curve.

use crate::glassy::{
    config::QualityLevel,
    context::EngineContext,
    events::EngineEvent,
    frame::FrameContext,
    limits::{MAX_COORDINATE, MAX_SURFACE_DIMENSION, MAX_TRANSITIONS},
    math::{clamp, clamp01, finite_or, Easing, Rect, Vec2},
    surface::valid_geometry,
    types::{MaterialId, SurfaceId, TransitionId},
    EngineError, Subengine, SubengineId, SubengineRequirements,
};
use alloc::vec::Vec;

/// What an interface element is doing.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TransitionKind {
    WindowOpen,
    WindowClose,
    WindowMinimize,
    WindowRestore,
    PanelExpand,
    PanelCollapse,
    LauncherOpen,
    ContextMenu,
    SettingsPanel,
    Notification,
    WorkspaceSwitch,
    FocusChange,
}

impl TransitionKind {
    pub const ALL: [Self; 12] = [
        Self::WindowOpen,
        Self::WindowClose,
        Self::WindowMinimize,
        Self::WindowRestore,
        Self::PanelExpand,
        Self::PanelCollapse,
        Self::LauncherOpen,
        Self::ContextMenu,
        Self::SettingsPanel,
        Self::Notification,
        Self::WorkspaceSwitch,
        Self::FocusChange,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WindowOpen => "window-open",
            Self::WindowClose => "window-close",
            Self::WindowMinimize => "window-minimize",
            Self::WindowRestore => "window-restore",
            Self::PanelExpand => "panel-expand",
            Self::PanelCollapse => "panel-collapse",
            Self::LauncherOpen => "launcher-open",
            Self::ContextMenu => "context-menu",
            Self::SettingsPanel => "settings-panel",
            Self::Notification => "notification",
            Self::WorkspaceSwitch => "workspace-switch",
            Self::FocusChange => "focus-change",
        }
    }

    /// Nominal duration in milliseconds before configuration and motion
    /// scaling are applied.
    pub const fn default_duration_ms(self) -> f32 {
        match self {
            Self::WindowOpen => 260.0,
            Self::WindowClose => 200.0,
            Self::WindowMinimize => 220.0,
            Self::WindowRestore => 280.0,
            Self::PanelExpand => 240.0,
            Self::PanelCollapse => 180.0,
            Self::LauncherOpen => 300.0,
            Self::ContextMenu => 160.0,
            Self::SettingsPanel => 320.0,
            Self::Notification => 340.0,
            Self::WorkspaceSwitch => 380.0,
            Self::FocusChange => 180.0,
        }
    }

    /// Whether this kind reveals an element instead of dismissing it.
    /// Opening kinds use an overshooting entrance curve; the rest settle with
    /// a calm cubic curve.
    pub const fn is_opening(self) -> bool {
        matches!(
            self,
            Self::WindowOpen
                | Self::WindowRestore
                | Self::PanelExpand
                | Self::LauncherOpen
                | Self::ContextMenu
                | Self::SettingsPanel
                | Self::Notification
        )
    }
}

/// Easing used for a transition kind.
#[inline]
fn easing_for(kind: TransitionKind) -> Easing {
    if kind.is_opening() {
        Easing::OutBack
    } else {
        Easing::CubicInOut
    }
}

/// Complete visual state of a surface at one instant of a transition.
///
/// The state carries geometry, corner radius, opacity, scale, material and the
/// content layout together: transitions never scale a flat image, they move
/// all of these in lockstep.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TransitionState {
    pub geometry: Rect,
    pub radius: f32,
    pub opacity: f32,
    pub scale: f32,
    pub material: MaterialId,
    pub content_scale: f32,
    pub content_inset: f32,
}

impl TransitionState {
    /// Fully degenerate state: zero geometry, zero opacity, no material.
    pub const ZERO: Self = Self {
        geometry: Rect::ZERO,
        radius: 0.0,
        opacity: 0.0,
        scale: 0.0,
        material: MaterialId::NONE,
        content_scale: 0.0,
        content_inset: 0.0,
    };

    /// Invisible but structurally sane: a surface faded out with its content
    /// slightly shrunk. Geometry is left empty on purpose, so applying it does
    /// not move the surface - only its visibility changes.
    pub const HIDDEN: Self = Self {
        geometry: Rect::ZERO,
        radius: 0.0,
        opacity: 0.0,
        scale: 0.92,
        material: MaterialId::NONE,
        content_scale: 0.92,
        content_inset: 8.0,
    };

    /// Builds a small hidden state anchored at `origin`, ready to grow into
    /// `target`.
    ///
    /// The seed rectangle is centered on the logical origin (a dock icon, a
    /// button, a pointer position) and sized relative to the target, so the
    /// geometry interpolation naturally opens the surface outward from where
    /// the user acted.
    pub fn from_origin(origin: Vec2, target: Rect, material: MaterialId) -> Self {
        let origin = Vec2::new(finite_or(origin.x, 0.0), finite_or(origin.y, 0.0));
        let target_w = finite_or(target.w, 0.0).max(0.0);
        let target_h = finite_or(target.h, 0.0).max(0.0);
        let seed_w = clamp(target_w * 0.08, 2.0, 64.0);
        let seed_h = clamp(target_h * 0.08, 2.0, 64.0);
        Self {
            geometry: Rect::new(
                origin.x - seed_w * 0.5,
                origin.y - seed_h * 0.5,
                seed_w,
                seed_h,
            ),
            radius: clamp(seed_w.min(seed_h) * 0.5, 1.0, 12.0),
            opacity: 0.0,
            scale: 0.85,
            material,
            content_scale: 0.85,
            content_inset: 12.0,
        }
        .sanitized()
    }

    /// Interpolates every field between two states.
    ///
    /// `t` is clamped to the unit interval; the engine's overshoot sampling
    /// uses the private bounded mixer below.
    pub fn lerp(from: Self, to: Self, t: f32) -> Self {
        mix_state(from, to, clamp01(t))
    }

    /// Clamps every field into its valid range. Non-finite values fall back
    /// to neutral values, and geometry stays inside the engine's hard bounds.
    pub fn sanitized(mut self) -> Self {
        self.geometry.x =
            clamp(finite_or(self.geometry.x, 0.0), -MAX_COORDINATE, MAX_COORDINATE);
        self.geometry.y =
            clamp(finite_or(self.geometry.y, 0.0), -MAX_COORDINATE, MAX_COORDINATE);
        self.geometry.w = clamp(finite_or(self.geometry.w, 0.0), 0.0, MAX_SURFACE_DIMENSION);
        self.geometry.h = clamp(finite_or(self.geometry.h, 0.0), 0.0, MAX_SURFACE_DIMENSION);
        self.radius = clamp(finite_or(self.radius, 0.0), 0.0, MAX_SURFACE_DIMENSION * 0.5);
        self.opacity = clamp01(finite_or(self.opacity, 0.0));
        self.scale = clamp(finite_or(self.scale, 1.0), 0.0, 4.0);
        self.content_scale = clamp(finite_or(self.content_scale, 1.0), 0.0, 4.0);
        self.content_inset =
            clamp(finite_or(self.content_inset, 0.0), 0.0, MAX_SURFACE_DIMENSION);
        self
    }
}

/// Lifecycle of one transition.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum TransitionStatus {
    /// Requested but not applied yet; the material change still has to be
    /// requested and the start event emitted.
    #[default]
    Pending,
    /// Being applied to the surface every frame.
    Running,
    /// Reached the target; removed from the active list this frame.
    Completed,
    /// Superseded, cancelled or lost its surface; removed without an event.
    Cancelled,
}

impl TransitionStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Whether the transition still owns the surface.
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Pending | Self::Running)
    }
}

/// One transition in flight.
#[derive(Clone, Debug)]
pub struct Transition {
    id: TransitionId,
    kind: TransitionKind,
    surface: SurfaceId,
    from: TransitionState,
    to: TransitionState,
    elapsed_ms: f32,
    duration_ms: f32,
    easing: Easing,
    hide_on_complete: bool,
    state: TransitionStatus,
    /// The surface's material transition has been pointed at `to.material`.
    material_requested: bool,
}

impl Transition {
    pub fn id(&self) -> TransitionId {
        self.id
    }

    pub fn kind(&self) -> TransitionKind {
        self.kind
    }

    pub fn surface(&self) -> SurfaceId {
        self.surface
    }

    pub fn from(&self) -> TransitionState {
        self.from
    }

    pub fn to(&self) -> TransitionState {
        self.to
    }

    pub fn elapsed_ms(&self) -> f32 {
        self.elapsed_ms
    }

    pub fn duration_ms(&self) -> f32 {
        self.duration_ms
    }

    pub fn easing(&self) -> Easing {
        self.easing
    }

    pub fn hide_on_complete(&self) -> bool {
        self.hide_on_complete
    }

    pub fn state(&self) -> TransitionStatus {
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

    /// Current interpolated state along the transition's easing curve.
    pub fn current(&self) -> TransitionState {
        let eased = self.easing.evaluate(self.progress());
        mix_state(self.from, self.to, eased).sanitized()
    }

    pub fn is_finished(&self) -> bool {
        matches!(self.state, TransitionStatus::Completed | TransitionStatus::Cancelled)
    }

    /// Eased progress with the overshoot capped for opening curves.
    fn eased(&self, max_overshoot: f32) -> f32 {
        let eased = self.easing.evaluate(self.progress());
        if matches!(self.easing, Easing::OutBack) {
            eased.min(1.0 + clamp(max_overshoot, 0.0, 0.5))
        } else {
            eased
        }
    }

    /// Continues from the currently visible state toward a new target.
    fn retarget_to(&mut self, to: TransitionState) {
        let remaining = (self.duration_ms - self.elapsed_ms).max(0.0);
        let current = self.current();
        let material_changed = self.to.material != to.material;
        self.from = current;
        self.to = to;
        self.elapsed_ms = 0.0;
        self.duration_ms = if remaining > 0.0 {
            remaining
        } else {
            self.kind.default_duration_ms()
        };
        if material_changed {
            self.material_requested = false;
        }
        // A pending transition stays pending: the first update still requests
        // the material and emits the start event. A running one keeps running.
    }
}

/// Mixes two states without clamping to the unit interval, so eased
/// overshoot stays visible. `t` is still bounded to keep garbage out.
fn mix_state(from: TransitionState, to: TransitionState, t: f32) -> TransitionState {
    let t = clamp(finite_or(t, 1.0), -1.0, 2.0);
    let mix = |a: f32, b: f32| a + (b - a) * t;
    TransitionState {
        geometry: Rect::new(
            mix(from.geometry.x, to.geometry.x),
            mix(from.geometry.y, to.geometry.y),
            mix(from.geometry.w, to.geometry.w),
            mix(from.geometry.h, to.geometry.h),
        ),
        radius: mix(from.radius, to.radius),
        opacity: mix(from.opacity, to.opacity),
        scale: mix(from.scale, to.scale),
        material: if t < 0.5 { from.material } else { to.material },
        content_scale: mix(from.content_scale, to.content_scale),
        content_inset: mix(from.content_inset, to.content_inset),
    }
}

/// Drives all surface transitions of the desktop.
#[derive(Clone, Debug)]
pub struct TransitionEngine {
    active: Vec<Transition>,
    next_id: u32,
    completed: u32,
    max_active: usize,
}

impl TransitionEngine {
    pub fn new() -> Self {
        Self {
            active: Vec::new(),
            next_id: 1,
            completed: 0,
            max_active: MAX_TRANSITIONS,
        }
    }

    /// Transitions completed since the engine was created.
    pub fn completed(&self) -> u32 {
        self.completed
    }

    /// Current concurrency bound (configuration lowered by the hard limit).
    pub fn max_active(&self) -> usize {
        self.max_active
    }

    /// Transitions currently in flight, oldest first.
    pub fn active(&self) -> &[Transition] {
        &self.active
    }

    /// Starts a transition that keeps the surface visible at the end.
    pub fn request(
        &mut self,
        kind: TransitionKind,
        surface: SurfaceId,
        from: TransitionState,
        to: TransitionState,
    ) -> Option<TransitionId> {
        self.request_hiding(kind, surface, from, to, false)
    }

    /// Starts a transition, optionally hiding the surface when it completes.
    ///
    /// A request for a surface that already has an active transition
    /// retargets it in place and returns the existing id, so an element never
    /// fights itself. Requests past the concurrency bounds are rejected.
    pub fn request_hiding(
        &mut self,
        kind: TransitionKind,
        surface: SurfaceId,
        from: TransitionState,
        to: TransitionState,
        hide_on_complete: bool,
    ) -> Option<TransitionId> {
        if !surface.is_valid() {
            return None;
        }
        let from = from.sanitized();
        let to = to.sanitized();
        let easing = easing_for(kind);
        if let Some(existing) = self
            .active
            .iter_mut()
            .find(|t| t.surface == surface && t.state.is_active())
        {
            existing.kind = kind;
            existing.easing = easing;
            existing.hide_on_complete = hide_on_complete;
            existing.retarget_to(to);
            return Some(existing.id);
        }
        if self.active.len() >= self.max_active {
            return None;
        }
        // Probe for a free id: among active.len() + 1 consecutive candidates
        // at least one is unused, even after the counter wraps.
        let mut raw = self.next_id.max(1);
        let mut attempts = 0usize;
        while self.active.iter().any(|transition| transition.id.0 == raw)
            && attempts <= self.active.len()
        {
            raw = raw.wrapping_add(1).max(1);
            attempts += 1;
        }
        self.next_id = raw.wrapping_add(1).max(1);
        let id = TransitionId(raw);
        self.active.push(Transition {
            id,
            kind,
            surface,
            from,
            to,
            elapsed_ms: 0.0,
            duration_ms: kind.default_duration_ms(),
            easing,
            hide_on_complete,
            state: TransitionStatus::Pending,
            material_requested: false,
        });
        Some(id)
    }

    /// Drops a transition. Returns false when the id is not active.
    pub fn cancel(&mut self, id: TransitionId) -> bool {
        match self.active.iter().position(|t| t.id == id) {
            Some(index) => {
                self.active.remove(index);
                true
            }
            None => false,
        }
    }

    /// Redirects a transition to a new target state, continuing from the
    /// currently visible state so nothing jumps.
    pub fn retarget(&mut self, id: TransitionId, to: TransitionState) -> bool {
        let Some(transition) = self
            .active
            .iter_mut()
            .find(|t| t.id == id && t.state.is_active())
        else {
            return false;
        };
        transition.retarget_to(to.sanitized());
        true
    }

    /// Progress of a transition in `0..=1`, if it is active.
    pub fn progress(&self, id: TransitionId) -> Option<f32> {
        self.active
            .iter()
            .find(|t| t.id == id)
            .map(Transition::progress)
    }

    /// Number of transitions in flight.
    pub fn active_count(&self) -> usize {
        self.active.len()
    }
}

impl Default for TransitionEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Subengine for TransitionEngine {
    fn id(&self) -> SubengineId {
        SubengineId::Transition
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
        self.max_active = ctx.config.transition.max_active.min(MAX_TRANSITIONS);
        Ok(())
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        let settings = ctx.config.transition;
        let limit = settings.max_active.min(MAX_TRANSITIONS);
        self.max_active = limit;

        let reduced = frame.reduced_motion || frame.settings.reduced_motion;
        let background = frame.background || frame.settings.background;
        let enabled = settings.enabled && ctx.config.enabled;
        let motion = if reduced {
            0.0
        } else {
            clamp(frame.settings.motion_scale, 0.0, 2.0)
        };
        // `duration_scale` multiplies the nominal duration, exactly like
        // `FrameContext::scaled_duration_secs`. The clock therefore advances
        // by `dt / scale`, so a scale of 0.5 halves every transition.
        let duration_scale = settings.duration_scale.max(0.0) * motion;
        let instant = !enabled
            || reduced
            || background
            || duration_scale <= 0.0
            || ctx.config.quality.animation == QualityLevel::Off;
        let overshoot = clamp(settings.overshoot, 0.0, 0.5);
        let dt = if frame.delta_ms.is_finite() { frame.delta_ms.max(0.0) } else { 0.0 };
        // Configuration may shrink the bound below the number already in
        // flight; the oldest excess transitions finish immediately.
        let overflow = self.active.len().saturating_sub(limit);

        let mut finished = [TransitionId::INVALID; MAX_TRANSITIONS];
        let mut finished_count = 0usize;

        for (index, transition) in self.active.iter_mut().enumerate() {
            let id = transition.id;
            if !ctx.surfaces.contains(transition.surface) {
                transition.state = TransitionStatus::Cancelled;
                continue;
            }

            let force = instant || index < overflow;
            if force {
                transition.elapsed_ms = transition.duration_ms;
            } else if transition.duration_ms > 0.0 {
                let advanced = transition.elapsed_ms + dt / duration_scale;
                transition.elapsed_ms = clamp(advanced, 0.0, transition.duration_ms);
            }

            let progress = transition.progress();
            let eased = transition.eased(overshoot);
            let sampled = mix_state(transition.from, transition.to, eased).sanitized();
            let material_ms = if force {
                0.0
            } else {
                (transition.duration_ms - transition.elapsed_ms).max(0.0) * duration_scale
            };

            let Some(surface) = ctx.surfaces.get_mut(transition.surface) else {
                transition.state = TransitionStatus::Cancelled;
                continue;
            };

            if !transition.material_requested {
                if transition.to.material.is_valid() {
                    surface.request_material(transition.to.material, material_ms);
                }
                transition.material_requested = true;
            }

            if transition.state == TransitionStatus::Pending {
                transition.state = TransitionStatus::Running;
                ctx.events.push(EngineEvent::TransitionStarted(id));
            }

            // Geometry is validated with the surface store's own rules; an
            // invalid sample keeps the previous valid rectangle.
            if valid_geometry(sampled.geometry) {
                let _ = surface.set_geometry(sampled.geometry);
            }
            let max_radius = surface.geometry.w.min(surface.geometry.h).max(0.0) * 0.5;
            surface.corner_radii = [clamp(sampled.radius, 0.0, max_radius); 4];
            surface.opacity = clamp01(sampled.opacity);
            surface.content_opacity = clamp01(sampled.opacity);
            surface.visual.scale = clamp(sampled.scale, 0.0, 4.0);
            surface.visual.content_scale = clamp(sampled.content_scale, 0.0, 4.0);
            surface.visual.content_inset = clamp(sampled.content_inset, 0.0, 1024.0);
            surface.dirty = true;

            if progress >= 1.0 {
                if transition.hide_on_complete {
                    surface.flags.visible = false;
                }
                transition.state = TransitionStatus::Completed;
                if finished_count < finished.len() {
                    finished[finished_count] = id;
                    finished_count += 1;
                }
            }
        }

        self.active.retain(|transition| !transition.is_finished());
        for id in &finished[..finished_count] {
            ctx.events.push(EngineEvent::TransitionCompleted(*id));
            self.completed = self.completed.saturating_add(1);
        }
    }

    fn shutdown(&mut self, _ctx: &mut EngineContext<'_>) {
        self.active.clear();
        self.next_id = 1;
        self.completed = 0;
        self.max_active = MAX_TRANSITIONS;
    }
}
