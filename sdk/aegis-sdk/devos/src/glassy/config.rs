//! Centralized Glassy Engine configuration.
//!
//! Configuration is data: a profile selects a set of validated defaults and a
//! flat key/value document (installed at
//! `/System/Core/GlassyEngine/Configuration/glassy.conf`) can override any
//! field. Every value is clamped to a safe range; a malformed line is counted
//! and ignored, never fatal. Applications never get to pick arbitrary resource
//! limits through this type - the engine keeps its own hard bounds.

use super::math::clamp;
use alloc::string::String;
use alloc::vec::Vec;

/// Named performance/visual profile.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Profile {
    Cinematic,
    Balanced,
    Lightweight,
    PowerSaving,
    ReducedMotion,
}

impl Profile {
    pub const ALL: [Self; 5] = [
        Self::Cinematic,
        Self::Balanced,
        Self::Lightweight,
        Self::PowerSaving,
        Self::ReducedMotion,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cinematic => "cinematic",
            Self::Balanced => "balanced",
            Self::Lightweight => "lightweight",
            Self::PowerSaving => "power-saving",
            Self::ReducedMotion => "reduced-motion",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Cinematic => "Cinematic",
            Self::Balanced => "Balanced",
            Self::Lightweight => "Lightweight",
            Self::PowerSaving => "Power Saving",
            Self::ReducedMotion => "Reduced Motion",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let lowered = text.trim();
        Self::ALL.into_iter().find(|profile| {
            profile.as_str().eq_ignore_ascii_case(lowered)
                || profile.name().eq_ignore_ascii_case(lowered)
        })
    }

    pub const fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Cinematic,
            2 => Self::Lightweight,
            3 => Self::PowerSaving,
            4 => Self::ReducedMotion,
            _ => Self::Balanced,
        }
    }

    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Cinematic => 0,
            Self::Balanced => 1,
            Self::Lightweight => 2,
            Self::PowerSaving => 3,
            Self::ReducedMotion => 4,
        }
    }

    /// Profiles that must behave as reduced motion even without an explicit
    /// accessibility override.
    pub const fn implies_reduced_motion(self) -> bool {
        matches!(self, Self::ReducedMotion | Self::PowerSaving)
    }

    /// Overall multiplier applied to decorative animation lengths.
    pub const fn motion_scale(self) -> f32 {
        match self {
            Self::Cinematic => 1.0,
            Self::Balanced => 0.85,
            Self::Lightweight => 0.6,
            Self::PowerSaving => 0.35,
            Self::ReducedMotion => 0.0,
        }
    }
}

impl Default for Profile {
    fn default() -> Self {
        Self::Balanced
    }
}

/// Coarse quality level shared by the effect categories.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum QualityLevel {
    Off,
    Low,
    Medium,
    High,
    Ultra,
}

impl QualityLevel {
    pub const ALL: [Self; 5] = [
        Self::Off,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::Ultra,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Ultra => "ultra",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|level| level.as_str().eq_ignore_ascii_case(text.trim()))
    }

    pub const fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Off,
            1 => Self::Low,
            2 => Self::Medium,
            3 => Self::High,
            _ => Self::Ultra,
        }
    }

    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Low => 1,
            Self::Medium => 2,
            Self::High => 3,
            Self::Ultra => 4,
        }
    }

    pub const fn enabled(self) -> bool {
        !matches!(self, Self::Off)
    }

    /// Multiplier in `0..=1` for effect strengths.
    pub const fn factor(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Low => 0.25,
            Self::Medium => 0.5,
            Self::High => 0.85,
            Self::Ultra => 1.0,
        }
    }

    /// Sample counts for sampling-based effects.
    pub const fn samples(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Low => 2,
            Self::Medium => 4,
            Self::High => 8,
            Self::Ultra => 16,
        }
    }
}

/// Per-category quality selection.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct QualitySettings {
    pub material: QualityLevel,
    pub blur: QualityLevel,
    pub refraction: QualityLevel,
    pub reflection: QualityLevel,
    pub lighting: QualityLevel,
    pub animation: QualityLevel,
    pub idle: QualityLevel,
    pub particles: QualityLevel,
}

impl QualitySettings {
    pub const fn balanced() -> Self {
        Self {
            material: QualityLevel::High,
            blur: QualityLevel::Medium,
            refraction: QualityLevel::Medium,
            reflection: QualityLevel::Medium,
            lighting: QualityLevel::High,
            animation: QualityLevel::High,
            idle: QualityLevel::Medium,
            particles: QualityLevel::Low,
        }
    }

    pub const fn cinematic() -> Self {
        Self {
            material: QualityLevel::Ultra,
            blur: QualityLevel::High,
            refraction: QualityLevel::High,
            reflection: QualityLevel::High,
            lighting: QualityLevel::Ultra,
            animation: QualityLevel::Ultra,
            idle: QualityLevel::High,
            particles: QualityLevel::Medium,
        }
    }

    pub const fn lightweight() -> Self {
        Self {
            material: QualityLevel::Medium,
            blur: QualityLevel::Low,
            refraction: QualityLevel::Low,
            reflection: QualityLevel::Low,
            lighting: QualityLevel::Medium,
            animation: QualityLevel::Medium,
            idle: QualityLevel::Low,
            particles: QualityLevel::Off,
        }
    }

    pub const fn power_saving() -> Self {
        Self {
            material: QualityLevel::Low,
            blur: QualityLevel::Off,
            refraction: QualityLevel::Off,
            reflection: QualityLevel::Low,
            lighting: QualityLevel::Low,
            animation: QualityLevel::Low,
            idle: QualityLevel::Off,
            particles: QualityLevel::Off,
        }
    }

    /// Reduced-motion keeps static visual quality but removes animation.
    pub const fn reduced_motion() -> Self {
        Self {
            material: QualityLevel::High,
            blur: QualityLevel::Medium,
            refraction: QualityLevel::Low,
            reflection: QualityLevel::Low,
            lighting: QualityLevel::Medium,
            animation: QualityLevel::Off,
            idle: QualityLevel::Off,
            particles: QualityLevel::Off,
        }
    }

    pub const fn for_profile(profile: Profile) -> Self {
        match profile {
            Profile::Cinematic => Self::cinematic(),
            Profile::Balanced => Self::balanced(),
            Profile::Lightweight => Self::lightweight(),
            Profile::PowerSaving => Self::power_saving(),
            Profile::ReducedMotion => Self::reduced_motion(),
        }
    }
}

impl Default for QualitySettings {
    fn default() -> Self {
        Self::balanced()
    }
}

/// Spring parameters shared by motion, dock and window physics.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SpringSettings {
    pub stiffness: f32,
    pub damping: f32,
    pub mass: f32,
    pub rest_threshold: f32,
    pub max_substep_secs: f32,
    pub max_velocity: f32,
}

impl SpringSettings {
    pub const fn responsive() -> Self {
        Self {
            stiffness: 260.0,
            damping: 28.0,
            mass: 1.0,
            rest_threshold: 0.01,
            max_substep_secs: 1.0 / 240.0,
            max_velocity: 20_000.0,
        }
    }

    pub const fn gentle() -> Self {
        Self {
            stiffness: 140.0,
            damping: 22.0,
            mass: 1.0,
            rest_threshold: 0.01,
            max_substep_secs: 1.0 / 240.0,
            max_velocity: 20_000.0,
        }
    }

    pub fn validate(&mut self) {
        self.stiffness = clamp(self.stiffness, 1.0, 2000.0);
        self.damping = clamp(self.damping, 0.0, 200.0);
        self.mass = clamp(self.mass, 0.05, 20.0);
        self.rest_threshold = clamp(self.rest_threshold, 1.0e-5, 1.0);
        self.max_substep_secs = clamp(self.max_substep_secs, 1.0 / 1000.0, 1.0 / 60.0);
        self.max_velocity = clamp(self.max_velocity, 100.0, 1_000_000.0);
    }

    /// Critical damping coefficient for the configured stiffness and mass.
    pub fn critical_damping(&self) -> f32 {
        2.0 * super::math::sqrt(self.stiffness * self.mass)
    }

    pub fn damping_ratio(&self) -> f32 {
        let critical = self.critical_damping();
        if critical <= 0.0 {
            0.0
        } else {
            self.damping / critical
        }
    }
}

impl Default for SpringSettings {
    fn default() -> Self {
        Self::responsive()
    }
}

/// Refraction tuning.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RefractionSettings {
    pub enabled: bool,
    pub strength: f32,
    pub edge_bias: f32,
    pub max_displacement: f32,
    pub quality_samples: u8,
    pub animate: bool,
    pub text_safe_limit: f32,
}

impl RefractionSettings {
    pub const fn defaults() -> Self {
        Self {
            enabled: true,
            strength: 0.5,
            edge_bias: 0.65,
            max_displacement: 18.0,
            quality_samples: 8,
            animate: true,
            text_safe_limit: 0.35,
        }
    }

    pub fn validate(&mut self) {
        self.strength = clamp(self.strength, 0.0, 1.0);
        self.edge_bias = clamp(self.edge_bias, 0.0, 1.0);
        self.max_displacement = clamp(self.max_displacement, 0.0, 64.0);
        self.quality_samples = self.quality_samples.min(32);
        self.text_safe_limit = clamp(self.text_safe_limit, 0.0, 1.0);
    }
}

impl Default for RefractionSettings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Lighting tuning.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LightingSettings {
    pub enabled: bool,
    pub ambient: f32,
    pub max_lights: usize,
    pub specular_strength: f32,
    pub pointer_influence: f32,
    pub coherence: f32,
}

impl LightingSettings {
    pub const fn defaults() -> Self {
        Self {
            enabled: true,
            ambient: 0.35,
            max_lights: 4,
            specular_strength: 0.6,
            pointer_influence: 0.8,
            coherence: 0.75,
        }
    }

    pub fn validate(&mut self) {
        self.ambient = clamp(self.ambient, 0.0, 1.0);
        self.max_lights = self.max_lights.clamp(0, 8);
        self.specular_strength = clamp(self.specular_strength, 0.0, 1.0);
        self.pointer_influence = clamp(self.pointer_influence, 0.0, 1.0);
        self.coherence = clamp(self.coherence, 0.0, 1.0);
    }
}

impl Default for LightingSettings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Reflection tuning.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ReflectionSettings {
    pub enabled: bool,
    pub intensity: f32,
    pub drift_speed: f32,
    pub band_width: f32,
    pub max_band: f32,
    pub soft_fallback: bool,
}

impl ReflectionSettings {
    pub const fn defaults() -> Self {
        Self {
            enabled: true,
            intensity: 0.45,
            drift_speed: 0.18,
            band_width: 0.35,
            max_band: 0.7,
            soft_fallback: true,
        }
    }

    pub fn validate(&mut self) {
        self.intensity = clamp(self.intensity, 0.0, 1.0);
        self.drift_speed = clamp(self.drift_speed, 0.0, 2.0);
        self.band_width = clamp(self.band_width, 0.05, 1.0);
        self.max_band = clamp(self.max_band, 0.0, 1.0);
    }
}

impl Default for ReflectionSettings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Pointer interaction tuning.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PointerSettings {
    pub enabled: bool,
    pub smoothing: f32,
    pub proximity_radius: f32,
    pub hover_radius: f32,
    pub velocity_scale: f32,
    pub max_velocity: f32,
    pub max_tracked_surfaces: usize,
}

impl PointerSettings {
    pub const fn defaults() -> Self {
        Self {
            enabled: true,
            smoothing: 18.0,
            proximity_radius: 96.0,
            hover_radius: 8.0,
            velocity_scale: 1.0,
            max_velocity: 8_000.0,
            max_tracked_surfaces: 128,
        }
    }

    pub fn validate(&mut self) {
        self.smoothing = clamp(self.smoothing, 0.1, 120.0);
        self.proximity_radius = clamp(self.proximity_radius, 0.0, 512.0);
        self.hover_radius = clamp(self.hover_radius, 0.0, 64.0);
        self.velocity_scale = clamp(self.velocity_scale, 0.0, 8.0);
        self.max_velocity = clamp(self.max_velocity, 0.0, 100_000.0);
        self.max_tracked_surfaces = self.max_tracked_surfaces.clamp(0, 512);
    }
}

impl Default for PointerSettings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Magnification tuning (dock and any other magnifiable strip).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MagnificationSettings {
    pub enabled: bool,
    pub radius: f32,
    pub max_scale: f32,
    pub neighbor_influence: f32,
    pub spacing_expansion: f32,
}

impl MagnificationSettings {
    pub const fn defaults() -> Self {
        Self {
            enabled: true,
            radius: 140.0,
            max_scale: 1.45,
            neighbor_influence: 0.65,
            spacing_expansion: 0.35,
        }
    }

    pub fn validate(&mut self) {
        self.radius = clamp(self.radius, 16.0, 512.0);
        self.max_scale = clamp(self.max_scale, 1.0, 2.0);
        self.neighbor_influence = clamp(self.neighbor_influence, 0.0, 1.0);
        self.spacing_expansion = clamp(self.spacing_expansion, 0.0, 1.0);
    }
}

impl Default for MagnificationSettings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Motion/animation bookkeeping.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MotionSettings {
    pub max_animations: usize,
    pub default_duration_ms: f32,
    pub intensity: f32,
    pub completion_queue: usize,
}

impl MotionSettings {
    pub const fn defaults() -> Self {
        Self {
            max_animations: 256,
            default_duration_ms: 220.0,
            intensity: 1.0,
            completion_queue: 64,
        }
    }

    pub fn validate(&mut self) {
        self.max_animations = self.max_animations.clamp(0, 1024);
        self.default_duration_ms = clamp(self.default_duration_ms, 0.0, 5000.0);
        self.intensity = clamp(self.intensity, 0.0, 2.0);
        self.completion_queue = self.completion_queue.clamp(0, 256);
    }
}

impl Default for MotionSettings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Window physics tuning.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct WindowPhysicsSettings {
    pub enabled: bool,
    pub spring: SpringSettings,
    pub snap_distance: f32,
    pub edge_attraction: f32,
    pub max_velocity: f32,
    pub momentum: f32,
    pub max_wobble: f32,
}

impl WindowPhysicsSettings {
    pub const fn defaults() -> Self {
        Self {
            enabled: true,
            spring: SpringSettings::responsive(),
            snap_distance: 24.0,
            edge_attraction: 0.35,
            max_velocity: 6_000.0,
            momentum: 0.25,
            max_wobble: 4.0,
        }
    }

    pub fn validate(&mut self) {
        self.spring.validate();
        self.snap_distance = clamp(self.snap_distance, 0.0, 128.0);
        self.edge_attraction = clamp(self.edge_attraction, 0.0, 1.0);
        self.max_velocity = clamp(self.max_velocity, 0.0, 100_000.0);
        self.momentum = clamp(self.momentum, 0.0, 1.0);
        self.max_wobble = clamp(self.max_wobble, 0.0, 32.0);
    }
}

impl Default for WindowPhysicsSettings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Transition tuning.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TransitionSettings {
    pub enabled: bool,
    pub duration_scale: f32,
    pub max_active: usize,
    pub overshoot: f32,
}

impl TransitionSettings {
    pub const fn defaults() -> Self {
        Self {
            enabled: true,
            duration_scale: 1.0,
            max_active: 32,
            overshoot: 0.06,
        }
    }

    pub fn validate(&mut self) {
        self.duration_scale = clamp(self.duration_scale, 0.0, 4.0);
        self.max_active = self.max_active.clamp(0, 128);
        self.overshoot = clamp(self.overshoot, 0.0, 0.5);
    }
}

impl Default for TransitionSettings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Morphing tuning.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MorphingSettings {
    pub enabled: bool,
    pub duration_ms: f32,
    pub max_active: usize,
    pub content_continuity: bool,
}

impl MorphingSettings {
    pub const fn defaults() -> Self {
        Self {
            enabled: true,
            duration_ms: 260.0,
            max_active: 16,
            content_continuity: true,
        }
    }

    pub fn validate(&mut self) {
        self.duration_ms = clamp(self.duration_ms, 0.0, 2000.0);
        self.max_active = self.max_active.clamp(0, 64);
    }
}

impl Default for MorphingSettings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Idle ambience tuning.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct IdleSettings {
    pub enabled: bool,
    pub intensity: f32,
    pub breathing_period_ms: f32,
    pub gradient_drift_period_ms: f32,
    pub reflection_drift_period_ms: f32,
    pub ambient_motion: f32,
    pub interaction_fade_ms: f32,
}

impl IdleSettings {
    pub const fn defaults() -> Self {
        Self {
            enabled: true,
            intensity: 0.35,
            breathing_period_ms: 9_000.0,
            gradient_drift_period_ms: 26_000.0,
            reflection_drift_period_ms: 18_000.0,
            ambient_motion: 0.18,
            interaction_fade_ms: 320.0,
        }
    }

    pub fn validate(&mut self) {
        self.intensity = clamp(self.intensity, 0.0, 1.0);
        self.breathing_period_ms = clamp(self.breathing_period_ms, 1_000.0, 600_000.0);
        self.gradient_drift_period_ms = clamp(self.gradient_drift_period_ms, 1_000.0, 600_000.0);
        self.reflection_drift_period_ms =
            clamp(self.reflection_drift_period_ms, 1_000.0, 600_000.0);
        self.ambient_motion = clamp(self.ambient_motion, 0.0, 1.0);
        self.interaction_fade_ms = clamp(self.interaction_fade_ms, 0.0, 10_000.0);
    }
}

impl Default for IdleSettings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Particle tuning.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ParticleSettings {
    pub enabled: bool,
    pub max_particles: usize,
    pub density: f32,
    pub desktop_only: bool,
}

impl ParticleSettings {
    pub const fn defaults() -> Self {
        Self {
            enabled: true,
            max_particles: 128,
            density: 0.35,
            desktop_only: true,
        }
    }

    pub fn validate(&mut self) {
        self.max_particles = self.max_particles.clamp(0, 512);
        self.density = clamp(self.density, 0.0, 1.0);
    }
}

impl Default for ParticleSettings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Focus feedback tuning.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FocusSettings {
    pub enabled: bool,
    pub transition_ms: f32,
    pub border_gain: f32,
    pub clarity_gain: f32,
    pub shadow_gain: f32,
    pub high_contrast_border: f32,
}

impl FocusSettings {
    pub const fn defaults() -> Self {
        Self {
            enabled: true,
            transition_ms: 180.0,
            border_gain: 0.5,
            clarity_gain: 0.2,
            shadow_gain: 0.35,
            high_contrast_border: 2.0,
        }
    }

    pub fn validate(&mut self) {
        self.transition_ms = clamp(self.transition_ms, 0.0, 2000.0);
        self.border_gain = clamp(self.border_gain, 0.0, 1.0);
        self.clarity_gain = clamp(self.clarity_gain, 0.0, 1.0);
        self.shadow_gain = clamp(self.shadow_gain, 0.0, 1.0);
        self.high_contrast_border = clamp(self.high_contrast_border, 0.5, 6.0);
    }
}

impl Default for FocusSettings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Dock tuning.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct DockSettings {
    pub enabled: bool,
    pub magnification: MagnificationSettings,
    pub spring: SpringSettings,
    pub hover_lift: f32,
    pub press_scale: f32,
    pub auto_hide: bool,
    pub visibility_animation_ms: f32,
    pub max_items: usize,
}

impl DockSettings {
    pub const fn defaults() -> Self {
        Self {
            enabled: true,
            magnification: MagnificationSettings::defaults(),
            spring: SpringSettings::gentle(),
            hover_lift: 8.0,
            press_scale: 0.92,
            auto_hide: false,
            visibility_animation_ms: 220.0,
            max_items: 24,
        }
    }

    pub fn validate(&mut self) {
        self.magnification.validate();
        self.spring.validate();
        self.hover_lift = clamp(self.hover_lift, 0.0, 32.0);
        self.press_scale = clamp(self.press_scale, 0.5, 1.0);
        self.visibility_animation_ms = clamp(self.visibility_animation_ms, 0.0, 2000.0);
        self.max_items = self.max_items.clamp(1, super::limits::MAX_DOCK_ITEMS);
    }
}

impl Default for DockSettings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Accessibility overrides. `None` means "follow the system preference".
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct AccessibilityOverrides {
    pub reduced_motion: Option<bool>,
    pub high_contrast: Option<bool>,
    pub reduced_transparency: Option<bool>,
    pub reduced_refraction: Option<bool>,
    pub magnification: Option<bool>,
    pub stable_focus: Option<bool>,
}

/// Resource and scheduling limits.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PerformanceSettings {
    pub max_surfaces: usize,
    pub max_animations: usize,
    pub max_particles: usize,
    pub frame_budget_us: u32,
    pub idle_throttle_ms: u32,
    pub allow_background_capture: bool,
}

impl PerformanceSettings {
    pub const fn defaults() -> Self {
        Self {
            max_surfaces: 192,
            max_animations: 256,
            max_particles: 128,
            frame_budget_us: 16_000,
            idle_throttle_ms: 250,
            allow_background_capture: true,
        }
    }

    pub fn validate(&mut self) {
        self.max_surfaces = self.max_surfaces.clamp(8, 1024);
        self.max_animations = self.max_animations.clamp(0, 4096);
        self.max_particles = self.max_particles.clamp(0, 2048);
        self.frame_budget_us = self.frame_budget_us.clamp(500, 200_000);
        self.idle_throttle_ms = self.idle_throttle_ms.clamp(0, 10_000);
    }
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Errors recorded while reading configuration. Nothing here is fatal.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ConfigError {
    LineTooLong,
    TooManyLines,
    InvalidValue,
    UnknownKey,
}

impl ConfigError {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LineTooLong => "configuration line exceeds the length limit",
            Self::TooManyLines => "configuration has too many lines",
            Self::InvalidValue => "configuration value is invalid; default kept",
            Self::UnknownKey => "unknown configuration key ignored",
        }
    }
}

/// Result of parsing a configuration document.
#[derive(Clone, Debug)]
pub struct ConfigLoad {
    pub config: GlassyConfig,
    pub errors: Vec<ConfigError>,
    pub overrides_applied: usize,
}

/// The complete engine configuration.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct GlassyConfig {
    pub enabled: bool,
    pub profile: Profile,
    pub quality: QualitySettings,
    pub spring: SpringSettings,
    pub refraction: RefractionSettings,
    pub lighting: LightingSettings,
    pub reflection: ReflectionSettings,
    pub pointer: PointerSettings,
    pub magnification: MagnificationSettings,
    pub motion: MotionSettings,
    pub window_physics: WindowPhysicsSettings,
    pub transition: TransitionSettings,
    pub morphing: MorphingSettings,
    pub idle: IdleSettings,
    pub particles: ParticleSettings,
    pub focus: FocusSettings,
    pub dock: DockSettings,
    pub accessibility: AccessibilityOverrides,
    pub performance: PerformanceSettings,
}

impl GlassyConfig {
    /// Defaults for a profile, fully validated.
    pub fn for_profile(profile: Profile) -> Self {
        let mut config = Self {
            enabled: true,
            profile,
            quality: QualitySettings::for_profile(profile),
            spring: SpringSettings::responsive(),
            refraction: RefractionSettings::defaults(),
            lighting: LightingSettings::defaults(),
            reflection: ReflectionSettings::defaults(),
            pointer: PointerSettings::defaults(),
            magnification: MagnificationSettings::defaults(),
            motion: MotionSettings::defaults(),
            window_physics: WindowPhysicsSettings::defaults(),
            transition: TransitionSettings::defaults(),
            morphing: MorphingSettings::defaults(),
            idle: IdleSettings::defaults(),
            particles: ParticleSettings::defaults(),
            focus: FocusSettings::defaults(),
            dock: DockSettings::defaults(),
            accessibility: AccessibilityOverrides::default(),
            performance: PerformanceSettings::defaults(),
        };
        config.apply_profile_limits();
        config.validate();
        config
    }

    pub fn balanced() -> Self {
        Self::for_profile(Profile::Balanced)
    }

    fn apply_profile_limits(&mut self) {
        match self.profile {
            Profile::Cinematic => {
                self.idle.intensity = 0.45;
                self.particles.density = 0.6;
                self.dock.magnification.max_scale = 1.55;
            }
            Profile::Balanced => {}
            Profile::Lightweight => {
                self.idle.intensity = 0.2;
                self.particles.enabled = false;
                self.dock.magnification.max_scale = 1.3;
            }
            Profile::PowerSaving => {
                self.idle.enabled = false;
                self.particles.enabled = false;
                self.transition.duration_scale = 0.5;
                self.dock.magnification.enabled = false;
            }
            Profile::ReducedMotion => {
                self.idle.enabled = false;
                self.particles.enabled = false;
                self.dock.magnification.enabled = false;
                self.accessibility.reduced_motion = Some(true);
            }
        }
    }

    /// Clamps every field into its safe range.
    pub fn validate(&mut self) {
        self.spring.validate();
        self.refraction.validate();
        self.lighting.validate();
        self.reflection.validate();
        self.pointer.validate();
        self.magnification.validate();
        self.motion.validate();
        self.window_physics.validate();
        self.transition.validate();
        self.morphing.validate();
        self.idle.validate();
        self.particles.validate();
        self.focus.validate();
        self.dock.validate();
        self.performance.validate();
    }

    /// Whether motion is disabled by profile or override.
    pub fn reduced_motion_requested(&self) -> Option<bool> {
        self.accessibility
            .reduced_motion
            .or(if self.profile.implies_reduced_motion() {
                Some(true)
            } else {
                None
            })
    }

    /// Parses a key/value configuration document.
    ///
    /// The format is line oriented: `#`/`;` comments, optional `[Section]`
    /// headers, and `key = value` pairs. Keys are accepted with or without
    /// their section prefix (both `dock.max_scale` and `max_scale` inside
    /// `[Dock]` work). Unknown keys are ignored and reported.
    pub fn parse(text: &str) -> ConfigLoad {
        const MAX_LINES: usize = 512;
        const MAX_LINE: usize = 256;
        let mut config = Self::balanced();
        let mut section = String::new();
        let mut errors = Vec::new();
        let mut overrides = 0usize;
        let mut line_count = 0usize;
        // Quality categories set explicitly by the document. A later
        // `profile` line resets quality to the profile defaults, so these are
        // re-applied afterwards: an explicit key beats a profile default
        // regardless of line order.
        let mut explicit_quality = [None; QUALITY_CATEGORIES];
        for raw in text.lines() {
            line_count += 1;
            if line_count > MAX_LINES {
                push_error(&mut errors, ConfigError::TooManyLines);
                break;
            }
            if raw.len() > MAX_LINE {
                push_error(&mut errors, ConfigError::LineTooLong);
                continue;
            }
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
                section.clear();
                for ch in name.trim().chars().take(31) {
                    section.push(ch.to_ascii_lowercase());
                }
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                push_error(&mut errors, ConfigError::InvalidValue);
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            match config.apply_key(&section, key, value, &mut explicit_quality) {
                Ok(()) => overrides += 1,
                Err(error) => push_error(&mut errors, error),
            }
        }
        config.validate();
        ConfigLoad { config, errors, overrides_applied: overrides }
    }

    fn apply_key(
        &mut self,
        section: &str,
        key: &str,
        value: &str,
        explicit_quality: &mut [Option<QualityLevel>; QUALITY_CATEGORIES],
    ) -> Result<(), ConfigError> {
        let full = if section.is_empty() {
            String::from(key)
        } else {
            let mut full = String::from(section);
            full.push('.');
            full.push_str(key);
            full
        };
        let key = full.to_ascii_lowercase();
        let key = key.as_str();
        match key {
            "glassy.enabled" | "enabled" => self.enabled = parse_bool(value)?,
            "glassy.profile" | "profile" => {
                self.profile = Profile::parse(value).ok_or(ConfigError::InvalidValue)?;
                let profile = self.profile;
                self.quality = QualitySettings::for_profile(profile);
                for (category, level) in explicit_quality.iter().copied().enumerate() {
                    if let Some(level) = level {
                        *quality_category(&mut self.quality, category) = level;
                    }
                }
                self.apply_profile_limits();
            }
            "quality.material" | "material.quality" => {
                self.set_quality(0, parse_quality(value)?, explicit_quality)
            }
            "quality.blur" | "blur.quality" => {
                self.set_quality(1, parse_quality(value)?, explicit_quality)
            }
            "quality.refraction" | "refraction.quality" => {
                self.set_quality(2, parse_quality(value)?, explicit_quality)
            }
            "quality.reflection" | "reflection.quality" => {
                self.set_quality(3, parse_quality(value)?, explicit_quality)
            }
            "quality.lighting" | "lighting.quality" => {
                self.set_quality(4, parse_quality(value)?, explicit_quality)
            }
            "quality.animation" | "animation.quality" => {
                self.set_quality(5, parse_quality(value)?, explicit_quality)
            }
            "quality.idle" | "idle.quality" => {
                self.set_quality(6, parse_quality(value)?, explicit_quality)
            }
            "quality.particles" | "particles.quality" => {
                self.set_quality(7, parse_quality(value)?, explicit_quality)
            }
            "animation.intensity" | "motion.intensity" => {
                self.motion.intensity = parse_f32(value)?
            }
            "animation.duration_ms" => self.motion.default_duration_ms = parse_f32(value)?,
            "refraction.enabled" => self.refraction.enabled = parse_bool(value)?,
            "refraction.strength" => self.refraction.strength = parse_f32(value)?,
            "refraction.edge_bias" => self.refraction.edge_bias = parse_f32(value)?,
            "refraction.max_displacement" => self.refraction.max_displacement = parse_f32(value)?,
            "refraction.animate" => self.refraction.animate = parse_bool(value)?,
            "lighting.enabled" => self.lighting.enabled = parse_bool(value)?,
            "lighting.ambient" => self.lighting.ambient = parse_f32(value)?,
            "lighting.specular" => self.lighting.specular_strength = parse_f32(value)?,
            "lighting.pointer_influence" => self.lighting.pointer_influence = parse_f32(value)?,
            "reflection.enabled" => self.reflection.enabled = parse_bool(value)?,
            "reflection.intensity" => self.reflection.intensity = parse_f32(value)?,
            "reflection.drift_speed" => self.reflection.drift_speed = parse_f32(value)?,
            "pointer.enabled" => self.pointer.enabled = parse_bool(value)?,
            "pointer.smoothing" => self.pointer.smoothing = parse_f32(value)?,
            "pointer.proximity_radius" => self.pointer.proximity_radius = parse_f32(value)?,
            "dock.enabled" => self.dock.enabled = parse_bool(value)?,
            "dock.magnification" | "dock.magnification.enabled" => {
                self.dock.magnification.enabled = parse_bool(value)?
            }
            "dock.max_scale" | "dock.magnification.max_scale" => {
                self.dock.magnification.max_scale = parse_f32(value)?
            }
            "dock.magnification_radius" | "dock.magnification.radius" => {
                self.dock.magnification.radius = parse_f32(value)?
            }
            "dock.hover_lift" => self.dock.hover_lift = parse_f32(value)?,
            "dock.auto_hide" => self.dock.auto_hide = parse_bool(value)?,
            "dock.spring.stiffness" => self.dock.spring.stiffness = parse_f32(value)?,
            "dock.spring.damping" => self.dock.spring.damping = parse_f32(value)?,
            "spring.stiffness" => self.spring.stiffness = parse_f32(value)?,
            "spring.damping" => self.spring.damping = parse_f32(value)?,
            "spring.mass" => self.spring.mass = parse_f32(value)?,
            "window_physics.enabled" => self.window_physics.enabled = parse_bool(value)?,
            "window_physics.snap_distance" => self.window_physics.snap_distance = parse_f32(value)?,
            "window_physics.momentum" => self.window_physics.momentum = parse_f32(value)?,
            "transition.enabled" => self.transition.enabled = parse_bool(value)?,
            "transition.duration_scale" => self.transition.duration_scale = parse_f32(value)?,
            "morphing.enabled" => self.morphing.enabled = parse_bool(value)?,
            "morphing.duration_ms" => self.morphing.duration_ms = parse_f32(value)?,
            "idle.enabled" => self.idle.enabled = parse_bool(value)?,
            "idle.intensity" => self.idle.intensity = parse_f32(value)?,
            "idle.breathing_period_ms" => self.idle.breathing_period_ms = parse_f32(value)?,
            "particles.enabled" => self.particles.enabled = parse_bool(value)?,
            "particles.density" => self.particles.density = parse_f32(value)?,
            "particles.max_particles" => {
                self.particles.max_particles = parse_usize(value)?
            }
            "focus.enabled" => self.focus.enabled = parse_bool(value)?,
            "focus.transition_ms" => self.focus.transition_ms = parse_f32(value)?,
            "accessibility.reduced_motion" => {
                self.accessibility.reduced_motion = Some(parse_bool(value)?)
            }
            "accessibility.high_contrast" => {
                self.accessibility.high_contrast = Some(parse_bool(value)?)
            }
            "accessibility.reduced_transparency" => {
                self.accessibility.reduced_transparency = Some(parse_bool(value)?)
            }
            "accessibility.reduced_refraction" => {
                self.accessibility.reduced_refraction = Some(parse_bool(value)?)
            }
            "accessibility.magnification" => {
                self.accessibility.magnification = Some(parse_bool(value)?)
            }
            "accessibility.stable_focus" => {
                self.accessibility.stable_focus = Some(parse_bool(value)?)
            }
            "performance.max_surfaces" => {
                self.performance.max_surfaces = parse_usize(value)?
            }
            "performance.max_animations" => {
                self.performance.max_animations = parse_usize(value)?
            }
            "performance.frame_budget_us" => {
                self.performance.frame_budget_us = parse_usize(value)?.min(u32::MAX as usize) as u32
            }
            "performance.idle_throttle_ms" => {
                self.performance.idle_throttle_ms = parse_usize(value)?.min(u32::MAX as usize) as u32
            }
            "performance.allow_background_capture" => {
                self.performance.allow_background_capture = parse_bool(value)?
            }
            _ => return Err(ConfigError::UnknownKey),
        }
        Ok(())
    }

    /// Applies one explicit quality selection and remembers it, so a later
    /// `profile` line cannot discard it.
    fn set_quality(
        &mut self,
        category: usize,
        level: QualityLevel,
        explicit: &mut [Option<QualityLevel>; QUALITY_CATEGORIES],
    ) {
        *quality_category(&mut self.quality, category) = level;
        explicit[category] = Some(level);
    }

    /// Renders a compact diagnostic summary in the configuration format.
    ///
    /// This is intentionally not a full round-trip: it reports the engine
    /// switch, the active profile and the quality levels, which is what the
    /// system diagnostics surface needs. Use the installed configuration file
    /// as the authoritative document.
    pub fn to_text(&self) -> String {
        use core::fmt::Write as _;
        let mut out = String::new();
        let _ = writeln!(out, "# Glassy Engine configuration");
        let _ = writeln!(out, "[Glassy]");
        let _ = writeln!(out, "enabled = {}", self.enabled);
        let _ = writeln!(out, "profile = {}", self.profile.as_str());
        let _ = writeln!(out, "[Quality]");
        let _ = writeln!(out, "material = {}", self.quality.material.as_str());
        let _ = writeln!(out, "blur = {}", self.quality.blur.as_str());
        let _ = writeln!(out, "refraction = {}", self.quality.refraction.as_str());
        let _ = writeln!(out, "reflection = {}", self.quality.reflection.as_str());
        let _ = writeln!(out, "lighting = {}", self.quality.lighting.as_str());
        let _ = writeln!(out, "animation = {}", self.quality.animation.as_str());
        let _ = writeln!(out, "idle = {}", self.quality.idle.as_str());
        let _ = writeln!(out, "particles = {}", self.quality.particles.as_str());
        out
    }
}

impl Default for GlassyConfig {
    fn default() -> Self {
        Self::balanced()
    }
}

fn parse_bool(value: &str) -> Result<bool, ConfigError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(ConfigError::InvalidValue),
    }
}

fn parse_f32(value: &str) -> Result<f32, ConfigError> {
    let cleaned = value.trim().trim_end_matches(|c: char| c == 'x' || c == '%');
    match cleaned.parse::<f32>() {
        Ok(v) if v.is_finite() => Ok(v),
        _ => Err(ConfigError::InvalidValue),
    }
}

fn parse_usize(value: &str) -> Result<usize, ConfigError> {
    match value.trim().parse::<usize>() {
        Ok(v) => Ok(v),
        Err(_) => Err(ConfigError::InvalidValue),
    }
}

fn parse_quality(value: &str) -> Result<QualityLevel, ConfigError> {
    QualityLevel::parse(value).ok_or(ConfigError::InvalidValue)
}

/// Number of per-category quality selections in [`QualitySettings`].
const QUALITY_CATEGORIES: usize = 8;

/// Field of [`QualitySettings`] selected by a category index.
fn quality_category(quality: &mut QualitySettings, index: usize) -> &mut QualityLevel {
    match index {
        0 => &mut quality.material,
        1 => &mut quality.blur,
        2 => &mut quality.refraction,
        3 => &mut quality.reflection,
        4 => &mut quality.lighting,
        5 => &mut quality.animation,
        6 => &mut quality.idle,
        _ => &mut quality.particles,
    }
}

/// Records an error once: the same problem repeated on many lines is noise.
fn push_error(errors: &mut Vec<ConfigError>, error: ConfigError) {
    if !errors.contains(&error) {
        errors.push(error);
    }
}
