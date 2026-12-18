//! Motion subengine: the general-purpose animation framework.
//!
//! Every animation is one bounded record that drives one [`MotionProperty`] on
//! an optional surface. Two drivers share the record: a keyframe driver
//! (`duration_ms` + [`Easing`]) and a spring driver (a normalized [`Spring`]
//! between `from` and `to`). The engine never allocates per frame: animations
//! live in a single `Vec` compacted with `retain`, and completions are handed
//! to the host through a bounded queue.
//!
//! Property application writes into [`crate::glassy::surface::SurfaceVisual`]
//! (or the surface opacity) and marks the surface dirty:
//!
//! | Property | Destination |
//! | --- | --- |
//! | Position | `visual.offset` (additive) |
//! | Scale | `visual.scale` (multiplicative) |
//! | Rotation | `visual.rotation` |
//! | Opacity | `surface.opacity` |
//! | Color | `visual.sample.tint` |
//! | Blur | `visual.sample.blur` |
//! | Distortion | `visual.sample.refraction` |
//! | Lighting | `visual.sample.highlight` |
//! | MaterialBlend | `visual.sample.opacity` |
//! | BorderWidth | `visual.border_width` |
//! | Shadow | `visual.shadow` |
//! | ContentScale | `visual.content_scale` |
//! | ContentInset | `visual.content_inset` |

use crate::glassy::config::SpringSettings;
use crate::glassy::context::EngineContext;
use crate::glassy::events::EngineEvent;
use crate::glassy::frame::FrameContext;
use crate::glassy::limits::{MAX_ANIMATIONS, MAX_FRAME_EVENTS};
use crate::glassy::math::{
    clamp, clamp01, finite_or, lerp as lerp_f32, Color, Easing, Vec2,
};
use crate::glassy::surface::GlassSurface;
use crate::glassy::types::{AnimationId, SurfaceId};
use crate::glassy::subengines::spring::Spring;
use crate::glassy::{EngineError, Subengine, SubengineId, SubengineRequirements};
use alloc::vec::Vec;

/// Longest accepted animation duration (ten minutes). Beyond this the value is
/// clamped rather than trusted.
const MAX_DURATION_MS: f32 = 600_000.0;
/// A retarget never finishes faster than this, so a late retarget stays
/// perceptible instead of snapping.
const MIN_RETARGET_MS: f32 = 80.0;
/// Fraction of the frame delta applied to animations whose owner is not
/// focused while the desktop is in the background. They still make progress
/// (and eventually complete) without costing a full simulation.
const BACKGROUND_DECAY: f32 = 0.25;

/// One animatable value.
///
/// The variant is the shape of the value; conversions between shapes are
/// total and return a sane value instead of panicking.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum AnimatedValue {
    Scalar(f32),
    Vector(Vec2),
    Color(Color),
}

impl AnimatedValue {
    /// Replaces non-finite components with zeros and clamps colors.
    pub fn sanitized(self) -> Self {
        match self {
            Self::Scalar(value) => Self::Scalar(finite_or(value, 0.0)),
            Self::Vector(vector) => {
                Self::Vector(Vec2::new(finite_or(vector.x, 0.0), finite_or(vector.y, 0.0)))
            }
            Self::Color(color) => Self::Color(Color::rgba(
                clamp01(finite_or(color.r, 0.0)),
                clamp01(finite_or(color.g, 0.0)),
                clamp01(finite_or(color.b, 0.0)),
                clamp01(finite_or(color.a, 0.0)),
            )),
        }
    }

    /// Interpolates between two values. Mismatched variants are coerced into a
    /// common shape first, so a retarget between kinds never jumps to garbage.
    pub fn lerp(from: Self, to: Self, t: f32) -> Self {
        let from = from.sanitized();
        let to = to.sanitized();
        let t = clamp01(t);
        match (from, to) {
            (Self::Scalar(a), Self::Scalar(b)) => Self::Scalar(lerp_f32(a, b, t)),
            (Self::Vector(a), Self::Vector(b)) => Self::Vector(a.lerp(b, t)),
            (Self::Color(a), Self::Color(b)) => Self::Color(a.lerp(b, t)),
            (Self::Scalar(a), Self::Vector(b)) => Self::Vector(Vec2::splat(a).lerp(b, t)),
            (Self::Vector(a), Self::Scalar(b)) => {
                Self::Scalar(lerp_f32((a.x + a.y) * 0.5, b, t))
            }
            (Self::Scalar(a), Self::Color(b)) => {
                let gray = clamp01(a);
                Self::Color(Color::rgba(gray, gray, gray, 1.0).lerp(b, t))
            }
            (Self::Color(a), Self::Scalar(b)) => Self::Scalar(lerp_f32(a.luminance(), b, t)),
            (Self::Vector(a), Self::Color(b)) => {
                Self::Color(Color::rgba(a.x, a.y, 0.0, 1.0).lerp(b, t))
            }
            (Self::Color(a), Self::Vector(b)) => Self::Vector(Vec2::new(a.r, a.g).lerp(b, t)),
        }
    }

    /// Scalar view: scalars pass through, vectors are averaged, colors use
    /// their luminance.
    pub fn as_scalar(&self) -> f32 {
        match self {
            Self::Scalar(value) => finite_or(*value, 0.0),
            Self::Vector(vector) => finite_or((vector.x + vector.y) * 0.5, 0.0),
            Self::Color(color) => finite_or(color.luminance(), 0.0),
        }
    }

    /// Vector view: scalars splat, colors use their red/green channels.
    pub fn as_vector(&self) -> Vec2 {
        match self {
            Self::Scalar(value) => Vec2::splat(finite_or(*value, 0.0)),
            Self::Vector(vector) => {
                Vec2::new(finite_or(vector.x, 0.0), finite_or(vector.y, 0.0))
            }
            Self::Color(color) => {
                Vec2::new(clamp01(finite_or(color.r, 0.0)), clamp01(finite_or(color.g, 0.0)))
            }
        }
    }

    /// Color view: scalars become gray, vectors use x/y as red/green.
    pub fn as_color(&self) -> Color {
        match self {
            Self::Scalar(value) => {
                let gray = clamp01(finite_or(*value, 0.0));
                Color::rgba(gray, gray, gray, 1.0)
            }
            Self::Vector(vector) => Color::rgba(
                clamp01(finite_or(vector.x, 0.0)),
                clamp01(finite_or(vector.y, 0.0)),
                0.0,
                1.0,
            ),
            Self::Color(color) => Color::rgba(
                clamp01(finite_or(color.r, 0.0)),
                clamp01(finite_or(color.g, 0.0)),
                clamp01(finite_or(color.b, 0.0)),
                clamp01(finite_or(color.a, 0.0)),
            ),
        }
    }
}

/// What an animation drives on its surface.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MotionProperty {
    Position,
    Scale,
    Rotation,
    Opacity,
    Color,
    Blur,
    Distortion,
    Lighting,
    MaterialBlend,
    BorderWidth,
    Shadow,
    ContentScale,
    ContentInset,
}

impl MotionProperty {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Position => "position",
            Self::Scale => "scale",
            Self::Rotation => "rotation",
            Self::Opacity => "opacity",
            Self::Color => "color",
            Self::Blur => "blur",
            Self::Distortion => "distortion",
            Self::Lighting => "lighting",
            Self::MaterialBlend => "material-blend",
            Self::BorderWidth => "border-width",
            Self::Shadow => "shadow",
            Self::ContentScale => "content-scale",
            Self::ContentInset => "content-inset",
        }
    }
}

/// Lifecycle of one animation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AnimationState {
    Running,
    Paused,
    Completed,
    Cancelled,
}

impl AnimationState {
    /// Whether no further work is needed for this animation.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// One tracked animation. All fields are private; read them through the
/// accessors.
#[derive(Clone, Debug)]
pub struct Animation {
    id: AnimationId,
    owner: Option<SurfaceId>,
    property: MotionProperty,
    from: AnimatedValue,
    to: AnimatedValue,
    current: AnimatedValue,
    elapsed_ms: f32,
    duration_ms: f32,
    easing: Easing,
    state: AnimationState,
    direction: f32,
    spring: Option<Spring>,
    completion_queued: bool,
}

impl Animation {
    pub fn id(&self) -> AnimationId {
        self.id
    }

    pub fn owner(&self) -> Option<SurfaceId> {
        self.owner
    }

    pub fn property(&self) -> MotionProperty {
        self.property
    }

    pub fn from(&self) -> AnimatedValue {
        self.from
    }

    pub fn to(&self) -> AnimatedValue {
        self.to
    }

    pub fn current(&self) -> AnimatedValue {
        self.current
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

    pub fn state(&self) -> AnimationState {
        self.state
    }

    /// Playback direction: `1` forward, `-1` after a reversal.
    pub fn direction(&self) -> f32 {
        self.direction
    }

    /// Owned spring for spring-driven animations.
    pub fn spring(&self) -> Option<&Spring> {
        self.spring.as_ref()
    }

    /// Whether the completion (or cancellation) was already reported.
    pub fn completion_queued(&self) -> bool {
        self.completion_queued
    }

    /// Linear progress in `0..=1`.
    pub fn progress(&self) -> f32 {
        if let Some(spring) = self.spring.as_ref() {
            clamp01(spring.value())
        } else if self.duration_ms <= 0.0 {
            1.0
        } else {
            clamp01(self.elapsed_ms / self.duration_ms)
        }
    }

    pub fn is_running(&self) -> bool {
        self.state == AnimationState::Running
    }

    pub fn is_terminal(&self) -> bool {
        self.state.is_terminal()
    }
}

/// Bounded animation framework.
pub struct MotionEngine {
    animations: Vec<Animation>,
    next_id: u32,
    max_animations: usize,
    completions: Vec<AnimationId>,
    dropped_completions: u32,
    applied: u64,
    orphaned: u32,
}

impl MotionEngine {
    /// Creates an empty engine at the hard animation bound.
    pub fn new() -> Self {
        Self {
            animations: Vec::new(),
            next_id: 1,
            max_animations: MAX_ANIMATIONS,
            completions: Vec::new(),
            dropped_completions: 0,
            applied: 0,
            orphaned: 0,
        }
    }

    /// Starts a keyframe animation. Returns `None` when the bound is reached.
    pub fn start(
        &mut self,
        owner: Option<SurfaceId>,
        property: MotionProperty,
        from: AnimatedValue,
        to: AnimatedValue,
        duration_ms: f32,
        easing: Easing,
    ) -> Option<AnimationId> {
        self.push_animation(
            owner,
            property,
            from,
            to,
            clamp(finite_or(duration_ms, 0.0), 0.0, MAX_DURATION_MS),
            easing,
            None,
        )
    }

    /// Starts a spring-driven animation. The spring integrates normalized
    /// progress between `from` and `to`, so any value shape works.
    pub fn start_spring(
        &mut self,
        owner: Option<SurfaceId>,
        property: MotionProperty,
        from: AnimatedValue,
        to: AnimatedValue,
        settings: SpringSettings,
    ) -> Option<AnimationId> {
        let mut spring = Spring::new(0.0, settings);
        spring.set_target(1.0);
        self.push_animation(owner, property, from, to, 0.0, Easing::Linear, Some(spring))
    }

    /// Pauses a running animation.
    pub fn pause(&mut self, id: AnimationId) -> bool {
        match self.find_mut(id) {
            Some(animation) if animation.state == AnimationState::Running => {
                animation.state = AnimationState::Paused;
                true
            }
            _ => false,
        }
    }

    /// Resumes a paused animation.
    pub fn resume(&mut self, id: AnimationId) -> bool {
        match self.find_mut(id) {
            Some(animation) if animation.state == AnimationState::Paused => {
                animation.state = AnimationState::Running;
                true
            }
            _ => false,
        }
    }

    /// Cancels an animation. The cancellation event is emitted on the next
    /// update, which also reclaims the slot.
    pub fn cancel(&mut self, id: AnimationId) -> bool {
        match self.find_mut(id) {
            Some(animation) if !animation.state.is_terminal() => {
                animation.state = AnimationState::Cancelled;
                animation.completion_queued = false;
                true
            }
            _ => false,
        }
    }

    /// Reverses an animation in place: swaps the endpoints, mirrors the elapsed
    /// time and flips the direction.
    pub fn reverse(&mut self, id: AnimationId) -> bool {
        let Some(animation) = self.find_mut(id) else {
            return false;
        };
        if animation.state.is_terminal() {
            return false;
        }
        core::mem::swap(&mut animation.from, &mut animation.to);
        animation.elapsed_ms = (animation.duration_ms - animation.elapsed_ms).max(0.0);
        animation.direction = -animation.direction;
        animation.completion_queued = false;
        if let Some(spring) = animation.spring.as_mut() {
            let progress = clamp01(spring.value());
            let velocity = -spring.velocity();
            spring.interrupt(1.0 - progress, velocity);
            spring.set_target(1.0);
        }
        true
    }

    /// Retargets a live animation from its current value. The remaining
    /// duration is kept (with a floor so the change stays visible).
    pub fn retarget(&mut self, id: AnimationId, to: AnimatedValue) -> bool {
        let to = to.sanitized();
        let Some(animation) = self.find_mut(id) else {
            return false;
        };
        if animation.state.is_terminal() {
            return false;
        }
        let remaining = (animation.duration_ms - animation.elapsed_ms).max(0.0);
        animation.from = animation.current;
        animation.to = to;
        animation.elapsed_ms = 0.0;
        animation.duration_ms = remaining.max(MIN_RETARGET_MS);
        animation.completion_queued = false;
        if let Some(spring) = animation.spring.as_mut() {
            let velocity = spring.velocity();
            spring.interrupt(0.0, velocity);
            spring.set_target(1.0);
        }
        true
    }

    /// Copies finished animation ids into `output`, removing them from the
    /// internal queue. Returns how many were written.
    pub fn drain_completions(&mut self, output: &mut [AnimationId]) -> usize {
        let count = self.completions.len().min(output.len());
        if count == 0 {
            return 0;
        }
        for (slot, id) in output.iter_mut().zip(self.completions.drain(..count)) {
            *slot = id;
        }
        count
    }

    /// Number of live animations (running or paused).
    pub fn active_count(&self) -> usize {
        self.animations.iter().filter(|animation| !animation.state.is_terminal()).count()
    }

    /// Looks up an animation by id.
    pub fn animation(&self, id: AnimationId) -> Option<&Animation> {
        self.animations.iter().find(|animation| animation.id == id)
    }

    /// Completions dropped because the bounded queue was full.
    pub fn dropped_completions(&self) -> u32 {
        self.dropped_completions
    }

    /// Number of property applications written to surfaces.
    pub fn applied(&self) -> u64 {
        self.applied
    }

    /// Animations removed because their surface disappeared.
    pub fn orphaned(&self) -> u32 {
        self.orphaned
    }

    fn find_mut(&mut self, id: AnimationId) -> Option<&mut Animation> {
        self.animations.iter_mut().find(|animation| animation.id == id)
    }

    /// Drops already-reported terminal animations so their slots can be
    /// reused without waiting for the next update.
    fn prune_reported(&mut self) {
        if self.animations.len() >= self.max_animations {
            self.animations
                .retain(|animation| !(animation.state.is_terminal() && animation.completion_queued));
        }
    }

    fn allocate_id(&mut self) -> AnimationId {
        let mut raw = self.next_id.max(1);
        let mut attempts = 0usize;
        while self.animations.iter().any(|animation| animation.id.0 == raw)
            && attempts <= self.animations.len()
        {
            raw = raw.wrapping_add(1).max(1);
            attempts += 1;
        }
        self.next_id = raw.wrapping_add(1).max(1);
        AnimationId(raw)
    }

    #[allow(clippy::too_many_arguments)]
    fn push_animation(
        &mut self,
        owner: Option<SurfaceId>,
        property: MotionProperty,
        from: AnimatedValue,
        to: AnimatedValue,
        duration_ms: f32,
        easing: Easing,
        spring: Option<Spring>,
    ) -> Option<AnimationId> {
        self.prune_reported();
        if self.animations.len() >= self.max_animations {
            return None;
        }
        let id = self.allocate_id();
        let from = from.sanitized();
        self.animations.push(Animation {
            id,
            owner,
            property,
            from,
            to: to.sanitized(),
            current: from,
            elapsed_ms: 0.0,
            duration_ms,
            easing,
            state: AnimationState::Running,
            direction: 1.0,
            spring,
            completion_queued: false,
        });
        Some(id)
    }
}

impl Default for MotionEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Subengine for MotionEngine {
    fn id(&self) -> SubengineId {
        SubengineId::Motion
    }

    fn requirements(&self) -> SubengineRequirements {
        SubengineRequirements { surfaces: true, ..SubengineRequirements::default() }
    }

    fn init(&mut self, ctx: &mut EngineContext<'_>) -> Result<(), EngineError> {
        self.max_animations = ctx.config.motion.max_animations.min(MAX_ANIMATIONS);
        self.animations.clear();
        self.completions.clear();
        self.dropped_completions = 0;
        self.applied = 0;
        self.orphaned = 0;
        if self.animations.capacity() < self.max_animations {
            self.animations.reserve(self.max_animations);
        }
        let completion_capacity = ctx.config.motion.completion_queue.min(MAX_FRAME_EVENTS);
        if self.completions.capacity() < completion_capacity {
            self.completions.reserve(completion_capacity);
        }
        Ok(())
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        // Configuration may change at runtime; the bound always reflects it.
        self.max_animations = ctx.config.motion.max_animations.min(MAX_ANIMATIONS);
        let reduced = frame.reduced_motion || frame.settings.reduced_motion;
        let quality_off =
            !ctx.config.enabled || !ctx.config.quality.animation.enabled();
        let motion_scale = clamp(frame.settings.motion_scale, 0.0, 2.0);
        let base_dt_ms = clamp(frame.delta_ms, 0.0, 100.0);
        let background = frame.background || frame.settings.background;
        let completion_capacity = ctx.config.motion.completion_queue.min(MAX_FRAME_EVENTS);

        let mut index = 0usize;
        while index < self.animations.len() {
            // Orphan cleanup first: a dead owner makes every later step
            // pointless, and the id must not linger in the pool.
            if let Some(owner) = self.animations[index].owner {
                if !ctx.surface_exists(owner) {
                    let id = self.animations[index].id;
                    self.animations[index].state = AnimationState::Cancelled;
                    self.animations[index].completion_queued = true;
                    self.orphaned = self.orphaned.saturating_add(1);
                    ctx.emit(EngineEvent::AnimationCancelled(id));
                    index += 1;
                    continue;
                }
            }

            match self.animations[index].state {
                AnimationState::Paused => {
                    index += 1;
                    continue;
                }
                AnimationState::Completed | AnimationState::Cancelled => {
                    // Externally cancelled animations are reported once here.
                    let id = self.animations[index].id;
                    let completed =
                        self.animations[index].state == AnimationState::Completed;
                    if !self.animations[index].completion_queued {
                        self.animations[index].completion_queued = true;
                        if completed {
                            if completion_capacity > 0
                                && self.completions.len() < completion_capacity
                            {
                                self.completions.push(id);
                            } else {
                                self.dropped_completions =
                                    self.dropped_completions.saturating_add(1);
                            }
                            ctx.emit(EngineEvent::AnimationCompleted(id));
                        } else {
                            ctx.emit(EngineEvent::AnimationCancelled(id));
                        }
                    }
                    index += 1;
                    continue;
                }
                AnimationState::Running => {}
            }

            let owner = self.animations[index].owner;
            let focused = match owner {
                None => true,
                Some(surface) => {
                    frame.focus.focused_surface == Some(surface)
                        || frame.active_window.is_some_and(|window| {
                            window.focused && window.surface == Some(surface)
                        })
                }
            };
            // In the background, unfocused owners keep only a slow decay so
            // their animations still finish, but the visual is not applied
            // until they come back.
            let applying = !background || focused;
            let scale =
                if applying { motion_scale } else { motion_scale * BACKGROUND_DECAY };
            let dt_ms = base_dt_ms * scale;
            let instant = reduced || quality_off || motion_scale <= 0.0;
            let mut finished = false;

            if instant {
                let to = self.animations[index].to;
                let duration = self.animations[index].duration_ms;
                self.animations[index].current = to;
                self.animations[index].elapsed_ms = duration;
                if let Some(spring) = self.animations[index].spring.as_mut() {
                    spring.snap();
                }
                finished = true;
            } else if self.animations[index].spring.is_some() {
                let from = self.animations[index].from;
                let to = self.animations[index].to;
                let mut progress = 1.0f32;
                let mut moving = false;
                if let Some(spring) = self.animations[index].spring.as_mut() {
                    moving = spring.step(dt_ms / 1000.0);
                    progress = clamp01(spring.value());
                }
                self.animations[index].elapsed_ms = clamp(
                    self.animations[index].elapsed_ms + dt_ms,
                    0.0,
                    MAX_DURATION_MS,
                );
                self.animations[index].current = AnimatedValue::lerp(from, to, progress);
                if !moving || progress >= 1.0 {
                    finished = true;
                }
            } else {
                let duration = self.animations[index].duration_ms;
                let elapsed = self.animations[index].elapsed_ms + dt_ms;
                let t = if duration <= 0.0 {
                    1.0
                } else {
                    clamp01(elapsed / duration)
                };
                let eased = self.animations[index].easing.evaluate(t);
                let from = self.animations[index].from;
                let to = self.animations[index].to;
                self.animations[index].current = AnimatedValue::lerp(from, to, eased);
                self.animations[index].elapsed_ms =
                    if duration > 0.0 { elapsed.min(duration) } else { 0.0 };
                if t >= 1.0 {
                    finished = true;
                }
            }

            if finished {
                let to = self.animations[index].to;
                self.animations[index].current = to;
            }

            let current = self.animations[index].current;
            let property = self.animations[index].property;
            if let Some(owner) = owner {
                if applying || finished {
                    if let Some(surface) = ctx.surface_mut(owner) {
                        apply_property(surface, property, &current);
                        self.applied = self.applied.saturating_add(1);
                    }
                }
            }

            if finished {
                let id = self.animations[index].id;
                self.animations[index].state = AnimationState::Completed;
                if !self.animations[index].completion_queued {
                    self.animations[index].completion_queued = true;
                    if completion_capacity > 0
                        && self.completions.len() < completion_capacity
                    {
                        self.completions.push(id);
                    } else {
                        self.dropped_completions =
                            self.dropped_completions.saturating_add(1);
                    }
                    ctx.emit(EngineEvent::AnimationCompleted(id));
                }
            }
            index += 1;
        }
        // Stable compaction: animation order is the application order, so
        // "last applied wins" keeps holding.
        self.animations.retain(|animation| !animation.state.is_terminal());
    }

    fn shutdown(&mut self, _ctx: &mut EngineContext<'_>) {
        self.animations.clear();
        self.completions.clear();
        self.next_id = 1;
        self.dropped_completions = 0;
        self.applied = 0;
        self.orphaned = 0;
    }
}

/// Writes one animated value into the surface visual. Every write is clamped
/// and marks the surface dirty.
fn apply_property(surface: &mut GlassSurface, property: MotionProperty, value: &AnimatedValue) {
    match property {
        MotionProperty::Position => {
            surface.visual.offset += value.as_vector();
        }
        MotionProperty::Scale => {
            let factor = value.as_scalar();
            surface.visual.scale = clamp(surface.visual.scale * factor, 0.0, 8.0);
        }
        MotionProperty::Rotation => {
            surface.visual.rotation = clamp(value.as_scalar(), -1_000.0, 1_000.0);
        }
        MotionProperty::Opacity => {
            surface.opacity = clamp01(value.as_scalar());
        }
        MotionProperty::Color => {
            surface.visual.sample.tint = value.as_color();
        }
        MotionProperty::Blur => {
            surface.visual.sample.blur = clamp01(value.as_scalar());
        }
        MotionProperty::Distortion => {
            surface.visual.sample.refraction = clamp01(value.as_scalar());
        }
        MotionProperty::Lighting => {
            surface.visual.sample.highlight = clamp01(value.as_scalar());
        }
        MotionProperty::MaterialBlend => {
            surface.visual.sample.opacity = clamp01(value.as_scalar());
        }
        MotionProperty::BorderWidth => {
            surface.visual.border_width = clamp(value.as_scalar(), 0.0, 64.0);
        }
        MotionProperty::Shadow => {
            surface.visual.shadow = clamp01(value.as_scalar());
        }
        MotionProperty::ContentScale => {
            surface.visual.content_scale = clamp(value.as_scalar(), 0.0, 8.0);
        }
        MotionProperty::ContentInset => {
            surface.visual.content_inset = clamp(value.as_scalar(), 0.0, 4_096.0);
        }
    }
    surface.dirty = true;
}
