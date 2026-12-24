//! Host integration boundary.
//!
//! Two embedding styles are supported, and both share the same frame
//! pipeline and render-list contract:
//!
//! - **Direct engine driving** (what the compositor bridge does): build a
//!   [`FrameInput`] from host state, call [`GlassyEngine::frame`], then submit
//!   [`GlassyEngine::render_list`] through a [`RenderBackend`]. This is the
//!   minimal path for hosts that already own their frame loop and need
//!   per-surface control.
//! - **Session driving**: [`GlassySession`] owns the engine plus
//!   start/present bookkeeping and drives it from a [`GlassyHost`]. It is the
//!   reference embedder API for hosts that want lifecycle, event draining and
//!   error counters handled for them (and for headless diagnostics through
//!   [`HeadlessHost`]).
//!
//! The session is a convenience layer over the same engine; it is not
//! required by the compositor, which drives [`GlassyEngine`] directly. The
//! engine never touches a `Surface`, a GPU queue or a window manager directly:
//! framebuffer details stay on the host side of this boundary.

use super::config::GlassyConfig;
use super::events::EngineEvent;
use super::frame::{
    ActiveWindowInfo, DisplayInfo, FocusState, FrameInput, PointerInput,
};
use super::render::{RecordingBackend, RenderBackend, RenderCapabilities, RenderError, RenderList};
use super::{EngineError, FrameSummary, GlassyEngine};

/// Everything the engine needs from its host for one frame.
///
/// Used by [`GlassySession`]; a host driving [`GlassyEngine`] directly builds
/// [`FrameInput`] itself.
pub trait GlassyHost {
    /// Monotonic time in milliseconds.
    fn now_ms(&self) -> u64;
    fn display(&self) -> DisplayInfo;
    fn pointer(&self) -> PointerInput;
    fn focus(&self) -> FocusState {
        FocusState::default()
    }
    fn active_window(&self) -> Option<ActiveWindowInfo> {
        None
    }
    /// Explicit accessibility override; `None` follows the engine config.
    fn reduced_motion_override(&self) -> Option<bool> {
        None
    }
    fn high_contrast(&self) -> bool {
        false
    }
    fn reduced_transparency(&self) -> bool {
        false
    }
    /// True when the desktop is not visible.
    fn background(&self) -> bool {
        false
    }
    fn render_capabilities(&self) -> RenderCapabilities;
    /// Executes one frame of backend-neutral commands.
    fn submit_render(&mut self, list: &RenderList) -> Result<(), RenderError>;
}

/// Errors observed by a session. Subengine and render failures are counted
/// here; they never unwind into the host.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionStats {
    pub frames: u64,
    pub render_errors: u32,
    pub engine_errors: u32,
    pub last_frame_commands: usize,
}

/// Owns a [`GlassyEngine`] and drives it from a [`GlassyHost`].
///
/// This is the reference embedder API, not a requirement: the compositor
/// drives [`GlassyEngine`] directly because it configures dock/focus surfaces
/// between frames. See the module documentation for both paths.
pub struct GlassySession {
    engine: GlassyEngine,
    started: bool,
    stats: SessionStats,
    last_summary: FrameSummary,
}

impl GlassySession {
    pub fn new(config: GlassyConfig) -> Self {
        Self {
            engine: GlassyEngine::new(config),
            started: false,
            stats: SessionStats::default(),
            last_summary: FrameSummary::EMPTY,
        }
    }

    pub fn with_defaults() -> Self {
        Self::new(GlassyConfig::balanced())
    }

    pub fn engine(&self) -> &GlassyEngine {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut GlassyEngine {
        &mut self.engine
    }

    pub fn stats(&self) -> SessionStats {
        self.stats
    }

    pub fn last_summary(&self) -> FrameSummary {
        self.last_summary
    }

    /// Initializes and starts the engine against the host's capabilities.
    pub fn start(&mut self, host: &impl GlassyHost) -> Result<(), EngineError> {
        if self.started {
            return Ok(());
        }
        self.engine.init(host.render_capabilities())?;
        self.engine.start(host.now_ms())?;
        self.started = true;
        Ok(())
    }

    fn build_input(host: &impl GlassyHost) -> FrameInput {
        let mut display = host.display();
        display.validate();
        FrameInput {
            timestamp_ms: host.now_ms(),
            display,
            pointer: host.pointer(),
            focus: host.focus(),
            active_window: host.active_window(),
            reduced_motion_override: host.reduced_motion_override(),
            high_contrast: host.high_contrast(),
            reduced_transparency: host.reduced_transparency(),
            background: host.background(),
        }
    }

    /// Runs one frame and submits the render list to the host.
    pub fn present(&mut self, host: &mut impl GlassyHost) -> FrameSummary {
        if !self.started {
            if let Err(_error) = self.start(host) {
                self.stats.engine_errors = self.stats.engine_errors.saturating_add(1);
                return FrameSummary::EMPTY;
            }
        }
        if host.render_capabilities().sanitized() != self.engine.capabilities() {
            self.engine.set_capabilities(host.render_capabilities());
        }
        let input = Self::build_input(host);
        let summary = self.engine.frame(&input);
        if let Err(_error) = host.submit_render(self.engine.render_list()) {
            // The host owns backend recovery; the session only records that
            // the frame was not presented so the caller can lower its tier.
            self.stats.render_errors = self.stats.render_errors.saturating_add(1);
        }
        self.stats.frames = self.stats.frames.saturating_add(1);
        self.stats.last_frame_commands = summary.render_commands;
        self.last_summary = summary;
        summary
    }

    /// Runs one frame without submitting the render list (for hosts that
    /// batch several engine passes before presenting).
    pub fn tick(&mut self, host: &impl GlassyHost) -> FrameSummary {
        if !self.started {
            if let Err(_error) = self.start(host) {
                self.stats.engine_errors = self.stats.engine_errors.saturating_add(1);
                return FrameSummary::EMPTY;
            }
        }
        let input = Self::build_input(host);
        let summary = self.engine.frame(&input);
        self.stats.frames = self.stats.frames.saturating_add(1);
        self.stats.last_frame_commands = summary.render_commands;
        self.last_summary = summary;
        summary
    }

    /// Drains engine events into `output`, returning how many were copied.
    /// Events that do not fit stay queued for the next call.
    pub fn drain_events(&mut self, output: &mut [EngineEvent]) -> usize {
        self.engine.drain_events(output)
    }

    /// Suspends animation without tearing down surfaces.
    pub fn suspend(&mut self) {
        self.engine.suspend();
    }

    /// Resumes after [`Self::suspend`].
    pub fn resume(&mut self) {
        self.engine.resume();
    }

    /// Full teardown.
    pub fn shutdown(&mut self) {
        self.engine.shutdown();
        self.started = false;
    }
}

/// A reference host for headless diagnostics: a fixed display, a static
/// pointer and a recording backend. It is not a display host; it exists so
/// the integration layer can be exercised without hardware drivers.
pub struct HeadlessHost {
    pub display: DisplayInfo,
    pub pointer: PointerInput,
    pub now: u64,
    pub capabilities: RenderCapabilities,
    pub reduce_motion: Option<bool>,
    pub high_contrast: bool,
    backend: RecordingBackend,
}

impl HeadlessHost {
    pub fn new(display: DisplayInfo) -> Self {
        Self {
            display,
            pointer: PointerInput::default(),
            now: 0,
            capabilities: RenderCapabilities::SOFTWARE,
            reduce_motion: None,
            high_contrast: false,
            backend: RecordingBackend::new(),
        }
    }

    pub fn recorded(&self) -> &[super::render::RenderCommand] {
        self.backend.last_frame()
    }

    pub fn advance(&mut self, ms: u64) {
        self.now = self.now.saturating_add(ms);
    }
}

impl GlassyHost for HeadlessHost {
    fn now_ms(&self) -> u64 {
        self.now
    }

    fn display(&self) -> DisplayInfo {
        self.display
    }

    fn pointer(&self) -> PointerInput {
        self.pointer
    }

    fn reduced_motion_override(&self) -> Option<bool> {
        self.reduce_motion
    }

    fn high_contrast(&self) -> bool {
        self.high_contrast
    }

    fn render_capabilities(&self) -> RenderCapabilities {
        self.capabilities
    }

    fn submit_render(&mut self, list: &RenderList) -> Result<(), RenderError> {
        self.backend.submit(list)
    }
}

impl RenderBackend for HeadlessHost {
    fn name(&self) -> &'static str {
        "headless-host"
    }

    fn capabilities(&self) -> RenderCapabilities {
        self.capabilities
    }

    fn submit(&mut self, list: &RenderList) -> Result<(), RenderError> {
        self.backend.submit(list)
    }
}
