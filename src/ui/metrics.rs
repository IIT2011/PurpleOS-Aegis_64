//! Frame cost measurement for the rust-glass surfaces.
//!
//! Times a section with the TSC and reports, every [`REPORT_EVERY`] frames,
//! the average cost in microseconds per frame. The milliseconds come from the
//! PIT, so the cycle count also calibrates the TSC against wall time on any
//! machine (including emulated ones).

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Frames between reports.
pub const REPORT_EVERY: u32 = 120;

/// A named accumulator of frame timings.
pub struct Meter {
    name: &'static str,
    cycles: AtomicU64,
    frames: AtomicU32,
    start_ticks: AtomicU64,
}

impl Meter {
    /// Creates an empty meter.
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            cycles: AtomicU64::new(0),
            frames: AtomicU32::new(0),
            start_ticks: AtomicU64::new(0),
        }
    }

    /// Starts a measurement.
    #[inline]
    pub fn begin(&self) -> u64 {
        unsafe { core::arch::x86_64::_rdtsc() }
    }

    /// Ends a measurement started with [`Meter::begin`].
    pub fn end(&self, start: u64) {
        let cycles = unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(start);
        self.cycles.fetch_add(cycles, Ordering::Relaxed);
        let frames = self.frames.fetch_add(1, Ordering::Relaxed) + 1;
        if frames >= REPORT_EVERY {
            self.report(frames);
        }
    }

    fn report(&self, frames: u32) {
        let cycles = self.cycles.swap(0, Ordering::Relaxed);
        self.frames.store(0, Ordering::Relaxed);
        let now = crate::drivers::pit::get_ticks();
        let since = self.start_ticks.swap(now, Ordering::Relaxed);
        if since == 0 {
            return;
        }
        let ms = crate::drivers::pit::ticks_to_millis(now.saturating_sub(since));
        if ms == 0 || frames == 0 {
            return;
        }
        let us_per_frame = ms.saturating_mul(1000) / frames as u64;
        let cycles_per_frame = cycles / frames as u64;
        crate::drivers::serial::print("UI timing: ");
        crate::drivers::serial::print(self.name);
        crate::drivers::serial::print(" avg ");
        crate::drivers::serial::print_u64(us_per_frame);
        crate::drivers::serial::print(" us/frame (");
        crate::drivers::serial::print_u64(cycles_per_frame);
        crate::drivers::serial::println(" cycles)");
    }
}

/// The top bar's rust-glass frame.
pub static BAR: Meter = Meter::new("bar");
/// The whole desktop scene pass.
pub static SCENE: Meter = Meter::new("scene");
/// The lock screen.
pub static LOCK: Meter = Meter::new("lock");
