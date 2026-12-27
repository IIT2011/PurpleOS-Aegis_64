//! Compositor integration for Glassy Engine.
//!
//! The compositor keeps ownership of the framebuffer, window management and
//! presentation. This bridge feeds the live desktop state into Glassy Engine
//! and consumes its resolved interaction output. The first integrated
//! consumer is the dock lift wave: the existing renderer keeps drawing the
//! dock, but the per-icon lift now comes from Glassy's spring-driven dock
//! engine (with magnification, neighbour influence and reduced-motion
//! handling), not from an ad-hoc counter.
//!
//! The bridge also mirrors the focused window as a glass surface so the
//! focus subengine has a real subject; the resolved focus emphasis is exposed
//! for the window chrome to consume.

use super::desktop::{Dock, DOCK_CAPACITY, DOCK_ICON_SIZE, DOCK_ICON_SPACING};
use super::window::{Window, MAX_WINDOWS};
use super::Cursor;
use crate::glassy::config::GlassyConfig;
use crate::glassy::frame::{ActiveWindowInfo, DisplayInfo, FocusState, FrameInput, PointerInput};
use crate::glassy::math::{Color, Rect, Vec2};
use crate::glassy::render::{RenderCapabilities, RenderFeature};
use crate::glassy::subengines::dock::DockItemSpec;
use crate::glassy::surface::SurfaceKind;
use crate::glassy::types::{DockPosition, Orientation, SurfaceId};
use crate::glassy::{FrameSummary, GlassyEngine};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Last material resolved for the dock chrome surface, published for the
/// renderer. Atomics keep the frame path lock-free: the engine writes once per
/// frame and the dock renderer reads once per frame, both under the
/// compositor lock.
static DOCK_CHROME_READY: AtomicBool = AtomicBool::new(false);
static DOCK_CHROME_FILL: AtomicU32 = AtomicU32::new(0);
static DOCK_CHROME_BORDER: AtomicU32 = AtomicU32::new(0);

/// Resolved dock glass colors `(fill, border)` in the compositor's packed
/// `0xAARRGGBB`, or `None` until the engine has produced a frame.
///
/// This is the migration point for the dock chrome surface: its material now
/// comes from Glassy's registry and material pipeline instead of a literal.
pub fn dock_chrome() -> Option<(u32, u32)> {
    if DOCK_CHROME_READY.load(Ordering::Acquire) {
        Some((
            DOCK_CHROME_FILL.load(Ordering::Relaxed),
            DOCK_CHROME_BORDER.load(Ordering::Relaxed),
        ))
    } else {
        None
    }
}

/// Clear published Glassy dock colors so the renderer falls back to defaults
/// immediately when Glassy Engine is turned off.
pub fn clear_dock_chrome() {
    DOCK_CHROME_READY.store(false, Ordering::Release);
}

fn publish_dock_chrome(engine: &GlassyEngine, surface: Option<SurfaceId>) {    let Some(surface) = surface.and_then(|id| engine.surface(id)) else {
        DOCK_CHROME_READY.store(false, Ordering::Release);
        return;
    };
    let sample = surface.visual.sample;
    let fill = sample
        .tint
        .with_alpha((sample.opacity * sample.tint.a).clamp(0.0, 1.0))
        .to_argb();
    // The rim keeps the system amethyst accent instead of inheriting the
    // nearly neutral smoked tint.
    let accent = Color::from_argb(0xFFA855F7);
    let border = sample
        .tint
        .lerp(accent, 0.55)
        .brightness(0.15)
        .with_alpha((0.18 + sample.edge * 0.12).clamp(0.0, 0.8))
        .to_argb();
    DOCK_CHROME_FILL.store(fill, Ordering::Relaxed);
    DOCK_CHROME_BORDER.store(border, Ordering::Relaxed);
    DOCK_CHROME_READY.store(true, Ordering::Release);
}

/// Owns the compositor's Glassy Engine instance.
pub struct GlassyDesktop {
    engine: GlassyEngine,
    started: bool,
    display: (usize, usize),
    dock_surface: Option<SurfaceId>,
    focus_surface: Option<SurfaceId>,
    focused_window: Option<usize>,
    focus_generation: u64,
    lift: [u8; DOCK_CAPACITY],
    last_summary: FrameSummary,
    frames: u64,
    drag_last_ms: u64,
}

impl GlassyDesktop {
    /// Creates the bridge and initializes the engine against the honest
    /// software-compositor capability set.
    pub fn new() -> Self {
        let mut engine = GlassyEngine::new(load_system_config());
        let _ = engine.init(RenderCapabilities::SOFTWARE);
        // The compositor still draws the desktop chrome with rust-glass: it
        // consumes the dock lift, launch bounce and resolved dock colors, not
        // the backend-neutral command list. Do not assemble a render list that
        // nothing submits; a future Glassy backend re-enables this.
        engine.set_render_enabled(false);
        Self {
            engine,
            started: false,
            display: (0, 0),
            dock_surface: None,
            focus_surface: None,
            focused_window: None,
            focus_generation: 0,
            lift: [0; DOCK_CAPACITY],
            last_summary: FrameSummary::EMPTY,
            frames: 0,
            drag_last_ms: 0,
        }
    }

    pub fn engine(&self) -> &GlassyEngine {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut GlassyEngine {
        &mut self.engine
    }

    pub fn last_summary(&self) -> FrameSummary {
        self.last_summary
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Display size the bridge last configured.
    pub fn display(&self) -> (usize, usize) {
        self.display
    }

    /// Runs one engine frame for the desktop and returns the dock lift array
    /// the existing dock renderer consumes.
    #[allow(clippy::too_many_arguments)]
    pub fn frame(
        &mut self,
        width: usize,
        height: usize,
        cursor: &Cursor,
        dock: &Dock,
        windows: &[Option<Window>; MAX_WINDOWS],
        pins: &[Option<crate::kernel::app_runtime::AppId>],
        focused_window: Option<usize>,
        buttons: u8,
        now_ms: u64,
        reduced_motion: bool,
        high_contrast: bool,
    ) -> Option<&[u8; DOCK_CAPACITY]> {
        if width == 0 || height == 0 {
            return None;
        }
        if !self.started {
            let _ = self.engine.start(now_ms);
            self.started = true;
        }
        if !self.engine.is_running() {
            // Initialization failed: let the compositor keep its legacy
            // animation path instead of blanking the dock.
            return None;
        }
        let display_rect = Rect::new(0.0, 0.0, width as f32, height as f32);
        self.display = (width, height);

        let dock_rect = dock_geometry(width, height, dock.len);
        self.sync_dock_surface(dock_rect);
        self.sync_focus_surface(windows, focused_window);

        let pointer = Vec2::new(cursor.x as f32, cursor.y as f32);
        let inside = cursor.visible
            && pointer.x >= 0.0
            && pointer.y >= 0.0
            && pointer.x < width as f32
            && pointer.y < height as f32;

        // Dock configuration and items. The dock's own rectangle is the
        // layout region so the engine's item centers line up with the real
        // dock; the full display is used when the dock is hidden.
        //
        // The engine centers its band at `rect.bottom() - base_size * 0.2 -
        // base_size * 0.5` = dock.bottom() - 28, while the renderer centers
        // the 40 px icons at `dock.y + (62 - 40) / 2 + 20` = dock.y + 31.
        // Handing it a rect 3 px higher aligns the band, the glyphs and the
        // hit region.
        let layout_rect = dock_rect.map_or(display_rect, |rect| {
            Rect::new(rect.x, rect.y - 3.0, rect.w, rect.h)
        });
        self.engine.dock_mut().configure(
            layout_rect,
            Orientation::Horizontal,
            DockPosition::Bottom,
            DOCK_ICON_SIZE as f32,
            DOCK_ICON_SPACING as f32,
        );
        let count = dock.len.min(crate::glassy::limits::MAX_DOCK_ITEMS);
        let slots = dock_slots(dock, count);
        let specs: [DockItemSpec; crate::glassy::limits::MAX_DOCK_ITEMS] =
            core::array::from_fn(|index| {
                let app_id = dock.items[index].app_id();
                DockItemSpec {
                    slot: slots[index],
                    pinned: index < count
                        && pins
                            .iter()
                            .flatten()
                            .any(|pin| app_id == Some(pin.as_str())),
                    running: index < count
                        && dock.items[index].windows(windows).next().is_some(),
                }
            });
        self.engine.dock_mut().set_items(&specs[..count]);
        self.engine.dock_mut().set_pointer(pointer, inside);

        let mut display = DisplayInfo {
            width: width.min(u32::MAX as usize) as u32,
            height: height.min(u32::MAX as usize) as u32,
            scale: 1.0,
            refresh_hz: super::desktop::current_refresh_hz().min(u32::MAX as u64) as u32,
        };
        display.validate();
        let mut input = FrameInput::new(
            now_ms,
            display,
            PointerInput { position: pointer, buttons, inside },
        );
        input.focus = FocusState {
            focused_surface: self.focus_surface,
            focused_window: focused_window.map(|id| id as u32),
            focus_generation: self.focus_generation,
        };
        input.active_window = focused_window
            .and_then(|id| windows.iter().flatten().find(|window| window.id == id))
            .map(|window| ActiveWindowInfo {
                window_id: window.id as u32,
                surface: self.focus_surface,
                bounds: Rect::new(
                    window.x as f32,
                    window.y as f32,
                    window.client_w as f32,
                    window.client_h as f32,
                ),
                focused: true,
            });
        input.reduced_motion_override = Some(reduced_motion);
        input.high_contrast = high_contrast;
        // The desktop is not visible behind the session lock, so Glassy may
        // suspend background animation and idle work for this frame.
        input.background = crate::kernel::desktop_lock::is_locked();
        self.last_summary = self.engine.frame(&input);
        self.frames = self.frames.saturating_add(1);
        publish_dock_chrome(&self.engine, self.dock_surface);

        if reduced_motion {
            self.lift = [0; DOCK_CAPACITY];
        } else {
            self.engine.dock_frame().lift_bytes(&mut self.lift);
        }
        Some(&self.lift)
    }

    /// Focus emphasis in `0..=1` for the focused window chrome.
    pub fn focus_progress(&self) -> f32 {
        self.engine.focus_frame().progress
    }

    /// Non-color focus indicator width in pixels.
    pub fn focus_indicator_width(&self) -> f32 {
        self.engine.focus_frame().indicator_width
    }

    /// Starts the dock's spring-driven launch bounce.
    pub fn dock_launch(&mut self, index: usize) {
        self.engine.dock_mut().launch_animation(index);
    }

    /// Whether the dock bounce still needs animation frames.
    pub fn dock_is_bouncing(&self) -> bool {
        self.engine.dock().is_bouncing()
    }

    /// Hands a window drag to the window-physics model. The body follows the
    /// pointer through a stiff critically damped spring, so the window keeps
    /// its immediate direction while gaining a little weight.
    pub fn window_drag_begin(
        &mut self,
        id: usize,
        pointer: (i32, i32),
        position: (i32, i32),
        size: (usize, usize),
        now_ms: u64,
    ) {
        self.drag_last_ms = now_ms;
        let physics = self.engine.window_physics_mut();
        let id = id.min(u32::MAX as usize) as u32;
        if physics.body(id).is_none() {
            let tracked = physics.track(
                id,
                Vec2::new(position.0 as f32, position.1 as f32),
                Vec2::new(size.0.max(1) as f32, size.1.max(1) as f32),
            );
            if !tracked {
                return;
            }
        }
        physics.begin_drag(id, Vec2::new(pointer.0 as f32, pointer.1 as f32));
    }

    /// Moves the drag target, integrates the drag spring immediately and
    /// returns the resolved window origin.
    pub fn window_drag_update(
        &mut self,
        id: usize,
        pointer: (i32, i32),
        now_ms: u64,
    ) -> Option<(i32, i32)> {
        let spring = self.engine.config().window_physics.spring;
        let display = Rect::new(0.0, 0.0, self.display.0 as f32, self.display.1 as f32);
        let dt_secs = if self.drag_last_ms == 0 || now_ms <= self.drag_last_ms {
            1.0 / 60.0
        } else {
            ((now_ms - self.drag_last_ms) as f32 / 1000.0).clamp(0.001, 0.05)
        };
        self.drag_last_ms = now_ms;
        let physics = self.engine.window_physics_mut();
        let id = id.min(u32::MAX as usize) as u32;
        physics.update_drag(id, Vec2::new(pointer.0 as f32, pointer.1 as f32));
        physics
            .step_drag_now(id, dt_secs, spring, display)
            .map(|position| (position.x as i32, position.y as i32))
    }

    /// Ends a drag and releases the body back to the compositor's own snap
    /// policy. Momentum remains a host choice: the compositor snaps on
    /// release, so it does not keep integrating afterwards.
    pub fn window_drag_end(&mut self, id: usize) {
        let physics = self.engine.window_physics_mut();
        let id = id.min(u32::MAX as usize) as u32;
        physics.end_drag(id);
        physics.untrack(id);
    }

    fn sync_dock_surface(&mut self, rect: Option<Rect>) {
        let material = self.engine.materials().preset(crate::glassy::material::MaterialPreset::DarkSmoked);
        match rect {
            Some(rect) if !rect.is_empty() => match self.dock_surface {
                Some(id) => {
                    if let Some(surface) = self.engine.surface_mut(id) {
                        let _ = surface.set_geometry(rect);
                    }
                }
                None => {
                    self.dock_surface = self
                        .engine
                        .create_surface(SurfaceKind::Dock, rect, material)
                        .ok();
                }
            },
            _ => {
                if let Some(id) = self.dock_surface.take() {
                    let _ = self.engine.destroy_surface(id);
                }
            }
        }
    }

    fn sync_focus_surface(
        &mut self,
        windows: &[Option<Window>; MAX_WINDOWS],
        focused_window: Option<usize>,
    ) {
        if self.focused_window != focused_window {
            self.focused_window = focused_window;
            self.focus_generation = self.focus_generation.wrapping_add(1);
            if let Some(id) = self.focus_surface.take() {
                let _ = self.engine.destroy_surface(id);
            }
        }
        let Some(window) = focused_window
            .and_then(|id| windows.iter().flatten().find(|window| window.id == id))
        else {
            if let Some(id) = self.focus_surface.take() {
                let _ = self.engine.destroy_surface(id);
            }
            return;
        };
        if !window.is_visible || window.is_minimized {
            if let Some(id) = self.focus_surface.take() {
                let _ = self.engine.destroy_surface(id);
            }
            return;
        }
        let geometry = Rect::new(
            (window.x + window.anim_x_offset()) as f32,
            (window.y + window.anim_y_offset()) as f32,
            (window.client_w + super::window::BORDER_WIDTH * 2) as f32,
            (window.client_h + window.titlebar_height() + super::window::BORDER_WIDTH * 2) as f32,
        );
        match self.focus_surface {
            Some(id) => {
                if let Some(surface) = self.engine.surface_mut(id) {
                    let _ = surface.set_geometry(geometry);
                }
            }
            None => {
                let material = self
                    .engine
                    .materials()
                    .preset(crate::glassy::material::MaterialPreset::Violet);
                self.focus_surface =
                    self.engine.create_surface(SurfaceKind::Window, geometry, material).ok();
            }
        }
    }
}

impl Default for GlassyDesktop {
    fn default() -> Self {
        Self::new()
    }
}

/// Reads the installed Glassy configuration, falling back to the Balanced
/// defaults when the file is absent, unreadable or malformed. Called once at
/// compositor initialization, never in the frame path.
const GLASSY_CONF_PATH: &str = "/System/Core/GlassyEngine/Configuration/glassy.conf";
const GLASSY_REGISTRY_PATH: &str = "/System/Core/GlassyEngine/Subengines/registry.conf";

const DEFAULT_GLASSY_CONF: &[u8] = b"# Purple OS Glassy Engine Configuration\n\
# Interconnected with compositor::glassy_bridge and all Glassy subengines.\n\
profile = balanced\n\
max_surface_dimension = 16384\n";

const DEFAULT_SUBENGINE_REGISTRY: &[u8] = b"# Purple OS Glassy Subengine Registry\n\
subengines = accessibility,action_fluid,dock,focus,idle,lighting,magnification,material_engine,morphing,motion,particle,pointer,reflection,refraction,spring,surface_glass,transition,window_physics\n\
compositor_bridge = src/compositor/glassy_bridge.rs\n";

fn seed_system_root_layout() {
    let _ = crate::fs::vfs::mkdir("/System/Core");
    let _ = crate::fs::vfs::mkdir("/System/Core/GlassyEngine");
    let _ = crate::fs::vfs::mkdir("/System/Core/GlassyEngine/Configuration");
    let _ = crate::fs::vfs::mkdir("/System/Core/GlassyEngine/Subengines");
    let mut probe = [0u8; 16];
    if crate::fs::vfs::read(GLASSY_CONF_PATH, &mut probe).is_err() {
        let _ = crate::fs::vfs::write(GLASSY_CONF_PATH, DEFAULT_GLASSY_CONF);
    }
    if crate::fs::vfs::read(GLASSY_REGISTRY_PATH, &mut probe).is_err() {
        let _ = crate::fs::vfs::write(GLASSY_REGISTRY_PATH, DEFAULT_SUBENGINE_REGISTRY);
    }
    crate::kernel::isolation::seed_isolation_root_policy();
    crate::compositor::aegis3d::seed_aegis3d_root_config();
    crate::kernel::modloader::seed_unsigned_driver_root();
}

fn load_system_config() -> GlassyConfig {
    seed_system_root_layout();
    let mut bytes = [0u8; 4096];
    match crate::fs::vfs::read(GLASSY_CONF_PATH, &mut bytes) {
        Ok(length) => {
            let text = core::str::from_utf8(&bytes[..length]).unwrap_or("");
            let load = GlassyConfig::parse(text);
            if !load.errors.is_empty() {
                crate::drivers::serial::print("Glassy: configuration warnings: ");
                crate::drivers::serial::print_u64(load.errors.len() as u64);
                crate::drivers::serial::println("");
            }
            load.config
        }
        Err(_) => GlassyConfig::balanced(),
    }
}

/// Number of 32-bit words a Glassy query response can contain.
pub const GLASSY_RESPONSE_WORDS: usize = 16;

/// Query: backend capabilities. Response words: profile, fallback level,
/// capability mask, max blur radius (f32 bits), max layers.
pub const GLASSY_QUERY_CAPABILITIES: u32 = 0;
/// Query: material preset (`arg` = preset index). Response words: tint ARGB,
/// then f32 bits for opacity, blur, refraction, curvature, highlight,
/// reflection, specular, saturation, brightness, edge, fresnel, shadow.
pub const GLASSY_QUERY_MATERIAL: u32 = 1;
/// Query: active profile. Response words: profile, motion scale (f32 bits),
/// packed quality levels, reduced-motion request, high-contrast override.
pub const GLASSY_QUERY_PROFILE: u32 = 2;

/// Resolves a read-only Glassy query into `output`.
///
/// Returns the number of bytes written. The ABI is deliberately narrow: it
/// exposes material and capability data to native applications without
/// handing them engine resources.
pub fn query(
    engine: &GlassyEngine,
    op: u32,
    arg: u32,
    output: &mut [u32; GLASSY_RESPONSE_WORDS],
) -> Result<usize, &'static str> {
    output.fill(0);
    match op {
        GLASSY_QUERY_CAPABILITIES => {
            let capabilities = engine.capabilities();
            let mut mask = 0u32;
            let mut index = 0usize;
            while index < RenderFeature::ALL.len() {
                if capabilities.supports(RenderFeature::ALL[index]) {
                    mask |= 1 << index;
                }
                index += 1;
            }
            output[0] = engine.config().profile.as_u8() as u32;
            output[1] = capabilities.fallback_level().as_u8() as u32;
            output[2] = mask;
            output[3] = capabilities.max_blur_radius.to_bits();
            output[4] = capabilities.max_layers as u32;
            Ok(5 * core::mem::size_of::<u32>())
        }
        GLASSY_QUERY_MATERIAL => {
            let preset = crate::glassy::material::MaterialPreset::ALL
                .get(arg as usize)
                .copied()
                .ok_or("unknown material preset")?;
            let id = engine.materials().preset(preset);
            let material = engine
                .materials()
                .get(id)
                .copied()
                .ok_or("material is not registered")?;
            let sample = material.to_sample();
            output[0] = sample.tint.to_argb();
            output[1] = sample.opacity.to_bits();
            output[2] = sample.blur.to_bits();
            output[3] = sample.refraction.to_bits();
            output[4] = sample.curvature.to_bits();
            output[5] = sample.highlight.to_bits();
            output[6] = sample.reflection.to_bits();
            output[7] = sample.specular.to_bits();
            output[8] = sample.saturation.to_bits();
            output[9] = sample.brightness.to_bits();
            output[10] = sample.edge.to_bits();
            output[11] = sample.fresnel.to_bits();
            output[12] = sample.shadow.to_bits();
            Ok(13 * core::mem::size_of::<u32>())
        }
        GLASSY_QUERY_PROFILE => {
            let config = engine.config();
            let quality = &config.quality;
            output[0] = config.profile.as_u8() as u32;
            output[1] = config.profile.motion_scale().to_bits();
            output[2] = (quality.material.as_u8() as u32)
                | (quality.blur.as_u8() as u32) << 4
                | (quality.refraction.as_u8() as u32) << 8
                | (quality.reflection.as_u8() as u32) << 12
                | (quality.lighting.as_u8() as u32) << 16
                | (quality.animation.as_u8() as u32) << 20
                | (quality.idle.as_u8() as u32) << 24
                | (quality.particles.as_u8() as u32) << 28;
            output[3] = if config.reduced_motion_requested().unwrap_or(false) { 1 } else { 0 };
            output[4] = if config.accessibility.high_contrast.unwrap_or(false) { 1 } else { 0 };
            Ok(5 * core::mem::size_of::<u32>())
        }
        _ => Err("unknown Glassy query"),
    }
}

/// The dock rectangle in compositor coordinates, matching the renderer's
/// layout. Thin adapter from the compositor's integer `Rect` to the engine's
/// floating-point one.
fn dock_geometry(width: usize, height: usize, count: usize) -> Option<Rect> {
    super::desktop::dock_rect(width, height, count).map(|rect| {
        Rect::new(rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32)
    })
}

/// Stable dock slot identities for the entries of one frame.
///
/// `DockItemSpec::slot` keys the dock engine's per-item spring state, which is
/// preserved by slot while the entry's index can change on reorder or unpin.
/// Hashing the application id keeps hover and bounce with their icon instead
/// of handing them to whatever entry moved into the old index. Collisions
/// within one frame are resolved by probing the next free slot.
fn dock_slots(dock: &Dock, count: usize) -> [u16; crate::glassy::limits::MAX_DOCK_ITEMS] {
    let mut slots = [0u16; crate::glassy::limits::MAX_DOCK_ITEMS];
    let mut index = 0;
    while index < count {
        let app_id = dock.items[index].app_id().unwrap_or("dock.overflow");
        let mut slot = fnv1a_u16(app_id.as_bytes());
        while slots[..index].contains(&slot) {
            slot = slot.wrapping_add(1).max(1);
        }
        slots[index] = slot;
        index += 1;
    }
    slots
}

/// FNV-1a (32-bit) of `bytes`, truncated to a non-zero `u16` (`0` is the
/// engine's neutral/empty slot).
fn fnv1a_u16(bytes: &[u8]) -> u16 {
    let mut hash: u32 = 0x811C_9DC5;
    for &byte in bytes {
        hash ^= byte as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    (hash as u16).max(1)
}
