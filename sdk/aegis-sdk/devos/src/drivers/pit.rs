use crate::arch::x86_64::io::{inb, outb};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

const PIT_CHANNEL0: u16 = 0x40;
const PIT_CHANNEL2: u16 = 0x42;
const PIT_COMMAND: u16 = 0x43;
pub const PIT_BASE_FREQ_HZ: u32 = 1_193_182;
pub const PIT_DEFAULT_TICK_HZ: u32 = 100;
pub const PIT_MAX_TONE_FREQUENCY_HZ: u32 = 20_000;
const PIT_MIN_TICK_HZ: u32 = PIT_BASE_FREQ_HZ / u16::MAX as u32;
const PIT_MAX_COUNTER: u16 = u16::MAX;
pub const PIT_MAX_DELAY_US: u32 =
    ((PIT_MAX_COUNTER as u64 * 1_000_000) / PIT_BASE_FREQ_HZ as u64) as u32;
static SYSTEM_TICK_HZ: AtomicU32 = AtomicU32::new(PIT_DEFAULT_TICK_HZ);

static SYSTEM_TICKS: AtomicU64 = AtomicU64::new(0);

pub fn init(frequency_hz: u32) {
    let requested_hz = if frequency_hz == 0 {
        PIT_DEFAULT_TICK_HZ
    } else {
        frequency_hz
    };
    let bounded_hz = requested_hz.clamp(PIT_MIN_TICK_HZ, PIT_BASE_FREQ_HZ);
    let divisor = (PIT_BASE_FREQ_HZ / bounded_hz).clamp(1, u16::MAX as u32) as u16;
    let actual_hz = PIT_BASE_FREQ_HZ / divisor as u32;
    SYSTEM_TICK_HZ.store(actual_hz, Ordering::Relaxed);

    unsafe {
        outb(PIT_COMMAND, 0x36); // Channel 0, lobyte/hibyte, rate generator (mode 2)
        outb(PIT_CHANNEL0, (divisor & 0xFF) as u8);
        outb(PIT_CHANNEL0, (divisor >> 8) as u8);
    }

    crate::arch::x86_64::pic::clear_mask(0); // Unmask IRQ 0
    crate::arch::x86_64::idt::register_handler(32, on_tick);

    crate::drivers::serial::print("PIT: 8254 Timer Initialized at ");
    crate::drivers::serial::print_u64(actual_hz as u64);
    crate::drivers::serial::println(" Hz");

    calibrate_tsc();
}

// ============================================================================
// TSC-interpolated monotonic clock.
// Calibrated once during pit::init (interrupts are briefly enabled there so
// PIT ticks advance; calibrating inside a syscall would deadlock because
// syscall entry clears IF). monotonic_nanos() itself never calibrates and
// is safe to call with locks held or interrupts off: before calibration it
// falls back to plain PIT tick conversion.
// ============================================================================

static TSC_READY: AtomicU32 = AtomicU32::new(0);
static TSC_BASE_TSC: AtomicU64 = AtomicU64::new(0);
static TSC_BASE_TICKS: AtomicU64 = AtomicU64::new(0);
static TSC_PER_TICK: AtomicU64 = AtomicU64::new(0);

#[inline]
fn rdtsc_now() -> u64 {
    unsafe { core::arch::x86_64::_rdtsc() }
}

fn calibrate_tsc() {
    use crate::arch::x86_64::cpu;
    // Only enable interrupts for the calibration window if they were off;
    // restore the caller's state instead of unconditionally clearing IF.
    let if_was_set = cpu::read_rflags() & (1 << 9) != 0;
    if !if_was_set {
        cpu::sti();
    }
    const CAL_TIMEOUT: u32 = 100_000_000;
    // Bracket a 20-tick window between tick boundaries for accuracy.
    let t0 = get_ticks();
    let mut timeout = CAL_TIMEOUT;
    while get_ticks() == t0 && timeout > 0 {
        timeout -= 1;
        core::hint::spin_loop();
    }
    if timeout == 0 {
        if !if_was_set {
            cpu::cli();
        }
        return;
    }
    let base_tsc = rdtsc_now();
    let base_ticks = get_ticks();
    let target = base_ticks + 20;
    timeout = CAL_TIMEOUT;
    while get_ticks() < target && timeout > 0 {
        timeout -= 1;
        core::hint::spin_loop();
    }
    let end_tsc = rdtsc_now();
    let end_ticks = get_ticks();
    if !if_was_set {
        cpu::cli();
    }
    if timeout == 0 {
        return;
    }
    let dticks = end_ticks.saturating_sub(base_ticks);
    if dticks == 0 {
        return;
    }
    let per_tick = (end_tsc - base_tsc) / dticks;
    if per_tick == 0 {
        return;
    }
    TSC_BASE_TSC.store(base_tsc, Ordering::Relaxed);
    TSC_BASE_TICKS.store(base_ticks, Ordering::Relaxed);
    TSC_PER_TICK.store(per_tick, Ordering::Relaxed);
    TSC_READY.store(1, Ordering::Release);
}

pub fn monotonic_nanos() -> u64 {
    if TSC_READY.load(Ordering::Acquire) == 0 {
        return ticks_to_nanos(get_ticks());
    }
    let per_tick = TSC_PER_TICK.load(Ordering::Relaxed);
    let base_tsc = TSC_BASE_TSC.load(Ordering::Relaxed);
    let base_ticks = TSC_BASE_TICKS.load(Ordering::Relaxed);
    if per_tick == 0 {
        return ticks_to_nanos(get_ticks());
    }
    let ns_per_tick = ticks_to_nanos(1) as u128;
    let delta = rdtsc_now().saturating_sub(base_tsc) as u128;
    let frac_ns = (delta * ns_per_tick / per_tick as u128) as u64;
    ticks_to_nanos(base_ticks).saturating_add(frac_ns)
}

pub fn tsc_clock_ready() -> bool {
    TSC_READY.load(Ordering::Acquire) != 0
}

/// Advance the single system tick source and run the scheduler hook.
/// Called by whichever timer IRQ is currently authoritative (PIT IRQ0 or
/// the BSP LAPIC timer) - never by more than one source at a time.
pub fn notify_tick() {
    SYSTEM_TICKS.fetch_add(1, Ordering::Relaxed);
    crate::kernel::task::timer_tick();
}

fn on_tick(_frame: &mut crate::arch::x86_64::idt::InterruptFrame) {
    notify_tick();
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

pub fn delay_us(us: u32) {
    if us == 0 {
        return;
    }
    let count =
        ((PIT_BASE_FREQ_HZ as u64 * us as u64) / 1_000_000).clamp(1, PIT_MAX_COUNTER as u64) as u16;

    unsafe {
        outb(0x61, (inb(0x61) & !0x02) | 0x01); // Gate high, speaker low
        outb(PIT_COMMAND, 0xB0); // Channel 2, lobyte/hibyte, mode 0
        outb(PIT_CHANNEL2, (count & 0xFF) as u8);
        outb(PIT_CHANNEL2, (count >> 8) as u8);

        let val = inb(0x61) & 0xFE;
        outb(0x61, val);
        outb(0x61, val | 0x01);

        let mut timeout = 500_000u32;
        while (inb(0x61) & 0x20) == 0 && timeout > 0 {
            timeout -= 1;
            core::hint::spin_loop();
        }
    }
}

pub fn delay_us_long(mut us: u64) {
    while us > 0 {
        let chunk = us.min(PIT_MAX_DELAY_US as u64) as u32;
        delay_us(chunk);
        us -= chunk as u64;
    }
}

pub fn delay_ms(ms: u64) {
    for _ in 0..ms {
        delay_us(1000);
    }
}

pub fn play_tone(freq_hz: u32, duration_ms: u32) {
    if freq_hz == 0 || freq_hz > PIT_MAX_TONE_FREQUENCY_HZ {
        return;
    }
    let divisor = (PIT_BASE_FREQ_HZ / freq_hz.max(1)).clamp(1, u16::MAX as u32) as u16;
    unsafe {
        outb(PIT_COMMAND, 0xB6); // Channel 2, square wave
        outb(PIT_CHANNEL2, (divisor & 0xFF) as u8);
        outb(PIT_CHANNEL2, ((divisor >> 8) & 0xFF) as u8);
        let val = inb(0x61);
        outb(0x61, val | 0x03);
    }
    let hz = SYSTEM_TICK_HZ.load(Ordering::Relaxed).max(1) as u64;
    let wait_ticks = (duration_ms as u64).saturating_mul(hz).saturating_add(999) / 1_000;
    if crate::arch::x86_64::cpu::read_rflags() & (1 << 9) != 0 {
        let start_ticks = get_ticks();
        while get_ticks().wrapping_sub(start_ticks) < wait_ticks {
            core::hint::spin_loop();
        }
    }
    unsafe {
        let val = inb(0x61);
        outb(0x61, val & !0x03);
    }
}
