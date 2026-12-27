//! Window physics subengine.
//!
//! A consistent, predictable motion model for native window dragging,
//! resizing, momentum, edge snapping and settling. The engine owns a bounded
//! set of [`WindowBody`] values and integrates them with fixed-step,
//! semi-implicit Euler springs, so the same gesture produces the same motion
//! at any refresh rate. Nothing here allocates.

use crate::glassy::config::SpringSettings;
use crate::glassy::context::EngineContext;
use crate::glassy::frame::FrameContext;
use crate::glassy::limits::{MAX_SURFACE_DIMENSION, MAX_TRACKED_WINDOWS};
use crate::glassy::math::{clamp, smoothing_alpha, sqrt, Rect, Vec2};
use crate::glassy::types::{Edge, SurfaceId};
use crate::glassy::{Subengine, SubengineId, SubengineRequirements};

/// Smallest window the physics model will produce.
const MIN_SIZE: Vec2 = Vec2::new(64.0, 32.0);
/// Upper bound on integration substeps per body per frame.
const MAX_SUBSTEPS: u32 = 8;
/// Stiffness multiplier while dragging: stiff enough to follow the pointer,
/// soft enough that the window keeps a sense of weight.
const DRAG_STIFFNESS_SCALE: f32 = 6.0;
/// Floor for the drag stiffness so light profiles still track the pointer.
const DRAG_MIN_STIFFNESS: f32 = 1_800.0;
/// Damping ratio floor for free motion. Below this a spring visibly wobbles.
const MIN_DAMPING_RATIO: f32 = 0.7;

/// One simulated native window.
///
/// All fields are public read-only state: the host inspects them after a frame
/// but drives changes through [`WindowPhysicsEngine`] methods so the spring
/// state stays consistent.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct WindowBody {
    /// Host window identifier.
    pub id: u32,
    /// Optional glass surface linked to this window (set from the focused
    /// window's surface when available).
    pub surface: Option<SurfaceId>,
    /// Current top-left position in display pixels.
    pub position: Vec2,
    /// Current size in display pixels.
    pub size: Vec2,
    /// Position the spring is pulling toward.
    pub target: Vec2,
    /// Size the resize interpolation is pulling toward.
    pub size_target: Vec2,
    /// Linear velocity in pixels per second.
    pub velocity: Vec2,
    /// Whether a drag gesture is in progress.
    pub dragging: bool,
    /// Pointer offset from the window origin captured at drag start.
    pub drag_offset: Vec2,
    /// Display edge the window is currently attracted to.
    pub snap: Option<Edge>,
    /// Whether this window is the focused one.
    pub focused: bool,
    /// Whether the body is at rest (position, size and velocity converged).
    pub settled: bool,
}

impl WindowBody {
    fn new(id: u32, position: Vec2, size: Vec2) -> Self {
        Self {
            id,
            surface: None,
            position,
            size,
            target: position,
            size_target: size,
            velocity: Vec2::ZERO,
            dragging: false,
            drag_offset: Vec2::ZERO,
            snap: None,
            focused: false,
            settled: true,
        }
    }
}

/// Bounded window physics model shared by the compositor and Glassy Engine.
#[derive(Clone, Debug)]
pub struct WindowPhysicsEngine {
    bodies: [Option<WindowBody>; MAX_TRACKED_WINDOWS],
    count: usize,
    display: Rect,
    last_pointer: Vec2,
    /// Cached `window_physics.momentum` so the configuration-free `end_drag`
    /// entry point still honours the active configuration.
    momentum: f32,
}

impl WindowPhysicsEngine {
    /// Creates an empty model sized for the fallback display. The real display
    /// is supplied by the first frame.
    pub fn new() -> Self {
        Self {
            bodies: [None; MAX_TRACKED_WINDOWS],
            count: 0,
            display: {
                let d = crate::glassy::frame::DisplayInfo::live();
                Rect::new(0.0, 0.0, d.width as f32, d.height as f32)
            },
            last_pointer: Vec2::ZERO,
            momentum: 0.25,
        }
    }

    /// Starts tracking a window. Returns false when the table is full.
    ///
    /// Re-tracking an existing id re-anchors it to the supplied geometry
    /// (ignored while the window is being dragged) and returns true. Geometry
    /// is sanitized here and clamped to the display on the next frame.
    pub fn track(&mut self, id: u32, position: Vec2, size: Vec2) -> bool {
        let size = sanitize_size(finite_vec(size, MIN_SIZE));
        let position = finite_vec(position, Vec2::ZERO);

        if let Some(body) = self.body_mut(id) {
            if !body.dragging {
                body.position = position;
                body.size = size;
                body.target = position;
                body.size_target = size;
                body.velocity = Vec2::ZERO;
                body.settled = true;
            }
            return true;
        }

        if self.count >= MAX_TRACKED_WINDOWS {
            return false;
        }
        for slot in &mut self.bodies {
            if slot.is_none() {
                *slot = Some(WindowBody::new(id, position, size));
                self.count += 1;
                return true;
            }
        }
        false
    }

    /// Stops tracking a window.
    pub fn untrack(&mut self, id: u32) {
        for slot in &mut self.bodies {
            if let Some(body) = slot {
                if body.id == id {
                    *slot = None;
                    self.count = self.count.saturating_sub(1);
                    return;
                }
            }
        }
    }

    /// Begins a drag gesture at `pointer`. Returns false when the window is not
    /// tracked.
    pub fn begin_drag(&mut self, id: u32, pointer: Vec2) -> bool {
        let pointer = finite_vec(pointer, self.last_pointer);
        let Some(body) = self.body_mut(id) else {
            return false;
        };
        body.dragging = true;
        body.drag_offset = pointer - body.position;
        body.target = body.position;
        body.velocity = Vec2::ZERO;
        body.snap = None;
        body.settled = false;
        self.last_pointer = pointer;
        true
    }

    /// Moves the drag target with the pointer.
    pub fn update_drag(&mut self, id: u32, pointer: Vec2) {
        let display = self.display;
        let pointer = finite_vec(pointer, self.last_pointer);
        if let Some(body) = self.body_mut(id) {
            if body.dragging {
                body.target = clamp_position(pointer - body.drag_offset, body.size, display);
                body.settled = false;
            }
        }
    }

    /// Ends a drag gesture, projecting the release velocity into a momentum
    /// target the spring coasts toward.
    pub fn end_drag(&mut self, id: u32) {
        let display = self.display;
        let momentum = self.momentum;
        if let Some(body) = self.body_mut(id) {
            if !body.dragging {
                return;
            }
            body.dragging = false;
            body.snap = None;
            let projected = body.position + body.velocity * momentum;
            body.target = clamp_position(projected, body.size, display);
            body.settled = body.target.distance_sq(body.position) <= 0.25
                && body.velocity.length_sq() <= 1.0;
            if body.settled {
                body.velocity = Vec2::ZERO;
                body.target = body.position;
            }
        }
    }

    /// Sets the position target of a tracked window.
    pub fn set_target(&mut self, id: u32, position: Vec2) {
        let display = self.display;
        if let Some(body) = self.body_mut(id) {
            body.target = clamp_position(finite_vec(position, body.position), body.size, display);
            body.settled = false;
        }
    }

    /// Sets the size target of a tracked window.
    pub fn set_size_target(&mut self, id: u32, size: Vec2) {
        let display = self.display;
        if let Some(body) = self.body_mut(id) {
            body.size_target = clamp_size(finite_vec(size, body.size), display);
            body.settled = false;
        }
    }

    /// Integrates one dragging body immediately.
    ///
    /// Event-driven hosts (a window server handling a motion event between
    /// frames) cannot wait for the next pipeline step, so the drag spring is
    /// advanced here with a bounded substep count. The subsequent frame update
    /// simply continues from the new state. Returns the resolved origin.
    pub fn step_drag_now(
        &mut self,
        id: u32,
        dt_secs: f32,
        spring: SpringSettings,
        display: Rect,
    ) -> Option<Vec2> {
        let display = if display.is_finite() && display.w > 0.0 && display.h > 0.0 {
            display
        } else {
            self.display
        };
        if display.is_finite() && display.w > 0.0 && display.h > 0.0 {
            self.display = display;
        }
        let dt = clamp(dt_secs, 0.0, 1.0 / 30.0);
        let body = self.body_mut(id)?;
        if !body.dragging || dt <= 0.0 {
            return Some(body.position);
        }
        body.position = finite_vec(body.position, Vec2::ZERO);
        body.target = finite_vec(body.target, body.position);
        body.velocity = finite_vec(body.velocity, Vec2::ZERO);
        body.size = clamp_size(body.size, display);
        body.target = clamp_position(body.target, body.size, display);

        let mass = spring.mass.max(0.05);
        let stable = mass / (4.0 * dt.max(1.0e-4) * dt.max(1.0e-4));
        let stiffness = ((spring.stiffness * DRAG_STIFFNESS_SCALE).max(DRAG_MIN_STIFFNESS))
            .min(stable);
        let damping = 2.0 * sqrt(stiffness * mass);
        let steps = 4u32;
        let h = dt / steps as f32;
        let mut step = 0;
        while step < steps {
            integrate_spring(
                &mut body.position,
                &mut body.velocity,
                body.target,
                stiffness,
                damping,
                mass,
                h,
                spring.max_velocity.max(0.0),
            );
            step += 1;
        }
        body.position = clamp_position(body.position, body.size, display);
        body.velocity = body.velocity.clamp_length(spring.max_velocity.max(0.0));
        Some(body.position)
    }

    /// Current position of a tracked window.
    pub fn position(&self, id: u32) -> Option<Vec2> {
        self.body(id).map(|body| body.position)
    }

    /// Current size of a tracked window.
    pub fn size(&self, id: u32) -> Option<Vec2> {
        self.body(id).map(|body| body.size)
    }

    /// Whether a tracked window is being dragged.
    pub fn is_dragging(&self, id: u32) -> bool {
        self.body(id).map(|body| body.dragging).unwrap_or(false)
    }

    /// Read-only view of a tracked window.
    pub fn body(&self, id: u32) -> Option<&WindowBody> {
        self.bodies
            .iter()
            .flatten()
            .find(|body| body.id == id)
    }

    /// Number of window bodies currently tracked.
    pub fn active_count(&self) -> usize {
        self.count
    }

    fn body_mut(&mut self, id: u32) -> Option<&mut WindowBody> {
        for slot in &mut self.bodies {
            if let Some(body) = slot {
                if body.id == id {
                    return Some(body);
                }
            }
        }
        None
    }
}

impl Default for WindowPhysicsEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Subengine for WindowPhysicsEngine {
    fn id(&self) -> SubengineId {
        SubengineId::WindowPhysics
    }

    fn requirements(&self) -> SubengineRequirements {
        // The model consumes host pointer input and configuration only; it
        // does not read the surface store or the material registry.
        SubengineRequirements::default()
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        let settings = ctx.config.window_physics;
        let spring = settings.spring;
        let max_velocity = settings.max_velocity.max(0.0);
        let snap_distance = settings.snap_distance.max(0.0);
        let edge_attraction = clamp(settings.edge_attraction, 0.0, 1.0);
        let max_wobble = settings.max_wobble.max(0.0);
        self.momentum = clamp(settings.momentum, 0.0, 1.0);

        let mut display = frame.display_rect();
        if !display.is_finite() || display.w <= 0.0 || display.h <= 0.0 {
            display = self.display;
        }
        self.display = display;

        let pointer = finite_vec(frame.pointer_input.position, self.last_pointer);
        let pointer_delta = pointer - self.last_pointer;
        let delta_secs = clamp(frame.delta_secs, 0.0, 0.05);
        let pointer_velocity = if delta_secs > 1.0e-4 {
            (pointer_delta / delta_secs).clamp_length(max_velocity)
        } else {
            Vec2::ZERO
        };

        let focus_id = frame.active_window.map(|active| active.window_id);
        let focus_surface = frame.active_window.and_then(|active| active.surface);
        // Motion quality: an explicit reduced-motion request or animation
        // quality "off" both collapse the simulation to direct following.
        let snap_motion =
            frame.reduced_motion || !ctx.config.quality.animation.enabled();
        let background = frame.background;

        let (mut steps, mut step_secs) = if frame.fixed_steps > 0 {
            (
                frame.fixed_steps.min(MAX_SUBSTEPS),
                clamp(frame.fixed_step_secs, 0.0, 1.0 / 60.0),
            )
        } else {
            (1, clamp(frame.delta_secs, 0.0, 1.0 / 60.0))
        };
        if background {
            // Background desktops get one cheap step instead of the full
            // fixed-step simulation.
            steps = 1;
            step_secs = delta_secs.min(1.0 / 60.0);
        }

        for slot in &mut self.bodies {
            let Some(body) = slot.as_mut() else {
                continue;
            };

            // Sanitize application-provided state before any arithmetic.
            body.position = finite_vec(body.position, Vec2::ZERO);
            body.size = finite_vec(body.size, MIN_SIZE);
            body.target = finite_vec(body.target, body.position);
            body.size_target = finite_vec(body.size_target, body.size);
            body.velocity = finite_vec(body.velocity, Vec2::ZERO);
            body.drag_offset = finite_vec(body.drag_offset, Vec2::ZERO);

            body.size = clamp_size(body.size, display);
            body.size_target = clamp_size(body.size_target, display);
            body.position = clamp_position(body.position, body.size, display);
            body.target = clamp_position(body.target, body.size, display);

            body.focused = focus_id == Some(body.id);
            if body.focused {
                if let Some(surface) = focus_surface {
                    body.surface = Some(surface);
                }
            }

            if body.dragging {
                body.target = clamp_position(pointer - body.drag_offset, body.size, display);
                // Pointer velocity gives the release momentum its direction;
                // blending keeps it from jittering on noisy input.
                body.velocity = body.velocity.lerp(pointer_velocity, 0.5);
                body.settled = false;
            }

            // Edge snapping: the target is pulled toward the nearest display
            // edge while it is inside the attraction zone, and released when
            // it leaves it.
            if snap_distance > 0.0 {
                if let Some(edge) = nearest_edge(body.target, body.size, display, snap_distance) {
                    body.snap = Some(edge);
                    let snapped = snapped_target(edge, body.target, body.size, display);
                    body.target = clamp_position(
                        body.target.lerp(snapped, edge_attraction),
                        body.size,
                        display,
                    );
                } else {
                    body.snap = None;
                }
            } else {
                body.snap = None;
            }

            let mass = spring.mass.max(0.05);
            let (stiffness, damping) = if body.dragging {
                // Very stiff, critically damped follow: immediate direction,
                // no wobble. Capped for the current step to keep explicit
                // integration stable.
                let stable = mass / (4.0 * step_secs.max(1.0e-4) * step_secs.max(1.0e-4));
                let stiffness = ((spring.stiffness * DRAG_STIFFNESS_SCALE)
                    .max(DRAG_MIN_STIFFNESS))
                .min(stable);
                (stiffness, 2.0 * sqrt(stiffness * mass))
            } else {
                let stiffness = spring.stiffness.max(1.0);
                let critical = 2.0 * sqrt(stiffness * mass);
                // Never allow less than the minimum damping ratio; a tighter
                // wobble budget forces critical damping.
                let min_ratio = if max_wobble <= 0.5 { 1.0 } else { MIN_DAMPING_RATIO };
                (stiffness, spring.damping.max(min_ratio * critical))
            };

            let size_rate = (sqrt(stiffness / mass) * 2.0).max(1.0);
            let mut step = 0;
            while step < steps {
                integrate_spring(
                    &mut body.position,
                    &mut body.velocity,
                    body.target,
                    stiffness,
                    damping,
                    mass,
                    step_secs,
                    max_velocity,
                );
                // The body stores only the linear velocity, so resize uses the
                // critically damped exponential response of the same spring.
                let alpha = smoothing_alpha(size_rate, step_secs);
                body.size = body.size.lerp(body.size_target, alpha);
                step += 1;
            }

            body.size = clamp_size(body.size, display);
            body.position = clamp_position(body.position, body.size, display);
            body.velocity = body.velocity.clamp_length(max_velocity);

            if snap_motion {
                body.size = clamp_size(body.size_target, display);
                body.position = clamp_position(body.target, body.size, display);
                body.target = body.position;
                body.velocity = Vec2::ZERO;
                body.settled = !body.dragging;
                continue;
            }

            if !body.dragging {
                let threshold = spring.rest_threshold.max(0.05);
                let distance = body.position.distance(body.target);
                let size_gap = body.size.distance(body.size_target);
                let speed = body.velocity.length();
                if distance <= threshold
                    && size_gap <= threshold
                    && speed <= (threshold * 100.0).max(1.0)
                {
                    body.position = body.target;
                    body.size = body.size_target;
                    body.velocity = Vec2::ZERO;
                    body.settled = true;
                } else {
                    body.settled = false;
                }
            }
        }

        self.last_pointer = pointer;
    }

    fn shutdown(&mut self, _ctx: &mut EngineContext<'_>) {
        self.bodies = [None; MAX_TRACKED_WINDOWS];
        self.count = 0;
        self.last_pointer = Vec2::ZERO;
    }
}

/// One semi-implicit Euler step of a damped spring on a 2D position.
#[allow(clippy::too_many_arguments)]
fn integrate_spring(
    position: &mut Vec2,
    velocity: &mut Vec2,
    target: Vec2,
    stiffness: f32,
    damping: f32,
    mass: f32,
    dt: f32,
    max_velocity: f32,
) {
    let dt = clamp(dt, 0.0, 1.0 / 60.0);
    if dt <= 0.0 {
        return;
    }
    let inv_mass = 1.0 / mass.max(0.05);
    let acceleration = (target - *position) * (stiffness * inv_mass)
        - *velocity * (damping * inv_mass);
    *velocity += acceleration * dt;
    *velocity = velocity.clamp_length(max_velocity);
    *position += *velocity * dt;
}

/// Replaces non-finite vectors with a safe fallback.
#[inline]
fn finite_vec(value: Vec2, fallback: Vec2) -> Vec2 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

/// Sanitizes a requested window size without assuming a display size yet.
fn sanitize_size(size: Vec2) -> Vec2 {
    Vec2::new(
        clamp(size.x, MIN_SIZE.x, MAX_SURFACE_DIMENSION),
        clamp(size.y, MIN_SIZE.y, MAX_SURFACE_DIMENSION),
    )
}

/// Clamps a size between the minimum window size and the display.
fn clamp_size(size: Vec2, display: Rect) -> Vec2 {
    let max = Vec2::new(display.w.max(1.0), display.h.max(1.0));
    let min = MIN_SIZE.min(max);
    Vec2::new(clamp(size.x, min.x, max.x), clamp(size.y, min.y, max.y))
}

/// Clamps a top-left position so the window stays fully inside the display.
fn clamp_position(position: Vec2, size: Vec2, display: Rect) -> Vec2 {
    let max_x = (display.w - size.x).max(0.0);
    let max_y = (display.h - size.y).max(0.0);
    Vec2::new(
        clamp(position.x, display.x, display.x + max_x),
        clamp(position.y, display.y, display.y + max_y),
    )
}

/// Nearest display edge within `threshold` of the window, if any.
fn nearest_edge(position: Vec2, size: Vec2, display: Rect, threshold: f32) -> Option<Edge> {
    if threshold <= 0.0 {
        return None;
    }
    let candidates = [
        (Edge::Left, position.x - display.x),
        (Edge::Right, display.right() - (position.x + size.x)),
        (Edge::Top, position.y - display.y),
        (Edge::Bottom, display.bottom() - (position.y + size.y)),
    ];
    let mut best: Option<(Edge, f32)> = None;
    for (edge, distance) in candidates {
        if distance <= threshold && best.map(|(_, current)| distance < current).unwrap_or(true) {
            best = Some((edge, distance));
        }
    }
    best.map(|(edge, _)| edge)
}

/// Position that places the window flush against `edge`.
fn snapped_target(edge: Edge, target: Vec2, size: Vec2, display: Rect) -> Vec2 {
    match edge {
        Edge::Left => Vec2::new(display.x, target.y),
        Edge::Right => Vec2::new(display.right() - size.x, target.y),
        Edge::Top => Vec2::new(target.x, display.y),
        Edge::Bottom => Vec2::new(target.x, display.bottom() - size.y),
    }
}
