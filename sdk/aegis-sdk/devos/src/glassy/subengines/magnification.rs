//! Magnification subengine: proximity-based magnification waves for the dock
//! and any other magnifiable strip.
//!
//! The wave is a pure function of pointer position and item centers, so the
//! dock subengine can share it without either engine owning the other. All
//! state is bounded by [`MAX_DOCK_ITEMS`] and no allocation happens per frame.

use crate::glassy::{
    context::EngineContext,
    frame::FrameContext,
    limits::{MAX_COORDINATE, MAX_DOCK_ITEMS},
    math::{clamp, finite_or, lerp, smoothing_alpha, smoothstep, Vec2},
    types::{Orientation, SurfaceId},
    Subengine, SubengineId, SubengineRequirements,
};

/// Nominal item pitch used to derive lifts when a strip has a single item.
const NOMINAL_PITCH: f32 = 32.0;

/// Smoothing rate (1/s) applied when magnification is turned off and the
/// field relaxes back to neutral.
const RELAX_RATE: f32 = 24.0;

/// Registered magnification strip and its resolved response.
#[derive(Clone, Debug, PartialEq)]
pub struct MagnificationField {
    /// Decorative surface that receives the aggregate scale, if any.
    pub surface: Option<SurfaceId>,
    /// Item centers in surface coordinates.
    pub centers: [Vec2; MAX_DOCK_ITEMS],
    /// Number of valid entries in the arrays.
    pub count: usize,
    /// Axis the strip is laid out along.
    pub orientation: Orientation,
    /// Per-item scale in `1..=max_scale`.
    pub scales: [f32; MAX_DOCK_ITEMS],
    /// Per-item lift in pixels, derived from the scale and the item pitch.
    pub lifts: [f32; MAX_DOCK_ITEMS],
    /// Whether the field is registered for magnification.
    pub enabled: bool,
}

impl MagnificationField {
    /// Creates an empty, enabled field.
    pub const fn new() -> Self {
        Self {
            surface: None,
            centers: [Vec2::ZERO; MAX_DOCK_ITEMS],
            count: 0,
            orientation: Orientation::Horizontal,
            scales: [1.0; MAX_DOCK_ITEMS],
            lifts: [0.0; MAX_DOCK_ITEMS],
            enabled: true,
        }
    }
}

impl Default for MagnificationField {
    fn default() -> Self {
        Self::new()
    }
}

/// Subengine that owns one registered magnification field.
pub struct MagnificationEngine {
    field: MagnificationField,
    last_pointer: Vec2,
}

impl MagnificationEngine {
    /// Creates an engine with no registered field.
    pub fn new() -> Self {
        Self {
            field: MagnificationField::default(),
            last_pointer: Vec2::ZERO,
        }
    }

    /// The shared continuous magnification wave.
    ///
    /// For every item the falloff is `smoothstep(radius, 0, |center - pointer|)`
    /// so it is `1` on the pointer and `0` at the radius. A weighted neighbour
    /// average (weight `1 / (1 + distance)`) is blended in by
    /// `neighbor_influence`, which keeps adjacent items responding
    /// proportionally instead of popping one at a time. Results are clamped to
    /// `1..=max_scale`; entries past `centers.len()` in `output` are reset to
    /// `1`.
    pub fn magnification_wave(
        pointer_along: f32,
        centers: &[f32],
        radius: f32,
        max_scale: f32,
        neighbor_influence: f32,
        output: &mut [f32],
    ) {
        let count = centers.len().min(output.len());
        let pointer = clamp(
            finite_or(pointer_along, 0.0),
            -MAX_COORDINATE,
            MAX_COORDINATE,
        );
        let radius = clamp(finite_or(radius, 0.0), 0.0, MAX_COORDINATE);
        let max_scale = clamp(finite_or(max_scale, 1.0), 1.0, 8.0);
        let influence = clamp(finite_or(neighbor_influence, 0.0), 0.0, 1.0);

        let falloff_at = |center: f32| -> f32 {
            let distance = (finite_or(center, pointer) - pointer).abs();
            if radius <= 0.0 {
                if distance <= 1.0e-3 {
                    1.0
                } else {
                    0.0
                }
            } else {
                smoothstep(radius, 0.0, distance)
            }
        };

        let mut index = 0;
        while index < count {
            let falloff = falloff_at(centers[index]);
            let mut weighted = 0.0;
            let mut weights = 0.0;
            let mut neighbor = 0;
            let mut other = 0;
            while other < count {
                if other != index {
                    let distance = (finite_or(centers[other], pointer) - pointer).abs();
                    if distance <= radius {
                        let weight = 1.0 / (1.0 + distance);
                        weighted += falloff_at(centers[other]) * weight;
                        weights += weight;
                        neighbor += 1;
                    }
                }
                other += 1;
            }
            let neighbor_avg = if neighbor > 0 && weights > 0.0 {
                weighted / weights
            } else {
                // An isolated item keeps its own falloff so the influence
                // blend never dims a peak that has no neighbours.
                falloff
            };
            let blended = falloff * (1.0 - influence) + neighbor_avg * influence;
            output[index] = clamp(1.0 + (max_scale - 1.0) * blended, 1.0, max_scale);
            index += 1;
        }
        for slot in output.iter_mut().skip(count) {
            *slot = 1.0;
        }
    }

    /// Registers (or replaces) the magnifiable strip. Returns `false` when the
    /// surface id or the centers are invalid, leaving any previous field
    /// untouched.
    pub fn register(
        &mut self,
        surface: SurfaceId,
        centers: &[Vec2],
        orientation: Orientation,
    ) -> bool {
        if !surface.is_valid() || centers.is_empty() {
            return false;
        }
        let count = centers.len().min(MAX_DOCK_ITEMS);
        self.field.surface = Some(surface);
        self.field.orientation = orientation;
        self.field.count = count;
        self.field.enabled = true;
        let mut index = 0;
        while index < count {
            let center = centers[index];
            self.field.centers[index] = Vec2::new(
                clamp(finite_or(center.x, 0.0), -MAX_COORDINATE, MAX_COORDINATE),
                clamp(finite_or(center.y, 0.0), -MAX_COORDINATE, MAX_COORDINATE),
            );
            self.field.scales[index] = 1.0;
            self.field.lifts[index] = 0.0;
            index += 1;
        }
        while index < MAX_DOCK_ITEMS {
            self.field.centers[index] = Vec2::ZERO;
            self.field.scales[index] = 1.0;
            self.field.lifts[index] = 0.0;
            index += 1;
        }
        true
    }

    /// Drops the registration and resets the field to neutral.
    pub fn clear(&mut self) {
        self.field = MagnificationField::default();
        self.last_pointer = Vec2::ZERO;
    }

    /// Resolved scales for the registered items.
    pub fn scales(&self) -> &[f32] {
        &self.field.scales[..self.field.count.min(MAX_DOCK_ITEMS)]
    }

    /// Resolved lifts for the registered items.
    pub fn lifts(&self) -> &[f32] {
        &self.field.lifts[..self.field.count.min(MAX_DOCK_ITEMS)]
    }

    /// Average distance between neighbouring centers, used to express lifts in
    /// pixels without knowing the strip's item size.
    fn pitch(&self) -> f32 {
        let count = self.field.count.min(MAX_DOCK_ITEMS);
        if count < 2 {
            return NOMINAL_PITCH;
        }
        let mut total = 0.0;
        let mut samples = 0;
        let mut index = 1;
        while index < count {
            let distance = self.field.centers[index].distance(self.field.centers[index - 1]);
            if distance.is_finite() && distance > 0.0 && distance <= MAX_COORDINATE {
                total += distance;
                samples += 1;
            }
            index += 1;
        }
        if samples == 0 {
            NOMINAL_PITCH
        } else {
            clamp(total / samples as f32, 1.0, 512.0)
        }
    }
}

impl Default for MagnificationEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Subengine for MagnificationEngine {
    fn id(&self) -> SubengineId {
        SubengineId::Magnification
    }

    fn requirements(&self) -> SubengineRequirements {
        SubengineRequirements {
            surfaces: true,
            shared_state: true,
            optional: true,
            ..SubengineRequirements::default()
        }
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        let dt = clamp(finite_or(frame.delta_secs, 0.0), 0.0, 0.1);
        let pointer_frame = ctx.shared.pointer;
        let pointer = if pointer_frame.position.is_finite() {
            pointer_frame.position
        } else {
            self.last_pointer
        };
        let pointer = Vec2::new(
            clamp(pointer.x, -MAX_COORDINATE, MAX_COORDINATE),
            clamp(pointer.y, -MAX_COORDINATE, MAX_COORDINATE),
        );
        if pointer_frame.inside {
            self.last_pointer = pointer;
        }

        let count = self.field.count.min(MAX_DOCK_ITEMS);
        let settings = ctx.config.dock.magnification;
        let reduced = frame.reduced_motion || frame.settings.reduced_motion;
        let quality_off = !ctx.config.quality.animation.enabled();
        let enabled = self.field.enabled
            && count > 0
            && pointer_frame.inside
            && ctx.config.dock.enabled
            && frame.settings.dock_magnification
            && settings.enabled
            && !reduced
            && !frame.background
            && !frame.settings.background;

        let mut target = [1.0f32; MAX_DOCK_ITEMS];
        if enabled {
            let mut centers_along = [0.0f32; MAX_DOCK_ITEMS];
            let mut across_sum = 0.0;
            let mut index = 0;
            while index < count {
                let (along, across) = self.field.orientation.axes(self.field.centers[index]);
                centers_along[index] = along;
                across_sum += across;
                index += 1;
            }
            let across_mean = across_sum / count as f32;
            let (pointer_along, pointer_across) = self.field.orientation.axes(pointer);
            // Fade the whole wave out with distance from the strip's axis so a
            // pointer far away in the across direction does not magnify it.
            let proximity = smoothstep(settings.radius, 0.0, (pointer_across - across_mean).abs());
            let max_scale = 1.0 + (settings.max_scale - 1.0) * proximity;
            Self::magnification_wave(
                pointer_along,
                &centers_along[..count],
                settings.radius,
                max_scale,
                settings.neighbor_influence * proximity,
                &mut target[..count],
            );
        }

        let alpha = smoothing_alpha(RELAX_RATE, dt);
        let mut index = 0;
        while index < count {
            let current = clamp(
                finite_or(self.field.scales[index], 1.0),
                1.0,
                settings.max_scale,
            );
            let next = if reduced {
                1.0
            } else if enabled {
                target[index]
            } else if quality_off {
                1.0
            } else {
                let relaxed = lerp(current, 1.0, alpha);
                if (relaxed - 1.0).abs() <= 1.0e-3 {
                    1.0
                } else {
                    relaxed
                }
            };
            self.field.scales[index] = clamp(next, 1.0, settings.max_scale);
            index += 1;
        }
        while index < MAX_DOCK_ITEMS {
            self.field.scales[index] = 1.0;
            index += 1;
        }

        let pitch = self.pitch();
        index = 0;
        while index < count {
            self.field.lifts[index] = clamp(
                (self.field.scales[index] - 1.0) * pitch * 0.5,
                0.0,
                MAX_COORDINATE,
            );
            index += 1;
        }
        while index < MAX_DOCK_ITEMS {
            self.field.lifts[index] = 0.0;
            index += 1;
        }

        if let Some(surface_id) = self.field.surface {
            let mut sum = 0.0;
            index = 0;
            while index < count {
                sum += self.field.scales[index];
                index += 1;
            }
            let average = if count > 0 {
                clamp(sum / count as f32, 1.0, settings.max_scale)
            } else {
                1.0
            };
            if let Some(surface) = ctx.surface_mut(surface_id) {
                surface.visual.scale = average;
                surface.dirty = true;
            }
        }
    }

    fn shutdown(&mut self, _ctx: &mut EngineContext<'_>) {
        self.clear();
    }
}
