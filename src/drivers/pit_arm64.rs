//! ARM64 generic-timer backed system tick for the shared `drivers::pit` API.
//!
//! The 100 Hz tick itself is programmed by [`crate::arch::aarch64::timer`];
//! this module owns the architecture-neutral tick counter and the millisecond
//! delay helpers built on the virtual counter.

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

pub const PIT_BASE_FREQ_HZ: u32 = 1_000_000;
pub const PIT_DEFAULT_TICK_HZ: u32 = 100;
pub const PIT_MAX_TONE_FREQUENCY_HZ: u32 = 20_000;
pub const PIT_MAX_DELAY_US: u32 = 1_000_000;

static SYSTEM_TICK_HZ: AtomicU32 = AtomicU32::new(PIT_DEFAULT_TICK_HZ);
static SYSTEM_TICKS: AtomicU64 = AtomicU64::new(0);

pub fn init(frequency_hz: u32) {
    let requested = if frequency_hz == 0 {
        PIT_DEFAULT_TICK_HZ
    } else {
        frequency_hz
    };
    SYSTEM_TICK_HZ.store(requested, Ordering::Relaxed);
    crate::drivers::serial::print("PIT: ARM generic timer tick source at ");
    crate::drivers::serial::print_u64(requested as u64);
    crate::drivers::serial::println(" Hz");
}

/// Nanosecond monotonic clock from the virtual counter.
pub fn monotonic_nanos() -> u64 {
    let count = crate::arch::aarch64::read_cntvct_el0();
    let frequency = crate::arch::aarch64::read_cntfrq_el0().max(1);
    (count as u128 * 1_000_000_000 / frequency as u128) as u64
}

pub fn tsc_clock_ready() -> bool {
    true
}

/// Advance the single system tick source. Called from the timer IRQ.
pub fn notify_tick() {
    SYSTEM_TICKS.fetch_add(1, Ordering::Relaxed);
}

pub fn get_ticks() -> u64 {
    SYSTEM_TICKS.load(Ordering::Relaxed)
}

pub fn ticks_to_millis(ticks: u64) -> u64 {
    let hz = SYSTEM_TICK_HZ.load(Ordering::Relaxed).max(1) as u64;
    ticks.saturating_mul(1_000) / hz
}

pub fn ticks_to_nanos(ticks: u64) -> u64 {
    let hz = SYSTEM_TICK_HZ.load(Ordering::Relaxed).max(1) as u64;
    ticks.saturating_mul(1_000_000_000) / hz
}

/// Wait until at least `deadline` virtual-counter ticks have elapsed.
fn wait_until(deadline: u64) {
    while crate::arch::aarch64::read_cntvct_el0() < deadline {
        core::hint::spin_loop();
    }
}

pub fn delay_us(us: u32) {
    if us == 0 {
        return;
    }
    let frequency = crate::arch::aarch64::read_cntfrq_el0().max(1);
    let delta = (us as u64).saturating_mul(frequency) / 1_000_000;
    wait_until(crate::arch::aarch64::read_cntvct_el0().saturating_add(delta.max(1)));
}

pub fn delay_us_long(us: u64) {
    let frequency = crate::arch::aarch64::read_cntfrq_el0().max(1);
    let delta = us.saturating_mul(frequency) / 1_000_000;
    wait_until(crate::arch::aarch64::read_cntvct_el0().saturating_add(delta.max(1)));
}

pub fn delay_ms(ms: u64) {
    delay_us_long(ms.saturating_mul(1_000));
}

/// The PL011 has no PC-speaker equivalent; the tone is intentionally silent.
pub fn play_tone(_freq_hz: u32, _duration_ms: u32) {}
