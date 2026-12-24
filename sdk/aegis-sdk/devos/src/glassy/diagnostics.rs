//! Bounded diagnostics for Glassy Engine.
//!
//! A privileged subsystem must be able to explain a degraded frame without
//! allocating without limit or writing to the serial console from deep inside
//! a render path. Entries are bounded and drained by the host's diagnostics
//! surface (serial log, System panel, crash report).

use super::limits::MAX_DIAGNOSTICS;
use super::types::SurfaceId;
use alloc::vec::Vec;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

impl Severity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warn",
            Self::Error => "error",
        }
    }
}

/// One diagnostic record. Messages are static strings so recording never
/// allocates.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub severity: Severity,
    pub code: &'static str,
    pub message: &'static str,
    pub surface: Option<SurfaceId>,
}

impl Entry {
    pub const fn new(severity: Severity, code: &'static str, message: &'static str) -> Self {
        Self { severity, code, message, surface: None }
    }

    pub const fn with_surface(mut self, surface: SurfaceId) -> Self {
        self.surface = Some(surface);
        self
    }
}

/// Counters describing engine health.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Counters {
    pub frames: u64,
    pub surfaces_updated: u64,
    pub animations_started: u64,
    pub animations_completed: u64,
    pub particles_spawned: u64,
    pub render_commands: u64,
    pub dropped_commands: u64,
    pub events: u64,
    pub dropped_events: u64,
    pub last_frame_us: u32,
    pub average_frame_us: u32,
}

/// Bounded diagnostic sink.
#[derive(Clone, Debug)]
pub struct Diagnostics {
    entries: Vec<Entry>,
    counters: Counters,
    dropped: usize,
}

impl Diagnostics {
    pub fn new() -> Self {
        Self { entries: Vec::with_capacity(16), counters: Counters::default(), dropped: 0 }
    }

    /// Clears per-frame entries. Counters are cumulative and survive.
    pub fn begin_frame(&mut self) {
        self.entries.clear();
        self.dropped = 0;
    }

    pub fn record(&mut self, entry: Entry) -> bool {
        if self.entries.len() >= MAX_DIAGNOSTICS {
            self.dropped += 1;
            return false;
        }
        self.entries.push(entry);
        true
    }

    pub fn info(&mut self, code: &'static str, message: &'static str) {
        self.record(Entry::new(Severity::Info, code, message));
    }

    pub fn warn(&mut self, code: &'static str, message: &'static str) {
        self.record(Entry::new(Severity::Warning, code, message));
    }

    pub fn error(&mut self, code: &'static str, message: &'static str) {
        self.record(Entry::new(Severity::Error, code, message));
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn dropped(&self) -> usize {
        self.dropped
    }

    pub fn counters(&self) -> &Counters {
        &self.counters
    }

    pub fn counters_mut(&mut self) -> &mut Counters {
        &mut self.counters
    }

    /// Records one frame's duration and maintains a smoothed average.
    pub fn record_frame_time_us(&mut self, micros: u32) {
        let micros = micros.min(10_000_000);
        self.counters.last_frame_us = micros;
        let average = self.counters.average_frame_us;
        self.counters.average_frame_us = if average == 0 {
            micros
        } else {
            ((average as u64 * 7 + micros as u64) / 8) as u32
        };
        self.counters.frames = self.counters.frames.saturating_add(1);
    }

    /// Highest severity recorded this frame.
    pub fn worst_severity(&self) -> Option<Severity> {
        let mut worst = None;
        for entry in &self.entries {
            worst = Some(match (worst, entry.severity) {
                (None, severity) => severity,
                (Some(Severity::Error), _) | (_, Severity::Error) => Severity::Error,
                (Some(Severity::Warning), _) | (_, Severity::Warning) => Severity::Warning,
                _ => Severity::Info,
            });
        }
        worst
    }

    pub fn error_count(&self) -> usize {
        self.entries.iter().filter(|entry| entry.severity == Severity::Error).count()
    }

    pub fn warning_count(&self) -> usize {
        self.entries.iter().filter(|entry| entry.severity == Severity::Warning).count()
    }
}

impl Default for Diagnostics {
    fn default() -> Self {
        Self::new()
    }
}
