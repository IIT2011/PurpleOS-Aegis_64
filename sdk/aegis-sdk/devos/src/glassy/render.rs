//! Rendering backend abstraction for Glassy Engine.
//!
//! Material definitions, animation and surface geometry never talk to a GPU
//! API directly. Subengines emit backend-neutral [`RenderCommand`]s, and a
//! backend reports what it can actually do through [`RenderCapabilities`].
//! Unsupported effects resolve to an explicit fallback instead of silently
//! pretending to be active.

use super::limits::MAX_RENDER_COMMANDS;
use super::math::{clamp, Color, Rect, Vec2};
use super::types::SurfaceId;
use alloc::string::String;
use alloc::vec::Vec;

/// A capability an effect can require from the backend.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RenderFeature {
    BackgroundSampling,
    Blur,
    Shaders,
    Distortion,
    DynamicLighting,
    Reflections,
    Transparency,
    Offscreen,
    RenderTargets,
    Compositing,
}

impl RenderFeature {
    pub const ALL: [Self; 10] = [
        Self::BackgroundSampling,
        Self::Blur,
        Self::Shaders,
        Self::Distortion,
        Self::DynamicLighting,
        Self::Reflections,
        Self::Transparency,
        Self::Offscreen,
        Self::RenderTargets,
        Self::Compositing,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BackgroundSampling => "background-sampling",
            Self::Blur => "blur",
            Self::Shaders => "shaders",
            Self::Distortion => "distortion",
            Self::DynamicLighting => "dynamic-lighting",
            Self::Reflections => "reflections",
            Self::Transparency => "transparency",
            Self::Offscreen => "offscreen",
            Self::RenderTargets => "render-targets",
            Self::Compositing => "compositing",
        }
    }
}

/// What a rendering backend can actually do.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RenderCapabilities {
    pub background_sampling: bool,
    pub blur: bool,
    pub shaders: bool,
    pub distortion: bool,
    pub dynamic_lighting: bool,
    pub reflections: bool,
    pub transparency: bool,
    pub offscreen: bool,
    pub render_targets: bool,
    pub compositing: bool,
    pub max_blur_radius: f32,
    pub max_layers: u16,
}

impl RenderCapabilities {
    /// Nothing beyond opaque composition: the reduced-effects tier.
    pub const MINIMAL: Self = Self {
        background_sampling: false,
        blur: false,
        shaders: false,
        distortion: false,
        dynamic_lighting: false,
        reflections: false,
        transparency: false,
        offscreen: false,
        render_targets: false,
        compositing: true,
        max_blur_radius: 0.0,
        max_layers: 1,
    };

    /// CPU software compositor: alpha blending and backdrop copies, no
    /// shader-based distortion or dynamic lighting.
    pub const SOFTWARE: Self = Self {
        background_sampling: true,
        blur: true,
        shaders: false,
        distortion: false,
        dynamic_lighting: false,
        reflections: true,
        transparency: true,
        offscreen: true,
        render_targets: false,
        compositing: true,
        max_blur_radius: 24.0,
        max_layers: 4,
    };

    /// A future accelerated backend with the full glass pipeline.
    pub const ACCELERATED: Self = Self {
        background_sampling: true,
        blur: true,
        shaders: true,
        distortion: true,
        dynamic_lighting: true,
        reflections: true,
        transparency: true,
        offscreen: true,
        render_targets: true,
        compositing: true,
        max_blur_radius: 64.0,
        max_layers: 16,
    };

    /// Clamps derived capabilities into a consistent set: an effect that
    /// needs shaders cannot claim support when shaders are absent.
    pub fn sanitized(mut self) -> Self {
        if !self.shaders {
            self.distortion = false;
            self.dynamic_lighting = false;
        }
        if !self.background_sampling {
            self.blur = false;
            self.reflections = false;
        }
        if !self.transparency {
            self.blur = false;
            self.reflections = false;
        }
        if !self.compositing {
            self.transparency = false;
        }
        self.max_blur_radius = clamp(self.max_blur_radius, 0.0, 256.0);
        self.max_layers = self.max_layers.clamp(1, 64);
        self
    }

    pub fn supports(self, feature: RenderFeature) -> bool {
        match feature {
            RenderFeature::BackgroundSampling => self.background_sampling,
            RenderFeature::Blur => self.blur,
            RenderFeature::Shaders => self.shaders,
            RenderFeature::Distortion => self.distortion,
            RenderFeature::DynamicLighting => self.dynamic_lighting,
            RenderFeature::Reflections => self.reflections,
            RenderFeature::Transparency => self.transparency,
            RenderFeature::Offscreen => self.offscreen,
            RenderFeature::RenderTargets => self.render_targets,
            RenderFeature::Compositing => self.compositing,
        }
    }

    /// Chooses the richest fallback tier this backend can honour.
    pub fn fallback_level(self) -> FallbackLevel {
        if self.shaders
            && self.distortion
            && self.dynamic_lighting
            && self.reflections
            && self.blur
            && self.background_sampling
            && self.transparency
        {
            FallbackLevel::FullGlass
        } else if self.blur && self.transparency && self.reflections {
            FallbackLevel::StandardGlass
        } else if self.transparency {
            FallbackLevel::LightweightGlass
        } else {
            FallbackLevel::ReducedEffects
        }
    }

    /// Resolves an effect request against the backend's real capabilities.
    pub fn resolve(self, feature: RenderFeature, desired: f32) -> EffectResolution {
        let desired = clamp(desired, 0.0, 1.0);
        if self.supports(feature) {
            EffectResolution { active: true, strength: desired, fallback: None }
        } else {
            EffectResolution {
                active: false,
                strength: 0.0,
                fallback: Some(feature.as_str()),
            }
        }
    }

    /// Human-readable summary used by diagnostics and the system panel.
    pub fn describe(self) -> String {
        let mut out = String::new();
        for feature in RenderFeature::ALL {
            if self.supports(feature) {
                if !out.is_empty() {
                    out.push(',');
                }
                out.push_str(feature.as_str());
            }
        }
        out
    }
}

impl Default for RenderCapabilities {
    fn default() -> Self {
        Self::SOFTWARE
    }
}

/// Result of asking a backend for an effect.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct EffectResolution {
    pub active: bool,
    pub strength: f32,
    /// Name of the capability that was missing, or `None` when active.
    pub fallback: Option<&'static str>,
}

impl EffectResolution {
    pub const INACTIVE: Self = Self { active: false, strength: 0.0, fallback: Some("unsupported") };

    #[inline]
    pub fn value_or(self, fallback: f32) -> f32 {
        if self.active {
            self.strength
        } else {
            fallback
        }
    }
}

/// Ordered richness tiers. Numerical order matches the specification:
/// 1 = full glass, 4 = reduced effects.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum FallbackLevel {
    FullGlass = 1,
    #[default]
    StandardGlass = 2,
    LightweightGlass = 3,
    ReducedEffects = 4,
}

impl FallbackLevel {
    pub const ALL: [Self; 4] = [
        Self::FullGlass,
        Self::StandardGlass,
        Self::LightweightGlass,
        Self::ReducedEffects,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FullGlass => "full-glass",
            Self::StandardGlass => "standard-glass",
            Self::LightweightGlass => "lightweight-glass",
            Self::ReducedEffects => "reduced-effects",
        }
    }

    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::FullGlass,
            3 => Self::LightweightGlass,
            4 => Self::ReducedEffects,
            _ => Self::StandardGlass,
        }
    }

    /// Whether an advanced effect may be attempted at this tier.
    pub const fn allows_refraction(self) -> bool {
        matches!(self, Self::FullGlass)
    }

    pub const fn allows_blur(self) -> bool {
        matches!(self, Self::FullGlass | Self::StandardGlass)
    }

    pub const fn allows_reflection(self) -> bool {
        matches!(self, Self::FullGlass | Self::StandardGlass)
    }

    pub const fn allows_dynamic_lighting(self) -> bool {
        matches!(self, Self::FullGlass)
    }

    /// Layout and hit testing are always preserved, whatever the tier.
    pub const fn preserves_layout(self) -> bool {
        true
    }
}

/// Fully resolved material values for one draw command.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MaterialSample {
    pub tint: Color,
    pub opacity: f32,
    pub blur: f32,
    pub refraction: f32,
    pub curvature: f32,
    pub highlight: f32,
    pub reflection: f32,
    pub specular: f32,
    pub saturation: f32,
    pub brightness: f32,
    pub edge: f32,
    pub fresnel: f32,
    pub shadow: f32,
}

impl MaterialSample {
    pub const NEUTRAL: Self = Self {
        tint: Color::WHITE,
        opacity: 1.0,
        blur: 0.0,
        refraction: 0.0,
        curvature: 0.0,
        highlight: 0.0,
        reflection: 0.0,
        specular: 0.0,
        saturation: 0.0,
        brightness: 0.0,
        edge: 1.0,
        fresnel: 0.0,
        shadow: 0.0,
    };

    pub fn sanitized(mut self) -> Self {
        self.opacity = clamp(self.opacity, 0.0, 1.0);
        self.blur = clamp(self.blur, 0.0, 1.0);
        self.refraction = clamp(self.refraction, 0.0, 1.0);
        self.curvature = clamp(self.curvature, 0.0, 1.0);
        self.highlight = clamp(self.highlight, 0.0, 1.0);
        self.reflection = clamp(self.reflection, 0.0, 1.0);
        self.specular = clamp(self.specular, 0.0, 1.0);
        self.saturation = clamp(self.saturation, -1.0, 1.0);
        self.brightness = clamp(self.brightness, -1.0, 1.0);
        self.edge = clamp(self.edge, 0.0, 8.0);
        self.fresnel = clamp(self.fresnel, 0.0, 1.0);
        self.shadow = clamp(self.shadow, 0.0, 1.0);
        self
    }
}

/// One backend-neutral drawing instruction.
#[derive(Clone, Debug, PartialEq)]
pub enum RenderCommand {
    /// A glass surface: the backend decides how much of the material it can
    /// realize based on its capabilities.
    Glass {
        surface: SurfaceId,
        rect: Rect,
        radius: f32,
        material: MaterialSample,
    },
    Fill {
        rect: Rect,
        color: Color,
        radius: f32,
    },
    Stroke {
        rect: Rect,
        color: Color,
        width: f32,
        radius: f32,
    },
    BlurBackdrop {
        rect: Rect,
        radius: f32,
        strength: f32,
    },
    Highlight {
        rect: Rect,
        color: Color,
        position: Vec2,
        intensity: f32,
    },
    ReflectionBand {
        rect: Rect,
        color: Color,
        phase: f32,
        intensity: f32,
    },
    Shadow {
        rect: Rect,
        color: Color,
        blur: f32,
        offset: Vec2,
    },
    Distort {
        rect: Rect,
        offset: Vec2,
        scale: f32,
    },
    Particle {
        position: Vec2,
        size: f32,
        color: Color,
        opacity: f32,
    },
    Clip {
        rect: Rect,
    },
    ClipPop,
}

impl RenderCommand {
    /// Approximate pixel cost, used for the frame budget estimate. These are
    /// relative weights, not benchmarks.
    pub fn cost(&self) -> u32 {
        match self {
            Self::Glass { rect, .. } => 8 + area_units(*rect),
            Self::Fill { rect, .. } => 1 + area_units(*rect) / 4,
            Self::Stroke { rect, .. } => 1 + perimeter_units(*rect),
            Self::BlurBackdrop { rect, strength, .. } => {
                4 + (area_units(*rect) as f32 * clamp(*strength, 0.0, 1.0) * 2.0) as u32
            }
            Self::Highlight { rect, .. } => 2 + area_units(*rect) / 2,
            Self::ReflectionBand { rect, .. } => 2 + area_units(*rect) / 2,
            Self::Shadow { rect, blur, .. } => 2 + area_units(*rect) / 4 + *blur as u32,
            Self::Distort { rect, .. } => 6 + area_units(*rect),
            Self::Particle { .. } => 1,
            Self::Clip { rect } => 1 + perimeter_units(*rect),
            Self::ClipPop => 1,
        }
    }
}

fn area_units(rect: Rect) -> u32 {
    (rect.w.max(0.0) * rect.h.max(0.0) / 4096.0) as u32
}

fn perimeter_units(rect: Rect) -> u32 {
    ((rect.w.max(0.0) + rect.h.max(0.0)) * 2.0 / 128.0) as u32
}

/// Counters for one rendered frame.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct RenderStats {
    pub commands: usize,
    pub dropped_commands: usize,
    pub glass_surfaces: usize,
    pub blur_commands: usize,
    pub distortion_commands: usize,
    pub lighting_commands: usize,
    pub reflection_commands: usize,
    pub particle_commands: usize,
    pub estimated_cost: u32,
}

/// Bounded list of commands produced for one frame.
#[derive(Clone, Debug, Default)]
pub struct RenderList {
    commands: Vec<RenderCommand>,
    fallback: FallbackLevel,
    stats: RenderStats,
}

impl RenderList {
    pub fn new() -> Self {
        Self {
            commands: Vec::with_capacity(64),
            fallback: FallbackLevel::StandardGlass,
            stats: RenderStats::default(),
        }
    }

    /// Clears the list for a new frame, keeping its allocation.
    pub fn begin_frame(&mut self, fallback: FallbackLevel) {
        self.commands.clear();
        self.fallback = fallback;
        self.stats = RenderStats::default();
    }

    /// Appends a command if the hard bound allows it. Returns false when the
    /// command was dropped, which is recorded in the stats.
    pub fn push(&mut self, command: RenderCommand) -> bool {
        if self.commands.len() >= MAX_RENDER_COMMANDS {
            self.stats.dropped_commands += 1;
            return false;
        }
        let cost = command.cost();
        match &command {
            RenderCommand::Glass { .. } => self.stats.glass_surfaces += 1,
            RenderCommand::BlurBackdrop { .. } => self.stats.blur_commands += 1,
            RenderCommand::Distort { .. } => self.stats.distortion_commands += 1,
            RenderCommand::Highlight { .. } => self.stats.lighting_commands += 1,
            RenderCommand::ReflectionBand { .. } => self.stats.reflection_commands += 1,
            RenderCommand::Particle { .. } => self.stats.particle_commands += 1,
            _ => {}
        }
        self.stats.commands += 1;
        self.stats.estimated_cost = self.stats.estimated_cost.saturating_add(cost);
        self.commands.push(command);
        true
    }

    pub fn iter(&self) -> impl Iterator<Item = &RenderCommand> {
        self.commands.iter()
    }

    pub fn commands(&self) -> &[RenderCommand] {
        &self.commands
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    pub fn fallback(&self) -> FallbackLevel {
        self.fallback
    }

    pub fn stats(&self) -> RenderStats {
        self.stats
    }
}

/// Errors a backend can report. They never panic the engine; the coordinator
/// records them and degrades to the next lower fallback.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RenderError {
    Unsupported,
    OutOfResources,
    DeviceLost,
    InvalidCommand,
}

impl RenderError {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported rendering operation",
            Self::OutOfResources => "rendering resources exhausted",
            Self::DeviceLost => "rendering device lost",
            Self::InvalidCommand => "invalid rendering command",
        }
    }
}

/// A rendering backend. Implementations live at the integration boundary
/// (compositor, future GPU service) so the engine core stays hardware neutral.
pub trait RenderBackend {
    /// Stable backend name for diagnostics.
    fn name(&self) -> &'static str;

    /// Real capabilities of this backend. Must not overstate support.
    fn capabilities(&self) -> RenderCapabilities;

    /// Executes one frame of commands.
    fn submit(&mut self, list: &RenderList) -> Result<(), RenderError>;

    /// Presents the submitted frame, if the backend is double buffered.
    fn present(&mut self) -> Result<(), RenderError> {
        Ok(())
    }

    /// Releases cached targets after the engine shuts down.
    fn release_targets(&mut self) {}
}

/// A backend that accepts commands but draws nothing. It reports minimal
/// capabilities, so the engine degrades instead of pretending to render.
#[derive(Copy, Clone, Debug, Default)]
pub struct NullBackend;

impl RenderBackend for NullBackend {
    fn name(&self) -> &'static str {
        "null"
    }

    fn capabilities(&self) -> RenderCapabilities {
        RenderCapabilities::MINIMAL
    }

    fn submit(&mut self, _list: &RenderList) -> Result<(), RenderError> {
        Ok(())
    }
}

/// A backend that records the last frame for inspection and headless
/// diagnostics. It is the reference implementation used by the engine's
/// self-description path; it is not a display backend.
#[derive(Clone, Debug, Default)]
pub struct RecordingBackend {
    last: Vec<RenderCommand>,
    frames: u64,
}

impl RecordingBackend {
    pub fn new() -> Self {
        Self { last: Vec::new(), frames: 0 }
    }

    pub fn last_frame(&self) -> &[RenderCommand] {
        &self.last
    }

    pub fn frame_count(&self) -> u64 {
        self.frames
    }
}

impl RenderBackend for RecordingBackend {
    fn name(&self) -> &'static str {
        "recording"
    }

    fn capabilities(&self) -> RenderCapabilities {
        RenderCapabilities::SOFTWARE
    }

    fn submit(&mut self, list: &RenderList) -> Result<(), RenderError> {
        self.last.clear();
        self.last.extend_from_slice(list.commands());
        self.frames = self.frames.saturating_add(1);
        Ok(())
    }
}
