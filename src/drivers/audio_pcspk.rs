//! Native PC speaker audio backend.
//!
//! The PC speaker is a one-bit output: 8254 channel 2 generates a square wave
//! and port `0x61` gates it into the speaker driver. There is no PCM path, no
//! DMA and no amplitude control - only a tone frequency and on/off - so the
//! [`AudioBackend`] entry points degrade to tone/gate operations.

use crate::arch::x86_64::io::{inb, outb};
use crate::drivers::audio_backend::AudioBackend;
use crate::drivers::{pit, purple_detect, serial};
use crate::sync::Spinlock;

const PIT_CHANNEL2: u16 = 0x42;
const PIT_COMMAND: u16 = 0x43;
/// ISA speaker control port: bit 0 gates 8254 channel 2, bit 1 enables the
/// speaker output driver.
const SPEAKER_PORT: u16 = 0x61;
const SPEAKER_ON_BITS: u8 = 0x03;
/// Channel 2, lobyte/hibyte access, mode 3 (square wave), binary counting.
const PIT_CH2_SQUARE_WAVE: u8 = 0xB6;

const PIT_BASE_FREQ_HZ: u32 = pit::PIT_BASE_FREQ_HZ;
const MAX_TONE_HZ: u32 = pit::PIT_MAX_TONE_FREQUENCY_HZ;
/// Lowest tone reachable with a 16-bit divisor (about 18 Hz).
const MIN_TONE_HZ: u32 = PIT_BASE_FREQ_HZ / u16::MAX as u32;
const DEFAULT_TONE_HZ: u32 = 1_000;
/// Upper bound for a single `beep` so a bogus duration cannot stall the CPU.
const MAX_BEEP_MS: u32 = 60_000;
/// Fallback iteration bound for `wait_millis`: if the monotonic clock cannot
/// advance (interrupts off before the TSC is calibrated) we still return.
const MAX_WAIT_SPINS: u64 = 100_000_000;

struct PcSpkState {
    ready: bool,
    /// The gate is open and a tone is playing.
    sounding: bool,
    /// Last programmed tone; 0 means none has been configured yet.
    freq_hz: u32,
    /// Requested volume: 0 = muted, 255 = fully on (the speaker is 1-bit).
    volume: u8,
    /// One-shot warning for PCM submissions.
    logged_pcm: bool,
}

static PCSPK: Spinlock<PcSpkState> = Spinlock::new(PcSpkState {
    ready: false,
    sounding: false,
    freq_hz: 0,
    volume: 0,
    logged_pcm: false,
});

/// Program 8254 channel 2 for `freq_hz` and return the tone actually produced
/// after clamping to the range a 16-bit divisor can represent.
fn program_tone(freq_hz: u32) -> u32 {
    let hz = freq_hz.clamp(MIN_TONE_HZ, MAX_TONE_HZ);
    let divisor = (PIT_BASE_FREQ_HZ / hz).clamp(1, u16::MAX as u32) as u16;
    unsafe {
        outb(PIT_COMMAND, PIT_CH2_SQUARE_WAVE);
        outb(PIT_CHANNEL2, (divisor & 0xFF) as u8);
        outb(PIT_CHANNEL2, (divisor >> 8) as u8);
    }
    PIT_BASE_FREQ_HZ / divisor as u32
}

/// Connect or disconnect the 8254 output from the speaker.
fn gate(open: bool) {
    unsafe {
        let value = inb(SPEAKER_PORT);
        if open {
            outb(SPEAKER_PORT, value | SPEAKER_ON_BITS);
        } else {
            outb(SPEAKER_PORT, value & !SPEAKER_ON_BITS);
        }
    }
}

/// Busy-wait for `ms`, bounded so a frozen clock cannot hang the kernel.
///
/// `monotonic_nanos` is TSC-backed once calibrated and advances with
/// interrupts disabled; before calibration it follows PIT ticks, which only
/// move while interrupts are enabled. `MAX_WAIT_SPINS` covers that case.
fn wait_millis(ms: u32) {
    let target_ns = ms as u64 * 1_000_000;
    let start = pit::monotonic_nanos();
    let mut spins: u64 = 0;
    while pit::monotonic_nanos().saturating_sub(start) < target_ns {
        spins = spins.saturating_add(1);
        if spins >= MAX_WAIT_SPINS {
            break;
        }
        core::hint::spin_loop();
    }
}

/// Start a continuous tone. Frequencies are clamped to the PIT's range.
pub fn tone_on(freq_hz: u32) {
    if freq_hz == 0 {
        tone_off();
        return;
    }
    let mut state = PCSPK.lock();
    let hz = program_tone(freq_hz);
    state.freq_hz = hz;
    gate(true);
    state.sounding = true;
    state.volume = 255;
}

/// Stop the tone. The last configured frequency is retained for `start`.
pub fn tone_off() {
    let mut state = PCSPK.lock();
    gate(false);
    state.sounding = false;
    state.volume = 0;
}

/// Play `freq_hz` for `duration_ms`, then silence the speaker.
pub fn beep(freq_hz: u32, duration_ms: u32) {
    if freq_hz == 0 || duration_ms == 0 {
        return;
    }
    tone_on(freq_hz);
    wait_millis(duration_ms.min(MAX_BEEP_MS));
    tone_off();
}

fn pcspk_probe() -> bool {
    let first = {
        let mut state = PCSPK.lock();
        if state.ready {
            false
        } else {
            // Silence anything the firmware left gated on, then preload the
            // default tone so `start` has something to play.
            gate(false);
            let hz = program_tone(DEFAULT_TONE_HZ);
            state.freq_hz = hz;
            state.sounding = false;
            state.volume = 0;
            state.ready = true;
            true
        }
    };

    if first {
        purple_detect::register(
            purple_detect::DeviceCategory::Audio,
            "PC Speaker",
            "IBM/Standard",
            "8254 PIT Channel 2 + Port 0x61",
            "ISA",
            SPEAKER_PORT as u64,
            0,
            purple_detect::DeviceState::Active,
        );
        serial::println("Audio: PC Speaker backend online (8254 channel 2, port 0x61)");
    }
    true
}

fn pcspk_submit_pcm(_data: &[u8]) -> usize {
    let warn = {
        let mut state = PCSPK.lock();
        let first = !state.logged_pcm;
        state.logged_pcm = true;
        first
    };
    if warn {
        serial::println("Audio: PC Speaker cannot play PCM; use beep()/tone_on() instead");
    }
    // The speaker has no sample queue, so nothing can be accepted.
    0
}

fn pcspk_start() {
    let mut state = PCSPK.lock();
    if state.freq_hz == 0 {
        return;
    }
    // Re-program channel 2: other users (e.g. pit::delay_us) may have
    // repurposed it since the tone was last configured.
    let hz = program_tone(state.freq_hz);
    state.freq_hz = hz;
    gate(true);
    state.sounding = true;
    state.volume = 255;
}

fn pcspk_stop() {
    let mut state = PCSPK.lock();
    gate(false);
    state.sounding = false;
    state.volume = 0;
}

/// Map the 0-255 volume onto the speaker's single-bit gate.
///
/// The PC speaker has no amplitude or duty control: 0 mutes it and any
/// non-zero value turns it fully on (reported back as 255). A non-zero value
/// only opens the gate when a tone has been configured.
fn pcspk_set_volume(volume: u8) {
    let mut state = PCSPK.lock();
    if volume == 0 {
        gate(false);
        state.sounding = false;
        state.volume = 0;
    } else {
        state.volume = 255;
        if state.freq_hz != 0 {
            let hz = program_tone(state.freq_hz);
            state.freq_hz = hz;
            gate(true);
            state.sounding = true;
        }
    }
}

fn pcspk_get_volume() -> u8 {
    PCSPK.lock().volume
}

fn pcspk_available() -> bool {
    // The speaker is part of every PC-compatible machine; `probe` only
    // silences the gate and records the device.
    true
}

fn pcspk_streaming() -> bool {
    PCSPK.lock().sounding
}

fn pcspk_position() -> u32 {
    // No DMA or sample ring exists, so there is never a play position.
    0
}

/// Backend descriptor consumed by the audio facade in `audio.rs`.
pub static BACKEND: AudioBackend = AudioBackend {
    name: "PC Speaker",
    probe: pcspk_probe,
    submit_pcm: pcspk_submit_pcm,
    start: pcspk_start,
    stop: pcspk_stop,
    set_volume: pcspk_set_volume,
    get_volume: pcspk_get_volume,
    is_available: pcspk_available,
    is_streaming: pcspk_streaming,
    position: pcspk_position,
};
