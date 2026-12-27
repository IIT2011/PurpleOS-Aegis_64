//! Frame context shared by every Glassy subengine.
//!
//! One [`FrameContext`] is built per frame from host input, and the same
//! immutable value is passed to every subengine. Mutable cross-subengine data
//! travels through [`SharedFrameState`], which is explicitly owned by the
//! engine and ordered: a producer runs before its consumers.

use super::config::Profile;
use super::limits::MAX_DOCK_ITEMS;
use super::math::{clamp, Rect, Vec2};
use super::render::RenderCapabilities;
use super::types::{DockPosition, Orientation, SurfaceId};

/// Geometry and refresh information for the active display.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct DisplayInfo {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub refresh_hz: u32,
}

impl DisplayInfo {
    pub const FALLBACK: Self = Self { width: 1280, height: 800, scale: 1.0, refresh_hz: 60 };

    /// Returns live display dimensions from the active video driver (up to 8K+),
    /// falling back to `FALLBACK` only if video has not initialized yet.
    pub fn live() -> Self {
        let w = crate::drivers::video::get_width() as u32;
        let h = crate::drivers::video::get_height() as u32;
        if w > 0 && h > 0 {
            Self { width: w, height: h, scale: 1.0, refresh_hz: 60 }
        } else {
            Self::FALLBACK
        }
    }

    pub fn validate(&mut self) {
        self.width = self.width.clamp(1, 16_384);
        self.height = self.height.clamp(1, 16_384);
        self.scale = clamp(self.scale, 0.5, 4.0);
        self.refresh_hz = self.refresh_hz.clamp(1, 1000);
    }

    #[inline]
    pub fn rect(self) -> Rect {
        Rect::new(0.0, 0.0, self.width as f32, self.height as f32)
    }

    #[inline]
    pub fn size(self) -> Vec2 {
        Vec2::new(self.width as f32, self.height as f32)
    }

    #[inline]
    pub fn center(self) -> Vec2 {
        self.size() * 0.5
    }

    /// Ideal frame delta in milliseconds for the refresh rate.
    #[inline]
    pub fn frame_ms(self) -> f32 {
        1000.0 / self.refresh_hz.max(1) as f32
    }
}

impl Default for DisplayInfo {
    fn default() -> Self {
        Self::FALLBACK
    }
}

/// Raw pointer sample supplied by the host.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct PointerInput {
    pub position: Vec2,
    pub buttons: u8,
    pub inside: bool,
}

impl PointerInput {
    #[inline]
    pub fn primary_down(self) -> bool {
        self.buttons & 1 != 0
    }
}

/// Pointer state after smoothing, owned by the pointer subengine and shared
/// with later subengines through [`SharedFrameState`].
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct PointerFrame {
    pub position: Vec2,
    pub velocity: Vec2,
    pub acceleration: Vec2,
    pub buttons: u8,
    pub inside: bool,
    pub down: bool,
    /// Surface directly under the pointer, if any.
    pub hovered_surface: Option<SurfaceId>,
    /// Nearest surface within the proximity radius when not hovering one.
    pub nearest_surface: Option<SurfaceId>,
    /// Distance to `nearest_surface`.
    pub nearest_distance: f32,
}

impl PointerFrame {
    #[inline]
    pub fn primary_down(&self) -> bool {
        self.buttons & 1 != 0
    }

    /// Interaction strength in `0..=1` for a proximity distance.
    pub fn proximity_strength(&self, radius: f32) -> f32 {
        if radius <= 0.0 {
            return 0.0;
        }
        (1.0 - clamp(self.nearest_distance / radius, 0.0, 1.0)).max(0.0)
    }
}

/// Focus state supplied by the host.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct FocusState {
    pub focused_surface: Option<SurfaceId>,
    pub focused_window: Option<u32>,
    pub focus_generation: u64,
}

impl FocusState {
    #[inline]
    pub fn is_focused(&self, surface: SurfaceId) -> bool {
        self.focused_surface == Some(surface)
    }
}

/// Information about the window that currently has keyboard focus.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct ActiveWindowInfo {
    pub window_id: u32,
    pub surface: Option<SurfaceId>,
    pub bounds: Rect,
    pub focused: bool,
}

/// Effective animation/accessibility settings for a frame.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AnimationSettings {
    pub reduced_motion: bool,
    pub motion_scale: f32,
    pub idle_scale: f32,
    pub dock_magnification: bool,
    pub particles_enabled: bool,
    pub refraction_scale: f32,
    pub transparency_scale: f32,
    pub high_contrast: bool,
    pub stable_focus_indicators: bool,
    pub background: bool,
}

impl AnimationSettings {
    /// Multiplier for a nominal animation duration; zero in reduced motion.
    #[inline]
    pub fn duration_scale(&self) -> f32 {
        if self.reduced_motion {
            0.0
        } else {
            self.motion_scale.max(0.0)
        }
    }

    /// Whether decorative continuous motion may run this frame.
    #[inline]
    pub fn ambient_allowed(&self) -> bool {
        !self.reduced_motion && self.idle_scale > 0.0
    }
}

impl Default for AnimationSettings {
    fn default() -> Self {
        Self {
            reduced_motion: false,
            motion_scale: 1.0,
            idle_scale: 1.0,
            dock_magnification: true,
            particles_enabled: true,
            refraction_scale: 1.0,
            transparency_scale: 1.0,
            high_contrast: false,
            stable_focus_indicators: false,
            background: false,
        }
    }
}

/// Host-provided input for one frame.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FrameInput {
    pub timestamp_ms: u64,
    pub display: DisplayInfo,
    pub pointer: PointerInput,
    pub focus: FocusState,
    pub active_window: Option<ActiveWindowInfo>,
    /// Explicit accessibility override; takes priority over the configuration.
    pub reduced_motion_override: Option<bool>,
    pub high_contrast: bool,
    pub reduced_transparency: bool,
    /// True when the desktop is not visible (lock screen, another workspace).
    pub background: bool,
}

impl FrameInput {
    pub fn new(timestamp_ms: u64, display: DisplayInfo, pointer: PointerInput) -> Self {
        Self {
            timestamp_ms,
            display,
            pointer,
            focus: FocusState::default(),
            active_window: None,
            reduced_motion_override: None,
            high_contrast: false,
            reduced_transparency: false,
            background: false,
        }
    }
}

impl Default for FrameInput {
    fn default() -> Self {
        Self::new(0, DisplayInfo::FALLBACK, PointerInput::default())
    }
}

/// Immutable per-frame context handed to every subengine.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FrameContext {
    pub frame_index: u64,
    pub now_ms: u64,
    pub delta_ms: f32,
    pub delta_secs: f32,
    pub time_secs: f32,
    pub fixed_steps: u32,
    pub fixed_step_secs: f32,
    pub interpolation: f32,
    pub display: DisplayInfo,
    pub pointer_input: PointerInput,
    pub focus: FocusState,
    pub active_window: Option<ActiveWindowInfo>,
    pub settings: AnimationSettings,
    pub capabilities: RenderCapabilities,
    pub profile: Profile,
    pub reduced_motion: bool,
    pub high_contrast: bool,
    pub reduced_transparency: bool,
    pub background: bool,
}

impl FrameContext {
    #[inline]
    pub fn display_rect(&self) -> Rect {
        self.display.rect()
    }

    #[inline]
    pub fn reduced(&self) -> bool {
        self.reduced_motion
    }

    /// Seconds for a nominal duration after motion scaling.
    #[inline]
    pub fn scaled_duration_secs(&self, nominal_ms: f32) -> f32 {
        (nominal_ms * self.settings.duration_scale() / 1000.0).max(0.0)
    }
}

/// Dock layout and response produced by the dock subengine.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct DockFrame {
    pub item_count: usize,
    pub item_centers: [Vec2; MAX_DOCK_ITEMS],
    pub item_sizes: [f32; MAX_DOCK_ITEMS],
    pub item_scales: [f32; MAX_DOCK_ITEMS],
    pub item_lifts: [f32; MAX_DOCK_ITEMS],
    pub hovered: Option<usize>,
    pub pressed: Option<usize>,
    pub visibility: f32,
    pub orientation: Orientation,
    pub position: DockPosition,
}

impl DockFrame {
    pub const EMPTY: Self = Self {
        item_count: 0,
        item_centers: [Vec2::ZERO; MAX_DOCK_ITEMS],
        item_sizes: [0.0; MAX_DOCK_ITEMS],
        item_scales: [1.0; MAX_DOCK_ITEMS],
        item_lifts: [0.0; MAX_DOCK_ITEMS],
        hovered: None,
        pressed: None,
        visibility: 1.0,
        orientation: Orientation::Horizontal,
        position: DockPosition::Bottom,
    };

    /// Converts lifts into the compositor's legacy `u8` array.
    pub fn lift_bytes(&self, output: &mut [u8]) {
        for (index, slot) in output.iter_mut().enumerate() {
            *slot = if index < self.item_count {
                self.item_lifts[index].clamp(0.0, 255.0) as u8
            } else {
                0
            };
        }
    }
}

impl Default for DockFrame {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Focus response produced by the focus subengine.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FocusFrame {
    pub surface: Option<SurfaceId>,
    pub previous: Option<SurfaceId>,
    pub progress: f32,
    pub indicator_width: f32,
    pub indicator_opacity: f32,
    pub active: bool,
}

impl FocusFrame {
    pub const EMPTY: Self = Self {
        surface: None,
        previous: None,
        progress: 0.0,
        indicator_width: 1.0,
        indicator_opacity: 0.0,
        active: false,
    };
}

impl Default for FocusFrame {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Mutable cross-subengine state for one frame.
///
/// The engine owns this value; subengines receive a mutable reference through
/// [`super::context::EngineContext`]. Producers and consumers are ordered by
/// the engine's update pipeline, never by a subengine reaching into another.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct SharedFrameState {
    pub pointer: PointerFrame,
    pub dock: DockFrame,
    pub focus: FocusFrame,
}

impl SharedFrameState {
    pub fn reset(&mut self) {
        self.pointer = PointerFrame::default();
        self.dock = DockFrame::EMPTY;
        self.focus = FocusFrame::EMPTY;
    }
}
