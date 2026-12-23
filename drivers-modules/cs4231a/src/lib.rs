//! Crystal CS4231A (Windows Sound System) ISA audio driver as an APDRV ABI
//! v3 module.
//!
//! Ported from the kernel-resident backend `src/drivers/audio_cs4231a.rs`.
//! The codec exposes a four-port register window at 0x534 (index/data/
//! status/PIO) and moves PCM with the system 8237 DMA controller (8-bit
//! channel 3). Register access uses the APDRV `port_read_u8` /
//! `port_write_u8` imports; the coherent playback ring comes from
//! `dma_alloc_coherent`.
//!
//! Playback is 16-bit signed stereo at 44.1 kHz in mode 2 (extended
//! registers). Data is staged in a coherent 32 KiB FIFO ring and the codec
//! consumes it in 4 KiB blocks through the ISA DMA channel. There is no IRQ
//! handler: block completion is polled from the 8237's remaining count,
//! exactly like the kernel driver.
//!
//! The card is ISA, so it has no PCI identity and the ABI v3 PCI match table
//! has no entry that could ever bind it. Hardware detection and the
//! `AudioOpsV1` registration therefore happen in `driver_init`, which the
//! loader runs once per module. The match table is empty on purpose; see
//! `REPORT.md`.

#![no_std]
#![no_main]

use aegis_driver_sdk::*;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

// The SDK does not wrap the port I/O imports; the packager resolves these
// names against the kernel driver ABI (CAP_PCI, same as the RTL8139 module).
extern "C" {
    fn port_read_u8(port: u16) -> u8;
    fn port_write_u8(port: u16, value: u8);
}

#[inline(always)]
fn inb(port: u16) -> u8 {
    unsafe { port_read_u8(port) }
}

#[inline(always)]
fn outb(port: u16, value: u8) {
    unsafe { port_write_u8(port, value) }
}

/// Port 0x80 I/O cycle: the historical x86 delay primitive.
#[inline(always)]
fn io_wait() {
    outb(0x80, 0);
}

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

// ---- Single-instance state under one spinlock ----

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

struct Cs4231State {
    base: u16,
    /// Aligned ring pointer handed to the 8237.
    dma: *mut u8,
    /// Physical (identity-mapped) address of `dma`.
    dma_phys: u64,
    /// Original allocation, freed with `raw_size`.
    raw: *mut u8,
    raw_size: u64,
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

impl Cs4231State {
    const fn new() -> Self {
        Self {
            base: CS_BASE,
            dma: core::ptr::null_mut(),
            dma_phys: 0,
            raw: core::ptr::null_mut(),
            raw_size: 0,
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

static mut STATE: Cs4231State = Cs4231State::new();

fn state() -> *mut Cs4231State {
    core::ptr::addr_of_mut!(STATE)
}

// ---- Codec register access ----

fn delay_us(us: u32) {
    let mut i = 0u32;
    while i < us {
        io_wait();
        i += 1;
    }
}

/// Wait (bounded) until the codec clears its INIT bit.
fn wait_init(base: u16) -> bool {
    let mut spins = 25_000u32;
    while spins > 0 {
        if inb(base + PORT_INDEX) & IDX_INIT == 0 {
            return true;
        }
        spins -= 1;
        delay_us(1);
    }
    false
}

fn codec_write(base: u16, reg: u8, value: u8) {
    let _ = wait_init(base);
    outb(base + PORT_INDEX, reg & 0x1F);
    outb(base + PORT_DATA, value);
}

fn codec_read(base: u16, reg: u8) -> u8 {
    let _ = wait_init(base);
    outb(base + PORT_INDEX, reg & 0x1F);
    inb(base + PORT_DATA)
}

/// Write an indirect register while Mode Change Enable is asserted.
fn codec_write_mce(base: u16, reg: u8, value: u8) {
    outb(base + PORT_INDEX, IDX_MCE | (reg & 0x1F));
    outb(base + PORT_DATA, value);
}

fn mce_up(base: u16) {
    let _ = wait_init(base);
    let current = inb(base + PORT_INDEX);
    outb(base + PORT_INDEX, IDX_MCE | (current & 0x1F));
}

fn mce_down(base: u16) {
    let _ = wait_init(base);
    let current = inb(base + PORT_INDEX);
    outb(base + PORT_INDEX, current & 0x1F);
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
        // SAFETY: index < 8 for both tables.
        let r1 = unsafe { *XTAL1.get_unchecked(index) };
        let r2 = unsafe { *XTAL2.get_unchecked(index) };
        if r1 == rate {
            return Some((index as u8) << 1);
        }
        if r2 == rate {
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
    let mut i = 0u32;
    while i < 25_000 {
        if inb(base + PORT_INDEX) & IDX_INIT == 0
            && codec_read(base, REG_TEST_INIT) & CALIB_IN_PROGRESS == 0
        {
            done = true;
            break;
        }
        delay_us(10);
        i += 1;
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

// ---- 8237 DMA channel 3 ----

fn dma_mask() {
    outb(DMA_MASK, DMA_CH3_MASK);
}

/// Remaining byte count of channel 3 (count register = transfers left - 1).
fn dma_remaining() -> u16 {
    // The address and count registers share one low/high flip-flop.
    outb(DMA_CLEAR_FF, 0xFF);
    let low = inb(DMA_COUNT_CH3) as u16;
    let high = inb(DMA_COUNT_CH3) as u16;
    (high << 8) | low
}

/// Program channel 3 for a single-cycle playback of `bytes` from `phys`.
fn dma_program(phys: u64, bytes: usize) {
    if bytes == 0 || bytes > 0x1_0000 {
        return;
    }
    let count = (bytes - 1) as u16;
    let address = (phys & 0xFFFF) as u16;
    let page = ((phys >> 16) & 0xFF) as u8;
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

/// Acknowledge pending codec interrupts (none are enabled, but a stale
/// request would keep the status bit set).
fn ack_irq(base: u16) {
    let _ = inb(base + PORT_STATUS);
    outb(base + PORT_STATUS, 0);
    codec_write(base, REG_IRQ_STATUS, IRQ_ALL);
    codec_write(base, REG_IRQ_STATUS, 0);
}

// ---- Playback engine ----

/// Wrap a ring offset. The capacity is always a power of two (`DMA_BYTES`)
/// once the device is ready, so a mask avoids a remainder-by-zero panic path
/// that the module import allowlist cannot satisfy.
#[inline(always)]
fn ring_wrap(pos: usize, capacity: usize) -> usize {
    pos & capacity.wrapping_sub(1)
}

/// Arm one 4 KiB block from the head of the ring. Short queues are padded
/// with silence so blocks always stay aligned and inside the DMA page.
fn arm_block(s: &mut Cs4231State) -> bool {
    if s.used == 0 || s.head % BLOCK_BYTES != 0 {
        return false;
    }
    let real = s.used.min(BLOCK_BYTES) & !3;
    if real == 0 {
        return false;
    }
    if s.used < BLOCK_BYTES {
        // Reserve the whole block: the producer continues after it while the
        // padding drains. `head` is block-aligned, so the padding never
        // wraps the ring.
        let pad = BLOCK_BYTES - s.used;
        let start = ring_wrap(s.head + s.used, s.capacity);
        unsafe { core::ptr::write_bytes(s.dma.add(start), 0, pad) };
        s.used = BLOCK_BYTES;
    }

    // The codec counts 16-bit stereo samples (frames), minus one.
    let frames = ((BLOCK_BYTES / 4) - 1) as u16;
    codec_write(s.base, REG_PLY_LWR_CNT, frames as u8);
    codec_write(s.base, REG_PLY_UPR_CNT, (frames >> 8) as u8);

    dma_program(s.dma_phys + s.head as u64, BLOCK_BYTES);
    s.initial_count = (BLOCK_BYTES - 1) as u16;
    s.block_real = real;
    s.block_done = 0;
    s.armed = true;

    // Enabling playback makes the codec request the bus; the channel is
    // already programmed and unmasked.
    codec_write(s.base, REG_IFACE_CTRL, IFACE_PLAYBACK_ENABLE);
    true
}

/// Retire played bytes and, once a block finishes, re-arm with the next one.
fn poll_and_refill(s: &mut Cs4231State) {
    if s.armed {
        let remaining = dma_remaining();
        let played_in_block = s.initial_count.wrapping_sub(remaining) as usize;
        let played_real = played_in_block.min(s.block_real) & !3;
        let fresh = played_real.saturating_sub(s.block_done);
        if fresh > 0 {
            s.block_done += fresh;
            s.played = saturating_add_u32(s.played, fresh as u32);
        }
        // At terminal count the 8-bit count register wraps to 0xFFFF. Testing
        // that exact value tolerates a torn low/high read better than
        // comparing the derived byte count.
        if remaining == 0xFFFF {
            // The 8237 completed the block. Drop the codec's request first,
            // then release the channel.
            codec_write(s.base, REG_IFACE_CTRL, 0);
            dma_mask();
            ack_irq(s.base);
            s.head = ring_wrap(s.head + BLOCK_BYTES, s.capacity);
            s.used = s.used.saturating_sub(BLOCK_BYTES);
            s.block_real = 0;
            s.block_done = 0;
            s.armed = false;
        }
    }
    if !s.armed && s.used > 0 {
        let _ = arm_block(s);
    }
}

fn saturating_add_u32(value: u32, add: u32) -> u32 {
    if value > u32::MAX - add {
        u32::MAX
    } else {
        value + add
    }
}

/// Stop the codec request and the DMA channel, then reset the ring.
fn stop_locked(s: &mut Cs4231State) {
    if !s.ready {
        return;
    }
    codec_write(s.base, REG_IFACE_CTRL, 0);
    dma_mask();
    ack_irq(s.base);
    s.armed = false;
    s.head = 0;
    s.used = 0;
    s.block_real = 0;
    s.block_done = 0;
}

/// Stop playback and give the coherent ring back to the kernel.
fn release_locked(s: &mut Cs4231State) {
    stop_locked(s);
    if !s.raw.is_null() {
        dma_free(s.raw, s.raw_size);
        s.raw = core::ptr::null_mut();
        s.dma = core::ptr::null_mut();
        s.dma_phys = 0;
        s.raw_size = 0;
        s.capacity = 0;
    }
    s.ready = false;
}

// ---- Hardware probe ----

fn probe_codec() -> bool {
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
        log_u64("CS4231A: WSS codec at 0x534 is not a CS4231A, version=", version as u64);
        return false;
    }

    ack_irq(base);

    let rate_bits = match format_rate_bits(SAMPLE_RATE) {
        Some(bits) => bits,
        None => return false,
    };
    if !calibrate(base) {
        log("CS4231A: auto-calibration timed out, continuing\n");
    }
    configure_codec(base, rate_bits);
    true
}

// ---- AudioOpsV1 callbacks ----

unsafe extern "C" fn cs_probe() -> i32 {
    let _guard = lock();
    // SAFETY: `state()` points at the module's single static state.
    if unsafe { (*state()).ready } {
        0
    } else {
        -19 // ENODEV
    }
}

unsafe extern "C" fn cs_submit_pcm(data: *const u8, len: u32) -> i32 {
    if data.is_null() {
        return -22;
    }
    let bytes = len as usize;
    let _guard = lock();
    // SAFETY: single static state, protected by LOCK.
    let s = unsafe { &mut *state() };
    if !s.ready || s.capacity == 0 {
        return -19;
    }
    poll_and_refill(s);

    // Only whole stereo frames (4 bytes) are copied so the left/right
    // pairing never shifts. The ring is copied in contiguous runs that stop
    // at the end of the buffer.
    let mut copied = 0usize;
    while copied + 4 <= bytes {
        let free = s.capacity - s.used;
        if free < 4 {
            break;
        }
        let tail = ring_wrap(s.head + s.used, s.capacity);
        let run = free.min(s.capacity - tail).min(bytes - copied) & !3;
        if run == 0 {
            break;
        }
        // SAFETY: the caller passes a valid `len`-byte PCM slice; `run`
        // stays inside it and inside the ring.
        unsafe {
            core::ptr::copy_nonoverlapping(data.add(copied), s.dma.add(tail), run);
        }
        s.used += run;
        copied += run;
    }

    poll_and_refill(s);
    copied as i32
}

unsafe extern "C" fn cs_start() -> i32 {
    let _guard = lock();
    // SAFETY: single static state, protected by LOCK.
    let s = unsafe { &mut *state() };
    if !s.ready {
        return -19;
    }
    poll_and_refill(s);
    0
}

unsafe extern "C" fn cs_stop() -> i32 {
    let _guard = lock();
    // SAFETY: single static state, protected by LOCK.
    let s = unsafe { &mut *state() };
    if !s.ready {
        return -19;
    }
    stop_locked(s);
    0
}

unsafe extern "C" fn cs_set_volume(volume: u8) -> i32 {
    let _guard = lock();
    // SAFETY: single static state, protected by LOCK.
    let s = unsafe { &mut *state() };
    s.volume = volume;
    if s.ready {
        apply_volume(s.base, volume);
    }
    0
}

unsafe extern "C" fn cs_get_volume() -> u8 {
    let _guard = lock();
    // SAFETY: single static state, protected by LOCK.
    unsafe { (*state()).volume }
}

unsafe extern "C" fn cs_is_streaming() -> i32 {
    let _guard = lock();
    // SAFETY: single static state, protected by LOCK.
    if unsafe { (*state()).armed } {
        1
    } else {
        0
    }
}

unsafe extern "C" fn cs_position() -> u32 {
    let _guard = lock();
    // SAFETY: single static state, protected by LOCK.
    let s = unsafe { &mut *state() };
    if !s.ready {
        return 0;
    }
    poll_and_refill(s);
    s.played
}

unsafe extern "C" fn cs_quiesce() -> i32 {
    let _guard = lock();
    // SAFETY: single static state, protected by LOCK.
    stop_locked(unsafe { &mut *state() });
    0
}

unsafe extern "C" fn cs_release() -> i32 {
    let _guard = lock();
    // SAFETY: single static state, protected by LOCK.
    release_locked(unsafe { &mut *state() });
    0
}

const AUDIO_NAME: &[u8] = b"cs4231a";

/// PCM sink registered with the kernel audio facade. `submit_pcm` receives
/// interleaved 16-bit stereo PCM; every callback runs with interrupts
/// disabled and must not sleep.
static AUDIO_OPS: AudioOpsV1 = AudioOpsV1 {
    version: 1,
    size: AUDIO_OPS_SIZE,
    name: AUDIO_NAME.as_ptr(),
    name_len: AUDIO_NAME.len() as u32,
    caps: 0,
    priority: 40,
    probe: Some(cs_probe),
    submit_pcm: Some(cs_submit_pcm),
    start: Some(cs_start),
    stop: Some(cs_stop),
    set_volume: Some(cs_set_volume),
    get_volume: Some(cs_get_volume),
    is_streaming: Some(cs_is_streaming),
    position: Some(cs_position),
    quiesce: Some(cs_quiesce),
    release: Some(cs_release),
    reserved: [0; 4],
};

static REGISTERED_SLOT: AtomicU32 = AtomicU32::new(u32::MAX);
static INITED: AtomicBool = AtomicBool::new(false);

// ---- APDRV entry points ----

/// Probe the fixed ISA codec window, allocate the playback ring and register
/// the PCM sink. Runs once per module load, before any device binding.
#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    if INITED.load(Ordering::Acquire) {
        return 0;
    }
    if !probe_codec() {
        log("CS4231A: no WSS codec at I/O 0x534, not registering\n");
        return 0;
    }

    let total = DMA_BYTES + DMA_ALIGN;
    let mut phys = 0u64;
    let raw = dma_alloc(total as u64, &mut phys);
    if raw.is_null() {
        log("CS4231A: coherent DMA allocation failed\n");
        return -12;
    }
    if phys
        .checked_add(total as u64)
        .is_none_or(|end| end > ISA_ADDRESS_LIMIT)
    {
        dma_free(raw, total as u64);
        log("CS4231A: DMA buffer above the 16 MiB ISA limit, skipped\n");
        return 0;
    }
    // The 8237 cannot cross a 64 KiB page: align the ring inside one.
    let aligned = (phys + DMA_ALIGN as u64 - 1) & !(DMA_ALIGN as u64 - 1);
    let offset = (aligned - phys) as usize;

    {
        let _guard = lock();
        // SAFETY: single static state, protected by LOCK.
        let s = unsafe { &mut *state() };
        s.base = CS_BASE;
        s.raw = raw;
        s.raw_size = total as u64;
        // SAFETY: offset < DMA_ALIGN and the allocation is `total` bytes.
        s.dma = unsafe { raw.add(offset) };
        s.dma_phys = aligned;
        s.capacity = DMA_BYTES;
        s.head = 0;
        s.used = 0;
        s.block_real = 0;
        s.block_done = 0;
        s.initial_count = 0;
        s.armed = false;
        s.played = 0;
        s.volume = 255;
        s.ready = true;
    }

    let slot = match audio_pcm_register(&AUDIO_OPS) {
        Some(slot) => slot,
        None => {
            log("CS4231A: audio_pcm_register failed\n");
            let _guard = lock();
            // SAFETY: single static state, protected by LOCK.
            release_locked(unsafe { &mut *state() });
            return -5;
        }
    };
    REGISTERED_SLOT.store(slot, Ordering::Release);
    INITED.store(true, Ordering::Release);
    log_u64("CS4231A: PCM sink registered, ISA DMA channel=", CS_DMA as u64);
    log_u64("CS4231A: IRQ line (not requested by this polled driver)=", CS_IRQ as u64);
    0
}

/// The card is ISA: no PCI identity exists, so the ABI v3 match table is
/// empty and this entry is never invoked. It exists because the packager's
/// default entry-probe name is `driver_probe`.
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
    INITED.store(false, Ordering::Release);
    0
}

#[no_mangle]
pub extern "C" fn apdrv_remove(handle: u32) -> i32 {
    let _ = handle;
    0
}

#[no_mangle]
pub extern "C" fn apdrv_suspend(handle: u32, state: u32) -> i32 {
    let _ = (handle, state);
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
    0
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

aegis_driver_sdk::apdrv_module! {
    caps: CAP_AUDIO | CAP_DMA_COHERENT | CAP_PCI,
    flags: 0,
    matches: [],
}
