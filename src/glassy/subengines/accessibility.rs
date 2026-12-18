//! Final accessibility and readability pass.
//!
//! [`AccessibilityEngine`] runs last in the output phase: every other
//! subengine has already written its visual values when this pass runs. It
//! enforces the accessibility preferences resolved for the frame (reduced
//! motion, high contrast, reduced transparency, reduced refraction, stable
//! focus) and the readability invariants that always hold (text-bearing
//! surfaces stay within the safe refraction limit and keep a usable contrast).
//!
//! The pass is conservative on purpose:
//!
//! - It edits only per-surface visual state. Functional geometry (window
//!   position, size) is never touched, and shared focus state is only clamped
//!   upward, never lowered.
//! - When a mode asks for a minimum (opacity, border width, indicator width)
//!   the value is raised with `max`, so a stronger value produced by an
//!   earlier subengine survives.
//! - Every float that can come from application data is clamped; NaN and
//!   infinity fall back to safe values instead of poisoning the frame.

use crate::glassy::config::AccessibilityOverrides;
use crate::glassy::{
    context::EngineContext,
    events::EngineEvent,
    frame::FrameContext,
    math::{clamp, clamp01, finite_or, nearly_equal, Color, Vec2},
    render::MaterialSample,
    surface::GlassSurface,
    EngineError, Subengine, SubengineId, SubengineRequirements,
};

/// Minimum contrast ratio between white text and the surface background
/// (WCAG AA for normal-size text).
const TEXT_CONTRAST_TARGET: f32 = 4.5;
/// Average luminance assumed for the desktop behind translucent glass. The
/// real backdrop is not known to a subengine, so the middle of the range is
/// the conservative choice for both light and dark wallpapers.
const ASSUMED_BACKDROP_LUMINANCE: f32 = 0.5;
/// Minimum sample opacity in high-contrast mode.
const HIGH_CONTRAST_OPACITY: f32 = 0.88;
/// Minimum sample opacity when transparency is reduced.
const REDUCED_TRANSPARENCY_OPACITY: f32 = 0.92;
/// Minimum sample opacity for surfaces that carry text.
const TEXT_MIN_OPACITY: f32 = 0.5;
/// Maximum sample blur for surfaces that carry text.
const TEXT_MAX_BLUR: f32 = 0.75;
/// Minimum non-color focus indicator width.
const MIN_INDICATOR_WIDTH: f32 = 2.0;
/// Minimum border width in high-contrast mode.
const MIN_BORDER_WIDTH: f32 = 2.0;
/// Minimum edge definition in high-contrast mode.
const MIN_EDGE: f32 = 1.5;
/// Half-width of the scale band allowed in reduced motion.
const REDUCED_MOTION_SCALE_BAND: f32 = 0.05;
/// Lower bound of the supported accessibility text scale.
const MIN_TEXT_SCALE: f32 = 1.0;
/// Upper bound of the supported accessibility text scale.
const MAX_TEXT_SCALE: f32 = 2.0;
/// Upper bound for stroke widths derived from application data.
const MAX_STROKE_WIDTH: f32 = 16.0;

/// Effective accessibility preferences for one frame.
///
/// The values are already resolved (host flags, animation settings and
/// configuration overrides combined) and clamped; consumers never need to
/// re-validate them.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AccessibilitySettings {
    /// Decorative motion, idle drift and oscillation are suppressed.
    pub reduced_motion: bool,
    /// Opaque, outlined, low-effect surfaces with a strong focus indicator.
    pub high_contrast: bool,
    /// Backdrop transparency is removed.
    pub reduced_transparency: bool,
    /// Optical refraction is removed.
    pub reduced_refraction: bool,
    /// Dock magnification is allowed.
    pub magnification: bool,
    /// Focus indicators keep a fixed width instead of pulsing.
    pub stable_focus: bool,
    /// Host text scale factor, clamped to `1.0..=2.0`.
    pub text_scale: f32,
}

impl AccessibilitySettings {
    /// Neutral settings: no accessibility mode active.
    pub const NONE: Self = Self {
        reduced_motion: false,
        high_contrast: false,
        reduced_transparency: false,
        reduced_refraction: false,
        magnification: true,
        stable_focus: false,
        text_scale: 1.0,
    };

    /// Compares two settings, treating a jittering text scale as unchanged so
    /// the engine does not emit an event every frame.
    fn same(self, other: Self) -> bool {
        self.reduced_motion == other.reduced_motion
            && self.high_contrast == other.high_contrast
            && self.reduced_transparency == other.reduced_transparency
            && self.reduced_refraction == other.reduced_refraction
            && self.magnification == other.magnification
            && self.stable_focus == other.stable_focus
            && nearly_equal(self.text_scale, other.text_scale)
    }
}

impl Default for AccessibilitySettings {
    fn default() -> Self {
        Self::NONE
    }
}

/// Final readability/accessibility pass over every surface.
///
/// The engine keeps only preferences and counters; all visual state lives in
/// the surface store.
#[derive(Clone, Debug)]
pub struct AccessibilityEngine {
    settings: AccessibilitySettings,
    last: Option<AccessibilitySettings>,
    changes: u32,
    surfaces_adjusted: u32,
}

impl AccessibilityEngine {
    /// Creates the engine with neutral settings.
    pub const fn new() -> Self {
        Self {
            settings: AccessibilitySettings::NONE,
            last: None,
            changes: 0,
            surfaces_adjusted: 0,
        }
    }

    /// Effective settings from the most recent update (or from the
    /// configuration overrides before the first frame).
    pub fn settings(&self) -> AccessibilitySettings {
        self.settings
    }

    /// Number of times the effective settings changed since initialization.
    pub fn changes(&self) -> u32 {
        self.changes
    }

    /// Number of surfaces adjusted during the most recent update.
    pub fn surfaces_adjusted(&self) -> u32 {
        self.surfaces_adjusted
    }

    /// WCAG-style contrast ratio (`1..=21`) between white text and the
    /// surface's effective background. Higher is more readable; `4.5` is the
    /// normal-text AA threshold.
    pub fn effective_text_contrast(&self, surface: &GlassSurface) -> f32 {
        contrast_of(surface.visual.sample)
    }
}

impl Default for AccessibilityEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Subengine for AccessibilityEngine {
    fn id(&self) -> SubengineId {
        SubengineId::Accessibility
    }

    fn requirements(&self) -> SubengineRequirements {
        SubengineRequirements {
            surfaces: true,
            materials: false,
            render: false,
            shared_state: true,
            optional: false,
        }
    }

    fn init(&mut self, ctx: &mut EngineContext<'_>) -> Result<(), EngineError> {
        // Overrides are optional booleans; normalizing them here means every
        // frame starts from a complete, clamped preference set. Nothing is
        // printed: an accessibility preference is never an error.
        self.settings = baseline_from_overrides(ctx.config.accessibility);
        self.last = None;
        Ok(())
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        let settings = resolve_settings(frame, ctx.config.accessibility);
        self.settings = settings;
        self.surfaces_adjusted = 0;

        // The first frame after init has no previous value and announces the
        // initial settings; afterwards only real changes are reported.
        if self.last.map_or(true, |last| !last.same(settings)) {
            self.last = Some(settings);
            self.changes = self.changes.saturating_add(1);
            ctx.emit(EngineEvent::AccessibilityChanged);
        }

        // Nothing on the desktop is visible when it runs in the background;
        // do not spend the frame adjusting surfaces that will not be drawn.
        if frame.background || frame.settings.background {
            return;
        }

        let text_safe_limit = clamp01(ctx.config.refraction.text_safe_limit);
        let mut adjusted = 0u32;
        for surface in ctx.surfaces.iter_mut() {
            if adjust_surface(surface, settings, text_safe_limit) {
                adjusted = adjusted.saturating_add(1);
            }
        }
        self.surfaces_adjusted = adjusted;

        // Shared focus state belongs to the focus engine: only ever raise the
        // indicator width, never shrink or otherwise rewrite it.
        if settings.stable_focus || settings.high_contrast {
            let width = finite_or(ctx.shared.focus.indicator_width, MIN_INDICATOR_WIDTH);
            ctx.shared.focus.indicator_width = width.max(MIN_INDICATOR_WIDTH);
        }
    }

    fn shutdown(&mut self, _ctx: &mut EngineContext<'_>) {
        self.settings = AccessibilitySettings::default();
        self.last = None;
        self.changes = 0;
        self.surfaces_adjusted = 0;
    }
}

/// Resolves the effective settings from the frame and configuration.
fn resolve_settings(
    frame: &FrameContext,
    overrides: AccessibilityOverrides,
) -> AccessibilitySettings {
    let mut settings = AccessibilitySettings {
        reduced_motion: frame.settings.reduced_motion || frame.reduced_motion,
        high_contrast: frame.settings.high_contrast || frame.high_contrast,
        reduced_transparency: frame.reduced_transparency
            || frame.settings.transparency_scale <= 0.0,
        reduced_refraction: frame.settings.refraction_scale <= 0.0,
        magnification: frame.settings.dock_magnification,
        stable_focus: frame.settings.stable_focus_indicators,
        // The frame contract has no dedicated text-scale input; the display
        // scale is the only host-provided scale factor, so it seeds the value.
        text_scale: frame.display.scale,
    };
    apply_overrides(&mut settings, overrides);
    settings.text_scale = clamp(settings.text_scale, MIN_TEXT_SCALE, MAX_TEXT_SCALE);
    settings
}

/// Baseline settings from configuration alone, used before the first frame.
fn baseline_from_overrides(overrides: AccessibilityOverrides) -> AccessibilitySettings {
    let mut settings = AccessibilitySettings::NONE;
    apply_overrides(&mut settings, overrides);
    settings.text_scale = clamp(settings.text_scale, MIN_TEXT_SCALE, MAX_TEXT_SCALE);
    settings
}

/// Applies explicit configuration overrides. `None` means "follow the system
/// preference", so the value already resolved in `settings` is kept.
fn apply_overrides(settings: &mut AccessibilitySettings, overrides: AccessibilityOverrides) {
    if let Some(value) = overrides.reduced_motion {
        settings.reduced_motion = value;
    }
    if let Some(value) = overrides.high_contrast {
        settings.high_contrast = value;
    }
    if let Some(value) = overrides.reduced_transparency {
        settings.reduced_transparency = value;
    }
    if let Some(value) = overrides.reduced_refraction {
        settings.reduced_refraction = value;
    }
    if let Some(value) = overrides.magnification {
        settings.magnification = value;
    }
    if let Some(value) = overrides.stable_focus {
        settings.stable_focus = value;
    }
}

/// Applies the accessibility invariants to one surface.
///
/// Returns true when anything was changed, so the caller can count it.
fn adjust_surface(
    surface: &mut GlassSurface,
    settings: AccessibilitySettings,
    text_safe_limit: f32,
) -> bool {
    let before_sample = surface.visual.sample;
    let before_reflection = surface.visual.reflection;
    let before_highlight = surface.visual.highlight;
    let before_offset = surface.visual.offset;
    let before_rotation = surface.visual.rotation;
    let before_scale = surface.visual.scale;
    let before_refraction_offset = surface.visual.refraction_offset;
    let before_idle = (
        surface.visual.idle_breath,
        surface.visual.idle_gradient,
        surface.visual.idle_reflection,
    );
    let before_border = surface.visual.border_width;
    let before_indicator = surface.visual.indicator_width;
    let before_idle_state = (
        surface.idle.breath,
        surface.idle.gradient_shift,
        surface.idle.reflection_shift,
        surface.idle.warp,
    );

    let mut sample = surface.visual.sample;
    // Application-provided colors are clamped before any contrast decision.
    sample.tint = Color::rgba(
        clamp01(sample.tint.r),
        clamp01(sample.tint.g),
        clamp01(sample.tint.b),
        clamp01(sample.tint.a),
    );

    if settings.high_contrast {
        sample.opacity = clamp01(sample.opacity.max(HIGH_CONTRAST_OPACITY));
        sample.blur = clamp01(sample.blur * 0.2);
        sample.refraction = 0.0;
        sample.edge = sample.edge.max(MIN_EDGE);
        surface.visual.border_width =
            clamp(surface.visual.border_width.max(MIN_BORDER_WIDTH), 0.0, MAX_STROKE_WIDTH);
        if surface.focus.progress > 0.0 {
            surface.visual.indicator_width = clamp(
                surface.visual.indicator_width.max(MIN_INDICATOR_WIDTH),
                0.0,
                MAX_STROKE_WIDTH,
            );
        }
        // Light tints are unreadable under white text; darken them instead of
        // trusting the backdrop.
        if sample.tint.relative_luminance() > 0.6 {
            sample.tint = sample.tint.lerp(Color::BLACK, 0.35);
        }
    }

    if settings.reduced_transparency {
        sample.opacity = clamp01(sample.opacity.max(REDUCED_TRANSPARENCY_OPACITY));
        sample.blur = 0.0;
        sample.reflection = clamp01(sample.reflection * 0.2);
        surface.visual.reflection = clamp01(surface.visual.reflection * 0.2);
    }

    if settings.reduced_refraction {
        sample.refraction = 0.0;
        surface.visual.refraction_offset = Vec2::ZERO;
    }

    if settings.reduced_motion {
        surface.visual.offset = Vec2::ZERO;
        surface.visual.rotation = 0.0;
        surface.visual.idle_breath = 0.0;
        surface.visual.idle_gradient = 0.0;
        surface.visual.idle_reflection = 0.0;
        surface.idle.ambience = 0.0;
        surface.idle.breath = 0.0;
        surface.idle.gradient_shift = 0.0;
        surface.idle.reflection_shift = 0.0;
        surface.idle.warp = 0.0;
        // Highlight and reflection keep their static material values; only
        // the oscillating idle contributions above are removed.
        sample.highlight = clamp01(sample.highlight);
        surface.visual.highlight = clamp01(surface.visual.highlight);
        surface.visual.reflection = clamp01(surface.visual.reflection);
        surface.visual.scale = clamp(
            finite_or(surface.visual.scale, 1.0),
            1.0 - REDUCED_MOTION_SCALE_BAND,
            1.0 + REDUCED_MOTION_SCALE_BAND,
        );
        // Window position and size live in `surface.geometry`: untouched.
    }

    if surface.kind.carries_text() {
        sample.refraction = sample.refraction.min(text_safe_limit);
        sample.blur = sample.blur.min(TEXT_MAX_BLUR);
        sample.opacity = clamp01(sample.opacity.max(TEXT_MIN_OPACITY));
        sample = ensure_text_contrast(sample);
    }

    if settings.stable_focus {
        surface.visual.indicator_width = clamp(
            surface.visual.indicator_width.max(MIN_INDICATOR_WIDTH),
            0.0,
            MAX_STROKE_WIDTH,
        );
        // No pulsing: `surface.focus.progress` is used exactly as the focus
        // engine left it.
    }

    surface.visual.sample = sample.sanitized();

    let adjusted = surface.visual.sample != before_sample
        || surface.visual.reflection != before_reflection
        || surface.visual.highlight != before_highlight
        || surface.visual.offset != before_offset
        || surface.visual.rotation != before_rotation
        || surface.visual.scale != before_scale
        || surface.visual.refraction_offset != before_refraction_offset
        || (
            surface.visual.idle_breath,
            surface.visual.idle_gradient,
            surface.visual.idle_reflection,
        ) != before_idle
        || surface.visual.border_width != before_border
        || surface.visual.indicator_width != before_indicator
        || (
            surface.idle.breath,
            surface.idle.gradient_shift,
            surface.idle.reflection_shift,
            surface.idle.warp,
        ) != before_idle_state;

    if adjusted {
        surface.dirty = true;
    }
    adjusted
}

/// Raises the contrast of a text-bearing sample toward the AA target without
/// ever lowering it.
///
/// Opacity is raised first: it pulls the assumed backdrop toward the tint, so
/// it only helps when the tint is darker than the backdrop (white text on
/// glass). Then the tint is darkened in bounded steps, which always increases
/// contrast against white text, and the loop stops as soon as a step would not
/// improve it.
fn ensure_text_contrast(mut sample: MaterialSample) -> MaterialSample {
    if contrast_of(sample) >= TEXT_CONTRAST_TARGET {
        return sample;
    }

    let mut step = 0;
    while step < 4 && contrast_of(sample) < TEXT_CONTRAST_TARGET {
        let candidate = MaterialSample { opacity: clamp01(sample.opacity + 0.1), ..sample };
        if contrast_of(candidate) <= contrast_of(sample) {
            break;
        }
        sample = candidate;
        step += 1;
    }

    let mut step = 0;
    while step < 8 && contrast_of(sample) < TEXT_CONTRAST_TARGET {
        let brightness = clamp(sample.brightness - 0.08, -1.0, 1.0);
        let candidate = MaterialSample { brightness, ..sample };
        if contrast_of(candidate) <= contrast_of(sample) {
            break;
        }
        sample = candidate;
        step += 1;
    }

    sample
}

/// Contrast ratio of white text over the sample's effective background.
fn contrast_of(sample: MaterialSample) -> f32 {
    let sample = sample.sanitized();
    let tint = sample.tint.brightness(sample.brightness);
    let backdrop = Color::rgb(
        ASSUMED_BACKDROP_LUMINANCE,
        ASSUMED_BACKDROP_LUMINANCE,
        ASSUMED_BACKDROP_LUMINANCE,
    );
    let background = backdrop.lerp(tint, sample.opacity);
    contrast_ratio(background.relative_luminance(), Color::WHITE.relative_luminance())
}

/// WCAG contrast ratio between two relative luminances, clamped to the
/// theoretical `1..=21` range and safe against non-finite input.
fn contrast_ratio(a: f32, b: f32) -> f32 {
    let a = finite_or(a, 0.0);
    let b = finite_or(b, 0.0);
    let (lighter, darker) = if a > b { (a, b) } else { (b, a) };
    clamp((lighter + 0.05) / (darker + 0.05), 1.0, 21.0)
}
