//! Spring subengine: the shared physical motion foundation.
//!
//! [`Spring`] is a damped harmonic oscillator integrated with semi-implicit
//! Euler in fixed substeps, so its behaviour does not depend on the display
//! refresh rate. Underdamped, critically damped and overdamped motion all fall
//! out of the same equation; no special cases are needed.
//!
//! [`SpringEngine`] owns a bounded pool of springs keyed by [`SpringId`]. Other
//! subengines use the pool (or embed a [`Spring`] directly) instead of growing
//! their own integrators, which keeps the physical feel of the whole desktop
//! consistent. Every value is validated: a NaN or infinite input can never
//! poison the simulation, and a settled spring snaps exactly onto its target.

// Re-exported so `subengines::spring::SpringSettings` stays a valid path for
// the public API facade and for subengines that embed a spring.
pub use crate::glassy::config::SpringSettings;
use crate::glassy::context::EngineContext;
use crate::glassy::frame::FrameContext;
use crate::glassy::limits::MAX_SPRINGS;
use crate::glassy::math::{clamp, finite_or};
use crate::glassy::types::SpringId;
use crate::glassy::{Subengine, SubengineId, SubengineRequirements};
use alloc::collections::BTreeMap;

/// Hard cap on integration substeps per [`Spring::step`] call. More substeps
/// only buy accuracy; the cap keeps one bad frame from becoming a stall.
const MAX_SUBSTEPS: usize = 8;

/// A scalar spring-damper integrator.
///
/// The shared physical primitive used by the motion, window physics, dock and
/// transition subengines. State is finite at all times: non-finite inputs are
/// rejected and the previous state is kept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    position: f32,
    velocity: f32,
    target: f32,
    settings: SpringSettings,
}

impl Spring {
    /// Creates a spring resting at `initial`, with `initial` as its target.
    pub fn new(initial: f32, settings: SpringSettings) -> Self {
        let mut settings = settings;
        settings.validate();
        let position = finite_or(initial, 0.0);
        Self { position, velocity: 0.0, target: position, settings }
    }

    /// Creates a spring at `initial` already moving at `velocity`.
    pub fn with_velocity(initial: f32, velocity: f32, settings: SpringSettings) -> Self {
        let mut spring = Self::new(initial, settings);
        spring.velocity = clamp(
            finite_or(velocity, 0.0),
            -spring.settings.max_velocity,
            spring.settings.max_velocity,
        );
        spring
    }

    /// Current position.
    #[inline]
    pub fn value(&self) -> f32 {
        self.position
    }

    /// Current velocity in units per second.
    #[inline]
    pub fn velocity(&self) -> f32 {
        self.velocity
    }

    /// Current target.
    #[inline]
    pub fn target(&self) -> f32 {
        self.target
    }

    /// Moves the target. Non-finite targets are ignored.
    pub fn set_target(&mut self, target: f32) {
        self.target = finite_or(target, self.target);
    }

    /// Changes the target while keeping both position and velocity, so an
    /// in-flight motion bends toward the new goal instead of restarting.
    pub fn retarget(&mut self, target: f32) {
        self.set_target(target);
    }

    /// Advances the spring by `dt_secs`. Returns true while it is moving.
    ///
    /// The step is split into at most eight equal substeps, none longer than
    /// `settings.max_substep_secs`. Time beyond that window is dropped rather
    /// than integrated with an unstable step.
    pub fn step(&mut self, dt_secs: f32) -> bool {
        if self.is_settled() {
            self.snap();
            return false;
        }
        let dt = clamp(
            dt_secs,
            0.0,
            self.settings.max_substep_secs * MAX_SUBSTEPS as f32,
        );
        if dt <= 0.0 {
            return true;
        }
        let mut substeps = 1usize;
        while substeps < MAX_SUBSTEPS
            && (substeps as f32) * self.settings.max_substep_secs < dt
        {
            substeps += 1;
        }
        let h = dt / substeps as f32;
        let mut index = 0;
        while index < substeps {
            index += 1;
            let previous_position = self.position;
            let previous_velocity = self.velocity;
            let displacement = self.position - self.target;
            let acceleration = (-self.settings.stiffness * displacement
                - self.settings.damping * self.velocity)
                / self.settings.mass;
            let velocity = self.velocity + acceleration * h;
            if velocity.is_nan() {
                // Reject the bad substep: keep the last good state.
                self.position = previous_position;
                self.velocity = previous_velocity;
                break;
            }
            // Infinite intermediate values (from extreme but finite inputs)
            // are clamped; NaN is the only value that poisons the state.
            self.velocity =
                clamp(velocity, -self.settings.max_velocity, self.settings.max_velocity);
            let position = self.position + self.velocity * h;
            if !position.is_finite() {
                self.position = previous_position;
                self.velocity = previous_velocity;
                break;
            }
            self.position = position;
            if self.is_settled() {
                self.snap();
                return false;
            }
        }
        !self.is_settled()
    }

    /// True when the spring is close enough to rest to be snapped.
    #[inline]
    pub fn is_settled(&self) -> bool {
        let threshold = self.settings.rest_threshold;
        (self.position - self.target).abs() < threshold
            && self.velocity.abs() < threshold * 10.0
    }

    /// Jumps onto the target and stops.
    pub fn snap(&mut self) {
        self.position = self.target;
        self.velocity = 0.0;
    }

    /// Damping ratio: below 1 is bouncy, 1 is critical, above 1 is sluggish.
    pub fn damping_ratio(&self) -> f32 {
        self.settings.damping_ratio()
    }

    /// Replaces position and velocity, e.g. when a gesture hands off to a
    /// spring. Non-finite values keep the previous state.
    pub fn interrupt(&mut self, position: f32, velocity: f32) {
        self.position = finite_or(position, self.position);
        self.velocity = clamp(
            finite_or(velocity, 0.0),
            -self.settings.max_velocity,
            self.settings.max_velocity,
        );
    }
}

/// Bounded pool of springs shared by the simulation phase.
pub struct SpringEngine {
    springs: BTreeMap<SpringId, Spring>,
    next_id: u32,
    steps: u64,
    max_springs: usize,
}

impl SpringEngine {
    /// Creates an empty pool at the engine-wide spring bound.
    pub fn new() -> Self {
        Self {
            springs: BTreeMap::new(),
            next_id: 1,
            steps: 0,
            max_springs: MAX_SPRINGS,
        }
    }

    /// Registers a spring. Returns `None` when the pool is full.
    pub fn create(&mut self, initial: f32, settings: SpringSettings) -> Option<SpringId> {
        if self.springs.len() >= self.max_springs {
            return None;
        }
        let mut raw = self.next_id.max(1);
        let mut attempts = 0usize;
        while self.springs.contains_key(&SpringId(raw)) && attempts <= self.springs.len() {
            raw = raw.wrapping_add(1).max(1);
            attempts += 1;
        }
        self.next_id = raw.wrapping_add(1).max(1);
        let id = SpringId(raw);
        self.springs.insert(id, Spring::new(initial, settings));
        Some(id)
    }

    /// Removes a spring. Returns whether it existed.
    pub fn remove(&mut self, id: SpringId) -> bool {
        self.springs.remove(&id).is_some()
    }

    pub fn get(&self, id: SpringId) -> Option<&Spring> {
        self.springs.get(&id)
    }

    pub fn get_mut(&mut self, id: SpringId) -> Option<&mut Spring> {
        self.springs.get_mut(&id)
    }

    /// Retargets a pooled spring. Returns false for an unknown id.
    pub fn retarget(&mut self, id: SpringId, target: f32) -> bool {
        match self.springs.get_mut(&id) {
            Some(spring) => {
                spring.retarget(target);
                true
            }
            None => false,
        }
    }

    /// Current value of a pooled spring.
    pub fn value(&self, id: SpringId) -> Option<f32> {
        self.springs.get(&id).map(|spring| spring.value())
    }

    /// Number of springs still moving.
    pub fn active_count(&self) -> usize {
        self.springs.values().filter(|spring| !spring.is_settled()).count()
    }

    /// Integrates every pooled spring by `dt_secs` (clamped for stability).
    pub fn step_all(&mut self, dt_secs: f32) {
        let dt = clamp(dt_secs, 0.0, 0.05);
        if dt <= 0.0 {
            return;
        }
        self.steps = self.steps.saturating_add(1);
        for spring in self.springs.values_mut() {
            spring.step(dt);
        }
    }

    /// Drops every pooled spring.
    pub fn clear(&mut self) {
        self.springs.clear();
    }

    pub fn len(&self) -> usize {
        self.springs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.springs.is_empty()
    }

    /// Number of integration passes performed so far.
    pub fn steps(&self) -> u64 {
        self.steps
    }
}

impl Default for SpringEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Subengine for SpringEngine {
    fn id(&self) -> SubengineId {
        SubengineId::Spring
    }

    fn requirements(&self) -> SubengineRequirements {
        SubengineRequirements::default()
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        // Reduced motion (or animation quality disabled) removes motion
        // entirely: settle every spring on its target instead of integrating.
        if frame.reduced_motion
            || frame.settings.reduced_motion
            || !ctx.config.enabled
            || !ctx.config.quality.animation.enabled()
        {
            for spring in self.springs.values_mut() {
                spring.snap();
            }
            return;
        }
        // Nothing is visible while the desktop is in the background; freeze
        // the simulation and resume exactly where it stopped.
        if frame.background || frame.settings.background {
            return;
        }
        self.step_all(frame.delta_secs);
    }

    fn shutdown(&mut self, _ctx: &mut EngineContext<'_>) {
        self.clear();
        self.next_id = 1;
        self.steps = 0;
    }
}
