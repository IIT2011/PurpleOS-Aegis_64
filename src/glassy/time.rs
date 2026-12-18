//! Shared animation clock for every Glassy subengine.
//!
//! One clock drives the whole engine. Subengines never read the PIT (or any
//! other timer) themselves: the host converts its monotonic source into
//! milliseconds and calls [`EngineClock::tick`], so every animation in a
//! frame sees exactly the same delta and fixed-step count.

use super::math::clamp;

/// Timing for one frame, produced by [`EngineClock::tick`].
#[derive(Copy, Clone, Debug, Default)]
pub struct FrameTiming {
    /// Monotonic timestamp of this frame in milliseconds.
    pub now_ms: u64,
    /// Milliseconds since the previous frame, already clamped.
    pub delta_ms: f32,
    /// `delta_ms` in seconds.
    pub delta_secs: f32,
    /// Number of fixed simulation steps to run this frame.
    pub fixed_steps: u32,
    /// Length of one fixed simulation step in seconds.
    pub fixed_step_secs: f32,
    /// Fraction of the next fixed step already elapsed (for interpolation).
    pub interpolation: f32,
    /// Monotonic frame counter.
    pub frame_index: u64,
    /// True when the clock was resumed this frame; delta is zero.
    pub resumed: bool,
}

/// Fixed-step accumulator clock.
///
/// The integration step is fixed so spring and physics behaviour does not
/// depend on the display refresh rate; the leftover time is exposed as an
/// interpolation factor for smooth presentation.
#[derive(Copy, Clone, Debug)]
pub struct EngineClock {
    started_ms: u64,
    last_ms: Option<u64>,
    frame_index: u64,
    fixed_step_ms: f32,
    accumulator_ms: f32,
    max_delta_ms: f32,
    max_fixed_steps: u32,
    suspended: bool,
    resumed: bool,
}

impl EngineClock {
    /// Longest frame delta accepted; longer gaps (a stalled desktop, a
    /// suspended window) are treated as this much time to keep simulations
    /// stable.
    pub const MAX_DELTA_MS: f32 = 50.0;
    /// The accumulator never grows beyond this, preventing a spiral of death
    /// after a long stall.
    pub const MAX_ACCUMULATOR_MS: f32 = 250.0;
    /// Default fixed step: 240 Hz, comfortably stable for the spring models.
    pub const DEFAULT_FIXED_STEP_MS: f32 = 1000.0 / 240.0;

    pub const fn new(fixed_step_ms: f32) -> Self {
        Self {
            started_ms: 0,
            last_ms: None,
            frame_index: 0,
            fixed_step_ms,
            accumulator_ms: 0.0,
            max_delta_ms: Self::MAX_DELTA_MS,
            max_fixed_steps: 8,
            suspended: false,
            resumed: false,
        }
    }

    pub const fn with_defaults() -> Self {
        Self::new(Self::DEFAULT_FIXED_STEP_MS)
    }

    /// Anchors the clock at `now_ms`. Call once when the engine starts.
    pub fn start(&mut self, now_ms: u64) {
        self.started_ms = now_ms;
        self.last_ms = Some(now_ms);
        self.frame_index = 0;
        self.accumulator_ms = 0.0;
        self.suspended = false;
        self.resumed = false;
    }

    /// Stops accumulating time. While suspended, ticks report zero delta.
    pub fn suspend(&mut self) {
        self.suspended = true;
        self.accumulator_ms = 0.0;
    }

    /// Resumes after [`Self::suspend`]. The next tick reports zero delta so
    /// animations do not jump by the wall-clock time spent suspended.
    pub fn resume(&mut self) {
        if self.suspended {
            self.suspended = false;
            self.resumed = true;
            self.last_ms = None;
        }
    }

    pub fn is_suspended(&self) -> bool {
        self.suspended
    }

    pub fn frame_index(&self) -> u64 {
        self.frame_index
    }

    pub fn fixed_step_ms(&self) -> f32 {
        self.fixed_step_ms
    }

    pub fn set_fixed_step_ms(&mut self, step_ms: f32) {
        self.fixed_step_ms = clamp(step_ms, 1000.0 / 1000.0, 1000.0 / 30.0);
    }

    /// Milliseconds elapsed since [`Self::start`].
    pub fn elapsed_ms(&self, now_ms: u64) -> u64 {
        now_ms.saturating_sub(self.started_ms)
    }

    /// Advances the clock and computes the frame timing.
    ///
    /// The first tick (and the first tick after a resume) reports zero delta;
    /// out-of-order timestamps are treated as a zero delta instead of moving
    /// time backwards.
    pub fn tick(&mut self, now_ms: u64) -> FrameTiming {
        self.frame_index = self.frame_index.wrapping_add(1);
        let resumed = self.resumed;
        self.resumed = false;
        if self.suspended {
            self.last_ms = Some(now_ms);
            return FrameTiming {
                now_ms,
                fixed_step_secs: self.fixed_step_ms / 1000.0,
                frame_index: self.frame_index,
                resumed,
                ..FrameTiming::default()
            };
        }
        let delta_ms = match self.last_ms {
            None => 0.0,
            Some(previous) => {
                let raw = now_ms.saturating_sub(previous) as f32;
                clamp(raw, 0.0, self.max_delta_ms)
            }
        };
        self.last_ms = Some(now_ms);
        self.accumulator_ms = clamp(
            self.accumulator_ms + delta_ms,
            0.0,
            Self::MAX_ACCUMULATOR_MS,
        );
        let step = self.fixed_step_ms.max(0.1);
        let mut fixed_steps = 0;
        while self.accumulator_ms >= step && fixed_steps < self.max_fixed_steps {
            self.accumulator_ms -= step;
            fixed_steps += 1;
        }
        // Drop any leftover beyond the step cap rather than carrying it into
        // the next frame forever.
        if fixed_steps == self.max_fixed_steps {
            self.accumulator_ms = self.accumulator_ms.min(step);
        }
        FrameTiming {
            now_ms,
            delta_ms,
            delta_secs: delta_ms / 1000.0,
            fixed_steps,
            fixed_step_secs: step / 1000.0,
            interpolation: self.accumulator_ms / step,
            frame_index: self.frame_index,
            resumed,
        }
    }
}

impl Default for EngineClock {
    fn default() -> Self {
        Self::with_defaults()
    }
}
