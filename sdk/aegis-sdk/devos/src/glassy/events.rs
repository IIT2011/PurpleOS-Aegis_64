//! Engine events: the only way subengines report something to the outside
//! world. Events are bounded, copyable, and drained once per frame by the
//! host, so they cannot accumulate without limit.

use super::limits::MAX_FRAME_EVENTS;
use super::render::FallbackLevel;
use super::types::{
    AnimationId, MaterialId, MorphId, SurfaceId, TransitionId,
};
use alloc::vec::Vec;

/// Something that happened inside the engine during a frame.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    SurfaceCreated(SurfaceId),
    SurfaceDestroyed(SurfaceId),
    MaterialTransitionStarted {
        surface: SurfaceId,
        from: MaterialId,
        to: MaterialId,
    },
    MaterialTransitionCompleted {
        surface: SurfaceId,
        material: MaterialId,
    },
    FocusChanged {
        surface: SurfaceId,
        focused: bool,
    },
    PointerEntered(SurfaceId),
    PointerExited(SurfaceId),
    AnimationStarted(AnimationId),
    AnimationCompleted(AnimationId),
    AnimationCancelled(AnimationId),
    TransitionStarted(TransitionId),
    TransitionCompleted(TransitionId),
    MorphStarted(MorphId),
    MorphCompleted(MorphId),
    DockHoverChanged(Option<usize>),
    DockActivated(usize),
    DockLaunch(usize),
    IdleChanged {
        surface: SurfaceId,
        idle: bool,
    },
    AccessibilityChanged,
    ConfigurationReloaded,
    RenderFallbackChanged(FallbackLevel),
    SurfaceLimitReached,
    FrameBudgetExceeded {
        estimated_cost: u32,
        budget: u32,
    },
    SubengineDegraded(&'static str),
}

impl EngineEvent {
    pub const fn kind(self) -> &'static str {
        match self {
            Self::SurfaceCreated(_) => "surface-created",
            Self::SurfaceDestroyed(_) => "surface-destroyed",
            Self::MaterialTransitionStarted { .. } => "material-transition-started",
            Self::MaterialTransitionCompleted { .. } => "material-transition-completed",
            Self::FocusChanged { .. } => "focus-changed",
            Self::PointerEntered(_) => "pointer-entered",
            Self::PointerExited(_) => "pointer-exited",
            Self::AnimationStarted(_) => "animation-started",
            Self::AnimationCompleted(_) => "animation-completed",
            Self::AnimationCancelled(_) => "animation-cancelled",
            Self::TransitionStarted(_) => "transition-started",
            Self::TransitionCompleted(_) => "transition-completed",
            Self::MorphStarted(_) => "morph-started",
            Self::MorphCompleted(_) => "morph-completed",
            Self::DockHoverChanged(_) => "dock-hover-changed",
            Self::DockActivated(_) => "dock-activated",
            Self::DockLaunch(_) => "dock-launch",
            Self::IdleChanged { .. } => "idle-changed",
            Self::AccessibilityChanged => "accessibility-changed",
            Self::ConfigurationReloaded => "configuration-reloaded",
            Self::RenderFallbackChanged(_) => "render-fallback-changed",
            Self::SurfaceLimitReached => "surface-limit-reached",
            Self::FrameBudgetExceeded { .. } => "frame-budget-exceeded",
            Self::SubengineDegraded(_) => "subengine-degraded",
        }
    }
}

/// Fixed-capacity event ring for one frame.
#[derive(Clone, Debug, Default)]
pub struct EventQueue {
    events: Vec<EngineEvent>,
    dropped: usize,
}

impl EventQueue {
    pub fn new() -> Self {
        Self { events: Vec::with_capacity(16), dropped: 0 }
    }

    /// Clears the queue for a new frame, keeping its allocation.
    pub fn begin_frame(&mut self) {
        self.events.clear();
        self.dropped = 0;
    }

    /// Pushes an event, dropping it (and counting the drop) past the bound.
    pub fn push(&mut self, event: EngineEvent) -> bool {
        if self.events.len() >= MAX_FRAME_EVENTS {
            self.dropped += 1;
            return false;
        }
        self.events.push(event);
        true
    }

    pub fn iter(&self) -> impl Iterator<Item = &EngineEvent> {
        self.events.iter()
    }

    pub fn as_slice(&self) -> &[EngineEvent] {
        &self.events
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn dropped(&self) -> usize {
        self.dropped
    }

    /// Copies up to `output.len()` events into `output` and removes the copied
    /// events from the queue. The queue keeps its allocation for the next
    /// frame. Returns the number of events copied; any remainder stays queued.
    pub fn drain_into(&mut self, output: &mut [EngineEvent]) -> usize {
        let count = self.events.len().min(output.len());
        output[..count].copy_from_slice(&self.events[..count]);
        self.events.drain(..count);
        count
    }
}
