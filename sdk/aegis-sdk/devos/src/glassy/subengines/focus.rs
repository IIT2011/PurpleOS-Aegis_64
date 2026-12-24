//! Focus subengine: consistent, non-color-only focus feedback.
//!
//! Focus is a system-wide concept, so the engine keeps exactly one focus
//! owner and derives every surface's indicator from it. The feedback is
//! deliberately redundant: a width/shape indicator plus border, clarity and
//! shadow emphasis, never color alone.
//!
//! Timing is linear over [`FocusSettings::transition_ms`]. Reduced motion and
//! an animation quality of `Off` settle the transition immediately, a
//! background desktop freezes it (no pulsing, no wasted work), and a
//! generation bump without a new surface never restarts an indicator.

use crate::glassy::config::FocusSettings;
use crate::glassy::context::EngineContext;
use crate::glassy::events::EngineEvent;
use crate::glassy::frame::{FocusFrame, FrameContext};
use crate::glassy::math::{approach, clamp01};
use crate::glassy::types::SurfaceId;
use crate::glassy::{Subengine, SubengineId, SubengineRequirements};

/// Focus feedback that is consistent across the desktop and never color-only.
#[derive(Clone, Debug)]
pub struct FocusEngine {
    /// Surface that owns focus right now.
    focused: Option<SurfaceId>,
    /// Surface that owned focus before the last change.
    previous: Option<SurfaceId>,
    /// Transition progress of the latest focus change in `0..=1`.
    progress: f32,
    /// Last `FocusState::focus_generation` observed.
    last_generation: u64,
    /// Duration of one focus transition in milliseconds.
    transition_ms: f32,
    /// Number of focus identity changes handled.
    changes: u32,
}

impl FocusEngine {
    /// Creates an engine with no focused surface.
    pub const fn new() -> Self {
        Self {
            focused: None,
            previous: None,
            progress: 0.0,
            last_generation: 0,
            transition_ms: FocusSettings::defaults().transition_ms,
            changes: 0,
        }
    }

    /// Surface that owns focus, if any.
    pub fn focused(&self) -> Option<SurfaceId> {
        self.focused
    }

    /// Progress of the latest focus transition in `0..=1`.
    pub fn progress(&self) -> f32 {
        clamp01(self.progress)
    }

    /// Number of focus identity changes since creation.
    pub fn change_count(&self) -> u32 {
        self.changes
    }
}

impl Default for FocusEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Subengine for FocusEngine {
    fn id(&self) -> SubengineId {
        SubengineId::Focus
    }

    fn requirements(&self) -> SubengineRequirements {
        SubengineRequirements {
            surfaces: true,
            shared_state: true,
            ..SubengineRequirements::default()
        }
    }

    fn update(&mut self, ctx: &mut EngineContext<'_>, frame: &FrameContext) {
        let settings = ctx.config.focus;
        self.transition_ms = settings.transition_ms;

        let dt_ms = if frame.delta_ms.is_finite() {
            frame.delta_ms.max(0.0)
        } else {
            0.0
        };
        let reduced = frame.reduced_motion || frame.settings.reduced_motion;
        let background = frame.background || frame.settings.background;
        let high_contrast = frame.high_contrast || frame.settings.high_contrast;
        let stable = frame.settings.stable_focus_indicators;
        let enabled = settings.enabled;
        // Focus is accessibility-critical: quality may remove the animation,
        // never the indicator itself.
        let animated = ctx.config.quality.animation.enabled();
        let snap = reduced || !animated || self.transition_ms <= 0.0;

        // --- focus identity ---
        let new_focus = frame.focus.focused_surface;
        let generation = frame.focus.focus_generation;
        let generation_changed = generation != self.last_generation;
        self.last_generation = generation;
        if new_focus != self.focused {
            let old = self.focused;
            self.previous = old;
            self.focused = new_focus;
            self.progress = 0.0;
            if let Some(surface) = new_focus {
                ctx.emit(EngineEvent::FocusChanged { surface, focused: true });
            }
            if let Some(surface) = old {
                ctx.emit(EngineEvent::FocusChanged { surface, focused: false });
            }
            self.changes = self.changes.saturating_add(1);
        } else if generation_changed && self.focused.is_none() {
            // Reassertion with no known surface: restart the idle fade only.
            self.progress = 0.0;
        }

        // --- global transition ---
        // A background desktop freezes the transition instead of spending
        // time animating something nobody can see; a focus change still
        // updates the identity above and resumes from zero in the foreground.
        let max_delta = if background {
            0.0
        } else if snap {
            1.0
        } else {
            clamp01(dt_ms / self.transition_ms)
        };
        self.progress = approach(clamp01(self.progress), 1.0, max_delta);

        // --- per-surface indicators ---
        let mut focused_width = 0.0f32;
        for surface in ctx.surfaces.iter_mut() {
            let is_target = self.focused == Some(surface.id);
            let feedback = surface.flags.focus_feedback;
            let target = if feedback && is_target { 1.0 } else { 0.0 };
            surface.focus.focused = feedback && is_target;
            let current = clamp01(surface.focus.progress);
            surface.focus.progress = approach(current, target, max_delta);
            let progress = clamp01(surface.focus.progress);

            if feedback && enabled {
                // Non-color indicator: always a visible stroke, wider under
                // high contrast and stable focus.
                let mut width = if stable { 2.0 } else { 1.0 + progress * 1.5 };
                if high_contrast {
                    width = width.max(2.0).max(settings.high_contrast_border);
                }
                surface.focus.indicator = width;
                surface.visual.indicator_width = width;
                surface.visual.focus_border = progress * settings.border_gain;
                surface.visual.focus_clarity = progress * settings.clarity_gain;
                surface.visual.shadow =
                    surface.visual.shadow.max(progress * settings.shadow_gain);
                if is_target {
                    focused_width = focused_width.max(width);
                }
            } else {
                surface.focus.indicator = 0.0;
                surface.visual.indicator_width = 0.0;
            }
        }

        // --- shared frame state ---
        let progress = clamp01(self.progress);
        let mut indicator_width = 0.0;
        if enabled && self.focused.is_some() {
            indicator_width = if focused_width > 0.0 {
                focused_width
            } else {
                // The focused surface has no focus feedback flag: still report
                // a usable indicator instead of pretending focus is invisible.
                let mut width = if stable { 2.0 } else { 1.0 + progress * 1.5 };
                if high_contrast {
                    width = width.max(2.0).max(settings.high_contrast_border);
                }
                width
            };
        }
        ctx.shared.focus = FocusFrame {
            surface: self.focused,
            previous: self.previous,
            progress,
            indicator_width,
            indicator_opacity: if enabled && self.focused.is_some() {
                progress
            } else {
                0.0
            },
            active: enabled && self.focused.is_some(),
        };
    }
}
