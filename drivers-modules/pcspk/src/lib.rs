//! PC speaker audio driver (APDRV ABI v3, `CAP_AUDIO` + `CAP_PCI`).
//!
//! Port of the kernel-resident backend in `src/drivers/audio_pcspk.rs`: the
//! PC speaker is a one-bit output driven by 8254 channel 2 (square wave) and
//! gated through port `0x61`. There is no PCM path, no DMA and no amplitude
//! control, so the `AudioOpsV1` entry points degrade to tone/gate operations:
//!
//! * `probe`    - silence the gate and preload a default tone.
//! * `start`    - re-program channel 2 and open the gate.
//! * `stop`     - close the gate.
//! * `set_volume` / `get_volume` - 0 mutes, any non-zero value is full on (255).
//! * `submit_pcm` - honestly rejected (`-EOPNOTSUPP`): a square-wave
//!   approximation would need a sample rate and a clock the ABI does not
//!   provide, and the 1-bit speaker cannot reproduce PCM anyway.
//! * `position` - always 0 (no sample ring exists).
//!
//! The module is not a PCI device, so its match table is empty and it
//! registers itself from the module init path (`driver_init` ->
//! `audio_pcm_register`).

#![no_std]
#![no_main]

use aegis_driver_sdk::*;
use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

// ---- 8254 channel 2 + ISA speaker gate ----

const PIT_CHANNEL2: u16 = 0x42;
const PIT_COMMAND: u16 = 0x43;
/// ISA speaker control port: bit 0 gates 8254 channel 2, bit 1 enables the
/// speaker output driver.
const SPEAKER_PORT: u16 = 0x61;
const SPEAKER_ON_BITS: u8 = 0x03;
/// Channel 2, lobyte/hibyte access, mode 3 (square wave), binary counting.
const PIT_CH2_SQUARE_WAVE: u8 = 0xB6;

const PIT_BASE_FREQ_HZ: u32 = 1_193_182;
const MAX_TONE_HZ: u32 = 20_000;
/// Lowest tone reachable with a 16-bit divisor (about 18 Hz).
const MIN_TONE_HZ: u32 = PIT_BASE_FREQ_HZ / u16::MAX as u32;
const DEFAULT_TONE_HZ: u32 = 1_000;

const ERR_NODEV: i32 = -19; // ENODEV
const ERR_INVAL: i32 = -22; // EINVAL
const ERR_NOTSUPP: i32 = -95; // EOPNOTSUPP

// ---- Kernel port I/O imports (ABI v3, CAP_PCI) ----

extern "C" {
    fn port_read_u8(port: u16) -> u8;
    fn port_write_u8(port: u16, value: u8);
}

#[inline]
fn inb(port: u16) -> u8 {
    unsafe { port_read_u8(port) }
}

#[inline]
fn outb(port: u16, value: u8) {
    unsafe { port_write_u8(port, value) }
}

// ---- Minimal spinlock (callbacks run with interrupts disabled) ----

struct SpinLock<T> {
    locked: AtomicBool,
    value: UnsafeCell<T>,
}

// The lock serializes every access to the inner value.
unsafe impl<T: Send> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    const fn new(value: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    fn lock(&self) -> SpinGuard<'_, T> {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        SpinGuard { lock: self }
    }
}

struct SpinGuard<'a, T> {
    lock: &'a SpinLock<T>,
}

impl<T> Deref for SpinGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // The guard guarantees exclusive access while it lives.
        unsafe { &*self.lock.value.get() }
    }
}

impl<T> DerefMut for SpinGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // The guard guarantees exclusive access while it lives.
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T> Drop for SpinGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
    }
}

// ---- Driver state ----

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

static PCSPK: SpinLock<PcSpkState> = SpinLock::new(PcSpkState {
    ready: false,
    sounding: false,
    freq_hz: 0,
    volume: 0,
    logged_pcm: false,
});

static REGISTERED_SLOT: AtomicU32 = AtomicU32::new(u32::MAX);

/// Program 8254 channel 2 for `freq_hz` and return the tone actually produced
/// after clamping to the range a 16-bit divisor can represent.
fn program_tone(freq_hz: u32) -> u32 {
    let hz = freq_hz.clamp(MIN_TONE_HZ, MAX_TONE_HZ);
    let divisor = (PIT_BASE_FREQ_HZ / hz).clamp(1, u16::MAX as u32) as u16;
    outb(PIT_COMMAND, PIT_CH2_SQUARE_WAVE);
    outb(PIT_CHANNEL2, (divisor & 0xFF) as u8);
    outb(PIT_CHANNEL2, (divisor >> 8) as u8);
    PIT_BASE_FREQ_HZ / divisor as u32
}

/// Connect or disconnect the 8254 output from the speaker.
fn gate(open: bool) {
    let value = inb(SPEAKER_PORT);
    if open {
        outb(SPEAKER_PORT, value | SPEAKER_ON_BITS);
    } else {
        outb(SPEAKER_PORT, value & !SPEAKER_ON_BITS);
    }
}

// ---- AudioOpsV1 callbacks ----

unsafe extern "C" fn pcspk_probe() -> i32 {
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
        log("PCSPK: PC Speaker sink online (8254 channel 2, port 0x61)\n");
    }
    0
}

/// The speaker has no sample queue and the ABI passes no format/rate, so PCM
/// cannot be rendered. Reject it instead of pretending to accept it.
unsafe extern "C" fn pcspk_submit_pcm(data: *const u8, len: u32) -> i32 {
    if len == 0 {
        return 0;
    }
    if data.is_null() {
        return ERR_INVAL;
    }
    let warn = {
        let mut state = PCSPK.lock();
        let first = !state.logged_pcm;
        state.logged_pcm = true;
        first
    };
    if warn {
        log("PCSPK: cannot play PCM; use start/stop/set_volume for a tone\n");
    }
    ERR_NOTSUPP
}

unsafe extern "C" fn pcspk_start() -> i32 {
    let mut state = PCSPK.lock();
    if !state.ready {
        return ERR_NODEV;
    }
    if state.freq_hz == 0 {
        return ERR_INVAL;
    }
    // Re-program channel 2: other users (e.g. a kernel delay routine) may
    // have repurposed it since the tone was last configured.
    let hz = program_tone(state.freq_hz);
    state.freq_hz = hz;
    gate(true);
    state.sounding = true;
    state.volume = 255;
    0
}

unsafe extern "C" fn pcspk_stop() -> i32 {
    let mut state = PCSPK.lock();
    gate(false);
    state.sounding = false;
    state.volume = 0;
    0
}

/// Map the 0-255 volume onto the speaker's single-bit gate: 0 mutes it and
/// any non-zero value turns it fully on (reported back as 255). A non-zero
/// value only opens the gate when a tone has been configured.
unsafe extern "C" fn pcspk_set_volume(volume: u8) -> i32 {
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
    0
}

unsafe extern "C" fn pcspk_get_volume() -> u8 {
    PCSPK.lock().volume
}

unsafe extern "C" fn pcspk_is_streaming() -> i32 {
    if PCSPK.lock().sounding {
        1
    } else {
        0
    }
}

unsafe extern "C" fn pcspk_position() -> u32 {
    // No DMA or sample ring exists, so there is never a play position.
    0
}

unsafe extern "C" fn pcspk_quiesce() -> i32 {
    let mut state = PCSPK.lock();
    gate(false);
    state.sounding = false;
    state.volume = 0;
    0
}

unsafe extern "C" fn pcspk_release() -> i32 {
    let mut state = PCSPK.lock();
    gate(false);
    state.sounding = false;
    state.volume = 0;
    state.ready = false;
    0
}

const PCSPK_NAME: &[u8] = b"PC Speaker";

/// PCM sink registered with the kernel audio facade. Immutable driver-owned
/// table: plain C function pointers and a static name.
pub static PCSPK_OPS: AudioOpsV1 = AudioOpsV1 {
    version: 1,
    size: AUDIO_OPS_SIZE,
    name: PCSPK_NAME.as_ptr(),
    name_len: PCSPK_NAME.len() as u32,
    caps: 0,
    priority: 10,
    probe: Some(pcspk_probe),
    submit_pcm: Some(pcspk_submit_pcm),
    start: Some(pcspk_start),
    stop: Some(pcspk_stop),
    set_volume: Some(pcspk_set_volume),
    get_volume: Some(pcspk_get_volume),
    is_streaming: Some(pcspk_is_streaming),
    position: Some(pcspk_position),
    quiesce: Some(pcspk_quiesce),
    release: Some(pcspk_release),
    reserved: [0; 4],
};

// ---- Module lifecycle ----

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    if REGISTERED_SLOT.load(Ordering::Acquire) != u32::MAX {
        return 0;
    }
    match audio_pcm_register(&PCSPK_OPS) {
        Some(slot) => {
            REGISTERED_SLOT.store(slot, Ordering::Release);
            log("PCSPK: registered with the kernel audio facade\n");
            0
        }
        None => {
            log("PCSPK: audio_register failed\n");
            -5
        }
    }
}

/// The PC speaker is not a PCI device; the empty match table means this is
/// never called by the PCI probe walk.
#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let _ = handle;
    PROBE_NOMATCH
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    let slot = REGISTERED_SLOT.swap(u32::MAX, Ordering::AcqRel);
    if slot != u32::MAX {
        let _ = audio_pcm_unregister(slot);
    }
    0
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

aegis_driver_sdk::apdrv_module! {
    caps: CAP_AUDIO | CAP_PCI,
    flags: 0,
    // The PC speaker is an ISA-class device with no PCI ID; the module
    // registers itself from driver_init instead of being probed.
    matches: [],
}
