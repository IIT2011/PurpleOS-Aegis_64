//! Glassy Engine: the native liquid-glass material, interaction, animation
//! and rendering engine of Purple OS / Aegis64.
//!
//! # Architecture
//!
//! The engine is a coordinator around a fixed set of subengines. Every frame
//! follows the same pipeline:
//!
//! 1. The host supplies a [`FrameInput`] (time, display, pointer, focus,
//!    accessibility state).
//! 2. [`GlassyEngine`] advances the shared [`EngineClock`](time::EngineClock)
//!    and computes one immutable [`FrameContext`].
//! 3. Subengines run in a fixed phase order, reading the context and writing
//!    through [`EngineContext`] to the surface store, material registry,
//!    render list, shared frame state, event queue and diagnostics.
//! 4. The engine assembles a backend-neutral [`RenderList`] from the resolved
//!    surfaces and returns a [`FrameSummary`].
//!
//! Subengines never call each other directly and never own a timer. The
//! pipeline order is the communication contract.
//!
//! # Lifecycle
//!
//! ```text
//! Uninitialized -> Initializing -> Ready -> Running -> Suspended
//!                     |                     |           |
//!                     v                     v           v
//!                  Recovering <---------- Recovering <-+
//!                     |
//!                     v
//!                ShuttingDown -> Uninitialized
//! ```
//!
//! A failing subengine is marked degraded and skipped; the desktop keeps
//! running with the remaining engines.

pub mod api;
pub mod config;
pub mod context;
pub mod diagnostics;
pub mod events;
pub mod frame;
pub mod integration;
pub mod limits;
pub mod material;
pub mod math;
pub mod render;
pub mod subengines;
pub mod surface;
pub mod time;
pub mod types;

use alloc::vec::Vec;
use config::{GlassyConfig, Profile};
use context::EngineContext;
use diagnostics::Diagnostics;
use events::{EngineEvent, EventQueue};
use frame::{
    ActiveWindowInfo, AnimationSettings, DisplayInfo, DockFrame, FocusFrame, FrameContext,
    FrameInput, PointerFrame, SharedFrameState,
};
use material::MaterialRegistry;
use math::{clamp, Color, Rect, Vec2};
use render::{FallbackLevel, RenderBackend, RenderCapabilities, RenderCommand, RenderError, RenderList};
use subengines::{
    AccessibilityEngine, DockEngine, FocusEngine, IdleEngine, LightingEngine, MagnificationEngine,
    MaterialEngine, MorphingEngine, MotionEngine, ParticleEngine, PointerEngine, ReflectionEngine,
    RefractionEngine, SpringEngine, TransitionEngine, WindowPhysicsEngine,
};
use surface::{GlassSurface, SurfaceError, SurfaceKind, SurfaceStore};
use time::EngineClock;
use types::{MaterialId, SurfaceId};

/// Number of built-in subengines.
pub const SUBENGINE_COUNT: usize = 16;

/// Capacity of the z-order scratch buffer used while assembling the render
/// list. Surfaces beyond this are not drawn this frame (the store itself is
/// bounded far below by default).
pub const RENDER_ORDER_CAPACITY: usize = 256;

/// Stable identity of a built-in subengine.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum SubengineId {
    Material = 0,
    Refraction,
    Lighting,
    Reflection,
    Pointer,
    Magnification,
    Spring,
    Motion,
    WindowPhysics,
    Transition,
    Morphing,
    Idle,
    Particle,
    Focus,
    Dock,
    Accessibility,
}

impl SubengineId {
    pub const ALL: [Self; SUBENGINE_COUNT] = [
        Self::Material,
        Self::Refraction,
        Self::Lighting,
        Self::Reflection,
        Self::Pointer,
        Self::Magnification,
        Self::Spring,
        Self::Motion,
        Self::WindowPhysics,
        Self::Transition,
        Self::Morphing,
        Self::Idle,
        Self::Particle,
        Self::Focus,
        Self::Dock,
        Self::Accessibility,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Material => "material",
            Self::Refraction => "refraction",
            Self::Lighting => "lighting",
            Self::Reflection => "reflection",
            Self::Pointer => "pointer",
            Self::Magnification => "magnification",
            Self::Spring => "spring",
            Self::Motion => "motion",
            Self::WindowPhysics => "window-physics",
            Self::Transition => "transition",
            Self::Morphing => "morphing",
            Self::Idle => "idle",
            Self::Particle => "particle",
            Self::Focus => "focus",
            Self::Dock => "dock",
            Self::Accessibility => "accessibility",
        }
    }

    pub const fn phase(self) -> SubenginePhase {
        match self {
            Self::Pointer => SubenginePhase::Input,
            Self::Focus | Self::Dock | Self::Magnification => SubenginePhase::Interaction,
            Self::Spring
            | Self::Motion
            | Self::WindowPhysics
            | Self::Transition
            | Self::Morphing => SubenginePhase::Simulation,
            Self::Material => SubenginePhase::Material,
            Self::Refraction | Self::Lighting | Self::Reflection => SubenginePhase::Visual,
            Self::Idle | Self::Particle => SubenginePhase::Ambient,
            Self::Accessibility => SubenginePhase::Output,
        }
    }
}

/// Pipeline phase. Subengines in an earlier phase run first.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SubenginePhase {
    /// Reads raw host input and produces smoothed frame state.
    Input,
    /// Surface-level interaction (focus, pointer response, dock layout).
    Interaction,
    /// Physics and animation integration.
    Simulation,
    /// Resolves material parameters into visual samples.
    Material,
    /// Adds lighting, reflection and refraction to resolved surfaces.
    Visual,
    /// Continuous ambient behaviour (idle, particles).
    Ambient,
    /// Final accessibility and readability pass.
    Output,
}

impl SubenginePhase {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Interaction => "interaction",
            Self::Simulation => "simulation",
            Self::Material => "material",
            Self::Visual => "visual",
            Self::Ambient => "ambient",
            Self::Output => "output",
        }
    }
}

/// What a subengine needs from the engine, and how its failure should be
/// treated. The coordinator consults this during initialization: required
/// services are checked before the subengine runs, and `optional` decides
/// whether a failure is an expected skip or a degraded pipeline.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct SubengineRequirements {
    pub surfaces: bool,
    pub materials: bool,
    pub render: bool,
    pub shared_state: bool,
    /// Optional subengines may be skipped on failure without degrading the
    /// core glass pipeline.
    pub optional: bool,
}

/// Static description of a built-in subengine.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SubengineDescriptor {
    pub id: SubengineId,
    pub name: &'static str,
    pub phase: SubenginePhase,
    pub optional: bool,
}

/// Every built-in subengine, in pipeline order.
pub const SUBENGINE_DESCRIPTORS: [SubengineDescriptor; SUBENGINE_COUNT] = [
    descriptor(SubengineId::Pointer),
    descriptor(SubengineId::Focus),
    descriptor(SubengineId::Dock),
    descriptor(SubengineId::Magnification),
    descriptor(SubengineId::Spring),
    descriptor(SubengineId::Motion),
    descriptor(SubengineId::WindowPhysics),
    descriptor(SubengineId::Transition),
    descriptor(SubengineId::Morphing),
    descriptor(SubengineId::Material),
    descriptor(SubengineId::Refraction),
    descriptor(SubengineId::Lighting),
    descriptor(SubengineId::Reflection),
    descriptor(SubengineId::Idle),
    descriptor(SubengineId::Particle),
    descriptor(SubengineId::Accessibility),
];

const fn descriptor(id: SubengineId) -> SubengineDescriptor {
    let optional = matches!(
        id,
        SubengineId::Idle | SubengineId::Particle | SubengineId::Magnification
    );
    SubengineDescriptor { id, name: id.as_str(), phase: id.phase(), optional }
}

/// Interface implemented by every subengine.
pub trait Subengine {
    fn id(&self) -> SubengineId;

    fn phase(&self) -> SubenginePhase {
        self.id().phase()
    }

    /// Declares the engine services this subengine uses and whether it is
    /// optional.
    ///
    /// The coordinator validates these flags before initialization: a
    /// required service that is unavailable records a diagnostic and skips
    /// the subengine. `optional` then decides the severity - an expected skip
    /// is logged as info, a required failure as a warning that degrades the
    /// pipeline. [`EngineContext`] always exposes every service; the flags
    /// describe what the subengine actually touches so degradation can be
    /// reasoned about.
    fn requirements(&self) -> SubengineRequirements {
        SubengineRequirements::default()
    }

    /// One-time initialization. Returning an error marks this subengine
    /// degraded; the engine continues without it.
    fn init(&mut self, _ctx: &mut EngineContext<'_>) -> Result<(), EngineError> {
        Ok(())
    }

    /// Per-frame update. Must be bounded: the engine calls this every frame.
    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext);

    /// Optional out-of-band event delivery.
    fn handle_event(&mut self, _ctx: &mut EngineContext<'_>, _event: &EngineEvent) {}

    /// Releases retained resources.
    fn shutdown(&mut self, _ctx: &mut EngineContext<'_>) {}
}

/// Engine lifecycle state.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EngineState {
    Uninitialized,
    Initializing,
    Ready,
    Running,
    Suspended,
    Recovering,
    ShuttingDown,
}

impl EngineState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Uninitialized => "uninitialized",
            Self::Initializing => "initializing",
            Self::Ready => "ready",
            Self::Running => "running",
            Self::Suspended => "suspended",
            Self::Recovering => "recovering",
            Self::ShuttingDown => "shutting-down",
        }
    }

    pub const fn can_render(self) -> bool {
        matches!(self, Self::Running)
    }
}

/// Fatal engine errors. Subengine failures are not fatal; they are recorded
/// as degraded and surfaced through diagnostics/events.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EngineError {
    InvalidState,
    InvalidConfiguration,
    Surface(SurfaceError),
    Render(RenderError),
    ResourceExhausted,
}

impl EngineError {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidState => "engine is not in a valid state for this operation",
            Self::InvalidConfiguration => "engine configuration is invalid",
            Self::Surface(error) => error.as_str(),
            Self::Render(error) => error.as_str(),
            Self::ResourceExhausted => "engine resources exhausted",
        }
    }
}

impl From<SurfaceError> for EngineError {
    fn from(error: SurfaceError) -> Self {
        Self::Surface(error)
    }
}

impl From<RenderError> for EngineError {
    fn from(error: RenderError) -> Self {
        Self::Render(error)
    }
}

/// Result of one [`GlassyEngine::frame`] call.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FrameSummary {
    pub frame_index: u64,
    pub delta_ms: f32,
    pub reduced_motion: bool,
    pub high_contrast: bool,
    pub dock_hovered: Option<usize>,
    pub dock_item_count: usize,
    pub focus_surface: Option<SurfaceId>,
    pub render_commands: usize,
    pub estimated_cost: u32,
    pub fallback: FallbackLevel,
    pub degraded: bool,
}

impl FrameSummary {
    /// Neutral summary used before the first frame and whenever the engine is
    /// not running. Nothing has been reduced or fallen back yet, so the
    /// accessibility flags stay clear and the fallback reports the baseline
    /// tier instead of a degraded one.
    pub const EMPTY: Self = Self {
        frame_index: 0,
        delta_ms: 0.0,
        reduced_motion: false,
        high_contrast: false,
        dock_hovered: None,
        dock_item_count: 0,
        focus_surface: None,
        render_commands: 0,
        estimated_cost: 0,
        fallback: FallbackLevel::StandardGlass,
        degraded: false,
    };
}

/// The central Glassy Engine coordinator.
pub struct GlassyEngine {
    state: EngineState,
    config: GlassyConfig,
    clock: EngineClock,
    materials: MaterialRegistry,
    surfaces: SurfaceStore,
    render: RenderList,
    shared: SharedFrameState,
    events: EventQueue,
    diagnostics: Diagnostics,
    capabilities: RenderCapabilities,
    frame_index: u64,
    /// Whether the render list is assembled each frame. Hosts with no backend
    /// consuming it can turn this off.
    render_enabled: bool,
    degraded: [bool; SUBENGINE_COUNT],
    display: DisplayInfo,
    reduced_motion: bool,
    high_contrast: bool,
    last_active_window: Option<ActiveWindowInfo>,
    last_summary: FrameSummary,
    last_background_frame_ms: u64,
    scratch_ids: Vec<SurfaceId>,
    // Built-in subengines, in pipeline order.
    pointer: PointerEngine,
    focus: FocusEngine,
    dock: DockEngine,
    magnification: MagnificationEngine,
    spring: SpringEngine,
    motion: MotionEngine,
    window_physics: WindowPhysicsEngine,
    transition: TransitionEngine,
    morphing: MorphingEngine,
    material_engine: MaterialEngine,
    refraction: RefractionEngine,
    lighting: LightingEngine,
    reflection: ReflectionEngine,
    idle: IdleEngine,
    particle: ParticleEngine,
    accessibility: AccessibilityEngine,
}

impl GlassyEngine {
    /// Creates an uninitialized engine with the given configuration.
    pub fn new(config: GlassyConfig) -> Self {
        let mut config = config;
        config.validate();
        Self {
            state: EngineState::Uninitialized,
            surfaces: SurfaceStore::new(config.performance.max_surfaces),
            config,
            clock: EngineClock::with_defaults(),
            materials: MaterialRegistry::new(),
            render: RenderList::new(),
            shared: SharedFrameState::default(),
            events: EventQueue::new(),
            diagnostics: Diagnostics::new(),
            capabilities: RenderCapabilities::SOFTWARE,
            frame_index: 0,
            render_enabled: true,
            degraded: [false; SUBENGINE_COUNT],
            display: DisplayInfo::FALLBACK,
            reduced_motion: false,
            high_contrast: false,
            last_active_window: None,
            last_summary: FrameSummary::EMPTY,
            last_background_frame_ms: 0,
            scratch_ids: Vec::new(),
            pointer: PointerEngine::new(),
            focus: FocusEngine::new(),
            dock: DockEngine::new(),
            magnification: MagnificationEngine::new(),
            spring: SpringEngine::new(),
            motion: MotionEngine::new(),
            window_physics: WindowPhysicsEngine::new(),
            transition: TransitionEngine::new(),
            morphing: MorphingEngine::new(),
            material_engine: MaterialEngine::new(),
            refraction: RefractionEngine::new(),
            lighting: LightingEngine::new(),
            reflection: ReflectionEngine::new(),
            idle: IdleEngine::new(),
            particle: ParticleEngine::new(),
            accessibility: AccessibilityEngine::new(),
        }
    }

    /// Creates an engine with the default Balanced profile.
    pub fn with_defaults() -> Self {
        Self::new(GlassyConfig::balanced())
    }

    pub fn state(&self) -> EngineState {
        self.state
    }

    /// Static registry of the built-in subengines in pipeline order.
    pub fn subengine_descriptors() -> &'static [SubengineDescriptor] {
        &SUBENGINE_DESCRIPTORS
    }

    pub fn is_running(&self) -> bool {
        self.state == EngineState::Running
    }

    pub fn config(&self) -> &GlassyConfig {
        &self.config
    }

    pub fn capabilities(&self) -> RenderCapabilities {
        self.capabilities
    }

    /// Enables or disables per-frame render-list assembly. A host that has no
    /// [`RenderBackend`] consuming the list can disable it to avoid the work;
    /// material resolution, subengine state and the frame summary do not
    /// depend on it.
    pub fn set_render_enabled(&mut self, enabled: bool) {
        self.render_enabled = enabled;
    }

    pub fn render_enabled(&self) -> bool {
        self.render_enabled
    }

    pub fn frame_index(&self) -> u64 {
        self.frame_index
    }

    pub fn materials(&self) -> &MaterialRegistry {
        &self.materials
    }

    pub fn materials_mut(&mut self) -> &mut MaterialRegistry {
        &mut self.materials
    }

    pub fn surfaces(&self) -> &SurfaceStore {
        &self.surfaces
    }

    pub fn surfaces_mut(&mut self) -> &mut SurfaceStore {
        &mut self.surfaces
    }

    pub fn surface(&self, id: SurfaceId) -> Option<&GlassSurface> {
        self.surfaces.get(id)
    }

    pub fn surface_mut(&mut self, id: SurfaceId) -> Option<&mut GlassSurface> {
        self.surfaces.get_mut(id)
    }

    pub fn render_list(&self) -> &RenderList {
        &self.render
    }

    pub fn events(&self) -> &EventQueue {
        &self.events
    }

    /// Copies pending events into `output` and removes the copied events from
    /// the queue, keeping its allocation. Returns how many were copied; events
    /// that do not fit stay queued for the next call.
    pub fn drain_events(&mut self, output: &mut [EngineEvent]) -> usize {
        self.events.drain_into(output)
    }

    pub fn diagnostics(&self) -> &Diagnostics {
        &self.diagnostics
    }

    pub fn pointer_frame(&self) -> &PointerFrame {
        &self.shared.pointer
    }

    pub fn dock_frame(&self) -> &DockFrame {
        &self.shared.dock
    }

    pub fn focus_frame(&self) -> &FocusFrame {
        &self.shared.focus
    }

    pub fn dock(&self) -> &DockEngine {
        &self.dock
    }

    pub fn dock_mut(&mut self) -> &mut DockEngine {
        &mut self.dock
    }

    pub fn pointer(&self) -> &PointerEngine {
        &self.pointer
    }

    pub fn focus(&self) -> &FocusEngine {
        &self.focus
    }

    pub fn magnification(&self) -> &MagnificationEngine {
        &self.magnification
    }

    pub fn material_engine(&self) -> &MaterialEngine {
        &self.material_engine
    }

    pub fn refraction(&self) -> &RefractionEngine {
        &self.refraction
    }

    pub fn reflection(&self) -> &ReflectionEngine {
        &self.reflection
    }

    pub fn idle(&self) -> &IdleEngine {
        &self.idle
    }

    pub fn motion(&self) -> &MotionEngine {
        &self.motion
    }

    pub fn motion_mut(&mut self) -> &mut MotionEngine {
        &mut self.motion
    }

    pub fn spring(&self) -> &SpringEngine {
        &self.spring
    }

    pub fn spring_mut(&mut self) -> &mut SpringEngine {
        &mut self.spring
    }

    pub fn window_physics(&self) -> &WindowPhysicsEngine {
        &self.window_physics
    }

    pub fn window_physics_mut(&mut self) -> &mut WindowPhysicsEngine {
        &mut self.window_physics
    }

    pub fn transition(&self) -> &TransitionEngine {
        &self.transition
    }

    pub fn transition_mut(&mut self) -> &mut TransitionEngine {
        &mut self.transition
    }

    pub fn morphing(&self) -> &MorphingEngine {
        &self.morphing
    }

    pub fn morphing_mut(&mut self) -> &mut MorphingEngine {
        &mut self.morphing
    }

    pub fn lighting(&self) -> &LightingEngine {
        &self.lighting
    }

    pub fn lighting_mut(&mut self) -> &mut LightingEngine {
        &mut self.lighting
    }

    pub fn particles(&self) -> &ParticleEngine {
        &self.particle
    }

    pub fn particles_mut(&mut self) -> &mut ParticleEngine {
        &mut self.particle
    }

    pub fn accessibility(&self) -> &AccessibilityEngine {
        &self.accessibility
    }

    pub fn is_degraded(&self, id: SubengineId) -> bool {
        self.degraded[id.index()]
    }

    pub fn degraded_mask(&self) -> u32 {
        let mut mask = 0;
        for id in SubengineId::ALL {
            if self.degraded[id.index()] {
                mask |= 1 << id.index();
            }
        }
        mask
    }

    /// Replaces the configuration. The engine re-validates it and applies
    /// capacity changes immediately.
    pub fn set_config(&mut self, config: GlassyConfig) {
        let mut config = config;
        config.validate();
        self.surfaces.set_capacity(config.performance.max_surfaces);
        self.config = config;
        self.events.push(EngineEvent::ConfigurationReloaded);
    }

    /// Applies a capability set reported by the active render backend.
    pub fn set_capabilities(&mut self, capabilities: RenderCapabilities) {
        self.capabilities = capabilities.sanitized();
    }

    /// Initializes every subengine. Subengine failures degrade that engine
    /// instead of aborting initialization.
    pub fn init(&mut self, capabilities: RenderCapabilities) -> Result<(), EngineError> {
        match self.state {
            EngineState::Uninitialized | EngineState::ShuttingDown => {}
            EngineState::Ready | EngineState::Running | EngineState::Suspended => return Ok(()),
            EngineState::Initializing | EngineState::Recovering => return Err(EngineError::InvalidState),
        }
        self.state = EngineState::Initializing;
        self.capabilities = capabilities.sanitized();
        self.config.validate();
        self.surfaces.set_capacity(self.config.performance.max_surfaces);
        self.degraded = [false; SUBENGINE_COUNT];
        self.render.begin_frame(self.capabilities.fallback_level());
        self.events.begin_frame();
        self.diagnostics.begin_frame();
        self.init_subengines();
        self.state = EngineState::Ready;
        Ok(())
    }

    /// Starts (or resumes) frame production at `now_ms`.
    pub fn start(&mut self, now_ms: u64) -> Result<(), EngineError> {
        match self.state {
            EngineState::Ready => {
                self.clock.start(now_ms);
                self.state = EngineState::Running;
                Ok(())
            }
            EngineState::Suspended => {
                self.clock.resume();
                self.state = EngineState::Running;
                Ok(())
            }
            EngineState::Running => Ok(()),
            _ => Err(EngineError::InvalidState),
        }
    }

    /// Suspends frame production, freezing animations in place.
    pub fn suspend(&mut self) {
        if self.state == EngineState::Running {
            self.clock.suspend();
            self.state = EngineState::Suspended;
        }
    }

    /// Resumes after [`Self::suspend`].
    pub fn resume(&mut self) {
        if self.state == EngineState::Suspended {
            self.clock.resume();
            self.state = EngineState::Running;
        }
    }

    /// Attempts to re-initialize degraded subengines and returns to Ready.
    pub fn recover(&mut self) -> Result<(), EngineError> {
        match self.state {
            EngineState::Ready | EngineState::Suspended => {
                self.state = EngineState::Recovering;
                for id in SubengineId::ALL {
                    if self.degraded[id.index()] && self.init_and_report(id) {
                        self.degraded[id.index()] = false;
                    }
                }
                self.state = EngineState::Ready;
                Ok(())
            }
            EngineState::Running => Ok(()),
            _ => Err(EngineError::InvalidState),
        }
    }

    /// Shuts down every subengine and releases surfaces, materials and render
    /// resources. The engine returns to `Uninitialized`.
    pub fn shutdown(&mut self) {
        match self.state {
            EngineState::Uninitialized => return,
            _ => {}
        }
        self.state = EngineState::ShuttingDown;
        self.shutdown_subengines();
        self.surfaces.clear();
        self.materials = MaterialRegistry::new();
        self.render = RenderList::new();
        self.shared.reset();
        self.events.begin_frame();
        self.last_summary = FrameSummary::EMPTY;
        self.state = EngineState::Uninitialized;
    }

    /// Creates a surface using a registered material.
    pub fn create_surface(
        &mut self,
        kind: SurfaceKind,
        geometry: Rect,
        material: MaterialId,
    ) -> Result<SurfaceId, SurfaceError> {
        let value = self.materials.get(material).copied().unwrap_or_default();
        let id = self
            .surfaces
            .create(kind, geometry, material, value, self.frame_index)?;
        self.events.push(EngineEvent::SurfaceCreated(id));
        Ok(id)
    }

    /// Creates a surface from a material value, registering the material.
    pub fn create_surface_with_material(
        &mut self,
        kind: SurfaceKind,
        geometry: Rect,
        material: material::GlassMaterial,
    ) -> Result<SurfaceId, EngineError> {
        let id = self
            .materials
            .register(material)
            .map_err(|_| EngineError::ResourceExhausted)?;
        self.create_surface(kind, geometry, id).map_err(EngineError::from)
    }

    /// Destroys a surface and its descendants.
    pub fn destroy_surface(&mut self, id: SurfaceId) -> Result<usize, SurfaceError> {
        let mut removed = core::mem::take(&mut self.scratch_ids);
        removed.clear();
        let result = self.surfaces.destroy(id, &mut removed);
        for surface in removed.drain(..) {
            let event = EngineEvent::SurfaceDestroyed(surface);
            self.events.push(event);
            self.dispatch_event(&event);
        }
        self.scratch_ids = removed;
        result
    }

    /// Requests an animated material change on a surface.
    pub fn set_surface_material(
        &mut self,
        id: SurfaceId,
        material: MaterialId,
        duration_ms: f32,
    ) -> Result<(), SurfaceError> {
        let Some(surface) = self.surfaces.get_mut(id) else {
            return Err(SurfaceError::NotFound);
        };
        surface.request_material(material, duration_ms);
        Ok(())
    }

    /// Runs one frame. Returns an empty summary unless the engine is Running.
    pub fn frame(&mut self, input: &FrameInput) -> FrameSummary {
        if self.state != EngineState::Running {
            return FrameSummary::EMPTY;
        }
        // Idle throttling: while the desktop is not visible, do real work at
        // most once per configured interval. The clock is not advanced for a
        // skipped frame, so the next real frame sees the elapsed time.
        if input.background {
            let throttle = self.config.performance.idle_throttle_ms as u64;
            if throttle > 0
                && input.timestamp_ms.saturating_sub(self.last_background_frame_ms) < throttle
            {
                return self.last_summary;
            }
            self.last_background_frame_ms = input.timestamp_ms;
        }
        let timing = self.clock.tick(input.timestamp_ms);
        self.frame_index = timing.frame_index;
        self.last_active_window = input.active_window;
        let mut display = input.display;
        display.validate();
        self.display = display;

        let (settings, reduced_motion, high_contrast) = self.effective_settings(input);
        self.reduced_motion = reduced_motion;
        self.high_contrast = high_contrast;

        let time_secs = (timing.now_ms as f64 / 1000.0) as f32;
        let frame = FrameContext {
            frame_index: timing.frame_index,
            now_ms: timing.now_ms,
            delta_ms: timing.delta_ms,
            delta_secs: timing.delta_secs,
            time_secs,
            fixed_steps: timing.fixed_steps,
            fixed_step_secs: timing.fixed_step_secs,
            interpolation: timing.interpolation,
            display,
            pointer_input: input.pointer,
            focus: input.focus,
            active_window: input.active_window,
            settings,
            capabilities: self.capabilities,
            profile: self.config.profile,
            reduced_motion,
            high_contrast,
            reduced_transparency: input.reduced_transparency
                || self.config.accessibility.reduced_transparency.unwrap_or(false),
            background: input.background,
        };

        self.begin_frame_books();
        let started_ns = crate::drivers::pit::monotonic_nanos();
        self.run_pipeline(&frame);
        if self.render_enabled {
            self.assemble_render(&frame);
        }
        // Bounded conversion: monotonic_nanos is u64, the diagnostics counter
        // is u32 microseconds.
        let elapsed_us = (crate::drivers::pit::monotonic_nanos().saturating_sub(started_ns) / 1_000)
            .min(u32::MAX as u64) as u32;
        self.diagnostics.record_frame_time_us(elapsed_us);
        self.finish_frame_books();
        // Bounded profiling: delta_ms is the wall clock between frames (high
        // means the guest is dropping frames), engine_us is the Glassy cost.
        if self.frame_index % 10 == 0 {
            crate::drivers::serial::print("[GLASSY] frame=");
            crate::drivers::serial::print_u64(self.frame_index);
            crate::drivers::serial::print(" delta_ms=");
            crate::drivers::serial::print_u64(frame.delta_ms as u64);
            crate::drivers::serial::print(" engine_us=");
            crate::drivers::serial::print_u64(elapsed_us as u64);
            crate::drivers::serial::print(" steps=");
            crate::drivers::serial::print_u64(frame.fixed_steps as u64);
            crate::drivers::serial::print(" render_cmds=");
            crate::drivers::serial::print_u64(self.render.len() as u64);
            crate::drivers::serial::println("");
        }

        let summary = FrameSummary {
            frame_index: frame.frame_index,
            delta_ms: frame.delta_ms,
            reduced_motion,
            high_contrast,
            dock_hovered: self.shared.dock.hovered,
            dock_item_count: self.shared.dock.item_count,
            focus_surface: self.shared.focus.surface,
            render_commands: self.render.len(),
            estimated_cost: self.render.stats().estimated_cost,
            fallback: self.render.fallback(),
            degraded: self.degraded_mask() != 0,
        };
        self.last_summary = summary;
        summary
    }

    /// Summary produced by the most recent frame.
    pub fn last_summary(&self) -> FrameSummary {
        self.last_summary
    }

    /// Clears per-frame state and resets computed visuals.
    fn begin_frame_books(&mut self) {
        self.shared.reset();
        self.render.begin_frame(self.capabilities.fallback_level());
        self.events.begin_frame();
        self.diagnostics.begin_frame();
        for surface in self.surfaces.iter_mut() {
            surface.visual.reset_effects();
            // Hover is recomputed from the pointer every frame; pressed state
            // persists until a release edge.
            surface.interaction.hovered = false;
            surface.dirty = false;
        }
    }

    fn finish_frame_books(&mut self) {
        let stats = self.render.stats();
        let counters = self.diagnostics.counters_mut();
        counters.render_commands = counters.render_commands.saturating_add(stats.commands as u64);
        counters.dropped_commands =
            counters.dropped_commands.saturating_add(stats.dropped_commands as u64);
        counters.events = counters.events.saturating_add(self.events.len() as u64);
        counters.dropped_events =
            counters.dropped_events.saturating_add(self.events.dropped() as u64);
    }

    /// Resolves the effective accessibility/quality settings for a frame.
    fn effective_settings(&self, input: &FrameInput) -> (AnimationSettings, bool, bool) {
        let reduced_motion = input.reduced_motion_override.unwrap_or(false)
            || self.config.reduced_motion_requested().unwrap_or(false);
        let high_contrast =
            input.high_contrast || self.config.accessibility.high_contrast.unwrap_or(false);
        let mut settings = AnimationSettings {
            reduced_motion,
            motion_scale: if reduced_motion {
                0.0
            } else {
                (self.config.profile.motion_scale() * self.config.motion.intensity)
                    .clamp(0.0, 2.0)
            },
            idle_scale: if reduced_motion || !self.config.idle.enabled {
                0.0
            } else {
                self.config.quality.idle.factor()
            },
            dock_magnification: self.config.dock.magnification.enabled
                && self.config.accessibility.magnification.unwrap_or(true)
                && !reduced_motion,
            particles_enabled: !reduced_motion
                && self.config.particles.enabled
                && self.config.quality.particles.enabled(),
            refraction_scale: if reduced_motion {
                self.config.quality.refraction.factor().min(0.25)
            } else {
                self.config.quality.refraction.factor()
            },
            transparency_scale: if input.reduced_transparency
                || self.config.accessibility.reduced_transparency.unwrap_or(false)
            {
                0.0
            } else {
                1.0
            },
            high_contrast,
            stable_focus_indicators: self.config.accessibility.stable_focus.unwrap_or(high_contrast),
            background: input.background,
        };
        if input.background {
            settings.idle_scale = 0.0;
            settings.particles_enabled = false;
        }
        (settings, reduced_motion, high_contrast)
    }

    /// Runs the fixed subengine pipeline in phase order.
    fn run_pipeline(&mut self, frame: &FrameContext) {
        macro_rules! run {
            ($field:ident, $id:ident) => {
                if !self.degraded[SubengineId::$id.index()] {
                    let mut ctx = EngineContext {
                        config: &self.config,
                        capabilities: self.capabilities,
                        materials: &mut self.materials,
                        surfaces: &mut self.surfaces,
                        render: &mut self.render,
                        shared: &mut self.shared,
                        events: &mut self.events,
                        diagnostics: &mut self.diagnostics,
                    };
                    self.$field.update(&mut ctx, frame);
                }
            };
        }
        // Input
        run!(pointer, Pointer);
        // Interaction
        run!(focus, Focus);
        run!(dock, Dock);
        run!(magnification, Magnification);
        // Simulation
        run!(spring, Spring);
        run!(motion, Motion);
        run!(window_physics, WindowPhysics);
        run!(transition, Transition);
        run!(morphing, Morphing);
        // Material resolution
        run!(material_engine, Material);
        // Visual effects
        run!(refraction, Refraction);
        run!(lighting, Lighting);
        run!(reflection, Reflection);
        // Ambience
        run!(idle, Idle);
        run!(particle, Particle);
        // Final readability/accessibility pass
        run!(accessibility, Accessibility);
    }

    /// Builds the backend-neutral render list from resolved surfaces.
    fn assemble_render(&mut self, frame: &FrameContext) {
        let mut order = [SurfaceId::INVALID; RENDER_ORDER_CAPACITY];
        let count = self.surfaces.z_sorted_ids(&mut order);
        let display = frame.display_rect();
        let budget = self.config.performance.frame_budget_us;
        let background_capture = self.config.performance.allow_background_capture;
        let background = frame.background || frame.settings.background;
        for id in &order[..count] {
            let Some(surface) = self.surfaces.get(*id) else {
                continue;
            };
            if !surface.is_visible() {
                continue;
            }
            let Some(rect) = surface.geometry.intersection(display) else {
                continue;
            };
            // Nested surfaces are clipped to their parent: no recursive
            // rendering, just a bounded one-level clip lookup.
            let clip = surface
                .parent
                .and_then(|parent| self.surfaces.get(parent))
                .and_then(|parent| parent.geometry.intersection(display));
            let mut clipped = false;
            if let Some(clip_rect) = clip {
                clipped = self.render.push(RenderCommand::Clip { rect: clip_rect });
            }

            let mut sample = surface.visual.sample;
            sample.opacity = clamp(sample.opacity * surface.effective_opacity(), 0.0, 1.0);
            sample.highlight = clamp(sample.highlight.max(surface.visual.highlight), 0.0, 1.0);
            sample.reflection = clamp(sample.reflection.max(surface.visual.reflection), 0.0, 1.0);
            sample.shadow = clamp(sample.shadow.max(surface.visual.shadow), 0.0, 1.0);
            sample = sample.sanitized();

            if sample.shadow > 0.01 && self.capabilities.compositing && !(background && !background_capture) {
                push_bounded(
                    &mut self.render,
                    RenderCommand::Shadow {
                        rect,
                        color: Color::BLACK.with_alpha(sample.shadow * 0.6),
                        blur: sample.shadow * 32.0,
                        offset: Vec2::new(0.0, sample.shadow * 8.0),
                    },
                    budget,
                );
            }
            if sample.blur > 0.01 && self.capabilities.blur && !(background && !background_capture) {
                push_bounded(
                    &mut self.render,
                    RenderCommand::BlurBackdrop {
                        rect,
                        radius: surface.radius(),
                        strength: sample.blur * self.config.quality.blur.factor(),
                    },
                    budget,
                );
            }
            self.render.push(RenderCommand::Glass {
                surface: *id,
                rect,
                radius: surface.radius(),
                material: sample,
            });
            if surface.visual.highlight > 0.01
                && (self.capabilities.shaders || self.capabilities.dynamic_lighting)
            {
                push_bounded(
                    &mut self.render,
                    RenderCommand::Highlight {
                        rect,
                        color: surface.visual.sample.tint,
                        position: rect.center()
                            + Vec2::new(
                                surface.visual.highlight_dir.x * rect.w * 0.35,
                                surface.visual.highlight_dir.y * rect.h * 0.35,
                            ),
                        intensity: surface.visual.highlight,
                    },
                    budget,
                );
            }
            if surface.visual.reflection > 0.01 && self.capabilities.reflections {
                push_bounded(
                    &mut self.render,
                    RenderCommand::ReflectionBand {
                        rect,
                        color: Color::WHITE,
                        phase: surface.idle.reflection_shift,
                        intensity: surface.visual.reflection,
                    },
                    budget,
                );
            }
            if self.capabilities.distortion && surface.visual.refraction_offset.length_sq() > 0.01 {
                push_bounded(
                    &mut self.render,
                    RenderCommand::Distort {
                        rect,
                        offset: surface.visual.refraction_offset,
                        scale: sample.refraction,
                    },
                    budget,
                );
            }
            let border_width = surface.visual.border_width.max(0.0);
            if border_width > 0.0 {
                self.render.push(RenderCommand::Stroke {
                    rect,
                    color: surface.visual.sample.tint.with_alpha(
                        (0.18 + surface.visual.focus_border * 0.6).clamp(0.0, 1.0),
                    ),
                    width: border_width,
                    radius: surface.radius(),
                });
            }
            if surface.visual.indicator_width > 0.0 && surface.focus.progress > 0.01 {
                self.render.push(RenderCommand::Stroke {
                    rect: rect.inflate(-1.0),
                    color: Color::WHITE.with_alpha(surface.focus.progress * 0.85),
                    width: surface.visual.indicator_width,
                    radius: (surface.radius() - 1.0).max(0.0),
                });
            }
            if clipped {
                self.render.push(RenderCommand::ClipPop);
            }
        }
        if self.render.stats().estimated_cost > budget {
            self.events.push(EngineEvent::FrameBudgetExceeded {
                estimated_cost: self.render.stats().estimated_cost,
                budget,
            });
        }
    }

    fn init_subengines(&mut self) {
        for id in SubengineId::ALL {
            if !self.init_and_report(id) {
                self.degraded[id.index()] = true;
                self.events.push(EngineEvent::SubengineDegraded(id.as_str()));
            }
        }
    }

    /// Initializes one subengine and records the outcome. Optional subengines
    /// that fail are logged as an expected skip; required ones as a warning.
    fn init_and_report(&mut self, id: SubengineId) -> bool {
        match self.init_one(id) {
            Ok(()) => true,
            Err(error) => {
                if self.requirements(id).optional {
                    self.diagnostics.info("init", error);
                } else {
                    self.diagnostics.warn("init", error);
                }
                false
            }
        }
    }

    /// Service requirements declared by one built-in subengine.
    fn requirements(&self, id: SubengineId) -> SubengineRequirements {
        macro_rules! requirements {
            ($field:ident) => {
                self.$field.requirements()
            };
        }
        match id {
            SubengineId::Pointer => requirements!(pointer),
            SubengineId::Focus => requirements!(focus),
            SubengineId::Dock => requirements!(dock),
            SubengineId::Magnification => requirements!(magnification),
            SubengineId::Spring => requirements!(spring),
            SubengineId::Motion => requirements!(motion),
            SubengineId::WindowPhysics => requirements!(window_physics),
            SubengineId::Transition => requirements!(transition),
            SubengineId::Morphing => requirements!(morphing),
            SubengineId::Material => requirements!(material_engine),
            SubengineId::Refraction => requirements!(refraction),
            SubengineId::Lighting => requirements!(lighting),
            SubengineId::Reflection => requirements!(reflection),
            SubengineId::Idle => requirements!(idle),
            SubengineId::Particle => requirements!(particle),
            SubengineId::Accessibility => requirements!(accessibility),
        }
    }

    /// Checks a subengine's declared requirements against the services this
    /// engine currently provides, returning a static reason on the first
    /// missing one.
    fn check_requirements(&self, id: SubengineId) -> Result<(), &'static str> {
        let requirements = self.requirements(id);
        if requirements.surfaces && self.surfaces.capacity() == 0 {
            return Err("surface store is unavailable");
        }
        if requirements.materials && self.materials.get(self.materials.fallback()).is_none() {
            return Err("material registry has no usable fallback");
        }
        if requirements.render && !self.capabilities.compositing {
            return Err("render backend cannot composite");
        }
        // `shared_state` is always provided by `EngineContext`.
        Ok(())
    }

    fn init_one(&mut self, id: SubengineId) -> Result<(), &'static str> {
        self.check_requirements(id)?;
        macro_rules! init {
            ($field:ident) => {{
                let mut ctx = EngineContext {
                    config: &self.config,
                    capabilities: self.capabilities,
                    materials: &mut self.materials,
                    surfaces: &mut self.surfaces,
                    render: &mut self.render,
                    shared: &mut self.shared,
                    events: &mut self.events,
                    diagnostics: &mut self.diagnostics,
                };
                self.$field.init(&mut ctx).map_err(|error| error.as_str())
            }};
        }
        match id {
            SubengineId::Pointer => init!(pointer),
            SubengineId::Focus => init!(focus),
            SubengineId::Dock => init!(dock),
            SubengineId::Magnification => init!(magnification),
            SubengineId::Spring => init!(spring),
            SubengineId::Motion => init!(motion),
            SubengineId::WindowPhysics => init!(window_physics),
            SubengineId::Transition => init!(transition),
            SubengineId::Morphing => init!(morphing),
            SubengineId::Material => init!(material_engine),
            SubengineId::Refraction => init!(refraction),
            SubengineId::Lighting => init!(lighting),
            SubengineId::Reflection => init!(reflection),
            SubengineId::Idle => init!(idle),
            SubengineId::Particle => init!(particle),
            SubengineId::Accessibility => init!(accessibility),
        }
    }

    fn shutdown_subengines(&mut self) {
        macro_rules! shutdown {
            ($field:ident) => {{
                let mut ctx = EngineContext {
                    config: &self.config,
                    capabilities: self.capabilities,
                    materials: &mut self.materials,
                    surfaces: &mut self.surfaces,
                    render: &mut self.render,
                    shared: &mut self.shared,
                    events: &mut self.events,
                    diagnostics: &mut self.diagnostics,
                };
                self.$field.shutdown(&mut ctx);
            }};
        }
        shutdown!(accessibility);
        shutdown!(particle);
        shutdown!(idle);
        shutdown!(reflection);
        shutdown!(lighting);
        shutdown!(refraction);
        shutdown!(material_engine);
        shutdown!(morphing);
        shutdown!(transition);
        shutdown!(window_physics);
        shutdown!(motion);
        shutdown!(spring);
        shutdown!(magnification);
        shutdown!(dock);
        shutdown!(focus);
        shutdown!(pointer);
    }

    /// Delivers an event to every subengine that handles events. Used by the
    /// host (and by surface destruction) for out-of-band notifications; the
    /// per-frame pipeline communicates through [`SharedFrameState`] instead.
    pub fn dispatch_event(&mut self, event: &EngineEvent) {
        macro_rules! deliver {
            ($($field:ident),* $(,)?) => {
                $({
                    let mut ctx = EngineContext {
                        config: &self.config,
                        capabilities: self.capabilities,
                        materials: &mut self.materials,
                        surfaces: &mut self.surfaces,
                        render: &mut self.render,
                        shared: &mut self.shared,
                        events: &mut self.events,
                        diagnostics: &mut self.diagnostics,
                    };
                    self.$field.handle_event(&mut ctx, event);
                })*
            };
        }
        deliver!(
            pointer,
            focus,
            dock,
            magnification,
            spring,
            motion,
            window_physics,
            transition,
            morphing,
            material_engine,
            refraction,
            lighting,
            reflection,
            idle,
            particle,
            accessibility
        );
    }

    /// Applies a configuration profile at runtime.
    pub fn apply_profile(&mut self, profile: Profile) {
        self.set_config(GlassyConfig::for_profile(profile));
    }

    /// Convenience accessor for the active profile.
    pub fn profile(&self) -> Profile {
        self.config.profile
    }

    /// Convenience accessor used by the integration layer.
    pub fn display(&self) -> DisplayInfo {
        self.display
    }

    /// Feeds a backend for one frame and presents it. The backend is supplied
    /// by the integration layer, keeping the engine hardware independent.
    pub fn submit_frame<B: RenderBackend>(&self, backend: &mut B) -> Result<(), RenderError> {
        backend.submit(&self.render)?;
        backend.present()
    }

    /// Describes the engine for diagnostics: state, subengine health and
    /// capability summary.
    pub fn describe(&self) -> EngineDescription {
        EngineDescription {
            state: self.state,
            frames: self.diagnostics.counters().frames,
            surfaces: self.surfaces.len(),
            materials: self.materials.len(),
            degraded: self.degraded_mask(),
            capabilities: self.capabilities,
            fallback: self.capabilities.fallback_level(),
            reduced_motion: self.reduced_motion,
            high_contrast: self.high_contrast,
        }
    }

    /// Creates a surface for a window and returns its handle.
    pub fn window_surface(
        &mut self,
        geometry: Rect,
        material: MaterialId,
    ) -> Result<SurfaceId, SurfaceError> {
        self.create_surface(SurfaceKind::Window, geometry, material)
    }

    /// Creates a surface for a dock background.
    pub fn dock_surface(
        &mut self,
        geometry: Rect,
        material: MaterialId,
    ) -> Result<SurfaceId, SurfaceError> {
        self.create_surface(SurfaceKind::Dock, geometry, material)
    }

    /// Creates a surface for a panel or menu.
    pub fn panel_surface(
        &mut self,
        kind: SurfaceKind,
        geometry: Rect,
        material: MaterialId,
    ) -> Result<SurfaceId, SurfaceError> {
        self.create_surface(kind, geometry, material)
    }

    /// Snapshot of the active window focus used by subengines.
    pub fn active_window(&self) -> Option<ActiveWindowInfo> {
        self.last_active_window
    }
}

/// Compact engine description for diagnostics.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct EngineDescription {
    pub state: EngineState,
    pub frames: u64,
    pub surfaces: usize,
    pub materials: usize,
    pub degraded: u32,
    pub capabilities: RenderCapabilities,
    pub fallback: FallbackLevel,
    pub reduced_motion: bool,
    pub high_contrast: bool,
}

impl Default for GlassyEngine {
    fn default() -> Self {
        Self::with_defaults()
    }
}

/// Pushes a command when the frame's estimated cost budget allows it.
///
/// Cost units are the renderer's relative weights, deliberately coarse: they
/// bound decorative work, they are not a hardware benchmark.
fn push_bounded(list: &mut RenderList, command: RenderCommand, budget: u32) -> bool {
    if list.stats().estimated_cost.saturating_add(command.cost()) <= budget {
        list.push(command)
    } else {
        false
    }
}
