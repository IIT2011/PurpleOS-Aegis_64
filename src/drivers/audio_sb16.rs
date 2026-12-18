//! Native Sound Blaster 16 (ISA) PCM playback driver.
//!
//! The SB16 DSP sits in the I/O window at 0x220-0x22F. 16-bit playback is
//! moved from memory to the card by the second 8237 DMA controller on
//! channel 5 (the 8-bit channel 1 is not used). Both the DSP and the 8237
//! are programmed directly through port I/O; there is no separate 8237
//! driver in this kernel.
//!
//! Polling model: this kernel has no IRQ handler for the card, so block
//! completion is detected by reading the 8237's remaining word count for
//! channel 5. `submit_pcm` (and `start`/`position`) poll that count, retire
//! the bytes already played from the ring and, once a block has finished,
//! re-arm the DSP and the DMA controller with the next contiguous run of
//! queued data. If the caller stops calling in, the armed block still plays
//! but playback ends there. IRQ 5 is masked because nothing services it;
//! the DSP's IRQ acknowledge ports are still read while polling so a
//! pending request is deasserted. All state lives under one spinlock and
//! every hardware wait is bounded.
//!
//! Register semantics were checked against QEMU's `hw/audio/sb16.c`,
//! DOSBox Staging's `soundblaster.cpp`, the Linux `snd-sb16` driver and
//! the OSDev wiki (Sound Blaster 16 and ISA DMA pages).

use crate::arch::x86_64::io::{inb, io_wait, outb};
use crate::arch::x86_64::pic;
use crate::drivers::audio_backend::AudioBackend;
use crate::drivers::{dma, purple_detect, serial};
use crate::sync::Spinlock;

/// Base I/O address of the card.
const SB_BASE: u16 = 0x220;
/// IRQ the card is jumpered to (unused by this polling driver).
const SB_IRQ: u8 = 5;

// ---- DSP ports, relative to the base ----
const DSP_MIXER_INDEX: u16 = 0x04;
const DSP_MIXER_DATA: u16 = 0x05;
const DSP_RESET: u16 = 0x06;
const DSP_READ: u16 = 0x0A;
const DSP_WRITE: u16 = 0x0C;
const DSP_READ_STATUS: u16 = 0x0E;
const DSP_ACK16: u16 = 0x0F;

// ---- DSP commands ----
const CMD_SET_RATE_OUT: u8 = 0x41;
const CMD_OUT16_SINGLE: u8 = 0xB0;
const CMD_SPEAKER_ON: u8 = 0xD1;
const CMD_HALT16: u8 = 0xD5;
const CMD_GET_VERSION: u8 = 0xE1;

/// Signed 16-bit stereo: bit 5 selects stereo, bit 4 selects signed samples.
const MODE_S16_STEREO: u8 = 0x30;

// ---- 8237 registers for the 16-bit controller (channels 4-7) ----
const DMA16_MASK: u16 = 0xD4;
const DMA16_MODE: u16 = 0xD6;
const DMA16_CLEAR_FF: u16 = 0xD8;
const DMA16_ADDR_CH5: u16 = 0xC4;
const DMA16_COUNT_CH5: u16 = 0xC6;
const DMA16_PAGE_CH5: u16 = 0x8B;
/// Mask bit plus the channel index (5 - 4) inside the second controller.
const DMA16_CH5_MASK: u8 = 0x05;
const DMA16_CH5_UNMASK: u8 = 0x01;
/// Single transfer, address increment, no auto-init, memory -> device,
/// channel 5.
const DMA16_MODE_SINGLE_PLAYBACK: u8 = 0x49;

// ---- Mixer registers ----
const MIXER_VOICE_VOLUME: u8 = 0x04;
const MIXER_OUTPUT_CTRL: u8 = 0x0E;
const MIXER_MASTER_VOLUME: u8 = 0x22;
const MIXER_IRQ: u8 = 0x80;
const MIXER_DMA: u8 = 0x81;

/// Playback rate programmed into the DSP.
const SAMPLE_RATE: u16 = 44_100;
/// Coherent ring buffer used for DMA playback.
const DMA_BYTES: usize = 32 * 1024;
/// ISA DMA page size; the ring is aligned inside one page.
const DMA_ALIGN: usize = 64 * 1024;
/// ISA DMA can only reach the first 16 MiB of physical memory.
const ISA_ADDRESS_LIMIT: u64 = 0x0100_0000;

struct Sb16State {
    base: u16,
    dma: *mut u8,
    dma_phys: u64,
    capacity: usize,
    /// Next byte the DMA engine reads (oldest queued data).
    head: usize,
    /// Next byte the producer writes.
    tail: usize,
    /// Bytes queued, including the block currently in flight.
    used: usize,
    /// Length of the armed block.
    block_bytes: usize,
    /// Bytes of the armed block already retired.
    block_done: usize,
    /// True while a block is programmed into the DSP and the 8237.
    armed: bool,
    /// Cumulative bytes played since the last stop.
    played: u32,
    volume: u8,
    ready: bool,
}

// The DMA pointer is fixed for the lifetime of the driver and all access
// goes through the SB16 spinlock.
unsafe impl Send for Sb16State {}

impl Sb16State {
    const fn new() -> Self {
        Self {
            base: SB_BASE,
            dma: core::ptr::null_mut(),
            dma_phys: 0,
            capacity: 0,
            head: 0,
            tail: 0,
            used: 0,
            block_bytes: 0,
            block_done: 0,
            armed: false,
            played: 0,
            volume: 255,
            ready: false,
        }
    }
}

static SB16: Spinlock<Sb16State> = Spinlock::new(Sb16State::new());

fn delay_us(us: u32) {
    // Port 0x80 I/O cycles are the historical x86 delay primitive.
    for _ in 0..us {
        unsafe { io_wait() }
    }
}

/// Write one byte to the DSP command/data port, waiting (bounded) until the
/// DSP reports it can accept a byte.
fn dsp_write(base: u16, value: u8) {
    let mut spins = 100_000u32;
    while spins > 0 && unsafe { inb(base + DSP_WRITE) } & 0x80 != 0 {
        spins -= 1;
        core::hint::spin_loop();
    }
    unsafe { outb(base + DSP_WRITE, value) };
}

/// Read one byte from the DSP, or `None` if it never becomes available.
fn dsp_read(base: u16) -> Option<u8> {
    let mut spins = 100_000u32;
    while spins > 0 {
        if unsafe { inb(base + DSP_READ_STATUS) } & 0x80 != 0 {
            return Some(unsafe { inb(base + DSP_READ) });
        }
        spins -= 1;
        core::hint::spin_loop();
    }
    None
}

/// Reset the DSP and wait for the 0xAA signature. This is also the probe:
/// only the card's own I/O window is touched.
fn dsp_reset(base: u16) -> bool {
    unsafe { outb(base + DSP_RESET, 1) };
    delay_us(3);
    unsafe { outb(base + DSP_RESET, 0) };
    // Bounded wait of up to ~5 ms for the card to come out of reset.
    for _ in 0..500 {
        delay_us(10);
        if unsafe { inb(base + DSP_READ_STATUS) } & 0x80 != 0 {
            if unsafe { inb(base + DSP_READ) } == 0xAA {
                return true;
            }
        }
    }
    false
}

fn mixer_write(base: u16, reg: u8, value: u8) {
    unsafe {
        outb(base + DSP_MIXER_INDEX, reg);
        outb(base + DSP_MIXER_DATA, value);
    }
}

fn dsp_set_rate(base: u16, rate: u16) {
    dsp_write(base, CMD_SET_RATE_OUT);
    dsp_write(base, (rate >> 8) as u8);
    dsp_write(base, rate as u8);
}

/// Map 0..=255 onto the mixer's 4-bit attenuation (0 = loudest, 15 = quietest).
fn volume_attenuation(volume: u8) -> u8 {
    (((255 - volume as u32) * 15) / 255) as u8
}

fn apply_volume(base: u16, volume: u8) {
    let atten = volume_attenuation(volume);
    let both = (atten << 4) | atten;
    mixer_write(base, MIXER_MASTER_VOLUME, both);
    mixer_write(base, MIXER_VOICE_VOLUME, both);
}

fn dma16_mask_channel5() {
    unsafe { outb(DMA16_MASK, DMA16_CH5_MASK) }
}

fn dma16_unmask_channel5() {
    unsafe { outb(DMA16_MASK, DMA16_CH5_UNMASK) }
}

/// Remaining word count of channel 5. The count starts at words - 1 and
/// wraps to 0xFFFF at terminal count.
fn dma16_remaining_words() -> u16 {
    unsafe {
        // The address and count registers share one low/high flip-flop.
        outb(DMA16_CLEAR_FF, 0xFF);
        let low = inb(DMA16_COUNT_CH5) as u16;
        let high = inb(DMA16_COUNT_CH5) as u16;
        (high << 8) | low
    }
}

/// Program channel 5 for a single-cycle playback of `bytes` from `phys`.
fn dma16_program(phys: u64, bytes: usize) {
    let words = (bytes / 2) as u16;
    if words == 0 {
        return;
    }
    let count = words.wrapping_sub(1);
    // 16-bit channels count words: the address register takes A16..A1 and
    // the page register supplies A23..A17. Its bit 0 is not connected, so
    // it is masked off (as Linux's set_dma_page does).
    let address = ((phys >> 1) & 0xFFFF) as u16;
    let page = ((phys >> 16) & 0xFE) as u8;
    unsafe {
        outb(DMA16_MASK, DMA16_CH5_MASK);
        outb(DMA16_CLEAR_FF, 0xFF);
        outb(DMA16_MODE, DMA16_MODE_SINGLE_PLAYBACK);
        outb(DMA16_PAGE_CH5, page);
        outb(DMA16_ADDR_CH5, address as u8);
        outb(DMA16_ADDR_CH5, (address >> 8) as u8);
        outb(DMA16_COUNT_CH5, count as u8);
        outb(DMA16_COUNT_CH5, (count >> 8) as u8);
    }
}

/// Acknowledge the 8-bit and 16-bit interrupt latches of the DSP.
fn ack_irq(base: u16) {
    unsafe {
        let _ = inb(base + DSP_READ_STATUS);
        let _ = inb(base + DSP_ACK16);
    }
}

/// Arm one contiguous run of queued data. Returns false when there is
/// nothing (or no whole stereo frame) to play.
fn arm_block(state: &mut Sb16State) -> bool {
    if state.used < 4 {
        return false;
    }
    // The ring lives inside one 64 KiB DMA page, so any run inside it is
    // safe for the 8237.
    let run = state.capacity - state.head;
    let bytes = state.used.min(run) & !3;
    if bytes < 4 {
        return false;
    }
    let phys = state.dma_phys + state.head as u64;
    dma16_program(phys, bytes);

    let words = (bytes / 2) as u16;
    let count = words.wrapping_sub(1);
    dsp_write(state.base, CMD_OUT16_SINGLE);
    dsp_write(state.base, MODE_S16_STEREO);
    dsp_write(state.base, count as u8);
    dsp_write(state.base, (count >> 8) as u8);
    // Unmask last: the card starts requesting the bus as soon as the DSP
    // accepts the command.
    dma16_unmask_channel5();

    state.block_bytes = bytes;
    state.block_done = 0;
    state.armed = true;
    true
}

/// Retire played bytes and, if the block finished, arm the next run.
fn poll_and_refill(state: &mut Sb16State) {
    if state.armed {
        let remaining = dma16_remaining_words() as u32;
        let block_words = (state.block_bytes / 2) as u32;
        let played_words = (block_words.wrapping_sub(1).wrapping_sub(remaining)) & 0xFFFF;
        // Clamp defensively; the count only decreases so accounting is
        // monotonic and a stale read is corrected by the next poll. Only
        // whole stereo frames are retired so the ring stays frame-aligned.
        let played_words = played_words.min(block_words) & !1;
        let played_bytes = played_words as usize * 2;
        let fresh = played_bytes.saturating_sub(state.block_done);
        if fresh > 0 {
            state.block_done += fresh;
            state.head = (state.head + fresh) % state.capacity;
            state.used = state.used.saturating_sub(fresh);
            state.played = state.played.saturating_add(fresh as u32);
        }
        if state.block_done >= state.block_bytes {
            state.armed = false;
            state.block_bytes = 0;
            state.block_done = 0;
            ack_irq(state.base);
        }
    }
    // Arming does not consume data, so one successful arm ends the loop;
    // the guard keeps that property explicit.
    let mut guard = 0;
    while !state.armed && state.used >= 4 && guard < 4 {
        if !arm_block(state) {
            break;
        }
        guard += 1;
    }
}

fn sb16_probe() -> bool {
    let base = SB_BASE;
    if !dsp_reset(base) {
        return false;
    }

    // Confirm this is a 16-bit capable DSP (the SB16 reports 4.x).
    dsp_write(base, CMD_GET_VERSION);
    let major = dsp_read(base).unwrap_or(0);
    let _minor = dsp_read(base).unwrap_or(0);
    if major < 4 {
        serial::println("Audio: Sound Blaster DSP found but it is not 16-bit capable");
        return false;
    }

    // Coherent DMA memory: reserve one extra 64 KiB window so the ring can
    // be aligned inside a single ISA DMA page.
    let total = DMA_BYTES + DMA_ALIGN;
    let (raw, raw_phys) = match unsafe { dma::alloc_coherent(total) } {
        Some(region) => region,
        None => return false,
    };
    if raw_phys + total as u64 > ISA_ADDRESS_LIMIT {
        unsafe { dma::free_coherent(raw, total) };
        serial::println("Audio: SB16 DMA buffer above the 16 MiB ISA limit, skipped");
        return false;
    }
    let align_offset = ((raw_phys + DMA_ALIGN as u64 - 1) & !(DMA_ALIGN as u64 - 1)) - raw_phys;
    let dma_ptr = unsafe { raw.add(align_offset as usize) };
    let dma_phys = raw_phys + align_offset;

    {
        let mut state = SB16.lock();
        state.base = base;
        state.dma = dma_ptr;
        state.dma_phys = dma_phys;
        state.capacity = DMA_BYTES;
        state.head = 0;
        state.tail = 0;
        state.used = 0;
        state.block_bytes = 0;
        state.block_done = 0;
        state.armed = false;
        state.played = 0;
        state.volume = 255;
        state.ready = true;
    }

    // Route IRQ 5 and DMA 1/5 in the card's mixer, enable stereo output,
    // then bring the DAC up at 44.1 kHz.
    mixer_write(base, MIXER_IRQ, 0x02); // IRQ 5
    mixer_write(base, MIXER_DMA, 0x22); // 8-bit DMA 1, 16-bit DMA 5
    mixer_write(base, MIXER_OUTPUT_CTRL, 0x02); // stereo
    dsp_set_rate(base, SAMPLE_RATE);
    dsp_write(base, CMD_SPEAKER_ON);
    apply_volume(base, 255);

    // Nothing services the card's interrupt, so keep it masked: an
    // unacknowledged level IRQ would retrigger forever. Completion is
    // polled instead.
    pic::set_mask(SB_IRQ);

    purple_detect::register(
        purple_detect::DeviceCategory::Audio,
        "Sound Blaster 16",
        "Creative",
        "SB16 DSP",
        "ISA",
        0x220,
        5,
        purple_detect::DeviceState::Active,
    );

    serial::print("Audio: Sound Blaster 16 initialized at I/O 0x");
    serial::print_hex(base as u64);
    serial::println(" (16-bit stereo, 44.1 kHz, DMA 5)");
    true
}

fn sb16_submit_pcm(data: &[u8]) -> usize {
    let mut state = SB16.lock();
    if !state.ready {
        return 0;
    }
    poll_and_refill(&mut state);

    // Only whole stereo frames (4 bytes) are copied so the left/right
    // pairing never shifts.
    let mut copied = 0usize;
    while copied + 4 <= data.len() {
        if state.capacity - state.used < 4 {
            break;
        }
        let tail = state.tail;
        unsafe {
            core::ptr::copy_nonoverlapping(data.as_ptr().add(copied), state.dma.add(tail), 4);
        }
        state.tail = (tail + 4) % state.capacity;
        state.used += 4;
        copied += 4;
    }

    poll_and_refill(&mut state);
    copied
}

fn sb16_start() {
    let mut state = SB16.lock();
    if !state.ready {
        return;
    }
    let base = state.base;
    dsp_write(base, CMD_SPEAKER_ON);
    dsp_set_rate(base, SAMPLE_RATE);
    poll_and_refill(&mut state);
}

fn sb16_stop() {
    let mut state = SB16.lock();
    if !state.ready {
        return;
    }
    dsp_write(state.base, CMD_HALT16);
    dma16_mask_channel5();
    ack_irq(state.base);
    state.armed = false;
    state.block_bytes = 0;
    state.block_done = 0;
    state.head = 0;
    state.tail = 0;
    state.used = 0;
}

fn sb16_set_volume(volume: u8) {
    let mut state = SB16.lock();
    state.volume = volume;
    if state.ready {
        apply_volume(state.base, volume);
    }
}

fn sb16_get_volume() -> u8 {
    SB16.lock().volume
}

fn sb16_available() -> bool {
    SB16.lock().ready
}

fn sb16_streaming() -> bool {
    SB16.lock().armed
}

fn sb16_position() -> u32 {
    let mut state = SB16.lock();
    if !state.ready {
        return 0;
    }
    poll_and_refill(&mut state);
    state.played
}

/// Backend descriptor consumed by the audio facade in `audio.rs`.
pub static BACKEND: AudioBackend = AudioBackend {
    name: "SB16",
    probe: sb16_probe,
    submit_pcm: sb16_submit_pcm,
    start: sb16_start,
    stop: sb16_stop,
    set_volume: sb16_set_volume,
    get_volume: sb16_get_volume,
    is_available: sb16_available,
    is_streaming: sb16_streaming,
    position: sb16_position,
};
