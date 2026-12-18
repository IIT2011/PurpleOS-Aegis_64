//! Native Adlib / Yamaha YM3812 (OPL2) FM synthesis driver.
//!
//! The OPL2 is a *synthesizer*, not a PCM sink: it generates nine
//! two-operator FM voices itself. This backend therefore exposes `note_on`,
//! `note_off`, `program` and `set_master_volume`, plus the generic
//! `AudioBackend` facade. `submit_pcm` accepts no data: it logs once and
//! returns 0 because there is no sample FIFO to feed.
//!
//! The card lives in the fixed Adlib I/O window 0x388 (index/status) and
//! 0x389 (data). Every register write follows the documented timing: poll
//! the status register until the IRQ/timer flags are clear, write the index,
//! wait ~3.3 us, write the data and wait ~23 us. Waits are bounded, so a
//! missing or wedged chip can never hang the kernel.
//!
//! The register layout, operator offsets (modulator 0x00..0x12, carrier at
//! +3), the F-number formula and the timer-based presence test follow the
//! Adlib Music Synthesizer Card Programming Guide (Tero Töttö) and the
//! YM3812 datasheet.

use crate::arch::x86_64::io::{inb, outb};
use crate::drivers::audio_backend::AudioBackend;
use crate::drivers::{purple_detect, serial};
use crate::sync::Spinlock;
use core::sync::atomic::{AtomicBool, Ordering};

/// Adlib I/O window: index/status port, with the data port at +1.
const OPL_ADDRESS: u16 = 0x388;
const OPL_DATA: u16 = OPL_ADDRESS + 1;

/// Native OPL2 sample rate: 3.579545 MHz master clock / 72.
const OPL_SAMPLE_RATE: u32 = 49_716;

// ---- Register group bases ----
const REG_WAVEFORM_ENABLE: u8 = 0x01;
const REG_TIMER1: u8 = 0x02;
const REG_TIMER_CONTROL: u8 = 0x04;
const REG_AM_VIB_EGT_KSR_MULT: u8 = 0x20;
const REG_KSL_TL: u8 = 0x40;
const REG_AR_DR: u8 = 0x60;
const REG_SL_RR: u8 = 0x80;
const REG_FNUM_LOW: u8 = 0xA0;
const REG_KEYON_BLOCK_FNUM_HI: u8 = 0xB0;
const REG_FEEDBACK_CONNECTION: u8 = 0xC0;
const REG_WAVEFORM: u8 = 0xE0;
const REG_RHYTHM: u8 = 0xBD;

/// Key-on bit in the B0..B8 registers.
const KEY_ON: u8 = 0x20;

const CHANNELS: usize = 9;

/// Modulator operator offset for each channel; the carrier is always +3.
const OPERATOR_OFFSET: [u8; CHANNELS] = [0x00, 0x01, 0x02, 0x08, 0x09, 0x0A, 0x10, 0x11, 0x12];

/// Number of built-in voices in `PATCHES`.
const PATCH_COUNT: usize = 8;

/// Semitone ratios 2^(s/12) in Q16, used to turn a MIDI note into an OPL2
/// F-number without floating point.
const SEMITONE_Q16: [u32; 12] = [
    65536, 69433, 73562, 77936, 82570, 87480, 92682, 98193, 104032, 110218, 116772, 123716,
];

/// Parameters of one operator, in the order the register groups expect.
#[derive(Copy, Clone)]
struct OperatorParams {
    am_vib_egt_ksr_mult: u8,
    ksl_tl: u8,
    ar_dr: u8,
    sl_rr: u8,
    waveform: u8,
}

/// A complete two-operator voice.
#[derive(Copy, Clone)]
struct Patch {
    modulator: OperatorParams,
    carrier: OperatorParams,
    feedback: u8,
    additive: bool,
}

/// Small built-in voice bank. These are deliberately simple OPL2
/// instruments (register values, not a hardware limit): patch 0 is also the
/// default loaded on every channel at probe time.
static PATCHES: [Patch; PATCH_COUNT] = [
    // 0: piano - bright attack, medium decay.
    Patch {
        modulator: OperatorParams {
            am_vib_egt_ksr_mult: 0x21,
            ksl_tl: 0x10,
            ar_dr: 0xF6,
            sl_rr: 0x47,
            waveform: 0,
        },
        carrier: OperatorParams {
            am_vib_egt_ksr_mult: 0x21,
            ksl_tl: 0x00,
            ar_dr: 0xF3,
            sl_rr: 0x02,
            waveform: 0,
        },
        feedback: 5,
        additive: false,
    },
    // 1: bass - short, punchy envelope.
    Patch {
        modulator: OperatorParams {
            am_vib_egt_ksr_mult: 0x21,
            ksl_tl: 0x08,
            ar_dr: 0xF4,
            sl_rr: 0x66,
            waveform: 0,
        },
        carrier: OperatorParams {
            am_vib_egt_ksr_mult: 0x21,
            ksl_tl: 0x00,
            ar_dr: 0xF4,
            sl_rr: 0x46,
            waveform: 0,
        },
        feedback: 3,
        additive: false,
    },
    // 2: flute - soft, sustained sine.
    Patch {
        modulator: OperatorParams {
            am_vib_egt_ksr_mult: 0x21,
            ksl_tl: 0x20,
            ar_dr: 0x93,
            sl_rr: 0x33,
            waveform: 0,
        },
        carrier: OperatorParams {
            am_vib_egt_ksr_mult: 0x21,
            ksl_tl: 0x00,
            ar_dr: 0xA4,
            sl_rr: 0x22,
            waveform: 0,
        },
        feedback: 0,
        additive: false,
    },
    // 3: organ - additive, both operators audible.
    Patch {
        modulator: OperatorParams {
            am_vib_egt_ksr_mult: 0x21,
            ksl_tl: 0x00,
            ar_dr: 0xF0,
            sl_rr: 0x00,
            waveform: 0,
        },
        carrier: OperatorParams {
            am_vib_egt_ksr_mult: 0x21,
            ksl_tl: 0x00,
            ar_dr: 0xF0,
            sl_rr: 0x00,
            waveform: 0,
        },
        feedback: 0,
        additive: true,
    },
    // 4: strings - slow attack, long release.
    Patch {
        modulator: OperatorParams {
            am_vib_egt_ksr_mult: 0x23,
            ksl_tl: 0x18,
            ar_dr: 0xA4,
            sl_rr: 0x25,
            waveform: 0,
        },
        carrier: OperatorParams {
            am_vib_egt_ksr_mult: 0x21,
            ksl_tl: 0x00,
            ar_dr: 0xA2,
            sl_rr: 0x14,
            waveform: 0,
        },
        feedback: 2,
        additive: false,
    },
    // 5: brass - medium attack with feedback.
    Patch {
        modulator: OperatorParams {
            am_vib_egt_ksr_mult: 0x21,
            ksl_tl: 0x10,
            ar_dr: 0xB2,
            sl_rr: 0x33,
            waveform: 0,
        },
        carrier: OperatorParams {
            am_vib_egt_ksr_mult: 0x21,
            ksl_tl: 0x00,
            ar_dr: 0xB1,
            sl_rr: 0x22,
            waveform: 0,
        },
        feedback: 4,
        additive: false,
    },
    // 6: bell - heavy FM using the half-sine waveform.
    Patch {
        modulator: OperatorParams {
            am_vib_egt_ksr_mult: 0x31,
            ksl_tl: 0x00,
            ar_dr: 0xF8,
            sl_rr: 0x77,
            waveform: 1,
        },
        carrier: OperatorParams {
            am_vib_egt_ksr_mult: 0x21,
            ksl_tl: 0x00,
            ar_dr: 0xF8,
            sl_rr: 0x77,
            waveform: 1,
        },
        feedback: 6,
        additive: false,
    },
    // 7: lead - bright sustained FM with the absolute-sine waveform.
    Patch {
        modulator: OperatorParams {
            am_vib_egt_ksr_mult: 0x21,
            ksl_tl: 0x04,
            ar_dr: 0xF3,
            sl_rr: 0x44,
            waveform: 2,
        },
        carrier: OperatorParams {
            am_vib_egt_ksr_mult: 0x21,
            ksl_tl: 0x00,
            ar_dr: 0xF2,
            sl_rr: 0x32,
            waveform: 2,
        },
        feedback: 5,
        additive: false,
    },
];

#[derive(Copy, Clone)]
struct ChannelState {
    fnum: u16,
    block: u8,
    key_on: bool,
    patch: u8,
    velocity_atten: u8,
}

impl ChannelState {
    const fn new() -> Self {
        Self {
            fnum: 0,
            block: 0,
            key_on: false,
            patch: 0,
            velocity_atten: 0,
        }
    }
}

struct AdlibState {
    ready: bool,
    volume: u8,
    channels: [ChannelState; CHANNELS],
}

impl AdlibState {
    const fn new() -> Self {
        Self {
            ready: false,
            volume: 255,
            channels: [ChannelState::new(); CHANNELS],
        }
    }
}

static ADLIB: Spinlock<AdlibState> = Spinlock::new(AdlibState::new());

/// Guards the one-time "not a PCM sink" log from `submit_pcm`.
static PCM_WARNED: AtomicBool = AtomicBool::new(false);

// ---- Low-level OPL2 interface ----

/// Wait until the status register's IRQ and timer-1 flags are clear.
///
/// The Adlib interface is slow compared to the CPU, so each access is
/// preceded by this handshake. The loop is bounded: a dead chip must not
/// hang the kernel.
fn wait_status() {
    let mut spins = 100_000u32;
    while spins > 0 {
        let status = unsafe { inb(OPL_ADDRESS) };
        if status & 0xC0 == 0 {
            return;
        }
        spins -= 1;
        core::hint::spin_loop();
    }
}

/// Delay by reading the status port: the Programming Guide specifies six
/// reads after an index write and thirty-six after a data write.
fn delay_reads(count: u32) {
    for _ in 0..count {
        let _ = unsafe { inb(OPL_ADDRESS) };
    }
}

fn write_register(reg: u8, value: u8, wait: bool) {
    if wait {
        wait_status();
    }
    unsafe { outb(OPL_ADDRESS, reg) };
    delay_reads(6);
    unsafe { outb(OPL_DATA, value) };
    delay_reads(36);
}

/// Timed register write used everywhere except while clearing timer flags.
fn opl_write(reg: u8, value: u8) {
    write_register(reg, value, true);
}

/// Register write without the status handshake, for the timer reset
/// sequence where the flags we are clearing are the ones the handshake
/// would wait on.
fn opl_write_raw(reg: u8, value: u8) {
    write_register(reg, value, false);
}

/// Documented Adlib presence test: mask both timers, clear the IRQ flags,
/// verify a clean status, let timer 1 overflow and verify that its flag
/// appears. The chip is always left with its timers stopped.
fn detect_chip() -> bool {
    opl_write_raw(REG_TIMER_CONTROL, 0x60); // mask T1 and T2
    opl_write_raw(REG_TIMER_CONTROL, 0x80); // reset IRQ/timer flags
    if unsafe { inb(OPL_ADDRESS) } & 0xE0 != 0 {
        return false;
    }

    opl_write_raw(REG_TIMER1, 0xFF);
    opl_write_raw(REG_TIMER_CONTROL, 0x21); // unmask and start timer 1

    let mut spins = 100_000u32;
    let mut overflowed = false;
    while spins > 0 {
        if unsafe { inb(OPL_ADDRESS) } & 0xE0 == 0xC0 {
            overflowed = true;
            break;
        }
        spins -= 1;
        core::hint::spin_loop();
    }

    opl_write_raw(REG_TIMER_CONTROL, 0x60);
    opl_write_raw(REG_TIMER_CONTROL, 0x80);
    overflowed
}

/// Put the chip into a known silent state and enable waveform selection.
fn init_chip() {
    for channel in 0..CHANNELS {
        opl_write(REG_KEYON_BLOCK_FNUM_HI + channel as u8, 0x00);
    }
    // Quick-and-dirty reset from the Programming Guide: zero every write
    // register, then re-enable the features we use.
    let mut reg = 0x01u8;
    while reg <= 0xF5 {
        opl_write(reg, 0x00);
        reg += 1;
    }
    opl_write(REG_WAVEFORM_ENABLE, 0x20); // waveform select enable
    opl_write(REG_RHYTHM, 0x00); // melodic mode, default AM/VIB depth
}

fn operator_offset(channel: usize) -> u8 {
    match OPERATOR_OFFSET.get(channel) {
        Some(&offset) => offset,
        None => 0,
    }
}

fn write_operator(offset: u8, params: &OperatorParams) {
    opl_write(REG_AM_VIB_EGT_KSR_MULT + offset, params.am_vib_egt_ksr_mult);
    opl_write(REG_KSL_TL + offset, params.ksl_tl);
    opl_write(REG_AR_DR + offset, params.ar_dr);
    opl_write(REG_SL_RR + offset, params.sl_rr);
    opl_write(REG_WAVEFORM + offset, params.waveform);
}

fn write_patch(channel: u8, patch: &Patch) {
    let offset = operator_offset(channel as usize);
    write_operator(offset, &patch.modulator);
    write_operator(offset + 3, &patch.carrier);
    let connection = ((patch.feedback & 0x07) << 1) | if patch.additive { 1 } else { 0 };
    opl_write(REG_FEEDBACK_CONNECTION + channel, connection);
}

fn write_frequency(channel: u8, fnum: u16, block: u8, key_on: bool) {
    opl_write(REG_FNUM_LOW + channel, (fnum & 0xFF) as u8);
    let mut high = ((block & 0x07) << 2) | (((fnum >> 8) as u8) & 0x03);
    if key_on {
        high |= KEY_ON;
    }
    opl_write(REG_KEYON_BLOCK_FNUM_HI + channel, high);
}

// ---- Pitch and level conversion ----

/// Convert a MIDI note (A4 = 69 = 440 Hz) into an OPL2 (F-number, block)
/// pair. `F-Num = frequency * 2^(20 - block) / 49716`, and the block is
/// chosen as large as possible so the 10-bit F-number keeps its resolution.
fn note_to_fnum_block(note: u8) -> (u16, u8) {
    let delta = note as i32 - 69;
    let octave = delta.div_euclid(12);
    let semitone = delta.rem_euclid(12) as usize;

    // F-number of A4 at block 0, kept in Q16.
    let a4_q16 = ((440u64 << 20) / OPL_SAMPLE_RATE as u64) << 16;
    let ratio = match SEMITONE_Q16.get(semitone) {
        Some(&value) => value as u64,
        None => 65536,
    };
    let mut f_q16 = (a4_q16 * ratio) >> 16;

    if octave >= 0 {
        f_q16 = match f_q16.checked_shl(octave as u32) {
            Some(value) => value,
            None => u64::MAX,
        };
    } else {
        f_q16 >>= (-octave) as u32;
    }

    let mut block = 0u8;
    while block < 7 && (f_q16 >> block as u32) >= (1024u64 << 16) {
        block += 1;
    }
    let rounded = ((f_q16 >> block as u32).saturating_add(0x8000)) >> 16;
    let fnum = if rounded > 1023 { 1023 } else { rounded };
    (fnum as u16, block)
}

/// Map 0..=255 user volume onto the OPL2 total-level attenuation field
/// (6 bits, 0 = loudest, 63 = quietest).
fn volume_attenuation(volume: u8) -> u8 {
    (((255 - volume as u32) * 63) / 255) as u8
}

/// Map note velocity onto extra carrier attenuation; 127 is full level.
fn velocity_attenuation(velocity: u8) -> u8 {
    (((127 - velocity.min(127)) as u32 * 32) / 127) as u8
}

fn write_level(offset: u8, ksl_tl: u8, extra_atten: u8) {
    let ksl = ksl_tl & 0xC0;
    let tl = (ksl_tl & 0x3F).saturating_add(extra_atten).min(63);
    opl_write(REG_KSL_TL + offset, ksl | tl);
}

/// The OPL2 has no global volume register: master volume and velocity are
/// applied as attenuation on the carrier (and on the modulator too for
/// additive voices, where both operators are audible).
fn apply_channel_level(state: &AdlibState, channel: usize) {
    let channel_state = match state.channels.get(channel) {
        Some(value) => value,
        None => return,
    };
    let patch = match PATCHES.get(channel_state.patch as usize) {
        Some(value) => value,
        None => return,
    };
    let offset = operator_offset(channel);
    let extra = volume_attenuation(state.volume)
        .saturating_add(channel_state.velocity_atten)
        .min(63);
    write_level(offset + 3, patch.carrier.ksl_tl, extra);
    if patch.additive {
        write_level(offset, patch.modulator.ksl_tl, extra);
    }
}

// ---- Public synthesis API ----

/// Start a note on one of the nine FM channels (0..=8).
///
/// `velocity` 0 is treated as a note-off. The channel is re-keyed so a
/// repeated note restarts its envelope from the attack phase.
pub fn note_on(channel: u8, note: u8, velocity: u8) {
    if channel as usize >= CHANNELS {
        return;
    }
    if velocity == 0 {
        note_off(channel);
        return;
    }
    let (fnum, block) = note_to_fnum_block(note);

    let mut state = ADLIB.lock();
    if !state.ready {
        return;
    }
    let index = channel as usize;

    // Key off first so the envelope restarts cleanly.
    write_frequency(
        channel,
        state.channels[index].fnum,
        state.channels[index].block,
        false,
    );
    state.channels[index].fnum = fnum;
    state.channels[index].block = block;
    state.channels[index].velocity_atten = velocity_attenuation(velocity);

    apply_channel_level(&state, index);
    write_frequency(channel, fnum, block, true);
    state.channels[index].key_on = true;
}

/// Release a note; the programmed release rate takes over from here.
pub fn note_off(channel: u8) {
    if channel as usize >= CHANNELS {
        return;
    }
    let mut state = ADLIB.lock();
    if !state.ready {
        return;
    }
    let index = channel as usize;
    write_frequency(
        channel,
        state.channels[index].fnum,
        state.channels[index].block,
        false,
    );
    state.channels[index].key_on = false;
}

/// Select one of the built-in voices (`PATCHES`) on a channel.
pub fn program(channel: u8, patch: u8) {
    if channel as usize >= CHANNELS {
        return;
    }
    if PATCHES.get(patch as usize).is_none() {
        return;
    }

    let mut state = ADLIB.lock();
    let index = channel as usize;
    state.channels[index].patch = patch;
    if !state.ready {
        return;
    }
    if let Some(selected) = PATCHES.get(patch as usize) {
        write_patch(channel, selected);
    }
    apply_channel_level(&state, index);
}

/// Set the master volume (0..=255) by scaling the carrier output levels.
pub fn set_master_volume(volume: u8) {
    let mut state = ADLIB.lock();
    state.volume = volume;
    if !state.ready {
        return;
    }
    for channel in 0..CHANNELS {
        apply_channel_level(&state, channel);
    }
}

// ---- AudioBackend entry points ----

fn adlib_probe() -> bool {
    let mut state = ADLIB.lock();
    if state.ready {
        return true;
    }
    if !detect_chip() {
        return false;
    }
    init_chip();

    state.volume = 255;
    for index in 0..CHANNELS {
        state.channels[index] = ChannelState::new();
        let channel = index as u8;
        if let Some(default_patch) = PATCHES.first() {
            write_patch(channel, default_patch);
        }
        write_frequency(channel, 0, 0, false);
        apply_channel_level(&state, index);
    }
    state.ready = true;
    drop(state);

    purple_detect::register(
        purple_detect::DeviceCategory::Audio,
        "Adlib OPL2",
        "Yamaha",
        "YM3812 FM Synthesizer",
        "ISA",
        OPL_ADDRESS as u64,
        0,
        purple_detect::DeviceState::Active,
    );

    serial::print("Audio: Adlib OPL2 (YM3812) FM synthesizer online at I/O 0x");
    serial::print_hex(OPL_ADDRESS as u64);
    serial::println(" (9 channels, 2 operators)");
    true
}

/// The OPL2 renders FM voices, not sample streams, so there is nothing to
/// accept here. Log once and report that no bytes were consumed.
fn adlib_submit_pcm(_data: &[u8]) -> usize {
    if !PCM_WARNED.swap(true, Ordering::Relaxed) {
        serial::println(
            "Audio: Adlib OPL2 is an FM synthesizer, not a PCM sink; submit_pcm ignored",
        );
    }
    0
}

fn adlib_start() {
    // The synthesizer runs continuously; there is no engine to kick.
}

fn adlib_stop() {
    let mut state = ADLIB.lock();
    if !state.ready {
        return;
    }
    for index in 0..CHANNELS {
        let channel = index as u8;
        let fnum = state.channels[index].fnum;
        let block = state.channels[index].block;
        write_frequency(channel, fnum, block, false);
        state.channels[index].key_on = false;
    }
}

fn adlib_set_volume(volume: u8) {
    set_master_volume(volume);
}

fn adlib_get_volume() -> u8 {
    ADLIB.lock().volume
}

fn adlib_available() -> bool {
    ADLIB.lock().ready
}

fn adlib_streaming() -> bool {
    let state = ADLIB.lock();
    state.ready && state.channels.iter().any(|channel| channel.key_on)
}

fn adlib_position() -> u32 {
    // FM synthesis has no byte-stream play position.
    0
}

/// Backend descriptor consumed by the audio facade in `audio.rs`.
pub static BACKEND: AudioBackend = AudioBackend {
    name: "Adlib OPL2",
    probe: adlib_probe,
    submit_pcm: adlib_submit_pcm,
    start: adlib_start,
    stop: adlib_stop,
    set_volume: adlib_set_volume,
    get_volume: adlib_get_volume,
    is_available: adlib_available,
    is_streaming: adlib_streaming,
    position: adlib_position,
};
