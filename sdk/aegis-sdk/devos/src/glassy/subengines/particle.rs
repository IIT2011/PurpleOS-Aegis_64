//! Ambient particle subengine.
//!
//! Restrained, deterministic particle motion for desktop decoration. The
//! engine never invents emitters for interface elements: the host registers
//! the rectangles that may emit, so particles cannot appear over content the
//! host did not opt in. All state is bounded by configuration and the hard
//! engine limits, and the random stream is a fixed xorshift generator so a
//! frame sequence is reproducible.

use crate::glassy::context::EngineContext;
use crate::glassy::frame::FrameContext;
use crate::glassy::limits::{
    MAX_COORDINATE, MAX_PARTICLES, MAX_RENDER_COMMANDS, MAX_SURFACE_DIMENSION,
};
use crate::glassy::math::{clamp, clamp01, floor, Color, Rect, Vec2};
use crate::glassy::render::{FallbackLevel, RenderCommand, RenderList};
use crate::glassy::{EngineError, Subengine, SubengineId, SubengineRequirements};
use alloc::vec::Vec;

/// Hard cap on registered emitters.
const MAX_EMITTERS: usize = 8;
/// Particle budget used before the first frame resolves the configuration.
const DEFAULT_MAX_PARTICLES: usize = 128;
/// Non-zero xorshift seed; the generator is reset to it on shutdown.
const RNG_SEED: u64 = 0x9E37_79B9_7F4A_7C15;
/// Highest emission rate accepted from the host, per second.
const MAX_EMITTER_RATE: f32 = 240.0;
/// Cap on the fractional spawn accumulator so a long frame cannot burst.
const MAX_ACCUMULATOR: f32 = 16.0;
/// Cap on particles spawned by one burst request.
const MAX_BURST: usize = 512;
/// Speed ceiling for particles, in pixels per second.
const MAX_PARTICLE_SPEED: f32 = 2_000.0;
/// Shared ambient acceleration ceiling, in pixels per second squared.
const MAX_DRIFT: f32 = 64.0;
/// Largest particle quad, in pixels.
const MAX_PARTICLE_SIZE: f32 = 64.0;
const MIN_PARTICLE_LIFETIME_MS: f32 = 100.0;
const MAX_PARTICLE_LIFETIME_MS: f32 = 60_000.0;
const DEFAULT_PARTICLE_LIFETIME_MS: f32 = 6_000.0;
const DEFAULT_PARTICLE_SIZE: f32 = 2.0;
/// Spawn velocity jitter, in pixels per second.
const SPAWN_JITTER: f32 = 24.0;
/// Age advance multiplier while particles fade out after being disabled.
const DISABLED_AGE_SPEED: f32 = 3.0;
/// Fade-out tail imposed when the subsystem is disabled.
const DISABLED_FADE_MS: f32 = 180.0;

/// One live ambient particle.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Particle {
    pub position: Vec2,
    pub velocity: Vec2,
    pub age_ms: f32,
    pub lifetime_ms: f32,
    pub size: f32,
    pub opacity: f32,
    pub fade_in_ms: f32,
    pub fade_out_ms: f32,
    pub color: Color,
}

/// A host-registered emission rectangle.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Emitter {
    pub rect: Rect,
    pub rate_per_sec: f32,
    pub accumulator: f32,
    pub velocity: Vec2,
    pub drift: Vec2,
    pub size: f32,
    pub lifetime_ms: f32,
    pub color: Color,
    pub enabled: bool,
}

/// Ambient particle simulation.
pub struct ParticleEngine {
    particles: Vec<Particle>,
    emitters: [Option<Emitter>; MAX_EMITTERS],
    emitter_count: usize,
    max_particles: usize,
    rng_state: u64,
    spawned: u64,
    dropped: u64,
    enabled: bool,
}

impl ParticleEngine {
    /// Creates an empty particle engine with a deterministic random stream.
    pub const fn new() -> Self {
        Self {
            particles: Vec::new(),
            emitters: [None; MAX_EMITTERS],
            emitter_count: 0,
            max_particles: DEFAULT_MAX_PARTICLES,
            rng_state: RNG_SEED,
            spawned: 0,
            dropped: 0,
            enabled: true,
        }
    }

    /// Registers an emission rectangle. Returns the emitter slot, or `None`
    /// when the rectangle is invalid or all slots are in use.
    pub fn add_emitter(&mut self, rect: Rect, rate_per_sec: f32) -> Option<usize> {
        let rect = sanitize_rect(rect)?;
        if self.emitter_count >= MAX_EMITTERS {
            return None;
        }
        let mut free = None;
        for (index, slot) in self.emitters.iter().enumerate() {
            if slot.is_none() {
                free = Some(index);
                break;
            }
        }
        let index = free?;
        self.emitters[index] = Some(Emitter {
            rect,
            rate_per_sec: clamp(rate_per_sec, 0.0, MAX_EMITTER_RATE),
            accumulator: 0.0,
            velocity: Vec2::new(0.0, -12.0),
            drift: Vec2::new(3.0, 0.0),
            size: DEFAULT_PARTICLE_SIZE,
            lifetime_ms: DEFAULT_PARTICLE_LIFETIME_MS,
            color: Color::rgba(0.78, 0.62, 1.0, 0.5),
            enabled: true,
        });
        self.emitter_count += 1;
        Some(index)
    }

    /// Removes an emitter slot, if it exists.
    pub fn remove_emitter(&mut self, index: usize) {
        if index >= MAX_EMITTERS {
            return;
        }
        if self.emitters[index].take().is_some() {
            self.emitter_count = self.emitter_count.saturating_sub(1);
        }
    }

    /// Spawns up to `count` particles inside `rect`, bounded by capacity.
    pub fn spawn_burst(&mut self, rect: Rect, count: usize) {
        if count == 0 {
            return;
        }
        if !self.enabled {
            self.dropped = self.dropped.saturating_add(count as u64);
            return;
        }
        let Some(rect) = sanitize_rect(rect) else {
            self.dropped = self.dropped.saturating_add(count as u64);
            return;
        };
        let requested = count.min(MAX_BURST);
        let emitter = Emitter {
            rect,
            rate_per_sec: 0.0,
            accumulator: 0.0,
            velocity: Vec2::new(0.0, -8.0),
            drift: Vec2::ZERO,
            size: DEFAULT_PARTICLE_SIZE,
            lifetime_ms: DEFAULT_PARTICLE_LIFETIME_MS,
            color: Color::rgba(0.78, 0.62, 1.0, 0.5),
            enabled: true,
        };
        for _ in 0..requested {
            if !self.spawn_from(&emitter) {
                self.dropped = self.dropped.saturating_add(1);
            }
        }
        if count > requested {
            self.dropped = self.dropped.saturating_add((count - requested) as u64);
        }
    }

    /// Host override for the running flag. The per-frame update recomputes the
    /// effective value from configuration and accessibility settings.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            for slot in self.emitters.iter_mut() {
                if let Some(emitter) = slot {
                    emitter.accumulator = 0.0;
                }
            }
        }
    }

    /// Number of live particles.
    pub fn active_count(&self) -> usize {
        self.particles.len()
    }

    /// Drops all particles and emitters, keeping the allocations.
    pub fn clear(&mut self) {
        self.particles.clear();
        self.emitters = [None; MAX_EMITTERS];
        self.emitter_count = 0;
    }

    /// Appends bounded particle draw commands to `list`.
    ///
    /// Particles are only emitted when the render tier still supports
    /// transparency (the reduced-effects tier does not). The list's own hard
    /// capacity stops the loop, so this can never overrun the frame.
    pub fn append_render(&self, list: &mut RenderList) {
        if self.particles.is_empty() || list.fallback() == FallbackLevel::ReducedEffects {
            return;
        }
        for particle in &self.particles {
            if list.len() >= MAX_RENDER_COMMANDS {
                break;
            }
            let opacity = clamp01(particle.opacity);
            if !particle.position.is_finite() {
                continue;
            }
            let position = Vec2::new(
                clamp(particle.position.x, -MAX_COORDINATE, MAX_COORDINATE),
                clamp(particle.position.y, -MAX_COORDINATE, MAX_COORDINATE),
            );
            let size = if particle.size.is_finite() {
                clamp(particle.size, 0.25, MAX_PARTICLE_SIZE)
            } else {
                DEFAULT_PARTICLE_SIZE
            };
            let color = Color::rgba(
                clamp01(particle.color.r),
                clamp01(particle.color.g),
                clamp01(particle.color.b),
                clamp01(particle.color.a),
            );
            list.push(RenderCommand::Particle {
                position,
                size,
                color,
                opacity,
            });
        }
    }

    /// Advances the xorshift stream.
    fn next_u64(&mut self) -> u64 {
        let mut x = self.rng_state;
        if x == 0 {
            x = RNG_SEED;
        }
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        x
    }

    /// Uniform value in `[0, 1)` from the deterministic stream.
    fn next_unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Spawns one particle from an emitter. Returns false when at capacity.
    fn spawn_from(&mut self, emitter: &Emitter) -> bool {
        if self.particles.len() >= self.max_particles {
            return false;
        }
        let Some(rect) = sanitize_rect(emitter.rect) else {
            return false;
        };
        let ux = self.next_unit();
        let uy = self.next_unit();
        let position = Vec2::new(
            clamp(rect.x + ux * rect.w, -MAX_COORDINATE, MAX_COORDINATE),
            clamp(rect.y + uy * rect.h, -MAX_COORDINATE, MAX_COORDINATE),
        );
        let jitter = Vec2::new(
            (self.next_unit() * 2.0 - 1.0) * SPAWN_JITTER,
            (self.next_unit() * 2.0 - 1.0) * SPAWN_JITTER,
        );
        let mut velocity = emitter.velocity + jitter;
        if !velocity.is_finite() {
            velocity = Vec2::ZERO;
        }
        velocity = velocity.clamp_length(MAX_PARTICLE_SPEED);
        let lifetime = if emitter.lifetime_ms.is_finite() {
            clamp(
                emitter.lifetime_ms,
                MIN_PARTICLE_LIFETIME_MS,
                MAX_PARTICLE_LIFETIME_MS,
            )
        } else {
            DEFAULT_PARTICLE_LIFETIME_MS
        };
        let size = if emitter.size.is_finite() {
            clamp(
                emitter.size * (0.75 + self.next_unit() * 0.5),
                0.25,
                MAX_PARTICLE_SIZE,
            )
        } else {
            DEFAULT_PARTICLE_SIZE
        };
        self.particles.push(Particle {
            position,
            velocity,
            age_ms: 0.0,
            lifetime_ms: lifetime,
            size,
            opacity: 0.0,
            fade_in_ms: (lifetime * 0.2).min(300.0),
            fade_out_ms: (lifetime * 0.35).min(600.0),
            color: emitter.color,
        });
        self.spawned = self.spawned.saturating_add(1);
        true
    }
}

impl Default for ParticleEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Subengine for ParticleEngine {
    fn id(&self) -> SubengineId {
        SubengineId::Particle
    }

    fn requirements(&self) -> SubengineRequirements {
        SubengineRequirements {
            surfaces: false,
            materials: false,
            render: true,
            shared_state: false,
            optional: true,
        }
    }

    fn init(&mut self, ctx: &mut EngineContext<'_>) -> Result<(), EngineError> {
        self.max_particles = ctx
            .config
            .particles
            .max_particles
            .min(ctx.config.performance.max_particles)
            .min(MAX_PARTICLES);
        if self.particles.capacity() < self.max_particles {
            self.particles
                .reserve(self.max_particles.saturating_sub(self.particles.len()));
        }
        Ok(())
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        let dt_secs = clamp(frame.delta_secs, 0.0, 0.25);
        let dt_ms = dt_secs * 1000.0;

        self.max_particles = ctx
            .config
            .particles
            .max_particles
            .min(ctx.config.performance.max_particles)
            .min(MAX_PARTICLES);
        if self.particles.len() > self.max_particles {
            self.particles.truncate(self.max_particles);
        }
        if self.particles.capacity() < self.max_particles {
            // Grow once to the configured bound; the hot path then only reuses
            // the existing allocation.
            self.particles
                .reserve(self.max_particles.saturating_sub(self.particles.len()));
        }

        let allowed = ctx.config.particles.enabled
            && frame.settings.particles_enabled
            && !frame.settings.reduced_motion
            && !frame.reduced_motion
            && !frame.settings.background
            && !frame.background;
        let was_enabled = self.enabled;
        self.enabled = allowed;
        let just_disabled = was_enabled && !allowed;

        // Emitter drift is shared ambient acceleration; particles carry no
        // per-emitter link, so the average of the enabled emitters is applied.
        let drift = if allowed {
            let mut sum = Vec2::ZERO;
            let mut count = 0.0f32;
            for slot in self.emitters.iter() {
                if let Some(emitter) = slot {
                    if emitter.enabled {
                        sum += emitter.drift;
                        count += 1.0;
                    }
                }
            }
            if count > 0.0 {
                (sum / count).clamp_length(MAX_DRIFT)
            } else {
                Vec2::ZERO
            }
        } else {
            Vec2::ZERO
        };

        if allowed {
            let density = clamp(ctx.config.particles.density, 0.0, 1.0);
            for index in 0..MAX_EMITTERS {
                let Some(mut emitter) = self.emitters[index] else {
                    continue;
                };
                if !emitter.enabled || sanitize_rect(emitter.rect).is_none() {
                    emitter.enabled = false;
                    emitter.accumulator = 0.0;
                    self.emitters[index] = Some(emitter);
                    continue;
                }
                emitter.rate_per_sec = clamp(emitter.rate_per_sec, 0.0, MAX_EMITTER_RATE);
                emitter.accumulator = clamp(
                    emitter.accumulator + emitter.rate_per_sec * dt_secs * density,
                    0.0,
                    MAX_ACCUMULATOR,
                );
                let spawn_count = floor(emitter.accumulator).max(0.0) as usize;
                emitter.accumulator = clamp(
                    emitter.accumulator - spawn_count as f32,
                    0.0,
                    MAX_ACCUMULATOR,
                );
                for _ in 0..spawn_count {
                    if !self.spawn_from(&emitter) {
                        self.dropped = self.dropped.saturating_add(1);
                    }
                }
                self.emitters[index] = Some(emitter);
            }
        } else {
            for slot in self.emitters.iter_mut() {
                if let Some(emitter) = slot {
                    emitter.accumulator = 0.0;
                }
            }
        }

        let mut index = 0;
        while index < self.particles.len() {
            let alive = {
                let particle = &mut self.particles[index];
                let lifetime = if particle.lifetime_ms.is_finite() {
                    clamp(particle.lifetime_ms, 0.0, MAX_PARTICLE_LIFETIME_MS)
                } else {
                    0.0
                };
                particle.lifetime_ms = lifetime;
                particle.fade_in_ms = if particle.fade_in_ms.is_finite() {
                    clamp(particle.fade_in_ms, 0.0, MAX_PARTICLE_LIFETIME_MS)
                } else {
                    0.0
                };
                particle.fade_out_ms = if particle.fade_out_ms.is_finite() {
                    clamp(particle.fade_out_ms, 0.0, MAX_PARTICLE_LIFETIME_MS)
                } else {
                    0.0
                };

                let age_step = if allowed {
                    dt_ms
                } else {
                    dt_ms * DISABLED_AGE_SPEED
                };
                particle.age_ms = clamp(particle.age_ms + age_step, 0.0, lifetime);
                if just_disabled {
                    // Shorten the remaining life once so a disabled subsystem
                    // clears quickly instead of finishing every original
                    // lifetime.
                    let tail = clamp(particle.fade_out_ms, 1.0, DISABLED_FADE_MS);
                    particle.fade_out_ms = tail;
                    particle.lifetime_ms = particle.lifetime_ms.min(particle.age_ms + tail);
                }

                let mut velocity = particle.velocity;
                if !velocity.is_finite() {
                    velocity = Vec2::ZERO;
                }
                velocity += drift * dt_secs;
                velocity = velocity.clamp_length(MAX_PARTICLE_SPEED);
                particle.velocity = velocity;

                let mut position = particle.position;
                if !position.is_finite() {
                    position = Vec2::ZERO;
                }
                position += velocity * dt_secs;
                particle.position = Vec2::new(
                    clamp(position.x, -MAX_COORDINATE, MAX_COORDINATE),
                    clamp(position.y, -MAX_COORDINATE, MAX_COORDINATE),
                );

                particle.size = if particle.size.is_finite() {
                    clamp(particle.size, 0.25, MAX_PARTICLE_SIZE)
                } else {
                    DEFAULT_PARTICLE_SIZE
                };
                particle.opacity = particle_opacity(particle);

                particle.age_ms < particle.lifetime_ms
                    && particle.lifetime_ms > 0.0
                    && particle.opacity.is_finite()
            };
            if alive {
                index += 1;
            } else {
                self.particles.swap_remove(index);
            }
        }

        // Ambient particles belong behind the interface: they are appended
        // before the surface pass assembles its commands. A background desktop
        // renders nothing at all.
        if !frame.background {
            self.append_render(ctx.render);
        }
    }

    fn shutdown(&mut self, _ctx: &mut EngineContext<'_>) {
        // Release the retained particle allocation; initialization reserves it
        // again if the engine is started once more.
        self.particles = Vec::new();
        self.emitters = [None; MAX_EMITTERS];
        self.emitter_count = 0;
        self.rng_state = RNG_SEED;
        self.enabled = false;
    }
}

/// Fade-in times fade-out ramp for a particle's current age.
fn particle_opacity(particle: &Particle) -> f32 {
    let lifetime = particle.lifetime_ms.max(0.0);
    let age = clamp(particle.age_ms, 0.0, lifetime);
    let fade_in = if particle.fade_in_ms > 0.001 {
        clamp01(age / particle.fade_in_ms)
    } else {
        1.0
    };
    let remaining = (lifetime - age).max(0.0);
    let fade_out = if particle.fade_out_ms > 0.001 {
        clamp01(remaining / particle.fade_out_ms)
    } else {
        1.0
    };
    clamp01(fade_in * fade_out)
}

/// Validates and bounds a host-provided emission rectangle.
fn sanitize_rect(rect: Rect) -> Option<Rect> {
    if !rect.is_finite() {
        return None;
    }
    let w = rect.w.min(MAX_SURFACE_DIMENSION);
    let h = rect.h.min(MAX_SURFACE_DIMENSION);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    Some(Rect::new(
        clamp(rect.x, -MAX_COORDINATE, MAX_COORDINATE),
        clamp(rect.y, -MAX_COORDINATE, MAX_COORDINATE),
        w,
        h,
    ))
}
