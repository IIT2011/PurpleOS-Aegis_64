//! Glass material model and registry.
//!
//! Materials are data. Applications request a named preset (or a validated
//! custom material) and the Material Engine resolves it into per-surface
//! parameters; no application ever supplies shader code. Every field is
//! clamped, and material changes are interpolated rather than snapped.

use super::config::QualitySettings;
use super::math::{clamp, lerp, Color, Vec2};
use super::render::MaterialSample;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

/// A simple two-stop internal gradient.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct InternalGradient {
    pub top: Color,
    pub bottom: Color,
    /// Direction in radians; zero points down.
    pub angle: f32,
}

impl InternalGradient {
    pub const NONE: Self = Self { top: Color::TRANSPARENT, bottom: Color::TRANSPARENT, angle: 0.0 };

    pub const fn vertical(top: Color, bottom: Color) -> Self {
        Self { top, bottom, angle: 0.0 }
    }

    pub fn validate(&mut self) {
        if !self.angle.is_finite() {
            self.angle = 0.0;
        }
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            top: self.top.lerp(other.top, t),
            bottom: self.bottom.lerp(other.bottom, t),
            angle: lerp(self.angle, other.angle, t),
        }
    }

    /// Samples the gradient at `t` (`0` = top, `1` = bottom).
    pub fn sample(self, t: f32) -> Color {
        self.top.lerp(self.bottom, t)
    }
}

/// Soft shadow parameters attached to a material.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ShadowParams {
    pub blur: f32,
    pub offset: Vec2,
    pub opacity: f32,
    pub spread: f32,
}

impl ShadowParams {
    pub const NONE: Self =
        Self { blur: 0.0, offset: Vec2::ZERO, opacity: 0.0, spread: 0.0 };

    pub const fn soft(blur: f32, offset: Vec2, opacity: f32) -> Self {
        Self { blur, offset, opacity, spread: 0.0 }
    }

    pub fn validate(&mut self) {
        self.blur = clamp(self.blur, 0.0, 128.0);
        self.offset.x = clamp(self.offset.x, -128.0, 128.0);
        self.offset.y = clamp(self.offset.y, -128.0, 128.0);
        self.opacity = clamp(self.opacity, 0.0, 1.0);
        self.spread = clamp(self.spread, -32.0, 64.0);
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            blur: lerp(self.blur, other.blur, t),
            offset: self.offset.lerp(other.offset, t),
            opacity: lerp(self.opacity, other.opacity, t),
            spread: lerp(self.spread, other.spread, t),
        }
    }
}

impl Default for ShadowParams {
    fn default() -> Self {
        Self::NONE
    }
}

/// A complete glass material description.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct GlassMaterial {
    /// Base color multiplied into the backdrop.
    pub tint: Color,
    /// Overall material opacity (`0` invisible, `1` fully tinted).
    pub opacity: f32,
    /// Backdrop blur strength in `0..=1`.
    pub blur: f32,
    /// Optical refraction strength in `0..=1`.
    pub refraction: f32,
    /// How far the refraction field bends near edges in `0..=1`.
    pub distortion_scale: f32,
    /// Apparent surface curvature in `0..=1` (higher bends more at the rim).
    pub curvature: f32,
    /// Thickness of the bright rim in `0..=1`.
    pub edge_thickness: f32,
    /// Specular highlight intensity in `0..=1`.
    pub highlight: f32,
    /// Environment reflection intensity in `0..=1`.
    pub reflection: f32,
    /// Sharp specular response in `0..=1`.
    pub specular: f32,
    /// Saturation adjustment in `-1..=1`.
    pub saturation: f32,
    /// Brightness adjustment in `-1..=1`.
    pub brightness: f32,
    /// Internal color gradient.
    pub gradient: InternalGradient,
    /// Fresnel-like edge brightening in `0..=1`.
    pub fresnel: f32,
    /// Shadow parameters.
    pub shadow: ShadowParams,
    /// Whether the material samples what is behind it.
    pub backdrop_capture: bool,
}

impl GlassMaterial {
    /// Neutral material with no color.
    pub const NEUTRAL: Self = Self {
        tint: Color::WHITE,
        opacity: 0.0,
        blur: 0.0,
        refraction: 0.0,
        distortion_scale: 0.0,
        curvature: 0.5,
        edge_thickness: 0.5,
        highlight: 0.0,
        reflection: 0.0,
        specular: 0.0,
        saturation: 0.0,
        brightness: 0.0,
        gradient: InternalGradient::NONE,
        fresnel: 0.0,
        shadow: ShadowParams::NONE,
        backdrop_capture: false,
    };

    /// Thin, nearly invisible glass.
    pub const fn clear_glass() -> Self {
        Self {
            tint: Color::rgba(0.90, 0.93, 1.0, 1.0),
            opacity: 0.18,
            blur: 0.30,
            refraction: 0.22,
            distortion_scale: 0.25,
            curvature: 0.45,
            edge_thickness: 0.55,
            highlight: 0.40,
            reflection: 0.28,
            specular: 0.45,
            saturation: 0.02,
            brightness: 0.02,
            gradient: InternalGradient::vertical(
                Color::rgba(1.0, 1.0, 1.0, 0.10),
                Color::rgba(1.0, 1.0, 1.0, 0.0),
            ),
            fresnel: 0.45,
            shadow: ShadowParams::soft(18.0, Vec2::new(0.0, 6.0), 0.22),
            backdrop_capture: true,
        }
    }

    /// Soft diffused glass with strong blur and low clarity.
    pub const fn frosted_glass() -> Self {
        Self {
            tint: Color::rgba(0.82, 0.84, 0.92, 1.0),
            opacity: 0.42,
            blur: 0.85,
            refraction: 0.10,
            distortion_scale: 0.10,
            curvature: 0.30,
            edge_thickness: 0.40,
            highlight: 0.30,
            reflection: 0.18,
            specular: 0.25,
            saturation: -0.10,
            brightness: 0.04,
            gradient: InternalGradient::vertical(
                Color::rgba(1.0, 1.0, 1.0, 0.08),
                Color::rgba(0.5, 0.5, 0.7, 0.06),
            ),
            fresnel: 0.25,
            shadow: ShadowParams::soft(26.0, Vec2::new(0.0, 8.0), 0.30),
            backdrop_capture: true,
        }
    }

    /// The signature amethyst glass.
    pub const fn violet_glass() -> Self {
        Self {
            tint: Color::rgba(0.66, 0.36, 0.97, 1.0),
            opacity: 0.34,
            blur: 0.55,
            refraction: 0.30,
            distortion_scale: 0.32,
            curvature: 0.55,
            edge_thickness: 0.65,
            highlight: 0.55,
            reflection: 0.45,
            specular: 0.60,
            saturation: 0.08,
            brightness: 0.03,
            gradient: InternalGradient::vertical(
                Color::rgba(0.78, 0.52, 1.0, 0.16),
                Color::rgba(0.35, 0.12, 0.62, 0.10),
            ),
            fresnel: 0.55,
            shadow: ShadowParams::soft(22.0, Vec2::new(0.0, 7.0), 0.32),
            backdrop_capture: true,
        }
    }

    /// Dense, dark violet glass for primary panels.
    pub const fn deep_purple_glass() -> Self {
        Self {
            tint: Color::rgba(0.30, 0.12, 0.48, 1.0),
            opacity: 0.58,
            blur: 0.62,
            refraction: 0.26,
            distortion_scale: 0.28,
            curvature: 0.60,
            edge_thickness: 0.55,
            highlight: 0.38,
            reflection: 0.34,
            specular: 0.42,
            saturation: 0.05,
            brightness: -0.02,
            gradient: InternalGradient::vertical(
                Color::rgba(0.45, 0.22, 0.68, 0.18),
                Color::rgba(0.12, 0.04, 0.22, 0.22),
            ),
            fresnel: 0.40,
            shadow: ShadowParams::soft(30.0, Vec2::new(0.0, 10.0), 0.40),
            backdrop_capture: true,
        }
    }

    /// High-clarity prismatic glass.
    pub const fn crystal_glass() -> Self {
        Self {
            tint: Color::rgba(0.92, 0.97, 1.0, 1.0),
            opacity: 0.20,
            blur: 0.20,
            refraction: 0.55,
            distortion_scale: 0.55,
            curvature: 0.72,
            edge_thickness: 0.80,
            highlight: 0.72,
            reflection: 0.58,
            specular: 0.78,
            saturation: 0.10,
            brightness: 0.05,
            gradient: InternalGradient::vertical(
                Color::rgba(1.0, 1.0, 1.0, 0.16),
                Color::rgba(0.6, 0.8, 1.0, 0.04),
            ),
            fresnel: 0.72,
            shadow: ShadowParams::soft(16.0, Vec2::new(0.0, 5.0), 0.20),
            backdrop_capture: true,
        }
    }

    /// Nearly opaque smoked glass for menus and overlays.
    pub const fn dark_smoked_glass() -> Self {
        Self {
            tint: Color::rgba(0.10, 0.08, 0.13, 1.0),
            opacity: 0.78,
            blur: 0.45,
            refraction: 0.08,
            distortion_scale: 0.08,
            curvature: 0.25,
            edge_thickness: 0.35,
            highlight: 0.18,
            reflection: 0.14,
            specular: 0.20,
            saturation: -0.05,
            brightness: -0.04,
            gradient: InternalGradient::vertical(
                Color::rgba(0.25, 0.20, 0.32, 0.10),
                Color::rgba(0.02, 0.01, 0.04, 0.18),
            ),
            fresnel: 0.18,
            shadow: ShadowParams::soft(24.0, Vec2::new(0.0, 9.0), 0.45),
            backdrop_capture: true,
        }
    }

    /// Pale lavender glass for light surfaces.
    pub const fn soft_lavender_glass() -> Self {
        Self {
            tint: Color::rgba(0.86, 0.76, 0.98, 1.0),
            opacity: 0.44,
            blur: 0.60,
            refraction: 0.20,
            distortion_scale: 0.18,
            curvature: 0.42,
            edge_thickness: 0.50,
            highlight: 0.46,
            reflection: 0.30,
            specular: 0.40,
            saturation: 0.04,
            brightness: 0.08,
            gradient: InternalGradient::vertical(
                Color::rgba(1.0, 0.96, 1.0, 0.20),
                Color::rgba(0.72, 0.58, 0.92, 0.10),
            ),
            fresnel: 0.36,
            shadow: ShadowParams::soft(20.0, Vec2::new(0.0, 6.0), 0.24),
            backdrop_capture: true,
        }
    }

    /// Opaque, strongly outlined glass for accessibility modes.
    pub const fn high_contrast_glass() -> Self {
        Self {
            tint: Color::rgba(0.04, 0.03, 0.06, 1.0),
            opacity: 0.94,
            blur: 0.05,
            refraction: 0.0,
            distortion_scale: 0.0,
            curvature: 0.0,
            edge_thickness: 1.0,
            highlight: 0.10,
            reflection: 0.05,
            specular: 0.10,
            saturation: 0.0,
            brightness: 0.0,
            gradient: InternalGradient::NONE,
            fresnel: 0.0,
            shadow: ShadowParams::soft(8.0, Vec2::new(0.0, 2.0), 0.55),
            backdrop_capture: false,
        }
    }

    /// Applies a builder-style change and returns the result.
    pub fn with_blur(mut self, blur: f32) -> Self {
        self.blur = clamp(blur, 0.0, 1.0);
        self
    }

    pub fn with_refraction(mut self, refraction: f32) -> Self {
        self.refraction = clamp(refraction, 0.0, 1.0);
        self
    }

    pub fn with_reflection(mut self, reflection: f32) -> Self {
        self.reflection = clamp(reflection, 0.0, 1.0);
        self
    }

    pub fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = clamp(opacity, 0.0, 1.0);
        self
    }

    pub fn with_tint(mut self, tint: Color) -> Self {
        self.tint = tint;
        self
    }

    pub fn with_highlight(mut self, highlight: f32) -> Self {
        self.highlight = clamp(highlight, 0.0, 1.0);
        self
    }

    pub fn with_curvature(mut self, curvature: f32) -> Self {
        self.curvature = clamp(curvature, 0.0, 1.0);
        self
    }

    pub fn with_edge_thickness(mut self, thickness: f32) -> Self {
        self.edge_thickness = clamp(thickness, 0.0, 1.0);
        self
    }

    pub fn with_shadow(mut self, shadow: ShadowParams) -> Self {
        self.shadow = shadow;
        self
    }

    /// Clamps every parameter into its valid range in place.
    pub fn validate(&mut self) {
        self.tint.r = clamp(self.tint.r, 0.0, 1.0);
        self.tint.g = clamp(self.tint.g, 0.0, 1.0);
        self.tint.b = clamp(self.tint.b, 0.0, 1.0);
        self.tint.a = clamp(self.tint.a, 0.0, 1.0);
        self.opacity = clamp(self.opacity, 0.0, 1.0);
        self.blur = clamp(self.blur, 0.0, 1.0);
        self.refraction = clamp(self.refraction, 0.0, 1.0);
        self.distortion_scale = clamp(self.distortion_scale, 0.0, 1.0);
        self.curvature = clamp(self.curvature, 0.0, 1.0);
        self.edge_thickness = clamp(self.edge_thickness, 0.0, 1.0);
        self.highlight = clamp(self.highlight, 0.0, 1.0);
        self.reflection = clamp(self.reflection, 0.0, 1.0);
        self.specular = clamp(self.specular, 0.0, 1.0);
        self.saturation = clamp(self.saturation, -1.0, 1.0);
        self.brightness = clamp(self.brightness, -1.0, 1.0);
        self.gradient.validate();
        self.fresnel = clamp(self.fresnel, 0.0, 1.0);
        self.shadow.validate();
    }

    /// Validated copy.
    pub fn sanitized(mut self) -> Self {
        self.validate();
        self
    }

    /// Smoothly interpolates every visual property between two materials.
    pub fn lerp(from: Self, to: Self, t: f32) -> Self {
        let t = clamp(t, 0.0, 1.0);
        Self {
            tint: from.tint.lerp(to.tint, t),
            opacity: lerp(from.opacity, to.opacity, t),
            blur: lerp(from.blur, to.blur, t),
            refraction: lerp(from.refraction, to.refraction, t),
            distortion_scale: lerp(from.distortion_scale, to.distortion_scale, t),
            curvature: lerp(from.curvature, to.curvature, t),
            edge_thickness: lerp(from.edge_thickness, to.edge_thickness, t),
            highlight: lerp(from.highlight, to.highlight, t),
            reflection: lerp(from.reflection, to.reflection, t),
            specular: lerp(from.specular, to.specular, t),
            saturation: lerp(from.saturation, to.saturation, t),
            brightness: lerp(from.brightness, to.brightness, t),
            gradient: from.gradient.lerp(to.gradient, t),
            fresnel: lerp(from.fresnel, to.fresnel, t),
            shadow: from.shadow.lerp(to.shadow, t),
            backdrop_capture: if t < 0.5 { from.backdrop_capture } else { to.backdrop_capture },
        }
    }

    /// Scales the effect strengths for the active quality profile. Layout and
    /// color are untouched; only costly effects shrink.
    pub fn quality_scaled(self, quality: &QualitySettings) -> Self {
        let mut out = self;
        out.blur = clamp(out.blur * quality.blur.factor(), 0.0, 1.0);
        out.refraction = clamp(out.refraction * quality.refraction.factor(), 0.0, 1.0);
        out.reflection = clamp(out.reflection * quality.reflection.factor(), 0.0, 1.0);
        out.highlight = clamp(out.highlight * quality.lighting.factor(), 0.0, 1.0);
        out.specular = clamp(out.specular * quality.lighting.factor(), 0.0, 1.0);
        out
    }

    /// Flattens the material into the backend-neutral sample consumed by the
    /// renderer. This is the only conversion point between material data and
    /// rendering data.
    pub fn to_sample(self) -> MaterialSample {
        MaterialSample {
            tint: self.tint,
            opacity: self.opacity,
            blur: self.blur,
            refraction: self.refraction,
            curvature: self.curvature,
            highlight: self.highlight,
            reflection: self.reflection,
            specular: self.specular,
            saturation: self.saturation,
            brightness: self.brightness,
            edge: 0.5 + self.edge_thickness,
            fresnel: self.fresnel,
            shadow: self.shadow.opacity,
        }
        .sanitized()
    }
}

impl Default for GlassMaterial {
    fn default() -> Self {
        Self::frosted_glass()
    }
}

/// Named built-in material presets.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MaterialPreset {
    Clear,
    Frosted,
    Violet,
    DeepPurple,
    Crystal,
    DarkSmoked,
    SoftLavender,
    HighContrast,
}

impl MaterialPreset {
    pub const ALL: [Self; 8] = [
        Self::Clear,
        Self::Frosted,
        Self::Violet,
        Self::DeepPurple,
        Self::Crystal,
        Self::DarkSmoked,
        Self::SoftLavender,
        Self::HighContrast,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Clear => "clear",
            Self::Frosted => "frosted",
            Self::Violet => "violet",
            Self::DeepPurple => "deep-purple",
            Self::Crystal => "crystal",
            Self::DarkSmoked => "dark-smoked",
            Self::SoftLavender => "soft-lavender",
            Self::HighContrast => "high-contrast",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Clear => "Clear Glass",
            Self::Frosted => "Frosted Glass",
            Self::Violet => "Violet Glass",
            Self::DeepPurple => "Deep Purple Glass",
            Self::Crystal => "Crystal Glass",
            Self::DarkSmoked => "Dark Smoked Glass",
            Self::SoftLavender => "Soft Lavender Glass",
            Self::HighContrast => "High-Contrast Glass",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| {
            preset.name().eq_ignore_ascii_case(text.trim())
                || preset.display_name().eq_ignore_ascii_case(text.trim())
        })
    }

    pub const fn material(self) -> GlassMaterial {
        match self {
            Self::Clear => GlassMaterial::clear_glass(),
            Self::Frosted => GlassMaterial::frosted_glass(),
            Self::Violet => GlassMaterial::violet_glass(),
            Self::DeepPurple => GlassMaterial::deep_purple_glass(),
            Self::Crystal => GlassMaterial::crystal_glass(),
            Self::DarkSmoked => GlassMaterial::dark_smoked_glass(),
            Self::SoftLavender => GlassMaterial::soft_lavender_glass(),
            Self::HighContrast => GlassMaterial::high_contrast_glass(),
        }
    }
}

/// Errors from registering or resolving materials.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MaterialError {
    RegistryFull,
    DuplicateName,
    InvalidName,
    NotFound,
    BuiltinImmutable,
}

impl MaterialError {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RegistryFull => "material registry is full",
            Self::DuplicateName => "material name already registered",
            Self::InvalidName => "material name is empty or too long",
            Self::NotFound => "material not found",
            Self::BuiltinImmutable => "built-in materials cannot be removed",
        }
    }
}

struct RegistryEntry {
    material: GlassMaterial,
    name: Option<String>,
    builtin: bool,
}

/// Bounded registry of materials by ID and optional name.
pub struct MaterialRegistry {
    entries: BTreeMap<MaterialIdKey, RegistryEntry>,
    names: BTreeMap<String, u16>,
    next: u16,
}

// `MaterialId` lives in `types`; the registry keys on its raw value so the
// map stays a plain ordered map without a custom hasher.
type MaterialIdKey = u16;

/// Hard cap on registered materials.
pub const MAX_MATERIALS: usize = 64;
const MAX_NAME: usize = 48;

impl MaterialRegistry {
    /// Creates a registry pre-populated with all built-in presets.
    pub fn new() -> Self {
        let mut registry = Self {
            entries: BTreeMap::new(),
            names: BTreeMap::new(),
            next: 1,
        };
        for preset in MaterialPreset::ALL {
            let _ = registry.register_named(preset.name(), preset.material(), true);
        }
        registry
    }

    fn allocate(&mut self) -> Option<u16> {
        if self.entries.len() >= MAX_MATERIALS {
            return None;
        }
        // Entries are capped at MAX_MATERIALS, so among MAX_MATERIALS + 1
        // consecutive candidates at least one is free - also after the
        // counter wraps around. Never hand out an id that is still in use.
        let mut id = self.next.max(1);
        for _ in 0..=MAX_MATERIALS {
            if !self.entries.contains_key(&id) {
                self.next = id.checked_add(1).unwrap_or(1);
                return Some(id);
            }
            id = id.checked_add(1).unwrap_or(1);
        }
        None
    }

    /// Registers a material under a name. Built-ins are registered during
    /// construction; applications cannot replace them.
    pub fn register_named(
        &mut self,
        name: &str,
        material: GlassMaterial,
        builtin: bool,
    ) -> Result<super::types::MaterialId, MaterialError> {
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_NAME {
            return Err(MaterialError::InvalidName);
        }
        if self.names.contains_key(trimmed) {
            return Err(MaterialError::DuplicateName);
        }
        let id = self.allocate().ok_or(MaterialError::RegistryFull)?;
        let mut material = material;
        material.validate();
        self.entries.insert(
            id,
            RegistryEntry {
                material,
                name: Some(String::from(trimmed)),
                builtin,
            },
        );
        self.names.insert(String::from(trimmed), id);
        Ok(super::types::MaterialId(id))
    }

    /// Registers an anonymous material and returns its handle.
    pub fn register(&mut self, material: GlassMaterial) -> Result<super::types::MaterialId, MaterialError> {
        let id = self.allocate().ok_or(MaterialError::RegistryFull)?;
        let mut material = material;
        material.validate();
        self.entries.insert(
            id,
            RegistryEntry { material, name: None, builtin: false },
        );
        Ok(super::types::MaterialId(id))
    }

    pub fn get(&self, id: super::types::MaterialId) -> Option<&GlassMaterial> {
        self.entries.get(&id.0).map(|entry| &entry.material)
    }

    pub fn get_mut(&mut self, id: super::types::MaterialId) -> Option<&mut GlassMaterial> {
        self.entries.get_mut(&id.0).map(|entry| &mut entry.material)
    }

    pub fn resolve_name(&self, name: &str) -> Option<super::types::MaterialId> {
        self.names.get(name.trim()).map(|raw| super::types::MaterialId(*raw))
    }

    /// Resolves a preset to its registered handle.
    pub fn preset(&self, preset: MaterialPreset) -> super::types::MaterialId {
        self.resolve_name(preset.name())
            .unwrap_or(super::types::MaterialId(1))
    }

    pub fn remove(&mut self, id: super::types::MaterialId) -> Result<(), MaterialError> {
        match self.entries.get(&id.0) {
            None => Err(MaterialError::NotFound),
            Some(entry) if entry.builtin => Err(MaterialError::BuiltinImmutable),
            Some(_) => {
                if let Some(entry) = self.entries.remove(&id.0) {
                    if let Some(name) = entry.name {
                        self.names.remove(&name);
                    }
                }
                Ok(())
            }
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Finds an identical material or registers it, so repeated surface
    /// creation cannot exhaust the registry with duplicates.
    pub fn find_or_register(
        &mut self,
        material: GlassMaterial,
    ) -> Result<super::types::MaterialId, MaterialError> {
        let mut material = material;
        material.validate();
        if let Some((id, _)) = self
            .entries
            .iter()
            .find(|(_, entry)| entry.material == material)
        {
            return Ok(super::types::MaterialId(*id));
        }
        self.register(material)
    }

    pub fn names(&self) -> impl Iterator<Item = (&str, super::types::MaterialId)> {
        self.names.iter().map(|(name, id)| (name.as_str(), super::types::MaterialId(*id)))
    }

    /// Ensures the registry always has a usable fallback material.
    pub fn fallback(&self) -> super::types::MaterialId {
        if self.entries.contains_key(&1) {
            super::types::MaterialId(1)
        } else {
            self.entries.keys().next().map(|id| super::types::MaterialId(*id)).unwrap_or(super::types::MaterialId(0))
        }
    }

    /// Diagnostic listing of registered material names that map to a
    /// built-in preset, bounded by the registry cap.
    pub fn describe(&self) -> Vec<(&str, MaterialPreset)> {
        let mut out = Vec::new();
        for name in self.names.keys() {
            if let Some(preset) = MaterialPreset::parse(name) {
                out.push((name.as_str(), preset));
            }
        }
        out
    }
}

impl Default for MaterialRegistry {
    fn default() -> Self {
        Self::new()
    }
}
