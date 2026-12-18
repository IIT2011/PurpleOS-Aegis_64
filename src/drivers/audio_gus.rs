//! Native Gravis UltraSound (GF1) PCM playback driver.
//!
//! The GF1 is an ISA wavetable synthesizer: up to 32 voices mix 8-bit
//! samples from on-board DRAM. Playing host PCM therefore takes two steps:
//! upload the samples into DRAM (the GF1's DMA engine moves them from host
//! memory through an 8237 channel) and then run one voice per output
//! channel over the uploaded block. `submit_pcm` accepts interleaved 16-bit
//! stereo, keeps it in a host ring and feeds two GF1 voices in lockstep:
//! voice 0 hard left and voice 1 hard right, each playing the signed 8-bit
//! high byte of its channel.
//!
//! I/O map (base 0x220 by default): the 0x22X window carries the mixer
//! control, IRQ status and the IRQ/DMA configuration latch; the 0x32X
//! window carries the GF1 register file (0x322 voice select, 0x323 register
//! select, 0x324 16-bit data, 0x325 8-bit data) and the DRAM data port
//! (0x327). DMA channel 3 uploads to DRAM. IRQ 5 is programmed into the card
//! but stays masked at the PIC because this kernel has no handler for it;
//! block completion is polled from the voice control register and the GF1
//! DMA control register instead. All state lives under one spinlock and
//! every hardware wait is bounded.
//!
//! Register semantics were checked against QEMU's `hw/audio/gus.c`,
//! `gusemu_hal.c` and `gusemu_mixer.c`, and the Linux `snd-gus` driver
//! (`gus_io.c`, `gus_pcm.c`, `gus_dma.c`, `gus_reset.c`, `gus_volume.c`).

use crate::arch::x86_64::io::{inb, inw, io_wait, outb, outw};
use crate::arch::x86_64::pic;
use crate::drivers::audio_backend::AudioBackend;
use crate::drivers::{dma, purple_detect, serial};
use crate::sync::Spinlock;

// ---- Card configuration ----
/// Base addresses the card can be jumpered to, most common first.
const GUS_BASES: [u16; 4] = [0x220, 0x240, 0x210, 0x230];
/// IRQ the card is configured for. Nothing services it, so it stays masked.
const GUS_IRQ: u8 = 5;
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

struct GusState {
    base: u16,
    /// Host ring of interleaved 16-bit stereo frames.
    ring: *mut u8,
    /// Host staging area for the deinterleaved 8-bit mono data.
    staging: *mut u8,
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

// The DMA pointers are fixed for the lifetime of the driver and all access
// goes through the GUS spinlock.
unsafe impl Send for GusState {}

impl GusState {
    const fn new() -> Self {
        Self {
            base: 0,
            ring: core::ptr::null_mut(),
            staging: core::ptr::null_mut(),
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

static GUS: Spinlock<GusState> = Spinlock::new(GusState::new());

fn delay_us(us: u32) {
    // Port 0x80 I/O cycles are the historical x86 delay primitive.
    for _ in 0..us {
        unsafe { io_wait() }
    }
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

/// Pop the pending wave IRQs and clear the card's IRQ latch. The line is
/// masked at the PIC, but an unacknowledged level IRQ must not stay asserted.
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
    if !upload(state.base, LEFT_SLOT[slot], state.staging_phys, frames) {
        return false;
    }
    if !upload(
        state.base,
        RIGHT_SLOT[slot],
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
    arm_voice(
        state.base,
        VOICE_LEFT,
        LEFT_SLOT[slot],
        frames,
        PAN_LEFT,
        volume,
    );
    arm_voice(
        state.base,
        VOICE_RIGHT,
        RIGHT_SLOT[slot],
        frames,
        PAN_RIGHT,
        volume,
    );
    state.armed = true;
    state.armed_frames = frames;
    state.armed_start = LEFT_SLOT[slot];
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

fn irq_code(irq: u8) -> u8 {
    // Encoding used by the card's IRQ/DMA configuration latch.
    match irq {
        2 => 1,
        3 => 3,
        5 => 2,
        7 => 4,
        9 => 1,
        11 => 5,
        12 => 6,
        15 => 7,
        _ => 0,
    }
}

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

/// Route IRQ and DMA in the card's configuration latch and enable line out.
fn init_mixer(base: u16) {
    let mix_ctrl: u8 = 0x01; // line out on, mic/line in off
    let dma_bits = 0x40 | dma_code(GUS_DMA);
    let irq_bits = 0x40 | irq_code(GUS_IRQ);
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
    if GUS.lock().ready {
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

    let (ring, _ring_phys) = match unsafe { dma::alloc_coherent(RING_BYTES) } {
        Some(region) => region,
        None => return false,
    };

    // Reserve one extra window so the staging area can be aligned to a
    // 64 KiB DMA page boundary.
    let total = STAGING_BYTES + STAGING_ALIGN;
    let (raw, raw_phys) = match unsafe { dma::alloc_coherent(total) } {
        Some(region) => region,
        None => return false,
    };
    if raw_phys + total as u64 > ISA_ADDRESS_LIMIT {
        unsafe { dma::free_coherent(raw, total) };
        serial::println("Audio: GUS staging buffer above the 16 MiB ISA limit, skipped");
        return false;
    }
    let offset =
        (((raw_phys + STAGING_ALIGN as u64 - 1) & !(STAGING_ALIGN as u64 - 1)) - raw_phys) as usize;
    let staging = unsafe { raw.add(offset) };
    let staging_phys = raw_phys + offset as u64;

    {
        let mut state = GUS.lock();
        state.base = base;
        state.ring = ring;
        state.staging = staging;
        state.staging_phys = staging_phys;
        state.head = 0;
        state.tail = 0;
        state.used = 0;
        state.armed = false;
        state.armed_frames = 0;
        state.armed_start = 0;
        state.prepared = false;
        state.prepared_frames = 0;
        state.prepared_slot = 0;
        state.slot_toggle = false;
        state.played = 0;
        state.volume = 255;
        state.ready = true;
    }

    // No handler services the card's IRQ, so keep it masked: an
    // unacknowledged level IRQ would retrigger forever.
    pic::set_mask(GUS_IRQ);

    purple_detect::register(
        purple_detect::DeviceCategory::Audio,
        "GUS GF1",
        "Gravis",
        "UltraSound GF1",
        "ISA",
        base as u64,
        GUS_IRQ,
        purple_detect::DeviceState::Active,
    );

    serial::print("Audio: Gravis UltraSound GF1 initialized at I/O 0x");
    serial::print_hex(base as u64);
    serial::println(" (8-bit stereo voices, 44.1 kHz, DMA 3)");
    true
}

// ---- Backend entry points ----

fn gus_submit_pcm(data: &[u8]) -> usize {
    let mut state = GUS.lock();
    if !state.ready {
        return 0;
    }
    service(&mut state);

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

    service(&mut state);
    copied
}

fn gus_start() {
    let mut state = GUS.lock();
    if !state.ready {
        return;
    }
    service(&mut state);
}

fn gus_stop() {
    let mut state = GUS.lock();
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
}

fn gus_set_volume(volume: u8) {
    let mut state = GUS.lock();
    state.volume = volume;
    if !state.ready || !state.armed {
        return;
    }
    let value = voice_volume(volume);
    select_voice(state.base, VOICE_LEFT);
    gf1_write16(state.base, V_REG_VOLUME, value);
    select_voice(state.base, VOICE_RIGHT);
    gf1_write16(state.base, V_REG_VOLUME, value);
}

fn gus_get_volume() -> u8 {
    GUS.lock().volume
}

fn gus_available() -> bool {
    GUS.lock().ready
}

fn gus_streaming() -> bool {
    GUS.lock().armed
}

fn gus_position() -> u32 {
    let mut state = GUS.lock();
    if !state.ready {
        return 0;
    }
    service(&mut state);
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
}

/// Backend descriptor consumed by the audio facade in `audio.rs`.
pub static BACKEND: AudioBackend = AudioBackend {
    name: "GUS GF1",
    probe: gus_probe,
    submit_pcm: gus_submit_pcm,
    start: gus_start,
    stop: gus_stop,
    set_volume: gus_set_volume,
    get_volume: gus_get_volume,
    is_available: gus_available,
    is_streaming: gus_streaming,
    position: gus_position,
};
