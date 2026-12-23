//! Gravis Ultrasound (GF1) PCM sink as an APDRV ABI v3 driver module.
//!
//! Port of the compiled-in backend in `src/drivers/audio_gus.rs`. The GF1 is
//! an ISA wavetable synthesizer: up to 32 voices mix 8-bit samples from
//! on-board DRAM. Playing host PCM therefore takes two steps: upload the
//! samples into DRAM (the GF1's DMA engine moves them from host memory
//! through an 8237 channel) and then run one voice per output channel over
//! the uploaded block. `submit_pcm` accepts interleaved 16-bit stereo, keeps
//! it in a host ring and feeds two GF1 voices in lockstep: voice 0 hard left
//! and voice 1 hard right, each playing the signed 8-bit high byte of its
//! channel.
//!
//! I/O map (base 0x220 by default): the 0x22X window carries the mixer
//! control, IRQ status and the IRQ/DMA configuration latch; the 0x32X
//! window carries the GF1 register file (0x322 voice select, 0x323 register
//! select, 0x324 16-bit data, 0x325 8-bit data) and the DRAM data port
//! (0x327). DMA channel 3 uploads to DRAM.
//!
//! Module-specific deviations from the kernel backend, forced by the APDRV
//! import surface:
//! - No PIC access: the card's IRQ routing is left disabled (latch code 0)
//!   instead of routing IRQ 5 and masking it. Voice and DMA completion are
//!   polled exactly as before, so playback does not depend on the IRQ line.
//! - No PurpleDetect registration (not an APDRV import); the module logs to
//!   the serial console through `log_str` instead.
//! - All state lives under a local spinlock (the SDK has no kernel lock);
//!   every hardware wait stays bounded.
//!
//! Register semantics were checked against QEMU's `hw/audio/gus.c`,
//! `gusemu_hal.c` and `gusemu_mixer.c`, and the Linux `snd-gus` driver
//! (`gus_io.c`, `gus_pcm.c`, `gus_dma.c`, `gus_reset.c`, `gus_volume.c`).

#![no_std]
#![no_main]

use aegis_driver_sdk::*;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

// ---- Driver ABI imports (allowlisted by scripts/build_driver_apdrv.py) ----

extern "C" {
    fn port_read_u8(port: u16) -> u8;
    fn port_read_u16(port: u16) -> u16;
    fn port_write_u8(port: u16, value: u8);
    fn port_write_u16(port: u16, value: u16);
}

#[inline(always)]
unsafe fn inb(port: u16) -> u8 {
    port_read_u8(port)
}

#[inline(always)]
unsafe fn inw(port: u16) -> u16 {
    port_read_u16(port)
}

#[inline(always)]
unsafe fn outb(port: u16, value: u8) {
    port_write_u8(port, value)
}

#[inline(always)]
unsafe fn outw(port: u16, value: u16) {
    port_write_u16(port, value)
}

// ---- Card configuration ----
/// Base addresses the card can be jumpered to, most common first.
const GUS_BASES: [u16; 4] = [0x220, 0x240, 0x210, 0x230];
/// 8-bit DMA channel used for the DRAM upload.
const GUS_DMA: u8 = 3;

// ---- Port offsets from the card base ----
const MIXER_CTRL: u16 = 0x00;
const IRQ_STATUS: u16 = 0x06;
const IRQ_DMA_CTRL: u16 = 0x0B;
const REG_CTRLS: u16 = 0x0F;
const GF1_PAGE: u16 = 0x102;
const GF1_REGSEL: u16 = 0x103;
const GF1_DATA16: u16 = 0x104;
const GF1_DATA8: u16 = 0x105;
const DRAM_PORT: u16 = 0x107;

// ---- GF1 register numbers ----
// Voice registers (16 registers per voice, addressed after selecting a voice).
const V_REG_CTRL: u8 = 0x00;
const V_REG_FREQ: u8 = 0x01;
const V_REG_START: u8 = 0x02;
const V_REG_END: u8 = 0x04;
const V_REG_VOL_RATE: u8 = 0x06;
const V_REG_VOL_START: u8 = 0x07;
const V_REG_VOL_END: u8 = 0x08;
const V_REG_VOLUME: u8 = 0x09;
const V_REG_CURRENT: u8 = 0x0A;
const V_REG_PAN: u8 = 0x0C;
const V_REG_VOL_CTRL: u8 = 0x0D;
// Global registers.
const G_REG_ACTIVE_VOICES: u8 = 0x0E;
const G_REG_VOICE_IRQ: u8 = 0x0F;
const G_REG_DMA_CTRL: u8 = 0x41;
const G_REG_DMA_ADDR: u8 = 0x42;
const G_REG_DRAM_IO_LOW: u8 = 0x43;
const G_REG_DRAM_IO_HIGH: u8 = 0x44;
const G_REG_RESET: u8 = 0x4C;

// ---- GF1 reset register (0x4c) bits ----
const RESET_RELEASE: u8 = 0x01;
const RESET_DAC: u8 = 0x02;
const RESET_IRQ: u8 = 0x04;

// ---- Voice address control (8-bit view) ----
/// Start the voice (also enables its wave IRQ).
const VOICE_CTRL_START: u8 = 0x20;
/// Set by the GF1 once the voice reached its end address.
const VOICE_CTRL_STOPPED: u8 = 0x01;
/// Written to the volume control register to park the volume ramp.
const VOICE_RAMP_STOP: u8 = 0x03;

// ---- GF1 DRAM DMA control register (0x41) ----
const DMA_CTRL_ENABLE: u8 = 0x01;

// ---- 8237 (8-bit controller) registers, channel 3 ----
const DMA_MASK: u16 = 0x0A;
const DMA_MODE: u16 = 0x0B;
const DMA_CLEAR_FF: u16 = 0x0C;
const DMA_ADDR: u16 = 0x06;
const DMA_COUNT: u16 = 0x07;
const DMA_PAGE: u16 = 0x82;
/// Single transfer, memory -> I/O, address increment, no auto-init, channel 3.
const DMA_MODE_SINGLE_WRITE: u8 = 0x48 | GUS_DMA;

// ---- Buffer geometry ----
/// Host ring holding interleaved 16-bit stereo source frames.
const RING_BYTES: usize = 128 * 1024;
/// Mono 8-bit frames uploaded per voice and slot.
const SLOT_BYTES: usize = 16 * 1024;
/// Staging area: one slot for the left voice, one for the right voice.
const STAGING_BYTES: usize = 2 * SLOT_BYTES;
/// Alignment that keeps each staging half inside one 64 KiB DMA page.
const STAGING_ALIGN: usize = 64 * 1024;
/// The 8237 can only reach the first 16 MiB of physical memory.
const ISA_ADDRESS_LIMIT: u64 = 0x0100_0000;
/// Smallest useful block, in stereo frames. Blocks are multiples of 16 so
/// the GF1 DMA address counter never carries a fractional remainder into the
/// next upload.
const MIN_FRAMES: usize = 16;

// ---- Voices and DRAM layout ----
const VOICE_LEFT: u8 = 0;
const VOICE_RIGHT: u8 = 1;
const PAN_LEFT: u8 = 0;
const PAN_RIGHT: u8 = 15;
/// Two alternating slots per voice so the next block can be uploaded while
/// the current one plays.
const LEFT_SLOT: [u32; 2] = [0x00000, 0x04000];
const RIGHT_SLOT: [u32; 2] = [0x08000, 0x0C000];

/// Playback rate of the source PCM.
const SAMPLE_RATE: u32 = 44_100;
/// GF1 mixing rate with 32 active voices (Linux `voices_tbl[32 - 14]`).
const MIX_RATE: u32 = 19_293;

// ---- State and locking ----

struct GusState {
    base: u16,
    /// Host ring of interleaved 16-bit stereo frames.
    ring: *mut u8,
    /// Host staging area for the deinterleaved 8-bit mono data.
    staging: *mut u8,
    /// Original staging allocation (the aligned pointer lives inside it).
    staging_raw: *mut u8,
    staging_total: usize,
    staging_phys: u64,
    /// Oldest byte still queued.
    head: usize,
    /// Producer position.
    tail: usize,
    /// Queued source bytes, including armed and prepared blocks.
    used: usize,
    /// Block currently playing.
    armed: bool,
    armed_frames: usize,
    armed_start: u32,
    /// Next block already uploaded into the spare slot.
    prepared: bool,
    prepared_frames: usize,
    prepared_slot: usize,
    /// Alternates the DRAM slot used by each upload.
    slot_toggle: bool,
    /// Source bytes retired since the last stop.
    played: u32,
    volume: u8,
    ready: bool,
}

impl GusState {
    const fn new() -> Self {
        Self {
            base: 0,
            ring: core::ptr::null_mut(),
            staging: core::ptr::null_mut(),
            staging_raw: core::ptr::null_mut(),
            staging_total: 0,
            staging_phys: 0,
            head: 0,
            tail: 0,
            used: 0,
            armed: false,
            armed_frames: 0,
            armed_start: 0,
            prepared: false,
            prepared_frames: 0,
            prepared_slot: 0,
            slot_toggle: false,
            played: 0,
            volume: 255,
            ready: false,
        }
    }
}

static mut STATE: GusState = GusState::new();

fn state_ptr() -> *mut GusState {
    &raw mut STATE
}

/// Serializes every hardware/state access: the ring, the 8237 programming and
/// the GF1 register file are all single-instance shared state.
static LOCK: AtomicBool = AtomicBool::new(false);

struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        LOCK.store(false, Ordering::Release);
    }
}

fn lock() -> Guard {
    while LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    Guard
}

/// Run `f` on the driver state with the driver lock held.
fn with_state<R>(f: impl FnOnce(&mut GusState) -> R) -> R {
    let _guard = lock();
    // SAFETY: `STATE` is only reachable through this helper, which holds the
    // lock for the whole duration of the borrow.
    f(unsafe { &mut *state_ptr() })
}

fn delay_us(us: u32) {
    // Port 0x80 I/O cycles are the historical x86 delay primitive.
    for _ in 0..us {
        unsafe { io_wait() }
    }
}

#[inline(always)]
unsafe fn io_wait() {
    let _ = port_read_u8(0x80);
}

/// The GF1 register file needs a few I/O cycles between the register select
/// write and the data access.
fn reg_delay() {
    for _ in 0..6 {
        unsafe { io_wait() }
    }
}

fn gf1_write8(base: u16, reg: u8, value: u8) {
    unsafe {
        outb(base + GF1_REGSEL, reg);
        reg_delay();
        outb(base + GF1_DATA8, value);
        reg_delay();
    }
}

fn gf1_read8(base: u16, reg: u8) -> u8 {
    unsafe {
        outb(base + GF1_REGSEL, reg | 0x80);
        reg_delay();
        inb(base + GF1_DATA8)
    }
}

fn gf1_write16(base: u16, reg: u8, value: u16) {
    unsafe {
        outb(base + GF1_REGSEL, reg);
        reg_delay();
        outw(base + GF1_DATA16, value);
        reg_delay();
    }
}

fn gf1_read16(base: u16, reg: u8) -> u16 {
    unsafe {
        outb(base + GF1_REGSEL, reg | 0x80);
        reg_delay();
        inw(base + GF1_DATA16)
    }
}

fn select_voice(base: u16, voice: u8) {
    unsafe { outb(base + GF1_PAGE, voice & 0x1F) }
}

/// Write a 20-bit DRAM byte address into a voice address register pair.
///
/// The GF1 stores the address as a 32-bit value in 23.9 fixed point split
/// over two 16-bit registers: high = addr >> 7, low = addr << 9.
fn write_voice_addr(base: u16, reg: u8, addr: u32) {
    let addr = addr & 0x000F_FFFF;
    gf1_write16(base, reg, (addr >> 7) as u16);
    gf1_write16(base, reg + 1, (addr << 9) as u16);
}

fn read_voice_addr(base: u16, reg: u8) -> u32 {
    let high = gf1_read16(base, reg) as u32;
    let low = gf1_read16(base, reg + 1) as u32;
    ((high << 7) | (low >> 9)) & 0x000F_FFFF
}

fn dram_select(base: u16, addr: u32) {
    gf1_write16(base, G_REG_DRAM_IO_LOW, (addr & 0xFFFF) as u16);
    gf1_write8(base, G_REG_DRAM_IO_HIGH, ((addr >> 16) & 0x0F) as u8);
}

fn dram_poke(base: u16, addr: u32, value: u8) {
    dram_select(base, addr);
    unsafe { outb(base + DRAM_PORT, value) };
}

fn dram_peek(base: u16, addr: u32) -> u8 {
    dram_select(base, addr);
    unsafe { inb(base + DRAM_PORT) }
}

/// Convert a linear 16-bit volume into the GF1 exponent/mantissa form
/// (exponent in the high byte, mantissa in the low byte).
fn volume_raw(vol: u32) -> u16 {
    let vol = vol.min(0xFFFF);
    let mut tmp = vol;
    let mut exp: u32 = 7;
    if tmp < 128 {
        while exp > 0 && tmp < (1 << exp) {
            exp -= 1;
        }
    } else {
        while tmp > 255 {
            tmp >>= 1;
            exp += 1;
        }
    }
    let mut mant = vol.wrapping_sub(1 << exp);
    if mant > 0 {
        if exp > 8 {
            mant >>= exp - 8;
        } else if exp < 8 {
            mant = mant.wrapping_shl(8 - exp);
        }
        mant &= 0xFF;
    }
    (((exp as u16) << 8) | mant as u16) & 0x0FFF
}

/// 16-bit GF1 volume register value for a 0..=255 user volume.
fn voice_volume(volume: u8) -> u16 {
    let linear = (volume as u32 * 0xFFFF) / 255;
    volume_raw(linear) << 4
}

/// GF1 phase increment for `rate` Hz at the 32-voice mixing rate. The
/// register has 10 fractional bits, so 1024 means one sample per output
/// sample at 44.1 kHz with a 44.1 kHz mixing rate.
fn frequency_reg(rate: u32) -> u16 {
    let mut freq = rate.saturating_mul(2);
    if freq < 50 {
        freq = 50;
    }
    freq &= 0x07FF_FFFF;
    let reg = (((freq as u64) << 9) + (MIX_RATE as u64 / 2)) / MIX_RATE as u64;
    reg.min(u16::MAX as u64) as u16
}

// ---- 8237 DMA helpers ----

/// Program the 8237 for a single-cycle transfer of `len` bytes from `phys`.
/// The channel stays masked until the GF1 is ready to request it.
fn dma_program(phys: u64, len: usize) {
    unsafe {
        outb(DMA_MASK, GUS_DMA | 4);
        outb(DMA_CLEAR_FF, 0);
        outb(DMA_MODE, DMA_MODE_SINGLE_WRITE);
        outb(DMA_PAGE, ((phys >> 16) & 0xFF) as u8);
        let addr = phys as u16;
        outb(DMA_ADDR, addr as u8);
        outb(DMA_ADDR, (addr >> 8) as u8);
        let count = (len - 1) as u16;
        outb(DMA_COUNT, count as u8);
        outb(DMA_COUNT, (count >> 8) as u8);
    }
}

/// Move `len` bytes from host physical address `phys` into GF1 DRAM at
/// `dram` through the GF1 DMA engine. The wait for the terminal count is
/// bounded; returns false when the transfer did not complete.
fn upload(base: u16, dram: u32, phys: u64, len: usize) -> bool {
    if len == 0 || len > SLOT_BYTES || (phys & 0xFFFF) as usize + len > 0x1_0000 {
        return false;
    }
    dma_program(phys, len);
    // Destination address is in 16-byte units for the 8-bit DMA path.
    gf1_write16(base, G_REG_DMA_ADDR, ((dram & 0xFFFF0) >> 4) as u16);
    unsafe { outb(DMA_MASK, GUS_DMA) }; // unmask before the GF1 requests
    gf1_write8(base, G_REG_DMA_CTRL, DMA_CTRL_ENABLE);

    let mut spins = 100_000u32;
    while spins > 0 {
        if gf1_read8(base, G_REG_DMA_CTRL) & DMA_CTRL_ENABLE == 0 {
            break;
        }
        spins -= 1;
        core::hint::spin_loop();
    }
    let done = spins > 0;
    gf1_write8(base, G_REG_DMA_CTRL, 0);
    unsafe { outb(DMA_MASK, GUS_DMA | 4) };
    // Clear the terminal-count IRQ latch.
    let _ = gf1_read8(base, G_REG_DMA_CTRL);
    done
}

// ---- Voice helpers ----

fn arm_voice(base: u16, voice: u8, dram: u32, frames: usize, pan: u8, volume: u16) {
    select_voice(base, voice);
    write_voice_addr(base, V_REG_START, dram);
    write_voice_addr(base, V_REG_END, dram + frames.saturating_sub(1) as u32);
    write_voice_addr(base, V_REG_CURRENT, dram);
    gf1_write16(base, V_REG_FREQ, frequency_reg(SAMPLE_RATE));
    gf1_write8(base, V_REG_PAN, pan & 0x0F);
    // Set the output volume and park the ramp so it holds the value.
    gf1_write16(base, V_REG_VOLUME, volume);
    gf1_write8(base, V_REG_VOL_RATE, 0);
    gf1_write8(base, V_REG_VOL_START, 0);
    gf1_write8(base, V_REG_VOL_END, 0);
    gf1_write8(base, V_REG_VOL_CTRL, VOICE_RAMP_STOP);
    // Last: clear the stop bits and start the voice.
    gf1_write8(base, V_REG_CTRL, VOICE_CTRL_START);
}

fn stop_voice(base: u16, voice: u8) {
    select_voice(base, voice);
    // Same sequence as Linux's snd_gf1_ctrl_stop: keep the stop bits, drop
    // the start and IRQ enable bits.
    let ctrl = gf1_read8(base, V_REG_CTRL);
    gf1_write8(base, V_REG_CTRL, (ctrl | 0x03) & !(0x80 | VOICE_CTRL_START));
    let ramp = gf1_read8(base, V_REG_VOL_CTRL);
    gf1_write8(base, V_REG_VOL_CTRL, (ramp | 0x03) & !(0x80 | 0x20));
}

/// Pop the pending wave IRQs and clear the card's IRQ latch. The line is not
/// routed by this module, but an unacknowledged level IRQ must not stay
/// asserted.
fn ack_voice_irq(base: u16) {
    select_voice(base, VOICE_LEFT);
    let _ = gf1_read8(base, G_REG_VOICE_IRQ);
    let _ = gf1_read8(base, G_REG_VOICE_IRQ);
    unsafe {
        let _ = inb(base + IRQ_STATUS);
    }
}

/// Deinterleave `frames` stereo frames starting at ring offset `src` into
/// the staging area, keeping the signed 8-bit high byte of each sample.
fn stage_frames(state: &GusState, src: usize, frames: usize) {
    for i in 0..frames {
        let offset = (src + i * 4) % RING_BYTES;
        let left = unsafe { core::ptr::read_unaligned(state.ring.add(offset) as *const i16) };
        let right = unsafe { core::ptr::read_unaligned(state.ring.add(offset + 2) as *const i16) };
        unsafe {
            *state.staging.add(i) = (left >> 8) as u8;
            *state.staging.add(SLOT_BYTES + i) = (right >> 8) as u8;
        }
    }
}

/// Upload the next queued block into the spare DRAM slot.
fn prepare_block(state: &mut GusState) -> bool {
    if state.prepared {
        return false;
    }
    let ahead = if state.armed {
        state.armed_frames * 4
    } else {
        0
    };
    let avail = state.used.saturating_sub(ahead) / 4;
    let frames = avail.min(SLOT_BYTES) & !15;
    if frames < MIN_FRAMES {
        return false;
    }
    let src = (state.head + ahead) % RING_BYTES;
    stage_frames(state, src, frames);

    let slot = state.slot_toggle as usize;
    // SAFETY: `slot_toggle` is a bool, so `slot` is 0 or 1 and both slot
    // tables have two entries. (Plain indexing would emit a
    // panic_bounds_check reference the module cannot import.)
    let (left_dram, right_dram) = unsafe { (*LEFT_SLOT.get_unchecked(slot), *RIGHT_SLOT.get_unchecked(slot)) };
    if !upload(state.base, left_dram, state.staging_phys, frames) {
        return false;
    }
    if !upload(
        state.base,
        right_dram,
        state.staging_phys + SLOT_BYTES as u64,
        frames,
    ) {
        return false;
    }

    state.slot_toggle = !state.slot_toggle;
    state.prepared = true;
    state.prepared_frames = frames;
    state.prepared_slot = slot;
    true
}

/// Start the prepared block on both voices. Caller holds the lock.
fn start_prepared(state: &mut GusState) {
    if !state.prepared {
        return;
    }
    let frames = state.prepared_frames;
    let slot = state.prepared_slot;
    let volume = voice_volume(state.volume);
    // SAFETY: `prepared_slot` is only ever written as 0 or 1.
    let (left_dram, right_dram) = unsafe { (*LEFT_SLOT.get_unchecked(slot), *RIGHT_SLOT.get_unchecked(slot)) };
    arm_voice(state.base, VOICE_LEFT, left_dram, frames, PAN_LEFT, volume);
    arm_voice(state.base, VOICE_RIGHT, right_dram, frames, PAN_RIGHT, volume);
    state.armed = true;
    state.armed_frames = frames;
    state.armed_start = left_dram;
    state.prepared = false;
    state.prepared_frames = 0;
}

/// Retire the playing block once the voice stopped and promote the prepared
/// one. Caller holds the lock.
fn poll_voices(state: &mut GusState) {
    if !state.armed {
        return;
    }
    select_voice(state.base, VOICE_LEFT);
    if gf1_read8(state.base, V_REG_CTRL) & VOICE_CTRL_STOPPED == 0 {
        return;
    }
    ack_voice_irq(state.base);
    let bytes = state.armed_frames * 4;
    state.head = (state.head + bytes) % RING_BYTES;
    state.used = state.used.saturating_sub(bytes);
    state.played = state.played.saturating_add(bytes as u32);
    state.armed = false;
    state.armed_frames = 0;
    start_prepared(state);
}

/// Advance the block pipeline: retire finished blocks, upload the next one
/// and start it when the voices are idle.
fn service(state: &mut GusState) {
    poll_voices(state);
    if !state.prepared {
        prepare_block(state);
    }
    if !state.armed {
        start_prepared(state);
    }
}

// ---- Probe ----

fn dma_code(channel: u8) -> u8 {
    // Encoding used by the card's IRQ/DMA configuration latch.
    match channel {
        0 => 6,
        1 => 1,
        2 => 0,
        3 => 2,
        5 => 3,
        6 => 4,
        7 => 5,
        _ => 0,
    }
}

/// Route DMA in the card's configuration latch and enable line out.
///
/// The kernel backend also routes IRQ 5 and then masks it at the PIC because
/// nothing services it. A module cannot touch the PIC, so the IRQ code is
/// left at 0 (none) and completion stays polled.
fn init_mixer(base: u16) {
    let mix_ctrl: u8 = 0x01; // line out on, mic/line in off
    let dma_bits = 0x40 | dma_code(GUS_DMA);
    let irq_bits = 0x40; // IRQ code 0 = no IRQ
    unsafe {
        outb(base + REG_CTRLS, 5);
        outb(base + MIXER_CTRL, mix_ctrl);
        outb(base + IRQ_DMA_CTRL, 0);
        outb(base + REG_CTRLS, 0);
    }
    delay_us(100);
    // The latch needs both writes twice on real cards; harmless elsewhere.
    for _ in 0..2 {
        unsafe {
            outb(base + MIXER_CTRL, mix_ctrl);
            outb(base + IRQ_DMA_CTRL, dma_bits);
            outb(base + MIXER_CTRL, mix_ctrl | 0x40);
            outb(base + IRQ_DMA_CTRL, irq_bits);
        }
        delay_us(100);
    }
    unsafe {
        // Enable the configuration latches and select voice 0.
        outb(base + MIXER_CTRL, mix_ctrl | 0x08);
        outb(base + GF1_PAGE, 0);
    }
}

/// Reset the GF1 and confirm a card with usable DRAM sits at `base`.
fn gus_reset(base: u16) -> bool {
    gf1_write8(base, G_REG_RESET, 0x00);
    delay_us(200);
    gf1_write8(base, G_REG_RESET, RESET_RELEASE);
    delay_us(200);

    // The voice IRQ register must report the idle state.
    if gf1_read8(base, G_REG_VOICE_IRQ) & 0xC0 != 0xC0 {
        return false;
    }

    // On-board DRAM presence check: write a pattern and read it back.
    dram_poke(base, 0, 0xAA);
    dram_poke(base, 1, 0x55);
    dram_poke(base, 0xFFFF, 0x5A);
    if dram_peek(base, 0) != 0xAA || dram_peek(base, 1) != 0x55 || dram_peek(base, 0xFFFF) != 0x5A {
        return false;
    }

    gf1_write8(base, G_REG_RESET, RESET_RELEASE | RESET_DAC | RESET_IRQ);
    delay_us(200);
    // Older chip revisions need the release written twice.
    gf1_write8(base, G_REG_RESET, RESET_RELEASE | RESET_DAC | RESET_IRQ);
    delay_us(200);
    true
}

fn gus_probe() -> bool {
    if with_state(|s| s.ready) {
        return true;
    }

    let mut found = 0u16;
    for &candidate in GUS_BASES.iter() {
        if gus_reset(candidate) {
            found = candidate;
            break;
        }
    }
    if found == 0 {
        return false;
    }
    let base = found;

    init_mixer(base);
    // Clear stale DMA/timer/sample state and enable 32 voices: the GF1
    // mixing rate is then 19.293 kHz, which `frequency_reg` assumes.
    gf1_write8(base, G_REG_DMA_CTRL, 0);
    gf1_write8(base, 0x45, 0); // Sound Blaster control
    gf1_write8(base, 0x49, 0); // sample control
    gf1_write8(base, G_REG_ACTIVE_VOICES, 0xC0 | 31);
    delay_us(100);

    // Silence any voice left running by a previous OS session.
    for voice in 0..32u8 {
        stop_voice(base, voice);
    }

    let mut ring_phys = 0u64;
    let ring = dma_alloc(RING_BYTES as u64, &mut ring_phys);
    if ring.is_null() {
        log("GUS: ring allocation failed\n");
        return false;
    }

    // Reserve one extra window so the staging area can be aligned to a
    // 64 KiB DMA page boundary.
    let total = STAGING_BYTES + STAGING_ALIGN;
    let mut raw_phys = 0u64;
    let raw = dma_alloc(total as u64, &mut raw_phys);
    if raw.is_null() {
        dma_free(ring, RING_BYTES as u64);
        log("GUS: staging allocation failed\n");
        return false;
    }
    if raw_phys + total as u64 > ISA_ADDRESS_LIMIT {
        dma_free(raw, total as u64);
        dma_free(ring, RING_BYTES as u64);
        log("GUS: staging buffer above the 16 MiB ISA limit, skipped\n");
        return false;
    }
    let offset =
        (((raw_phys + STAGING_ALIGN as u64 - 1) & !(STAGING_ALIGN as u64 - 1)) - raw_phys) as usize;
    let staging = unsafe { raw.add(offset) };
    let staging_phys = raw_phys + offset as u64;

    with_state(|s| {
        s.base = base;
        s.ring = ring;
        s.staging_raw = raw;
        s.staging_total = total;
        s.staging = staging;
        s.staging_phys = staging_phys;
        s.head = 0;
        s.tail = 0;
        s.used = 0;
        s.armed = false;
        s.armed_frames = 0;
        s.armed_start = 0;
        s.prepared = false;
        s.prepared_frames = 0;
        s.prepared_slot = 0;
        s.slot_toggle = false;
        s.played = 0;
        s.volume = 255;
        s.ready = true;
    });

    log_u64("GUS: GF1 ready at I/O base ", base as u64);
    true
}

/// Stop both voices, drop queued audio and free every DMA allocation.
fn gus_release() -> i32 {
    with_state(|s| {
        if s.base != 0 {
            stop_voice(s.base, VOICE_LEFT);
            stop_voice(s.base, VOICE_RIGHT);
            ack_voice_irq(s.base);
        }
        if !s.ring.is_null() {
            dma_free(s.ring, RING_BYTES as u64);
            s.ring = core::ptr::null_mut();
        }
        if !s.staging_raw.is_null() {
            dma_free(s.staging_raw, s.staging_total as u64);
            s.staging_raw = core::ptr::null_mut();
        }
        s.staging = core::ptr::null_mut();
        s.staging_total = 0;
        s.staging_phys = 0;
        s.base = 0;
        s.head = 0;
        s.tail = 0;
        s.used = 0;
        s.armed = false;
        s.armed_frames = 0;
        s.armed_start = 0;
        s.prepared = false;
        s.prepared_frames = 0;
        s.ready = false;
        0
    })
}

// ---- PCM entry points ----

fn gus_submit_pcm(data: &[u8]) -> usize {
    with_state(|state| {
        if !state.ready {
            return 0;
        }
        service(state);

        // Only whole stereo frames are copied so the channel pairing never
        // shifts.
        let mut copied = 0usize;
        while copied + 4 <= data.len() && state.used + 4 <= RING_BYTES {
            let tail = state.tail;
            unsafe {
                core::ptr::copy_nonoverlapping(data.as_ptr().add(copied), state.ring.add(tail), 4);
            }
            state.tail = (tail + 4) % RING_BYTES;
            state.used += 4;
            copied += 4;
        }

        service(state);
        copied
    })
}

fn gus_start() {
    with_state(|state| {
        if state.ready {
            service(state);
        }
    });
}

fn gus_stop() {
    with_state(|state| {
        if !state.ready {
            return;
        }
        stop_voice(state.base, VOICE_LEFT);
        stop_voice(state.base, VOICE_RIGHT);
        ack_voice_irq(state.base);
        state.armed = false;
        state.armed_frames = 0;
        state.prepared = false;
        state.prepared_frames = 0;
        state.head = 0;
        state.tail = 0;
        state.used = 0;
    });
}

fn gus_set_volume(volume: u8) {
    with_state(|state| {
        state.volume = volume;
        if !state.ready || !state.armed {
            return;
        }
        let value = voice_volume(volume);
        select_voice(state.base, VOICE_LEFT);
        gf1_write16(state.base, V_REG_VOLUME, value);
        select_voice(state.base, VOICE_RIGHT);
        gf1_write16(state.base, V_REG_VOLUME, value);
    });
}

fn gus_get_volume() -> u8 {
    with_state(|state| state.volume)
}

fn gus_streaming() -> bool {
    with_state(|state| state.armed)
}

fn gus_position() -> u32 {
    with_state(|state| {
        if !state.ready {
            return 0;
        }
        service(state);
        let mut position = state.played;
        if state.armed {
            select_voice(state.base, VOICE_LEFT);
            let current = read_voice_addr(state.base, V_REG_CURRENT);
            let live = current
                .saturating_sub(state.armed_start)
                .min(state.armed_frames as u32);
            position = position.saturating_add(live * 4);
        }
        position
    })
}

// ---- AudioOpsV1 callbacks ----

unsafe extern "C" fn audio_probe() -> i32 {
    if with_state(|state| state.ready) {
        0
    } else {
        -19 // ENODEV
    }
}

unsafe extern "C" fn audio_submit_pcm(data: *const u8, len: u32) -> i32 {
    if data.is_null() {
        return -22; // EINVAL
    }
    let data = core::slice::from_raw_parts(data, len as usize);
    gus_submit_pcm(data) as i32
}

unsafe extern "C" fn audio_start() -> i32 {
    gus_start();
    0
}

unsafe extern "C" fn audio_stop() -> i32 {
    gus_stop();
    0
}

unsafe extern "C" fn audio_set_volume(volume: u8) -> i32 {
    gus_set_volume(volume);
    0
}

unsafe extern "C" fn audio_get_volume() -> u8 {
    gus_get_volume()
}

unsafe extern "C" fn audio_is_streaming() -> i32 {
    gus_streaming() as i32
}

unsafe extern "C" fn audio_position() -> u32 {
    gus_position()
}

unsafe extern "C" fn audio_quiesce() -> i32 {
    gus_stop();
    0
}

unsafe extern "C" fn audio_release() -> i32 {
    gus_release()
}

const AUDIO_NAME: &[u8] = b"gus-gf1";

static AUDIO_OPS: AudioOpsV1 = AudioOpsV1 {
    version: 1,
    size: AUDIO_OPS_SIZE,
    name: AUDIO_NAME.as_ptr(),
    name_len: AUDIO_NAME.len() as u32,
    caps: 0,
    priority: 35,
    probe: Some(audio_probe),
    submit_pcm: Some(audio_submit_pcm),
    start: Some(audio_start),
    stop: Some(audio_stop),
    set_volume: Some(audio_set_volume),
    get_volume: Some(audio_get_volume),
    is_streaming: Some(audio_is_streaming),
    position: Some(audio_position),
    quiesce: Some(audio_quiesce),
    release: Some(audio_release),
    reserved: [0; 4],
};

static REGISTERED_SLOT: AtomicU32 = AtomicU32::new(u32::MAX);

// ---- APDRV lifecycle ----

/// Module init: the GUS is an ISA card, so there is no PCI device handle to
/// probe. Detect the card on its jumpered I/O base and register the PCM sink.
#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    if !gus_probe() {
        log("GUS: no Gravis UltraSound GF1 found\n");
        return 0; // loaded but idle; nothing to service
    }
    match audio_pcm_register(&AUDIO_OPS) {
        Some(slot) => {
            REGISTERED_SLOT.store(slot, Ordering::Release);
            log("GUS: PCM sink registered (GF1, 8-bit stereo voices)\n");
            0
        }
        None => {
            log("GUS: audio_pcm_register failed\n");
            gus_release();
            -5 // EIO
        }
    }
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    let slot = REGISTERED_SLOT.swap(u32::MAX, Ordering::AcqRel);
    if slot != u32::MAX {
        let _ = audio_pcm_unregister(slot);
    }
    // Idempotent: after audio_pcm_unregister the kernel already called
    // quiesce and release, so this only cleans up if registration never
    // happened or the sink was detached another way.
    let _ = gus_release();
    0
}

/// The GUS is an ISA device and the module's match table is empty, so the
/// loader never dispatches a PCI probe here. The symbol exists because the
/// packager's default `--entry-probe` names it.
#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let _ = handle;
    PROBE_NOMATCH
}

#[no_mangle]
pub extern "C" fn apdrv_remove(handle: u32) -> i32 {
    let _ = handle;
    0
}

#[no_mangle]
pub extern "C" fn apdrv_suspend(handle: u32, state: u32) -> i32 {
    let _ = (handle, state);
    gus_stop();
    0
}

#[no_mangle]
pub extern "C" fn apdrv_resume(handle: u32) -> i32 {
    let _ = handle;
    0
}

#[no_mangle]
pub extern "C" fn apdrv_shutdown(handle: u32) -> i32 {
    let _ = handle;
    gus_stop();
    0
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

aegis_driver_sdk::apdrv_module! {
    caps: CAP_PCI | CAP_DMA_COHERENT | CAP_AUDIO,
    flags: 0,
    matches: [],
}
