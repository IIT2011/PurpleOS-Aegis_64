//! Sound Blaster 16 (ISA) PCM playback driver (APDRV ABI v3).
//!
//! Port of the kernel-resident `src/drivers/audio_sb16.rs` into a loadable
//! driver module. The SB16 DSP sits in the I/O window at 0x220-0x22F;
//! 16-bit playback is moved from memory to the card by the second 8237 DMA
//! controller on channel 5. Both the DSP and the 8237 are programmed
//! directly through port I/O.
//!
//! Polling model (unchanged from the kernel driver): no IRQ handler is
//! registered, so block completion is detected by reading the 8237's
//! remaining word count for channel 5. `submit_pcm` (and `start`/`position`)
//! poll that count, retire the bytes already played from the ring and, once
//! a block finished, re-arm the DSP and the DMA controller with the next
//! contiguous run of queued data.
//!
//! The module registers an `AudioOpsV1` PCM sink with the kernel audio
//! facade from its init path (`driver_init`), which runs once when the
//! module is loaded. Being an ISA card it has no PCI ID to match, so the
//! match table is empty and the DSP signature probe at 0x220 decides
//! whether the sink is registered.

#![no_std]
#![no_main]

use aegis_driver_sdk::*;
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

// ---- Kernel driver ABI imports (resolved by name at load time) ----
//
// The SDK does not wrap the ABI v2 port I/O surface, so the two byte
// accessors this driver needs are declared here. `port_*` imports require
// CAP_PCI, exactly like the RTL8139 module.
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

#[inline(always)]
fn io_wait() {
    // Port 0x80 I/O cycles are the historical x86 delay primitive.
    outb(0x80, 0);
}

/// Base I/O address of the card.
const SB_BASE: u16 = 0x220;
/// IRQ the card is jumpered to (not used by this polling driver).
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
    /// Raw coherent allocation (the aligned ring lives inside it).
    dma_raw: *mut u8,
    dma_raw_size: usize,
    /// 64 KiB-aligned ring used by the 8237.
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

impl Sb16State {
    const fn new() -> Self {
        Self {
            base: SB_BASE,
            dma_raw: ptr::null_mut(),
            dma_raw_size: 0,
            dma: ptr::null_mut(),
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

static mut STATE: Sb16State = Sb16State::new();

fn state() -> *mut Sb16State {
    &raw mut STATE
}

// Serializes all hardware access and ring bookkeeping: every callback may
// run in a different context and the single SB16 is shared state.
static LOCK: AtomicBool = AtomicBool::new(false);

struct LockGuard;

impl Drop for LockGuard {
    fn drop(&mut self) {
        LOCK.store(false, Ordering::Release);
    }
}

fn lock() -> LockGuard {
    while LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    LockGuard
}

/// Registry slot of the registered PCM sink (`u32::MAX` = not registered).
static SLOT: AtomicU32 = AtomicU32::new(u32::MAX);

fn delay_us(us: u32) {
    for _ in 0..us {
        io_wait();
    }
}

/// Advance `pos` by `by` inside a ring of `cap` bytes. Callers guarantee
/// `pos < cap` and `by <= cap`, so a single subtraction wraps. (Avoids the
/// division-by-zero panic path a variable-divisor `%` would pull in.)
#[inline(always)]
fn ring_advance(pos: usize, by: usize, cap: usize) -> usize {
    let next = pos + by;
    if next >= cap {
        next - cap
    } else {
        next
    }
}

/// Write one byte to the DSP command/data port, waiting (bounded) until the
/// DSP reports it can accept a byte.
fn dsp_write(base: u16, value: u8) {
    let mut spins = 100_000u32;
    while spins > 0 && inb(base + DSP_WRITE) & 0x80 != 0 {
        spins -= 1;
        core::hint::spin_loop();
    }
    outb(base + DSP_WRITE, value);
}

/// Read one byte from the DSP, or `None` if it never becomes available.
fn dsp_read(base: u16) -> Option<u8> {
    let mut spins = 100_000u32;
    while spins > 0 {
        if inb(base + DSP_READ_STATUS) & 0x80 != 0 {
            return Some(inb(base + DSP_READ));
        }
        spins -= 1;
        core::hint::spin_loop();
    }
    None
}

/// Reset the DSP and wait for the 0xAA signature. This is also the probe:
/// only the card's own I/O window is touched.
fn dsp_reset(base: u16) -> bool {
    outb(base + DSP_RESET, 1);
    delay_us(3);
    outb(base + DSP_RESET, 0);
    // Bounded wait of up to ~5 ms for the card to come out of reset.
    for _ in 0..500 {
        delay_us(10);
        if inb(base + DSP_READ_STATUS) & 0x80 != 0 && inb(base + DSP_READ) == 0xAA {
            return true;
        }
    }
    false
}

fn mixer_write(base: u16, reg: u8, value: u8) {
    outb(base + DSP_MIXER_INDEX, reg);
    outb(base + DSP_MIXER_DATA, value);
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

/// Mask IRQ `irq` on the 8259 PIC. The kernel driver calls `pic::set_mask`;
/// the module ABI does not export the PIC helper, so the same register is
/// programmed through allowed port I/O. Nothing services the card's IRQ, so
/// leaving it unmasked would let a level-triggered line retrigger forever.
fn mask_irq(irq: u8) {
    let (port, line) = if irq < 8 {
        (0x21u16, irq)
    } else {
        (0xA1u16, irq - 8)
    };
    let value = inb(port) | (1 << line);
    outb(port, value);
}

fn dma16_mask_channel5() {
    outb(DMA16_MASK, DMA16_CH5_MASK)
}

fn dma16_unmask_channel5() {
    outb(DMA16_MASK, DMA16_CH5_UNMASK)
}

/// Remaining word count of channel 5. The count starts at words - 1 and
/// wraps to 0xFFFF at terminal count.
fn dma16_remaining_words() -> u16 {
    // The address and count registers share one low/high flip-flop.
    outb(DMA16_CLEAR_FF, 0xFF);
    let low = inb(DMA16_COUNT_CH5) as u16;
    let high = inb(DMA16_COUNT_CH5) as u16;
    (high << 8) | low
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
    outb(DMA16_MASK, DMA16_CH5_MASK);
    outb(DMA16_CLEAR_FF, 0xFF);
    outb(DMA16_MODE, DMA16_MODE_SINGLE_PLAYBACK);
    outb(DMA16_PAGE_CH5, page);
    outb(DMA16_ADDR_CH5, address as u8);
    outb(DMA16_ADDR_CH5, (address >> 8) as u8);
    outb(DMA16_COUNT_CH5, count as u8);
    outb(DMA16_COUNT_CH5, (count >> 8) as u8);
}

/// Acknowledge the 8-bit and 16-bit interrupt latches of the DSP.
fn ack_irq(base: u16) {
    let _ = inb(base + DSP_READ_STATUS);
    let _ = inb(base + DSP_ACK16);
}

/// Arm one contiguous run of queued data. Returns false when there is
/// nothing (or no whole stereo frame) to play.
unsafe fn arm_block(s: &mut Sb16State) -> bool {
    if s.used < 4 || s.capacity == 0 {
        return false;
    }
    // The ring lives inside one 64 KiB DMA page, so any run inside it is
    // safe for the 8237.
    let run = s.capacity - s.head;
    let bytes = s.used.min(run) & !3;
    if bytes < 4 {
        return false;
    }
    let phys = s.dma_phys + s.head as u64;
    dma16_program(phys, bytes);

    let words = (bytes / 2) as u16;
    let count = words.wrapping_sub(1);
    dsp_write(s.base, CMD_OUT16_SINGLE);
    dsp_write(s.base, MODE_S16_STEREO);
    dsp_write(s.base, count as u8);
    dsp_write(s.base, (count >> 8) as u8);
    // Unmask last: the card starts requesting the bus as soon as the DSP
    // accepts the command.
    dma16_unmask_channel5();

    s.block_bytes = bytes;
    s.block_done = 0;
    s.armed = true;
    true
}

/// Retire played bytes and, if the block finished, arm the next run.
unsafe fn poll_and_refill(s: &mut Sb16State) {
    if s.capacity == 0 {
        return;
    }
    if s.armed {
        let remaining = dma16_remaining_words() as u32;
        let block_words = (s.block_bytes / 2) as u32;
        let played_words = (block_words.wrapping_sub(1).wrapping_sub(remaining)) & 0xFFFF;
        // Clamp defensively; the count only decreases so accounting is
        // monotonic and a stale read is corrected by the next poll. Only
        // whole stereo frames are retired so the ring stays frame-aligned.
        let played_words = played_words.min(block_words) & !1;
        let played_bytes = played_words as usize * 2;
        let fresh = played_bytes.saturating_sub(s.block_done);
        if fresh > 0 {
            s.block_done += fresh;
            s.head = ring_advance(s.head, fresh, s.capacity);
            s.used = s.used.saturating_sub(fresh);
            s.played = s.played.saturating_add(fresh as u32);
        }
        if s.block_done >= s.block_bytes {
            s.armed = false;
            s.block_bytes = 0;
            s.block_done = 0;
            ack_irq(s.base);
        }
    }
    // Arming does not consume data, so one successful arm ends the loop;
    // the guard keeps that property explicit.
    let mut guard = 0;
    while !s.armed && s.used >= 4 && guard < 4 {
        if !arm_block(s) {
            break;
        }
        guard += 1;
    }
}

/// Stop the engine, mask the DMA channel and acknowledge the DSP latches.
unsafe fn halt_locked(s: &mut Sb16State) {
    if !s.ready {
        return;
    }
    dsp_write(s.base, CMD_HALT16);
    dma16_mask_channel5();
    ack_irq(s.base);
    s.armed = false;
    s.block_bytes = 0;
    s.block_done = 0;
}

/// Release the DMA buffer and mark the sink unavailable (lock held).
unsafe fn release_hw_locked(s: &mut Sb16State) {
    halt_locked(s);
    if !s.dma_raw.is_null() {
        dma_free(s.dma_raw, s.dma_raw_size as u64);
        s.dma_raw = ptr::null_mut();
        s.dma_raw_size = 0;
    }
    s.dma = ptr::null_mut();
    s.dma_phys = 0;
    s.capacity = 0;
    s.head = 0;
    s.tail = 0;
    s.used = 0;
    s.ready = false;
}

/// Probe the card, allocate the DMA ring and bring the DAC up.
/// Returns true when the sink is ready to be registered.
unsafe fn hardware_init() -> bool {
    let base = SB_BASE;
    if !dsp_reset(base) {
        return false;
    }

    // Confirm this is a 16-bit capable DSP (the SB16 reports 4.x).
    dsp_write(base, CMD_GET_VERSION);
    let major = dsp_read(base).unwrap_or(0);
    let _minor = dsp_read(base).unwrap_or(0);
    if major < 4 {
        log("SB16: DSP found but it is not 16-bit capable\n");
        return false;
    }

    // Coherent DMA memory: reserve one extra 64 KiB window so the ring can
    // be aligned inside a single ISA DMA page.
    let total = DMA_BYTES + DMA_ALIGN;
    let mut raw_phys = 0u64;
    let raw = dma_alloc(total as u64, &mut raw_phys);
    if raw.is_null() {
        log("SB16: DMA buffer allocation failed\n");
        return false;
    }
    if raw_phys + total as u64 > ISA_ADDRESS_LIMIT {
        dma_free(raw, total as u64);
        log("SB16: DMA buffer above the 16 MiB ISA limit, skipped\n");
        return false;
    }
    let align_offset =
        ((raw_phys + DMA_ALIGN as u64 - 1) & !(DMA_ALIGN as u64 - 1)) - raw_phys;
    let dma_ptr = raw.add(align_offset as usize);
    let dma_phys = raw_phys + align_offset;

    {
        let _guard = lock();
        let s = &mut *state();
        *s = Sb16State::new();
        s.base = base;
        s.dma_raw = raw;
        s.dma_raw_size = total;
        s.dma = dma_ptr;
        s.dma_phys = dma_phys;
        s.capacity = DMA_BYTES;
        s.volume = 255;
        s.ready = true;
    }

    // Route IRQ 5 and DMA 1/5 in the card's mixer, enable stereo output,
    // then bring the DAC up at 44.1 kHz.
    mixer_write(base, MIXER_IRQ, 0x02); // IRQ 5
    mixer_write(base, MIXER_DMA, 0x22); // 8-bit DMA 1, 16-bit DMA 5
    mixer_write(base, MIXER_OUTPUT_CTRL, 0x02); // stereo
    dsp_set_rate(base, SAMPLE_RATE);
    dsp_write(base, CMD_SPEAKER_ON);
    apply_volume(base, 255);

    // Nothing services the card's interrupt: keep IRQ 5 masked and poll
    // completion instead, exactly like the kernel driver.
    mask_irq(SB_IRQ);
    true
}

// ---- AudioOpsV1 callbacks ----

unsafe extern "C" fn ops_probe() -> i32 {
    let _guard = lock();
    if (*state()).ready {
        0
    } else {
        -19
    }
}

unsafe extern "C" fn ops_submit_pcm(data: *const u8, len: u32) -> i32 {
    if data.is_null() || len == 0 {
        return -22;
    }
    let _guard = lock();
    let s = &mut *state();
    if !s.ready {
        return -19;
    }
    poll_and_refill(s);

    let data = core::slice::from_raw_parts(data, len as usize);
    // Only whole stereo frames (4 bytes) are copied so the left/right
    // pairing never shifts.
    let mut copied = 0usize;
    while copied + 4 <= data.len() {
        if s.capacity - s.used < 4 {
            break;
        }
        let tail = s.tail;
        ptr::copy_nonoverlapping(data.as_ptr().add(copied), s.dma.add(tail), 4);
        s.tail = ring_advance(tail, 4, s.capacity);
        s.used += 4;
        copied += 4;
    }

    poll_and_refill(s);
    copied as i32
}

unsafe extern "C" fn ops_start() -> i32 {
    let _guard = lock();
    let s = &mut *state();
    if !s.ready {
        return -19;
    }
    dsp_write(s.base, CMD_SPEAKER_ON);
    dsp_set_rate(s.base, SAMPLE_RATE);
    poll_and_refill(s);
    0
}

unsafe extern "C" fn ops_stop() -> i32 {
    let _guard = lock();
    let s = &mut *state();
    if !s.ready {
        return -19;
    }
    halt_locked(s);
    s.head = 0;
    s.tail = 0;
    s.used = 0;
    0
}

unsafe extern "C" fn ops_set_volume(volume: u8) -> i32 {
    let _guard = lock();
    let s = &mut *state();
    s.volume = volume;
    if s.ready {
        apply_volume(s.base, volume);
    }
    0
}

unsafe extern "C" fn ops_get_volume() -> u8 {
    let _guard = lock();
    (*state()).volume
}

unsafe extern "C" fn ops_is_streaming() -> i32 {
    let _guard = lock();
    (*state()).armed as i32
}

unsafe extern "C" fn ops_position() -> u32 {
    let _guard = lock();
    let s = &mut *state();
    if !s.ready {
        return 0;
    }
    poll_and_refill(s);
    s.played
}

unsafe extern "C" fn ops_quiesce() -> i32 {
    let _guard = lock();
    halt_locked(&mut *state());
    0
}

unsafe extern "C" fn ops_release() -> i32 {
    let _guard = lock();
    release_hw_locked(&mut *state());
    0
}

const SINK_NAME: &[u8] = b"SB16";

static OPS: AudioOpsV1 = AudioOpsV1 {
    version: 1,
    size: AUDIO_OPS_SIZE,
    name: SINK_NAME.as_ptr(),
    name_len: SINK_NAME.len() as u32,
    caps: 0,
    priority: 40,
    probe: Some(ops_probe),
    submit_pcm: Some(ops_submit_pcm),
    start: Some(ops_start),
    stop: Some(ops_stop),
    set_volume: Some(ops_set_volume),
    get_volume: Some(ops_get_volume),
    is_streaming: Some(ops_is_streaming),
    position: Some(ops_position),
    quiesce: Some(ops_quiesce),
    release: Some(ops_release),
    reserved: [0; 4],
};

// ---- APDRV entry points ----

/// ISA card: no PCI ID to match, so probing happens in `driver_init`.
#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let _ = handle;
    PROBE_NOMATCH
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    if unsafe { hardware_init() } {
        match audio_pcm_register(&OPS) {
            Some(slot) => {
                SLOT.store(slot, Ordering::Release);
                log("SB16: registered PCM sink (16-bit stereo, 44.1 kHz, DMA 5)\n");
            }
            None => {
                log("SB16: audio_pcm_register failed\n");
                let _guard = lock();
                unsafe { release_hw_locked(&mut *state()) };
            }
        }
    } else {
        log("SB16: no Sound Blaster 16 detected at I/O 0x220\n");
    }
    0
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    let slot = SLOT.swap(u32::MAX, Ordering::AcqRel);
    if slot != u32::MAX {
        // Unregister runs the sink's quiesce + release callbacks.
        let _ = audio_pcm_unregister(slot);
    } else {
        let _guard = lock();
        unsafe { release_hw_locked(&mut *state()) };
    }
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
    let _guard = lock();
    unsafe { halt_locked(&mut *state()) };
    0
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

aegis_driver_sdk::apdrv_module! {
    caps: CAP_AUDIO | CAP_PCI | CAP_DMA_COHERENT,
    flags: 0,
    matches: [],
}
