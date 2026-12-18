//! Native Crystal CS4231A (Windows Sound System) ISA audio driver.
//!
//! The CS4231A is a codec-only ISA part. It exposes a four-port register
//! window at 0x534 (index/data/status/PIO) and moves PCM with the system
//! 8237 DMA controller (8-bit channel 3 by default) plus IRQ 9. This driver
//! uses the fixed configuration QEMU's `-device cs4231a` models.
//!
//! Playback is 16-bit signed stereo at 44.1 kHz in mode 2 (extended
//! registers). Data is staged in a coherent 32 KiB FIFO ring; the codec
//! consumes it in 4 KiB blocks through the ISA DMA channel. There is no IRQ
//! handler, so block completion is polled from the 8237's remaining count
//! exactly like the SB16 driver does, and IRQ 9 stays masked. All state lives
//! under one spinlock and every hardware wait is bounded.
//!
//! Register semantics were checked against QEMU's `hw/audio/cs4231a.c` and
//! `hw/dma/i8257.c`, the Linux `snd-wss-lib` driver and
//! `include/sound/cs4231-regs.h`.

use crate::arch::x86_64::io::{inb, io_wait, outb};
use crate::arch::x86_64::pic;
use crate::drivers::audio_backend::AudioBackend;
use crate::drivers::{dma, purple_detect, serial};
use crate::sync::Spinlock;

// ---- Fixed ISA configuration (`-device cs4231a`: iobase, irq, dma) ----
const CS_BASE: u16 = 0x534;
const CS_IRQ: u8 = 9;
const CS_DMA: u8 = 3;

// ---- Codec ports, relative to the base ----
const PORT_INDEX: u16 = 0;
const PORT_DATA: u16 = 1;
const PORT_STATUS: u16 = 2;

// ---- Index register bits ----
/// Codec is initializing (also set while auto-calibration runs).
const IDX_INIT: u8 = 0x80;
/// Mode change enable: required to write the format registers.
const IDX_MCE: u8 = 0x40;

// ---- Indirect registers (mode 1: 0-15, mode 2: 0-31) ----
const REG_LEFT_OUTPUT: u8 = 0x06;
const REG_RIGHT_OUTPUT: u8 = 0x07;
const REG_PLAY_FORMAT: u8 = 0x08;
const REG_IFACE_CTRL: u8 = 0x09;
const REG_PIN_CTRL: u8 = 0x0A;
const REG_TEST_INIT: u8 = 0x0B;
const REG_MISC_INFO: u8 = 0x0C;
const REG_PLY_UPR_CNT: u8 = 0x0E;
const REG_PLY_LWR_CNT: u8 = 0x0F;
const REG_ALT_FEATURE_1: u8 = 0x10;
const REG_ALT_FEATURE_2: u8 = 0x11;
const REG_IRQ_STATUS: u8 = 0x18;
const REG_VERSION: u8 = 0x19;

// ---- Register bit values ----
/// 16-bit signed little-endian stereo; the rate divisor bits are OR'ed in.
const FORMAT_16_STEREO: u8 = 0x40 | 0x10;
/// Auto-calibrate request in the Interface Configuration register.
const IFACE_AUTOCALIB: u8 = 0x08;
/// Playback enable in the Interface Configuration register.
const IFACE_PLAYBACK_ENABLE: u8 = 0x01;
/// Mode 2 select in the Miscellaneous Information register.
const MISC_MODE2: u8 = 0x40;
/// WSS/codec ID nibble in the Miscellaneous Information register.
const WSS_ID: u8 = 0x0A;
/// CS4231A chip version in register 0x19.
const CS4231A_VERSION: u8 = 0xA0;
/// Auto-calibration in progress (Test and Initialization register).
const CALIB_IN_PROGRESS: u8 = 0x20;
/// Output level bit recommended for the Alternate Feature 1 register.
const ALT_FEATURE_1_OLB: u8 = 0x80;
/// Default value for the Alternate Feature 2 register.
const ALT_FEATURE_2_DEFAULT: u8 = 0x01;
/// Playback/record/timer IRQ bits in the IRQ Status register.
const IRQ_ALL: u8 = 0x70;

// ---- 8237 first DMA controller (8-bit channels 0-3) ----
const DMA_MASK: u16 = 0x0A;
const DMA_MODE: u16 = 0x0B;
const DMA_CLEAR_FF: u16 = 0x0C;
const DMA_ADDR_CH3: u16 = 0x06;
const DMA_COUNT_CH3: u16 = 0x07;
const DMA_PAGE_CH3: u16 = 0x82;
/// Single-channel mask register: channel 3 plus the mask bit.
const DMA_CH3_MASK: u8 = 0x07;
/// Single-channel mask register: channel 3 with the mask bit clear.
const DMA_CH3_UNMASK: u8 = 0x03;
/// Single transfer, address increment, no auto-init, memory -> device,
/// channel 3.
const DMA_MODE_SINGLE_PLAYBACK_CH3: u8 = 0x4B;

/// Playback rate programmed into the codec.
const SAMPLE_RATE: u32 = 44_100;
/// Coherent ring buffer used for DMA playback.
const DMA_BYTES: usize = 32 * 1024;
/// One DMA block; must divide `DMA_BYTES` so blocks never straddle the ring.
const BLOCK_BYTES: usize = 4 * 1024;
/// ISA DMA page size; the ring is aligned inside one 64 KiB page.
const DMA_ALIGN: usize = 64 * 1024;
/// ISA DMA can only reach the first 16 MiB of physical memory.
const ISA_ADDRESS_LIMIT: u64 = 0x0100_0000;

struct Cs4231State {
    base: u16,
    dma: *mut u8,
    dma_phys: u64,
    capacity: usize,
    /// Ring offset of the armed block (always a multiple of `BLOCK_BYTES`).
    head: usize,
    /// Queued bytes, including the block currently reserved for DMA.
    used: usize,
    /// Real audio bytes in the armed block (the rest is silence padding).
    block_real: usize,
    /// Real bytes of the armed block already retired.
    block_done: usize,
    /// 8237 count loaded for the armed block, for position accounting.
    initial_count: u16,
    armed: bool,
    played: u32,
    volume: u8,
    ready: bool,
}

// The DMA pointer is fixed for the lifetime of the driver and all access
// goes through the CS4231A spinlock.
unsafe impl Send for Cs4231State {}

impl Cs4231State {
    const fn new() -> Self {
        Self {
            base: CS_BASE,
            dma: core::ptr::null_mut(),
            dma_phys: 0,
            capacity: 0,
            head: 0,
            used: 0,
            block_real: 0,
            block_done: 0,
            initial_count: 0,
            armed: false,
            played: 0,
            volume: 255,
            ready: false,
        }
    }
}

static CS4231: Spinlock<Cs4231State> = Spinlock::new(Cs4231State::new());

fn delay_us(us: u32) {
    // Port 0x80 I/O cycles are the historical x86 delay primitive.
    for _ in 0..us {
        unsafe { io_wait() }
    }
}

/// Wait (bounded) until the codec clears its INIT bit.
fn wait_init(base: u16) -> bool {
    let mut spins = 25_000u32;
    while spins > 0 {
        if unsafe { inb(base + PORT_INDEX) } & IDX_INIT == 0 {
            return true;
        }
        spins -= 1;
        delay_us(1);
    }
    false
}

fn codec_write(base: u16, reg: u8, value: u8) {
    let _ = wait_init(base);
    unsafe {
        outb(base + PORT_INDEX, reg & 0x1F);
        outb(base + PORT_DATA, value);
    }
}

fn codec_read(base: u16, reg: u8) -> u8 {
    let _ = wait_init(base);
    unsafe {
        outb(base + PORT_INDEX, reg & 0x1F);
        inb(base + PORT_DATA)
    }
}

/// Write an indirect register while Mode Change Enable is asserted.
fn codec_write_mce(base: u16, reg: u8, value: u8) {
    unsafe {
        outb(base + PORT_INDEX, IDX_MCE | (reg & 0x1F));
        outb(base + PORT_DATA, value);
    }
}

fn mce_up(base: u16) {
    let _ = wait_init(base);
    unsafe {
        let current = inb(base + PORT_INDEX);
        outb(base + PORT_INDEX, IDX_MCE | (current & 0x1F));
    }
}

fn mce_down(base: u16) {
    let _ = wait_init(base);
    unsafe {
        let current = inb(base + PORT_INDEX);
        outb(base + PORT_INDEX, current & 0x1F);
    }
}

/// Map a 0..=255 user volume onto the CS4231A 6-bit DAC attenuation field
/// (0 = 0 dB, 0x3F = -94.5 dB) with the mute bit for silence.
fn volume_value(volume: u8) -> u8 {
    let atten = (((255 - volume as u32) * 0x3F) / 255) as u8;
    if volume == 0 {
        0x80 | atten
    } else {
        atten
    }
}

fn apply_volume(base: u16, volume: u8) {
    let value = volume_value(volume);
    codec_write(base, REG_LEFT_OUTPUT, value);
    codec_write(base, REG_RIGHT_OUTPUT, value);
}

/// Format register divisor bits for a supported rate.
///
/// Bit 0 selects the crystal (0 = 24.576 MHz, 1 = 16.9344 MHz) and bits 3:1
/// select the divisor index.
fn format_rate_bits(rate: u32) -> Option<u8> {
    const XTAL1: [u32; 8] = [8000, 16000, 27420, 32000, 0, 0, 48000, 9000];
    const XTAL2: [u32; 8] = [5510, 11025, 18900, 22050, 37800, 44100, 33075, 6620];
    if rate == 0 {
        return None;
    }
    let mut index = 0usize;
    while index < XTAL1.len() {
        if XTAL1[index] == rate {
            return Some((index as u8) << 1);
        }
        if XTAL2[index] == rate {
            return Some(((index as u8) << 1) | 1);
        }
        index += 1;
    }
    None
}

/// Run the codec's auto-calibration: request it under MCE, drop MCE to start
/// it and wait (bounded) for the codec to finish.
fn calibrate(base: u16) -> bool {
    mce_up(base);
    codec_write_mce(base, REG_IFACE_CTRL, IFACE_AUTOCALIB);
    mce_down(base);

    let mut done = false;
    for _ in 0..25_000u32 {
        if unsafe { inb(base + PORT_INDEX) } & IDX_INIT == 0
            && codec_read(base, REG_TEST_INIT) & CALIB_IN_PROGRESS == 0
        {
            done = true;
            break;
        }
        delay_us(10);
    }

    mce_up(base);
    codec_write_mce(base, REG_IFACE_CTRL, 0);
    mce_down(base);
    done
}

/// Program the 16-bit stereo format (and its rate divisor) with MCE held,
/// then set up the auxiliary registers and the DAC volume.
fn configure_codec(base: u16, rate_bits: u8) {
    mce_up(base);
    codec_write_mce(base, REG_PLAY_FORMAT, FORMAT_16_STEREO | rate_bits);
    mce_down(base);

    codec_write(base, REG_ALT_FEATURE_1, ALT_FEATURE_1_OLB);
    codec_write(base, REG_ALT_FEATURE_2, ALT_FEATURE_2_DEFAULT);
    codec_write(base, REG_PIN_CTRL, 0);
    apply_volume(base, 255);
}

fn dma_mask() {
    unsafe { outb(DMA_MASK, DMA_CH3_MASK) }
}

/// Remaining byte count of channel 3 (count register = transfers left - 1).
fn dma_remaining() -> u16 {
    unsafe {
        // The address and count registers share one low/high flip-flop.
        outb(DMA_CLEAR_FF, 0xFF);
        let low = inb(DMA_COUNT_CH3) as u16;
        let high = inb(DMA_COUNT_CH3) as u16;
        (high << 8) | low
    }
}

/// Program channel 3 for a single-cycle playback of `bytes` from `phys`.
fn dma_program(phys: u64, bytes: usize) {
    if bytes == 0 || bytes > 0x1_0000 {
        return;
    }
    let count = (bytes - 1) as u16;
    let address = (phys & 0xFFFF) as u16;
    let page = ((phys >> 16) & 0xFF) as u8;
    unsafe {
        outb(DMA_MASK, DMA_CH3_MASK);
        outb(DMA_CLEAR_FF, 0xFF);
        outb(DMA_MODE, DMA_MODE_SINGLE_PLAYBACK_CH3);
        outb(DMA_PAGE_CH3, page);
        outb(DMA_ADDR_CH3, address as u8);
        outb(DMA_ADDR_CH3, (address >> 8) as u8);
        outb(DMA_COUNT_CH3, count as u8);
        outb(DMA_COUNT_CH3, (count >> 8) as u8);
        outb(DMA_MASK, DMA_CH3_UNMASK);
    }
}

/// Acknowledge pending codec interrupts (none are enabled, but a stale
/// request would keep the status bit set).
fn ack_irq(base: u16) {
    unsafe {
        let _ = inb(base + PORT_STATUS);
        outb(base + PORT_STATUS, 0);
    }
    codec_write(base, REG_IRQ_STATUS, IRQ_ALL);
    codec_write(base, REG_IRQ_STATUS, 0);
}

/// Arm one 4 KiB block from the head of the ring. Short queues are padded
/// with silence so blocks always stay aligned and inside the DMA page.
fn arm_block(state: &mut Cs4231State) -> bool {
    if state.used == 0 || state.head % BLOCK_BYTES != 0 {
        return false;
    }
    let real = state.used.min(BLOCK_BYTES) & !3;
    if real == 0 {
        return false;
    }
    if state.used < BLOCK_BYTES {
        // Reserve the whole block: the producer continues after it while the
        // padding drains.
        let pad = BLOCK_BYTES - state.used;
        let start = (state.head + state.used) % state.capacity;
        unsafe { core::ptr::write_bytes(state.dma.add(start), 0, pad) };
        state.used = BLOCK_BYTES;
    }

    // The codec counts 16-bit stereo samples (frames), minus one.
    let frames = ((BLOCK_BYTES / 4) - 1) as u16;
    codec_write(state.base, REG_PLY_LWR_CNT, frames as u8);
    codec_write(state.base, REG_PLY_UPR_CNT, (frames >> 8) as u8);

    dma_program(state.dma_phys + state.head as u64, BLOCK_BYTES);
    state.initial_count = (BLOCK_BYTES - 1) as u16;
    state.block_real = real;
    state.block_done = 0;
    state.armed = true;

    // Enabling playback makes the codec request the bus; the channel is
    // already programmed and unmasked.
    codec_write(state.base, REG_IFACE_CTRL, IFACE_PLAYBACK_ENABLE);
    true
}

/// Retire played bytes and, once a block finishes, re-arm with the next one.
fn poll_and_refill(state: &mut Cs4231State) {
    if state.armed {
        let remaining = dma_remaining();
        let played_in_block = state.initial_count.wrapping_sub(remaining) as usize;
        let played_real = played_in_block.min(state.block_real) & !3;
        let fresh = played_real.saturating_sub(state.block_done);
        if fresh > 0 {
            state.block_done += fresh;
            state.played = state.played.saturating_add(fresh as u32);
        }
        // At terminal count the 8-bit count register wraps to 0xFFFF. Testing
        // that exact value tolerates a torn low/high read better than
        // comparing the derived byte count.
        if remaining == 0xFFFF {
            // The 8237 completed the block. Drop the codec's request first,
            // then release the channel.
            codec_write(state.base, REG_IFACE_CTRL, 0);
            dma_mask();
            ack_irq(state.base);
            state.head = (state.head + BLOCK_BYTES) % state.capacity;
            state.used = state.used.saturating_sub(BLOCK_BYTES);
            state.block_real = 0;
            state.block_done = 0;
            state.armed = false;
        }
    }
    if !state.armed && state.used > 0 {
        let _ = arm_block(state);
    }
}

fn cs4231a_probe() -> bool {
    let base = CS_BASE;

    if !wait_init(base) {
        return false;
    }

    // The ID nibble of the Miscellaneous Information register identifies a
    // WSS-compatible codec; a floating bus reads 0xFF.
    let misc = codec_read(base, REG_MISC_INFO);
    if misc & 0x0F != WSS_ID {
        return false;
    }

    // Mode 2 unlocks registers 16-31, where the chip version lives.
    codec_write(base, REG_MISC_INFO, MISC_MODE2);
    if codec_read(base, REG_MISC_INFO) & 0x0F != WSS_ID {
        codec_write(base, REG_MISC_INFO, 0);
        return false;
    }
    let version = codec_read(base, REG_VERSION);
    if version & 0xE7 != CS4231A_VERSION {
        codec_write(base, REG_MISC_INFO, 0);
        serial::print("Audio: CS4231 at 0x");
        serial::print_hex(base as u64);
        serial::println(" is not a CS4231A, skipped");
        return false;
    }

    ack_irq(base);

    let rate_bits = match format_rate_bits(SAMPLE_RATE) {
        Some(bits) => bits,
        None => return false,
    };
    if !calibrate(base) {
        serial::println("Audio: CS4231A auto-calibration timed out, continuing");
    }
    configure_codec(base, rate_bits);

    // Coherent DMA memory: reserve one extra 64 KiB window so the ring can
    // be aligned inside a single ISA DMA page.
    let total = DMA_BYTES + DMA_ALIGN;
    let (raw, raw_phys) = match unsafe { dma::alloc_coherent(total) } {
        Some(region) => region,
        None => return false,
    };
    if raw_phys + total as u64 > ISA_ADDRESS_LIMIT {
        unsafe { dma::free_coherent(raw, total) };
        serial::println("Audio: CS4231A DMA buffer above the 16 MiB ISA limit, skipped");
        return false;
    }
    let align_offset = ((raw_phys + DMA_ALIGN as u64 - 1) & !(DMA_ALIGN as u64 - 1)) - raw_phys;
    let dma_ptr = unsafe { raw.add(align_offset as usize) };
    let dma_phys = raw_phys + align_offset;

    {
        let mut state = CS4231.lock();
        state.base = base;
        state.dma = dma_ptr;
        state.dma_phys = dma_phys;
        state.capacity = DMA_BYTES;
        state.head = 0;
        state.used = 0;
        state.block_real = 0;
        state.block_done = 0;
        state.initial_count = 0;
        state.armed = false;
        state.played = 0;
        state.volume = 255;
        state.ready = true;
    }

    // Nothing services the card's interrupt, so keep it masked.
    pic::set_mask(CS_IRQ);

    purple_detect::register(
        purple_detect::DeviceCategory::Audio,
        "CS4231A",
        "Crystal",
        "CS4231A Codec",
        "ISA",
        CS_BASE as u64,
        CS_IRQ,
        purple_detect::DeviceState::Active,
    );

    serial::print("Audio: Crystal CS4231A initialized at I/O 0x");
    serial::print_hex(base as u64);
    serial::print(" (16-bit stereo, ");
    serial::print_u64(SAMPLE_RATE as u64);
    serial::print(" Hz, 8-bit DMA ");
    serial::print_u64(CS_DMA as u64);
    serial::println(")");
    true
}

fn cs4231a_submit_pcm(data: &[u8]) -> usize {
    let mut state = CS4231.lock();
    if !state.ready {
        return 0;
    }
    poll_and_refill(&mut state);

    // Only whole stereo frames (4 bytes) are copied so the left/right
    // pairing never shifts. The ring is copied in contiguous runs that stop
    // at the end of the buffer.
    let mut copied = 0usize;
    while copied + 4 <= data.len() {
        let free = state.capacity - state.used;
        if free < 4 {
            break;
        }
        let tail = (state.head + state.used) % state.capacity;
        let run = free.min(state.capacity - tail).min(data.len() - copied) & !3;
        if run == 0 {
            break;
        }
        unsafe {
            core::ptr::copy_nonoverlapping(data.as_ptr().add(copied), state.dma.add(tail), run);
        }
        state.used += run;
        copied += run;
    }

    poll_and_refill(&mut state);
    copied
}

fn cs4231a_start() {
    let mut state = CS4231.lock();
    if !state.ready {
        return;
    }
    poll_and_refill(&mut state);
}

fn cs4231a_stop() {
    let mut state = CS4231.lock();
    if !state.ready {
        return;
    }
    codec_write(state.base, REG_IFACE_CTRL, 0);
    dma_mask();
    ack_irq(state.base);
    state.armed = false;
    state.head = 0;
    state.used = 0;
    state.block_real = 0;
    state.block_done = 0;
}

fn cs4231a_set_volume(volume: u8) {
    let mut state = CS4231.lock();
    state.volume = volume;
    if state.ready {
        apply_volume(state.base, volume);
    }
}

fn cs4231a_get_volume() -> u8 {
    CS4231.lock().volume
}

fn cs4231a_available() -> bool {
    CS4231.lock().ready
}

fn cs4231a_streaming() -> bool {
    CS4231.lock().armed
}

fn cs4231a_position() -> u32 {
    let mut state = CS4231.lock();
    if !state.ready {
        return 0;
    }
    poll_and_refill(&mut state);
    state.played
}

/// Backend descriptor consumed by the audio facade in `audio.rs`.
pub static BACKEND: AudioBackend = AudioBackend {
    name: "CS4231A",
    probe: cs4231a_probe,
    submit_pcm: cs4231a_submit_pcm,
    start: cs4231a_start,
    stop: cs4231a_stop,
    set_volume: cs4231a_set_volume,
    get_volume: cs4231a_get_volume,
    is_available: cs4231a_available,
    is_streaming: cs4231a_streaming,
    position: cs4231a_position,
};
