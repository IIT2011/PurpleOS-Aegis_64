//! Lighting subengine: one coherent dynamic lighting model.
//!
//! Lights are bounded ([`MAX_LIGHTS`]) and owned by the engine. Every surface
//! resolves a single highlight direction from the weighted contribution of
//! the lights, the pointer offset and the engine's global direction, blended
//! by `config.lighting.coherence`, so neighbouring surfaces never disagree
//! about where the light is.
//!
//! Dynamic lighting needs a shader-capable backend. When the backend cannot
//! provide it the engine still computes the direction but writes a
//! quarter-strength static highlight, and never claims the dynamic effect ran.

use crate::glassy::context::EngineContext;
use crate::glassy::frame::FrameContext;
use crate::glassy::limits::{MAX_COORDINATE, MAX_LIGHTS};
use crate::glassy::math::{
    clamp, clamp01, finite_or, lerp, sin, smoothstep, smoothing_alpha, wrap01, Color, Vec2, TAU,
};
use crate::glassy::{EngineError, Subengine, SubengineId, SubengineRequirements};

/// Rate at which a light's intensity approaches its target.
const LIGHT_FADE_RATE: f32 = 9.0;
/// Intensity below which a removed light is dropped from the pool.
const LIGHT_MIN_INTENSITY: f32 = 0.002;
/// Largest accepted light radius in pixels.
const MAX_LIGHT_RADIUS: f32 = 4096.0;
/// Direction used when neither a light nor the pointer provides one.
const DEFAULT_DIRECTION: Vec2 = Vec2::new(-0.35, -1.0);

/// One simulated light source.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LightSource {
    /// Position in display coordinates.
    pub position: Vec2,
    /// Emitted color, retained for color-aware backends.
    pub color: Color,
    /// Smoothed intensity in `0..=1`.
    pub intensity: f32,
    /// Intensity the light is fading toward.
    pub target_intensity: f32,
    /// Influence radius in pixels.
    pub radius: f32,
    /// Whether the light is live. Removed lights fade out before dropping.
    pub active: bool,
}

impl LightSource {
    /// A dormant pool slot.
    const OFF: Self = Self {
        position: Vec2::ZERO,
        color: Color::WHITE,
        intensity: 0.0,
        target_intensity: 0.0,
        radius: 0.0,
        active: false,
    };
}

impl Default for LightSource {
    fn default() -> Self {
        Self::OFF
    }
}

/// A coherent dynamic lighting model.
pub struct LightingEngine {
    lights: [LightSource; MAX_LIGHTS],
    count: usize,
    global_direction: Vec2,
    phase: f32,
}

impl LightingEngine {
    /// Creates an engine with no lights and a default top-left key light.
    pub fn new() -> Self {
        Self {
            lights: [LightSource::OFF; MAX_LIGHTS],
            count: 0,
            global_direction: DEFAULT_DIRECTION.normalize_or_zero(),
            phase: 0.0,
        }
    }

    /// Adds a light and returns its slot, or `None` when every slot holds a
    /// live light. Invalid values are clamped, never rejected.
    pub fn add_light(
        &mut self,
        position: Vec2,
        color: Color,
        intensity: f32,
        radius: f32,
    ) -> Option<usize> {
        let mut slot = None;
        for index in 0..self.count {
            let light = self.lights[index];
            if !light.active && light.intensity <= LIGHT_MIN_INTENSITY {
                slot = Some(index);
                break;
            }
        }
        let index = match slot {
            Some(index) => index,
            None => {
                if self.count >= MAX_LIGHTS {
                    return None;
                }
                let index = self.count;
                self.count += 1;
                index
            }
        };
        self.lights[index] = LightSource {
            position: Vec2::new(
                clamp(finite_or(position.x, 0.0), -MAX_COORDINATE, MAX_COORDINATE),
                clamp(finite_or(position.y, 0.0), -MAX_COORDINATE, MAX_COORDINATE),
            ),
            color: sanitize_color(color),
            // New lights fade in from nothing instead of jumping on.
            intensity: 0.0,
            target_intensity: clamp01(finite_or(intensity, 0.0)),
            radius: clamp(finite_or(radius, 0.0), 0.0, MAX_LIGHT_RADIUS),
            active: true,
        };
        Some(index)
    }

    /// Requests removal of a light. It fades out and is dropped by a later
    /// update, so indices stay stable until then.
    pub fn remove_light(&mut self, index: usize) {
        if index < self.count {
            self.lights[index].active = false;
            self.lights[index].target_intensity = 0.0;
        }
    }

    /// Sets the engine-wide light direction used to keep surfaces coherent.
    /// A degenerate direction restores the default key light.
    pub fn set_global_direction(&mut self, direction: Vec2) {
        let direction = Vec2::new(
            finite_or(direction.x, 0.0),
            finite_or(direction.y, 0.0),
        );
        self.global_direction = if direction.length_sq() > 0.0 {
            direction.normalize_or_zero()
        } else {
            DEFAULT_DIRECTION.normalize_or_zero()
        };
    }

    /// Removes every light immediately.
    pub fn clear(&mut self) {
        self.lights = [LightSource::OFF; MAX_LIGHTS];
        self.count = 0;
    }

    /// Number of live lights. Removed lights are excluded immediately even
    /// while they finish fading out.
    pub fn light_count(&self) -> usize {
        self.lights[..self.count]
            .iter()
            .filter(|light| light.active)
            .count()
    }

    /// Advances intensities toward their targets and compacts dead slots.
    fn advance_lights(&mut self, dt: f32) {
        let fade = smoothing_alpha(LIGHT_FADE_RATE, dt);
        let mut write = 0;
        for read in 0..self.count {
            let mut light = self.lights[read];
            let target = if light.active {
                clamp01(light.target_intensity)
            } else {
                0.0
            };
            light.target_intensity = target;
            light.intensity = clamp01(lerp(light.intensity, target, fade));
            light.position = Vec2::new(
                clamp(finite_or(light.position.x, 0.0), -MAX_COORDINATE, MAX_COORDINATE),
                clamp(finite_or(light.position.y, 0.0), -MAX_COORDINATE, MAX_COORDINATE),
            );
            light.radius = clamp(finite_or(light.radius, 0.0), 0.0, MAX_LIGHT_RADIUS);
            if !light.active && light.intensity <= LIGHT_MIN_INTENSITY {
                continue;
            }
            self.lights[write] = light;
            write += 1;
        }
        for slot in write..self.count {
            self.lights[slot] = LightSource::OFF;
        }
        self.count = write;
    }
}

/// Clamps a color into the valid range, replacing non-finite channels.
fn sanitize_color(color: Color) -> Color {
    Color::rgba(
        clamp01(finite_or(color.r, 0.0)),
        clamp01(finite_or(color.g, 0.0)),
        clamp01(finite_or(color.b, 0.0)),
        clamp01(finite_or(color.a, 1.0)),
    )
}

impl Subengine for LightingEngine {
    fn id(&self) -> SubengineId {
        SubengineId::Lighting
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

    fn init(&mut self, _ctx: &mut EngineContext<'_>) -> Result<(), EngineError> {
        self.phase = 0.0;
        if !(self.global_direction.length_sq() > 0.0) {
            self.global_direction = DEFAULT_DIRECTION.normalize_or_zero();
        }
        Ok(())
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        let dt = clamp(finite_or(frame.delta_secs, 0.0), 0.0, 0.25);
        let reduced = frame.reduced_motion || frame.settings.reduced_motion;

        if !reduced && !frame.background {
            self.phase = wrap01((self.phase + dt) / TAU) * TAU;
        }
        self.advance_lights(dt);

        // Background frames keep the light state but do no per-surface work.
        if frame.background || !ctx.config.lighting.enabled {
            return;
        }

        let settings = ctx.config.lighting;
        let quality = ctx.config.quality.lighting.factor();
        let response = if frame.capabilities.dynamic_lighting {
            1.0
        } else {
            // Static, low-cost highlight when dynamic lighting is absent.
            0.25
        };
        let ambient = clamp01(settings.ambient);
        let specular_strength = clamp01(settings.specular_strength);
        let pointer_influence = clamp01(settings.pointer_influence);
        let coherence = clamp01(settings.coherence);
        let max_lights = settings.max_lights.min(MAX_LIGHTS).min(self.count);

        let global = self.global_direction.normalize_or_zero();
        let global = if global.length_sq() > 0.0 {
            global
        } else {
            DEFAULT_DIRECTION.normalize_or_zero()
        };
        let pulse = if reduced {
            1.0
        } else {
            0.92 + 0.08 * (0.5 + 0.5 * sin(self.phase))
        };

        for surface in ctx.surfaces.iter_mut() {
            if !surface.is_visible() {
                continue;
            }
            let center = surface.geometry.center();
            let mut direction_sum = Vec2::ZERO;
            let mut intensity_sum = 0.0;
            for light in &self.lights[..max_lights] {
                if !light.active {
                    continue;
                }
                let to_light = center - light.position;
                let distance = to_light.length();
                let attenuation =
                    smoothstep(light.radius, 0.0, distance) * clamp01(light.intensity);
                direction_sum += to_light.normalize_or_zero() * attenuation;
                intensity_sum += attenuation;
            }
            let pointer_offset = Vec2::new(
                clamp(finite_or(surface.interaction.pointer_offset.x, 0.0), -1.0, 1.0),
                clamp(finite_or(surface.interaction.pointer_offset.y, 0.0), -1.0, 1.0),
            );
            // Reduced motion keeps the light direction static: the pointer
            // only steers the highlight when motion is allowed.
            if !reduced {
                direction_sum += pointer_offset * pointer_influence;
            }

            let local = direction_sum.normalize_or_zero();
            let local = if local.length_sq() > 0.0 { local } else { global };
            let blended = local.lerp(global, coherence).normalize_or_zero();
            let light_dir = if blended.length_sq() > 0.0 { blended } else { global };

            let sample = surface.visual.sample;
            let specular =
                clamp01(intensity_sum) * specular_strength * clamp01(sample.specular) * pulse;
            let mut edge: f32 = 0.0;
            edge = edge.max(clamp01(light_dir.dot(Vec2::new(-1.0, 0.0))));
            edge = edge.max(clamp01(light_dir.dot(Vec2::new(1.0, 0.0))));
            edge = edge.max(clamp01(light_dir.dot(Vec2::new(0.0, -1.0))));
            edge = edge.max(clamp01(light_dir.dot(Vec2::new(0.0, 1.0))));
            let edge_light = edge * clamp01(sample.fresnel);

            let highlight = clamp01((ambient + specular + edge_light * 0.5) * quality);
            surface.visual.highlight_dir = light_dir;
            surface.visual.highlight = clamp01(highlight * response);
            surface.visual.edge_light = clamp01(edge_light * quality * response);
        }
    }

    fn shutdown(&mut self, _ctx: &mut EngineContext<'_>) {
        self.clear();
        self.phase = 0.0;
    }
}

impl Default for LightingEngine {
    fn default() -> Self {
        Self::new()
    }
}
