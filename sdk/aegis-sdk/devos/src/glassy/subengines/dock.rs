//! Dock subengine: layout, hit testing, magnification and activation for the
//! desktop dock.
//!
//! The dock owns only bounded per-item state (at most [`MAX_DOCK_ITEMS`]).
//! Base item centers are derived from the configured pitch, never from the
//! magnified layout, so the magnification wave cannot feed back into itself.
//! The wave itself is the shared pure function of the magnification subengine.
//!
//! Layout uses the magnified widths when placing items: a center is advanced by
//! half of its own scaled width before and after, which keeps icons from
//! overlapping uncontrollably when the wave is strong.

use crate::glassy::{
    context::EngineContext,
    events::EngineEvent,
    frame::{DockFrame, FrameContext},
    limits::{MAX_COORDINATE, MAX_DOCK_ITEMS, MAX_SURFACE_DIMENSION},
    math::{approach, clamp, clamp01, finite_or, lerp, smoothstep, Rect, Vec2},
    subengines::magnification::MagnificationEngine,
    types::{DockPosition, Orientation, Visibility},
    Subengine, SubengineId, SubengineRequirements,
};

/// Default inset from the display edge before [`DockEngine::configure`] runs.
const DEFAULT_MARGIN: f32 = 8.0;
/// Default icon extent before [`DockEngine::configure`] runs.
const DEFAULT_BASE_SIZE: f32 = 40.0;
/// Default gap between icons before [`DockEngine::configure`] runs.
const DEFAULT_SPACING: f32 = 12.0;
/// Extra pointer slop around the dock band, in pixels.
const HOVER_SLOP: f32 = 12.0;
/// Launch bounce impulse in multiples of the base icon size.
const LAUNCH_IMPULSE: f32 = 3.5;

/// Description of one dock entry supplied by the host.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct DockItemSpec {
    /// Stable application slot. State is preserved while the slot stays.
    pub slot: u16,
    /// Whether the entry is pinned to the dock.
    pub pinned: bool,
    /// Whether an application instance is running.
    pub running: bool,
}

/// Resolved per-item dock state.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct DockItem {
    pub slot: u16,
    pub pinned: bool,
    pub running: bool,
    /// Smoothed hover weight in `0..=1`.
    pub hover: f32,
    /// Smoothed press weight in `0..=1`.
    pub press: f32,
    /// Decaying launch bounce in pixels.
    pub bounce: f32,
    /// Current icon scale (`1` at rest).
    pub scale: f32,
    /// Current icon lift in pixels.
    pub lift: f32,
}

impl DockItem {
    /// Neutral item used to fill unused slots.
    pub const EMPTY: Self = Self {
        slot: 0,
        pinned: false,
        running: false,
        hover: 0.0,
        press: 0.0,
        bounce: 0.0,
        scale: 1.0,
        lift: 0.0,
    };
}

impl Default for DockItem {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Minimal critically-damped scalar spring used for the dock's per-item
/// animation. It is stepped with bounded substeps so a long frame cannot
/// destabilize the integration.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
struct DampedValue {
    value: f32,
    velocity: f32,
}

impl DampedValue {
    const REST: Self = Self {
        value: 0.0,
        velocity: 0.0,
    };
    const NEUTRAL_SCALE: Self = Self {
        value: 1.0,
        velocity: 0.0,
    };

    fn snap(&mut self, value: f32) {
        self.value = finite_or(value, 0.0);
        self.velocity = 0.0;
    }

    fn step(&mut self, target: f32, stiffness: f32, damping: f32, dt: f32) {
        let dt = clamp(finite_or(dt, 0.0), 0.0, 0.1);
        if dt <= 0.0 {
            return;
        }
        let target = finite_or(target, 0.0);
        let stiffness = clamp(finite_or(stiffness, 140.0), 1.0, 4000.0);
        let damping = clamp(finite_or(damping, 22.0), 0.0, 400.0);
        // Keep every substep at or below 120 Hz for a stable semi-implicit
        // Euler integration of the stiffest configured spring.
        let steps = (1 + (dt * 120.0) as u32).min(12);
        let h = dt / steps as f32;
        let mut index = 0;
        while index < steps {
            let acceleration = (target - self.value) * stiffness - self.velocity * damping;
            self.velocity = clamp(self.velocity + acceleration * h, -1.0e5, 1.0e5);
            self.value = clamp(self.value + self.velocity * h, -1.0e5, 1.0e5);
            index += 1;
        }
        if (target - self.value).abs() <= 1.0e-3 && self.velocity.abs() <= 1.0e-2 {
            self.value = target;
            self.velocity = 0.0;
        }
    }
}

/// Subengine that turns pointer position and press/release into dock layout,
/// hover, magnification and activation events.
pub struct DockEngine {
    items: [DockItem; MAX_DOCK_ITEMS],
    len: usize,
    orientation: Orientation,
    position: DockPosition,
    display: Rect,
    base_size: f32,
    spacing: f32,
    margin: f32,
    visibility: f32,
    visibility_target: f32,
    hovered: Option<usize>,
    pressed: Option<usize>,
    last_activated: Option<usize>,
    pointer: Vec2,
    pointer_inside: bool,
    press_bounce: [f32; MAX_DOCK_ITEMS],
    /// Items rejected because they exceeded [`MAX_DOCK_ITEMS`].
    dropped: usize,
    /// Last `dropped` value reported through diagnostics.
    reported_dropped: usize,
    /// Visibility policy requested by the host.
    policy: Visibility,
    /// Host-provided "pointer is available" flag, kept separate from the
    /// geometric inside test recomputed every frame.
    pointer_available: bool,
    /// Base (unmagnified) item centers from the last update.
    centers: [Vec2; MAX_DOCK_ITEMS],
    scale_springs: [DampedValue; MAX_DOCK_ITEMS],
    lift_springs: [DampedValue; MAX_DOCK_ITEMS],
    hover_springs: [DampedValue; MAX_DOCK_ITEMS],
    press_springs: [DampedValue; MAX_DOCK_ITEMS],
    bounce_springs: [DampedValue; MAX_DOCK_ITEMS],
    /// Activation produced by `release`, emitted on the next update.
    pending_activated: Option<usize>,
    /// Bit mask of launches produced by `launch_animation`, emitted on the
    /// next update (a mask keeps multiple launches without allocating).
    pending_launches: u32,
}

impl DockEngine {
    /// Creates an empty dock with neutral layout defaults.
    pub fn new() -> Self {
        Self {
            items: [DockItem::EMPTY; MAX_DOCK_ITEMS],
            len: 0,
            orientation: Orientation::Horizontal,
            position: DockPosition::Bottom,
            display: Rect::ZERO,
            base_size: DEFAULT_BASE_SIZE,
            spacing: DEFAULT_SPACING,
            margin: DEFAULT_MARGIN,
            visibility: 1.0,
            visibility_target: 1.0,
            hovered: None,
            pressed: None,
            last_activated: None,
            pointer: Vec2::ZERO,
            pointer_inside: false,
            press_bounce: [0.0; MAX_DOCK_ITEMS],
            dropped: 0,
            reported_dropped: 0,
            policy: Visibility::Visible,
            pointer_available: false,
            centers: [Vec2::ZERO; MAX_DOCK_ITEMS],
            scale_springs: [DampedValue::NEUTRAL_SCALE; MAX_DOCK_ITEMS],
            lift_springs: [DampedValue::REST; MAX_DOCK_ITEMS],
            hover_springs: [DampedValue::REST; MAX_DOCK_ITEMS],
            press_springs: [DampedValue::REST; MAX_DOCK_ITEMS],
            bounce_springs: [DampedValue::REST; MAX_DOCK_ITEMS],
            pending_activated: None,
            pending_launches: 0,
        }
    }

    /// Sets the dock's layout area, axis, screen edge, icon extent and gap.
    ///
    /// `display` is the region the dock positions itself in (normally the
    /// whole display); the dock band is inset from the matching edge by an
    /// internal margin derived from the icon size. Non-finite values are
    /// clamped rather than trusted.
    pub fn configure(
        &mut self,
        display: Rect,
        orientation: Orientation,
        position: DockPosition,
        base_size: f32,
        spacing: f32,
    ) {
        self.display = sanitize_rect(display);
        self.orientation = orientation;
        self.position = position;
        self.base_size = clamp(finite_or(base_size, 0.0), 0.0, 512.0);
        self.spacing = clamp(finite_or(spacing, 0.0), 0.0, 512.0);
        // `configure` has no margin parameter; scale the edge inset with the
        // icon so a tiny dock does not float far from its edge.
        self.margin = clamp(self.base_size * 0.2, 0.0, 32.0);
    }

    /// Replaces the dock entries, preserving animation state for entries whose
    /// slot is unchanged at the same index. Extra entries are ignored and
    /// counted in the engine's `dropped` tally.
    pub fn set_items(&mut self, items: &[DockItemSpec]) {
        let limit = items.len().min(MAX_DOCK_ITEMS);
        self.dropped = items.len().saturating_sub(limit);
        let old = self.items;
        let old_len = self.len;
        let mut index = 0;
        while index < limit {
            let spec = items[index];
            let reuse = index < old_len && old[index].slot == spec.slot;
            let mut item = if reuse { old[index] } else { DockItem::EMPTY };
            item.slot = spec.slot;
            item.pinned = spec.pinned;
            item.running = spec.running;
            if !reuse {
                self.scale_springs[index].snap(1.0);
                self.lift_springs[index].snap(0.0);
                self.hover_springs[index].snap(0.0);
                self.press_springs[index].snap(0.0);
                self.bounce_springs[index].snap(0.0);
                self.press_bounce[index] = 0.0;
            }
            self.items[index] = item;
            index += 1;
        }
        while index < MAX_DOCK_ITEMS {
            self.items[index] = DockItem::EMPTY;
            index += 1;
        }
        self.len = limit;
        self.hovered = self.hovered.filter(|&slot| slot < limit);
        self.pressed = self.pressed.filter(|&slot| slot < limit);
        self.last_activated = self.last_activated.filter(|&slot| slot < limit);
        self.pending_activated = self.pending_activated.filter(|&slot| slot < limit);
        self.pending_launches &= if limit >= 32 {
            u32::MAX
        } else {
            (1u32 << limit) - 1
        };
    }

    /// Removes every entry and resets its animation state.
    pub fn clear_items(&mut self) {
        self.len = 0;
        self.dropped = 0;
        self.reported_dropped = 0;
        self.hovered = None;
        self.pressed = None;
        self.last_activated = None;
        self.pending_activated = None;
        self.pending_launches = 0;
        let mut index = 0;
        while index < MAX_DOCK_ITEMS {
            self.items[index] = DockItem::EMPTY;
            self.centers[index] = Vec2::ZERO;
            self.press_bounce[index] = 0.0;
            self.scale_springs[index].snap(1.0);
            self.lift_springs[index].snap(0.0);
            self.hover_springs[index].snap(0.0);
            self.press_springs[index].snap(0.0);
            self.bounce_springs[index].snap(0.0);
            index += 1;
        }
    }

    /// Records the latest pointer sample and whether the pointer is available
    /// to the dock at all.
    pub fn set_pointer(&mut self, position: Vec2, inside: bool) {
        self.pointer = if position.is_finite() {
            Vec2::new(
                clamp(position.x, -MAX_COORDINATE, MAX_COORDINATE),
                clamp(position.y, -MAX_COORDINATE, MAX_COORDINATE),
            )
        } else {
            Vec2::ZERO
        };
        self.pointer_inside = inside;
        self.pointer_available = inside;
    }

    /// Presses the currently hovered entry. Returns the pressed index.
    pub fn press(&mut self) -> Option<usize> {
        let pressed = self.hovered.filter(|&index| index < self.len);
        self.pressed = pressed;
        pressed
    }

    /// Releases the pressed entry. Returns the activated index when press and
    /// release landed on the same entry; the [`EngineEvent::DockActivated`]
    /// event and launch bounce are emitted by the next update.
    pub fn release(&mut self) -> Option<usize> {
        let pressed = self.pressed.take();
        match pressed {
            Some(index) if self.hovered == Some(index) && index < self.len => {
                self.last_activated = Some(index);
                self.pending_activated = Some(index);
                Some(index)
            }
            _ => None,
        }
    }

    /// Updates the running flag of the entry with `slot`.
    pub fn set_running(&mut self, slot: u16, running: bool) {
        let mut index = 0;
        while index < self.len {
            if self.items[index].slot == slot {
                self.items[index].running = running;
            }
            index += 1;
        }
    }

    /// Applies a visibility policy. `AutoHide` is re-evaluated every frame
    /// against the pointer proximity.
    pub fn set_visibility(&mut self, visibility: Visibility) {
        self.policy = visibility;
        self.visibility_target = match visibility {
            Visibility::Hidden => 0.0,
            Visibility::Visible => 1.0,
            Visibility::AutoHide => {
                if self.pointer_inside {
                    1.0
                } else {
                    0.0
                }
            }
        };
    }

    /// Starts the launch bounce for an entry (and queues a
    /// [`EngineEvent::DockLaunch`] for the next update).
    pub fn launch_animation(&mut self, index: usize) {
        if index >= self.len || index >= MAX_DOCK_ITEMS {
            return;
        }
        let impulse = clamp(self.base_size.max(8.0) * LAUNCH_IMPULSE, 4.0, MAX_SURFACE_DIMENSION);
        self.press_bounce[index] = clamp(self.press_bounce[index] + impulse, -8192.0, 8192.0);
        self.pending_launches |= 1u32 << index;
    }

    /// Current scale of an entry (`1` when out of range).
    pub fn item_scale(&self, index: usize) -> f32 {
        if index < self.len {
            self.items[index].scale
        } else {
            1.0
        }
    }

    /// Current lift of an entry (`0` when out of range).
    pub fn item_lift(&self, index: usize) -> f32 {
        if index < self.len {
            self.items[index].lift
        } else {
            0.0
        }
    }

    /// Entry under the pointer from the last update.
    pub fn hovered(&self) -> Option<usize> {
        self.hovered
    }

    /// Entry currently held down.
    pub fn pressed(&self) -> Option<usize> {
        self.pressed
    }

    /// Entry activated by the last completed press/release pair.
    pub fn last_activated(&self) -> Option<usize> {
        self.last_activated
    }

    /// Smoothed dock visibility in `0..=1`.
    pub fn visibility(&self) -> f32 {
        self.visibility
    }

    /// Number of tracked entries.
    pub fn item_count(&self) -> usize {
        self.len.min(MAX_DOCK_ITEMS)
    }

    /// True while any launch bounce is still in flight, so the host knows to
    /// keep rendering animation frames.
    pub fn is_bouncing(&self) -> bool {
        self.bounce_springs[..self.len.min(MAX_DOCK_ITEMS)]
            .iter()
            .any(|spring| spring.value.abs() > 1.0e-3 || spring.velocity.abs() > 1.0e-2)
    }

    /// Across-axis coordinate of the dock band for a layout area.
    fn band_across(&self, display: Rect) -> f32 {
        let half = self.base_size * 0.5;
        let across = match self.orientation {
            Orientation::Horizontal => match self.position {
                DockPosition::Bottom => display.bottom() - self.margin - half,
                DockPosition::Top => display.y + self.margin + half,
                _ => display.center().y,
            },
            Orientation::Vertical => match self.position {
                DockPosition::Left => display.x + self.margin + half,
                DockPosition::Right => display.right() - self.margin - half,
                _ => display.center().x,
            },
        };
        clamp(across, -MAX_COORDINATE, MAX_COORDINATE)
    }

    /// Recomputes the base centers for `count` items into `self.centers`.
    fn layout_base_centers(&mut self, display: Rect, count: usize) {
        let pitch = (self.base_size + self.spacing).max(0.0);
        let along_center = self.orientation.axes(display.center()).0;
        let across = self.band_across(display);
        let mut index = 0;
        while index < count {
            let along = along_center + (index as f32 - (count as f32 - 1.0) * 0.5) * pitch;
            self.centers[index] = self.orientation.vector(along, across);
            index += 1;
        }
    }

    /// Nearest entry to the pointer, or `None` when the pointer is outside the
    /// dock band. Uses the base centers, so hover never depends on the
    /// magnified layout.
    fn hit_test(&self, pointer: Vec2, pointer_valid: bool, count: usize) -> Option<usize> {
        if !pointer_valid || count == 0 {
            return None;
        }
        let (pointer_along, pointer_across) = self.orientation.axes(pointer);
        let band_across = self.orientation.axes(self.centers[0]).1;
        let band_half = self.base_size * 0.5 + self.margin.max(HOVER_SLOP);
        if (pointer_across - band_across).abs() > band_half {
            return None;
        }
        let first = self.orientation.axes(self.centers[0]).0;
        let last = self.orientation.axes(self.centers[count - 1]).0;
        let along_half = self.base_size * 0.5 + HOVER_SLOP;
        if pointer_along < first - along_half || pointer_along > last + along_half {
            return None;
        }
        let mut best = None;
        let mut best_distance = f32::MAX;
        let mut index = 0;
        while index < count {
            let distance = (pointer_along - self.orientation.axes(self.centers[index]).0).abs();
            if distance < best_distance {
                best_distance = distance;
                best = Some(index);
            }
            index += 1;
        }
        best
    }
}

impl Default for DockEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Subengine for DockEngine {
    fn id(&self) -> SubengineId {
        SubengineId::Dock
    }

    fn requirements(&self) -> SubengineRequirements {
        SubengineRequirements {
            shared_state: true,
            ..SubengineRequirements::default()
        }
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        let dt = clamp(finite_or(frame.delta_secs, 0.0), 0.0, 0.1);
        let reduced = frame.reduced_motion || frame.settings.reduced_motion;
        let background = frame.background || frame.settings.background;
        let dock_settings = ctx.config.dock;
        let animate = ctx.config.quality.animation.enabled() && !reduced;
        let count = self.len.min(MAX_DOCK_ITEMS);
        let display = if self.display.is_empty() {
            sanitize_rect(frame.display_rect())
        } else {
            sanitize_rect(self.display)
        };
        if self.dropped != self.reported_dropped {
            if self.dropped > self.reported_dropped {
                ctx.diagnostics
                    .warn("dock", "dock entries exceeded capacity and were ignored");
            }
            self.reported_dropped = self.dropped;
        }

        // An explicit pointer sample wins; the smoothed pointer frame is the
        // fallback when the host has not supplied one.
        let shared_pointer = ctx.shared.pointer;
        let mut pointer = self.pointer;
        let mut pointer_valid = self.pointer_available;
        if !pointer_valid && shared_pointer.inside {
            if shared_pointer.position.is_finite() {
                pointer = Vec2::new(
                    clamp(shared_pointer.position.x, -MAX_COORDINATE, MAX_COORDINATE),
                    clamp(shared_pointer.position.y, -MAX_COORDINATE, MAX_COORDINATE),
                );
            }
            pointer_valid = true;
        }

        self.layout_base_centers(display, count);
        let (pointer_along, pointer_across) = self.orientation.axes(pointer);
        let across_center = self.band_across(display);
        let band_half = self.base_size * 0.5 + self.margin.max(HOVER_SLOP);
        let inside_band = (pointer_across - across_center).abs() <= band_half;
        let along_half = self.base_size * 0.5 + HOVER_SLOP;
        let inside_along = if count > 0 {
            let first = self.orientation.axes(self.centers[0]).0;
            let last = self.orientation.axes(self.centers[count - 1]).0;
            pointer_along >= first - along_half && pointer_along <= last + along_half
        } else {
            false
        };
        self.pointer_inside = pointer_valid && inside_band && inside_along;

        let interactive = dock_settings.enabled
            && !background
            && self.policy != Visibility::Hidden
            && (self.visibility > 0.15
                || self.policy == Visibility::AutoHide
                || dock_settings.auto_hide);
        let hovered = if self.pointer_inside && interactive {
            self.hit_test(pointer, pointer_valid, count)
        } else {
            None
        };
        if hovered != self.hovered {
            self.hovered = hovered;
            ctx.emit(EngineEvent::DockHoverChanged(hovered));
        }

        // Continuous magnification wave sampled at the stable base centers.
        let mut wave = [1.0f32; MAX_DOCK_ITEMS];
        let magnification = dock_settings.magnification;
        let magnify = dock_settings.enabled
            && frame.settings.dock_magnification
            && magnification.enabled
            && !reduced
            && !background
            && pointer_valid
            && self.policy != Visibility::Hidden
            && count > 0;
        if magnify {
            let mut centers_along = [0.0f32; MAX_DOCK_ITEMS];
            let mut index = 0;
            while index < count {
                centers_along[index] = self.orientation.axes(self.centers[index]).0;
                index += 1;
            }
            let proximity = smoothstep(
                magnification.radius,
                0.0,
                (pointer_across - across_center).abs(),
            );
            let max_scale = 1.0 + (magnification.max_scale - 1.0) * proximity;
            MagnificationEngine::magnification_wave(
                pointer_along,
                &centers_along[..count],
                magnification.radius,
                max_scale,
                magnification.neighbor_influence,
                &mut wave[..count],
            );
        }

        // Layout with scaled widths: each center is preceded and followed by
        // half of its own width, so magnified items never overlap.
        let mut widths = [0.0f32; MAX_DOCK_ITEMS];
        let mut total = 0.0;
        let mut index = 0;
        while index < count {
            widths[index] = clamp(
                self.base_size * clamp(wave[index], 1.0, magnification.max_scale),
                0.0,
                MAX_SURFACE_DIMENSION,
            );
            total += widths[index];
            index += 1;
        }
        if count > 1 {
            total += self.spacing * (count - 1) as f32;
        }
        let available = match self.orientation {
            Orientation::Horizontal => display.w - self.margin * 2.0,
            Orientation::Vertical => display.h - self.margin * 2.0,
        }
        .max(0.0);
        let mut layout_spacing = self.spacing;
        if total > available && total > 0.0 {
            let factor = clamp(available / total, 0.0, 1.0);
            index = 0;
            while index < count {
                widths[index] *= factor;
                index += 1;
            }
            layout_spacing *= factor;
            total = clamp(
                total * factor,
                0.0,
                MAX_SURFACE_DIMENSION * MAX_DOCK_ITEMS as f32,
            );
        }
        let along_center = self.orientation.axes(display.center()).0;
        let mut cursor = along_center - total * 0.5;
        let mut layout_centers = [Vec2::ZERO; MAX_DOCK_ITEMS];
        index = 0;
        while index < count {
            layout_centers[index] = self
                .orientation
                .vector(cursor + widths[index] * 0.5, across_center);
            cursor += widths[index] + layout_spacing;
            index += 1;
        }

        // Emit queued interaction events and feed their impulses into the
        // bounce springs before integration.
        if let Some(activated) = self.pending_activated.take() {
            if activated < count {
                ctx.emit(EngineEvent::DockActivated(activated));
                let impulse = clamp(self.base_size.max(8.0) * LAUNCH_IMPULSE, 4.0, MAX_SURFACE_DIMENSION);
                self.press_bounce[activated] =
                    clamp(self.press_bounce[activated] + impulse, -8192.0, 8192.0);
            }
        }
        if self.pending_launches != 0 {
            let launches = self.pending_launches;
            self.pending_launches = 0;
            let mut slot = 0;
            while slot < count {
                if launches & (1u32 << slot) != 0 {
                    ctx.emit(EngineEvent::DockLaunch(slot));
                }
                slot += 1;
            }
        }

        // Visibility transition. `visibility_target` tracks the host policy;
        // AutoHide re-evaluates it against pointer proximity every frame.
        if self.policy == Visibility::AutoHide {
            self.visibility_target = if self.pointer_inside { 1.0 } else { 0.0 };
        }
        let target = if background || !dock_settings.enabled || self.policy == Visibility::Hidden {
            0.0
        } else if dock_settings.auto_hide || self.policy == Visibility::AutoHide {
            if self.pointer_inside {
                1.0
            } else {
                0.0
            }
        } else {
            self.visibility_target
        };
        if !animate || dock_settings.visibility_animation_ms <= 0.0 {
            self.visibility = target;
        } else {
            let duration = dock_settings.visibility_animation_ms / 1000.0;
            let speed = if duration > 0.0 { dt / duration } else { 1.0 };
            self.visibility = approach(self.visibility, target, speed.max(0.0));
        }
        self.visibility = clamp01(self.visibility);

        // Per-item springs.
        let spring = dock_settings.spring;
        let stiffness = clamp(finite_or(spring.stiffness, 140.0), 1.0, 2000.0);
        let damping = clamp(finite_or(spring.damping, 22.0), 0.0, 200.0);
        let hover_lift = clamp(finite_or(dock_settings.hover_lift, 0.0), 0.0, 32.0);
        let press_scale = clamp(finite_or(dock_settings.press_scale, 1.0), 0.5, 1.0);
        index = 0;
        while index < count {
            let hover_target = if self.hovered == Some(index) {
                1.0
            } else {
                0.0
            };
            let press_target = if self.pressed == Some(index) {
                1.0
            } else {
                0.0
            };
            if reduced {
                self.hover_springs[index].snap(hover_target);
                self.press_springs[index].snap(0.0);
                self.scale_springs[index].snap(1.0);
                self.lift_springs[index].snap(0.0);
                self.bounce_springs[index].snap(0.0);
                self.press_bounce[index] = 0.0;
            } else {
                if animate {
                    self.hover_springs[index].step(
                        hover_target,
                        stiffness * 1.6,
                        damping * 1.2,
                        dt,
                    );
                    self.press_springs[index].step(
                        press_target,
                        stiffness * 2.2,
                        damping * 1.5,
                        dt,
                    );
                } else {
                    // No animation budget: resolve the interaction state
                    // immediately while keeping hit testing and activation.
                    self.hover_springs[index].snap(hover_target);
                    self.press_springs[index].snap(press_target);
                }
                let impulse = self.press_bounce[index];
                if animate && impulse != 0.0 {
                    self.bounce_springs[index].velocity = clamp(
                        self.bounce_springs[index].velocity + impulse,
                        -32_000.0,
                        32_000.0,
                    );
                    self.press_bounce[index] = 0.0;
                } else if !animate {
                    self.press_bounce[index] = 0.0;
                }
                if animate {
                    self.bounce_springs[index].step(0.0, stiffness * 1.8, damping.max(6.0), dt);
                } else {
                    self.bounce_springs[index].snap(0.0);
                }
                let press = clamp01(self.press_springs[index].value);
                let scale_target = clamp(wave[index] * lerp(1.0, press_scale, press), 0.5, 3.0);
                if animate {
                    self.scale_springs[index].step(scale_target, stiffness, damping, dt);
                } else {
                    self.scale_springs[index].snap(scale_target);
                }
                let scale = clamp(self.scale_springs[index].value, 0.5, 3.0);
                let hover = clamp01(self.hover_springs[index].value);
                let bounce = clamp(
                    self.bounce_springs[index].value,
                    -self.base_size.max(1.0),
                    self.base_size.max(1.0),
                );
                let lift_target = clamp(
                    (scale - 1.0) * self.base_size * 0.5 + hover_lift * hover + bounce,
                    -self.base_size * 2.0,
                    self.base_size * 4.0 + 64.0,
                );
                if animate {
                    self.lift_springs[index].step(lift_target, stiffness, damping, dt);
                } else {
                    self.lift_springs[index].snap(lift_target);
                }
            }
            self.items[index].hover = clamp01(self.hover_springs[index].value);
            self.items[index].press = clamp01(self.press_springs[index].value);
            self.items[index].bounce = clamp(self.bounce_springs[index].value, -8192.0, 8192.0);
            self.items[index].scale = clamp(self.scale_springs[index].value, 0.5, 3.0);
            self.items[index].lift = clamp(self.lift_springs[index].value, -8192.0, 8192.0);
            index += 1;
        }

        // Publish the frame contract for the compositor and later subengines.
        let mut dock_frame = DockFrame::EMPTY;
        dock_frame.item_count = count;
        dock_frame.hovered = self.hovered;
        dock_frame.pressed = self.pressed;
        dock_frame.visibility = self.visibility;
        dock_frame.orientation = self.orientation;
        dock_frame.position = self.position;
        index = 0;
        while index < count {
            dock_frame.item_centers[index] = layout_centers[index];
            dock_frame.item_sizes[index] = widths[index];
            dock_frame.item_scales[index] = self.items[index].scale;
            dock_frame.item_lifts[index] = self.items[index].lift;
            index += 1;
        }
        ctx.shared.dock = dock_frame;
    }

    fn shutdown(&mut self, _ctx: &mut EngineContext<'_>) {
        self.clear_items();
        self.visibility = 0.0;
        self.visibility_target = 0.0;
    }
}

/// Clamps a rectangle into finite engine coordinates.
fn sanitize_rect(rect: Rect) -> Rect {
    if !rect.is_finite() {
        return Rect::ZERO;
    }
    Rect::new(
        clamp(rect.x, -MAX_COORDINATE, MAX_COORDINATE),
        clamp(rect.y, -MAX_COORDINATE, MAX_COORDINATE),
        clamp(rect.w, 0.0, MAX_SURFACE_DIMENSION),
        clamp(rect.h, 0.0, MAX_SURFACE_DIMENSION),
    )
}
