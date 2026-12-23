//! Ensoniq AudioPCI ES1370 audio driver - Aegis64 APDRV module.
//!
//! Port of the kernel-resident driver `src/drivers/audio_es1370.rs` to the
//! APDRV ABI v3 module surface. The module registers an [`AudioOpsV1`] PCM
//! sink with the kernel audio facade (`audio_register`, `CAP_AUDIO`) and
//! drives the ES1370 DAC2 engine in looping mode over a 64 KiB coherent DMA
//! ring.
//!
//! The ES1370 (PCI `1274:5000`) exposes a 256-port I/O BAR. Playback uses
//! DAC2 (the general-purpose PCM output channel) in looping mode; the frame
//! counter is the only position source. The codec is an AK4531, AC'97-like
//! but not register compatible: register 0x10 carries an 8-bit index in
//! bits 15:8 and 8-bit data in bits 7:0, and the status register reports
//! when a write may be issued.
//!
//! All kernel services are reached through the stable import surface
//! declared below; the register/ring logic is preserved from the
//! compiled-in driver. Register semantics were checked there against QEMU's
//! `hw/audio/es1370.c` and the Linux `ens1370.c` / `ak4531_codec.c` drivers.

#![no_std]
#![no_main]

use aegis_driver_sdk::*;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

// ---- Kernel driver ABI imports (x86 port I/O; not wrapped by the SDK) ----

extern "C" {
    fn port_read_u8(port: u16) -> u8;
    fn port_read_u32(port: u16) -> u32;
    fn port_write_u16(port: u16, value: u16);
    fn port_write_u32(port: u16, value: u32);
}

// ---- PCI identifiers ----
const ENSONIQ_VENDOR: u16 = 0x1274;
const ES1370_DEVICE: u16 = 0x5000;

// ---- Direct registers (BAR0) ----
const REG_CONTROL: u16 = 0x00;
const REG_STATUS: u16 = 0x04;
const REG_MEMPAGE: u16 = 0x0C;
const REG_CODEC: u16 = 0x10;
const REG_SERIAL_CONTROL: u16 = 0x20;
const REG_DAC2_SCOUNT: u16 = 0x28;
/// DAC2 frame address on memory page 0x0c.
const REG_PAGE_FRAME_ADDR: u16 = 0x38;
/// DAC2 frame count / current count on memory page 0x0c.
const REG_PAGE_FRAME_CNT: u16 = 0x3C;

const MEMPAGE_DAC: u32 = 0x0C;

// Control register bits.
const CTRL_PCLKDIV: u32 = 0x1FFF_0000;
const CTRL_SH_PCLKDIV: u32 = 16;
const CTRL_DAC2_EN: u32 = 0x0000_0020;
const CTRL_CDC_EN: u32 = 0x0000_0002;

// Serial interface control bits (DAC2 / "P2" channel).
const SCTRL_P2_END_INC: u32 = 0x0038_0000;
const SCTRL_SH_P2ENDINC: u32 = 19;
const SCTRL_P2_ST_INC: u32 = 0x0007_0000;
const SCTRL_P2_LOOP_SEL: u32 = 0x0000_4000;
const SCTRL_P2_PAUSE: u32 = 0x0000_1000;
const SCTRL_P2_INT_EN: u32 = 0x0000_0200;
const SCTRL_P2_FMT: u32 = 0x0000_000C;
const SCTRL_SH_P2FMT: u32 = 2;
/// 16-bit stereo.
const SCTRL_FMT_16BIT_STEREO: u32 = 0x03;

// Status register bits.
const STAT_CSTAT: u32 = 0x0000_0400;

// AK4531 codec registers.
const AK4531_LMASTER: u8 = 0x00;
const AK4531_RMASTER: u8 = 0x01;
const AK4531_LVOICE: u8 = 0x02;
const AK4531_RVOICE: u8 = 0x03;
const AK4531_OUT_SW2: u8 = 0x11;
const AK4531_RESET: u8 = 0x16;
const AK4531_CLOCK: u8 = 0x17;

/// PCM playback switch bits in the AK4531 output mixer (left/right DAC).
const AK4531_PCM_SWITCH: u8 = 0x0C;

/// Size of the coherent playback ring in bytes.
const DMA_BYTES: usize = 64 * 1024;
/// Ring size in 32-bit words, the unit of the frame count registers.
const DMA_DWORDS: u32 = (DMA_BYTES / 4) as u32;
/// Nominal playback rate; PCLKDIV yields 48662 Hz for this value.
const SAMPLE_RATE: u32 = 48_000;
/// Reference clock feeding the DAC2/ADC rate divider.
const REF_CLOCK: u32 = 1_411_200;
/// Bound on codec write polling.
const CODEC_SPINS: u32 = 100_000;
/// Bound on control-register readback polling.
const CTRL_SPINS: u32 = 10_000;

// ---- Port I/O helpers ----

#[inline(always)]
unsafe fn inl(io: u16, reg: u16) -> u32 {
    port_read_u32(io.wrapping_add(reg))
}

#[inline(always)]
unsafe fn outl(io: u16, reg: u16, value: u32) {
    port_write_u32(io.wrapping_add(reg), value)
}

#[inline(always)]
unsafe fn outw(io: u16, reg: u16, value: u16) {
    port_write_u16(io.wrapping_add(reg), value)
}

fn delay_us(us: u32) {
    // Port 0x80 I/O cycles are the historical x86 delay primitive.
    for _ in 0..us {
        unsafe {
            let _ = port_read_u8(0x80);
        }
    }
}

// ---- Driver state ----

struct Es1370State {
    io: u16,
    dma: *mut u8,
    dma_phys: u64,
    write_pos: usize,
    queued: usize,
    last_pos: usize,
    volume: u8,
    running: bool,
    ready: bool,
    codec: [u8; 0x20],
}

// The DMA pointer is fixed for the lifetime of the driver and all access goes
// through the module spinlock.
unsafe impl Send for Es1370State {}

impl Es1370State {
    const fn new() -> Self {
        Self {
            io: 0,
            dma: core::ptr::null_mut(),
            dma_phys: 0,
            write_pos: 0,
            queued: 0,
            last_pos: 0,
            volume: 255,
            running: false,
            ready: false,
            codec: [0; 0x20],
        }
    }
}

static mut STATE: Es1370State = Es1370State::new();
static LOCK: AtomicBool = AtomicBool::new(false);
static REGISTERED_SLOT: AtomicU32 = AtomicU32::new(u32::MAX);

struct StateGuard;

impl Drop for StateGuard {
    fn drop(&mut self) {
        LOCK.store(false, Ordering::Release);
    }
}

impl core::ops::Deref for StateGuard {
    type Target = Es1370State;

    fn deref(&self) -> &Es1370State {
        unsafe { &*core::ptr::addr_of!(STATE) }
    }
}

impl core::ops::DerefMut for StateGuard {
    fn deref_mut(&mut self) -> &mut Es1370State {
        unsafe { &mut *core::ptr::addr_of_mut!(STATE) }
    }
}

fn lock_state() -> StateGuard {
    while LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    StateGuard
}

// ---- Codec (AK4531) ----

/// PCLKDIV value for a DAC2/ADC sample rate.
fn pclk_div(rate: u32) -> u32 {
    if rate == 0 {
        return 0x1FFF;
    }
    ((REF_CLOCK + rate / 2) / rate)
        .saturating_sub(2)
        .min(0x1FFF)
}

/// AK4531 attenuation byte for a 0..=255 user volume. The codec attenuates
/// with larger values (0 = 0 dB, 0x1f = -62 dB) and bit 7 mutes.
fn attenuation(volume: u8) -> u8 {
    let atten = (((255 - volume as u32) * 0x1F) / 255) as u8;
    if volume == 0 {
        atten | 0x80
    } else {
        atten
    }
}

/// Write one AK4531 register through the ES1370 codec port.
///
/// The status register reports a codec access in progress; the wait is
/// bounded and a timed-out write is dropped rather than stalling the kernel.
fn codec_write(state: &mut Es1370State, reg: u8, value: u8) {
    let mut spins = CODEC_SPINS;
    while spins > 0 {
        if unsafe { inl(state.io, REG_STATUS) } & STAT_CSTAT == 0 {
            break;
        }
        spins -= 1;
        core::hint::spin_loop();
    }
    if spins == 0 {
        return;
    }
    unsafe { outw(state.io, REG_CODEC, ((reg as u16) << 8) | value as u16) };
    if let Some(slot) = state.codec.get_mut(reg as usize & 0x1f) {
        *slot = value;
    }
}

fn init_codec(state: &mut Es1370State) {
    codec_write(state, AK4531_RESET, 0x03); // power up, no reset
    delay_us(100);
    codec_write(state, AK4531_CLOCK, 0x00);
    let atten = attenuation(state.volume);
    codec_write(state, AK4531_LMASTER, atten);
    codec_write(state, AK4531_RMASTER, atten);
    codec_write(state, AK4531_LVOICE, atten);
    codec_write(state, AK4531_RVOICE, atten);
    // Unmute the PCM DAC into the output mixer.
    let switches = state
        .codec
        .get(AK4531_OUT_SW2 as usize)
        .copied()
        .unwrap_or(0)
        | AK4531_PCM_SWITCH;
    codec_write(state, AK4531_OUT_SW2, switches);
}

// ---- DAC2 engine ----

/// Silence the ring. Called only when the queue drains or is overrun so that a
/// wrap of the looping engine cannot replay samples from a previous lap.
fn silence_ring(state: &Es1370State) {
    if !state.dma.is_null() {
        unsafe { core::ptr::write_bytes(state.dma, 0, DMA_BYTES) };
    }
}

/// Fold the engine's current frame counter into the software ring bookkeeping
/// and return the current play offset in bytes (0..DMA_BYTES).
///
/// QEMU and the ES1370 both keep a 16-bit current dword index in the high half
/// of the frame count register, wrapping at the programmed ring size. The
/// delta since the last sample is what the engine consumed; if it exceeds the
/// queued bytes the engine has underrun and the queue is resynchronised to the
/// play head.
fn sample_engine(state: &mut Es1370State) -> usize {
    unsafe {
        outl(state.io, REG_MEMPAGE, MEMPAGE_DAC);
        let frame = inl(state.io, REG_PAGE_FRAME_CNT);
        let pos = (((frame >> 16) as usize) << 2) % DMA_BYTES;
        let delta = pos.wrapping_sub(state.last_pos) & (DMA_BYTES - 1);
        let had_queued = state.queued > 0;
        if delta > state.queued {
            if had_queued {
                silence_ring(state);
            }
            state.queued = 0;
            state.write_pos = pos;
        } else {
            state.queued -= delta;
            if had_queued && state.queued == 0 {
                silence_ring(state);
                state.write_pos = pos;
            }
        }
        state.last_pos = pos;
        pos
    }
}

/// Enable the DAC2 engine and release its pause bit. Caller holds the lock.
fn start_locked(state: &mut Es1370State) {
    if !state.ready || state.running || state.queued == 0 {
        return;
    }
    let io = state.io;
    let rate_div = pclk_div(SAMPLE_RATE);
    let control = unsafe { inl(io, REG_CONTROL) };
    let serial_ctrl = unsafe { inl(io, REG_SERIAL_CONTROL) };
    let serial_ctrl = (serial_ctrl
        & !(SCTRL_P2_PAUSE
            | SCTRL_P2_LOOP_SEL
            | SCTRL_P2_INT_EN
            | SCTRL_P2_FMT
            | SCTRL_P2_END_INC
            | SCTRL_P2_ST_INC))
        | (SCTRL_FMT_16BIT_STEREO << SCTRL_SH_P2FMT)
        | (2 << SCTRL_SH_P2ENDINC);
    unsafe {
        outl(io, REG_CONTROL, control & !CTRL_DAC2_EN);
        outl(io, REG_MEMPAGE, MEMPAGE_DAC);
        outl(io, REG_PAGE_FRAME_ADDR, state.dma_phys as u32);
        outl(io, REG_PAGE_FRAME_CNT, DMA_DWORDS - 1);
        outl(io, REG_DAC2_SCOUNT, DMA_DWORDS - 1);
        outl(io, REG_SERIAL_CONTROL, serial_ctrl);
        outl(
            io,
            REG_CONTROL,
            (control & !CTRL_PCLKDIV) | (rate_div << CTRL_SH_PCLKDIV) | CTRL_DAC2_EN,
        );
    }
    state.running = true;
    state.last_pos = 0;
}

/// Pause DAC2, disable the engine and reset the ring bookkeeping.
fn stop_locked(state: &mut Es1370State) {
    if !state.ready {
        return;
    }
    let io = state.io;
    unsafe {
        let control = inl(io, REG_CONTROL);
        outl(io, REG_CONTROL, control & !CTRL_DAC2_EN);
        let serial_ctrl = inl(io, REG_SERIAL_CONTROL);
        outl(io, REG_SERIAL_CONTROL, serial_ctrl | SCTRL_P2_PAUSE);
    }
    // Bounded wait until the enable bit reads back clear.
    let mut spins = CTRL_SPINS;
    while spins > 0 && unsafe { inl(io, REG_CONTROL) } & CTRL_DAC2_EN != 0 {
        spins -= 1;
        core::hint::spin_loop();
    }
    silence_ring(state);
    state.write_pos = 0;
    state.queued = 0;
    state.last_pos = 0;
    state.running = false;
}

/// Stop the engine and release the coherent ring. Idempotent.
fn release_locked(state: &mut Es1370State) {
    stop_locked(state);
    if !state.dma.is_null() {
        dma_free(state.dma, DMA_BYTES as u64);
        state.dma = core::ptr::null_mut();
        state.dma_phys = 0;
    }
    state.ready = false;
    state.codec = [0; 0x20];
}

// ---- AudioOpsV1 callbacks ----

unsafe extern "C" fn ops_submit_pcm(data: *const u8, len: u32) -> i32 {
    if data.is_null() || len == 0 {
        return 0;
    }
    let samples = core::slice::from_raw_parts(data, len as usize);
    let mut state = lock_state();
    if !state.ready {
        return 0;
    }
    if state.running {
        sample_engine(&mut state);
    }
    let space = DMA_BYTES.saturating_sub(state.queued);
    let mut copied = 0usize;
    while copied + 2 <= samples.len() && copied < space {
        unsafe {
            core::ptr::copy_nonoverlapping(
                samples.as_ptr().add(copied),
                state.dma.add(state.write_pos),
                2,
            );
        }
        state.write_pos = (state.write_pos + 2) % DMA_BYTES;
        state.queued += 2;
        copied += 2;
    }
    if !state.running && state.queued > 0 {
        start_locked(&mut state);
    }
    copied as i32
}

unsafe extern "C" fn ops_start() -> i32 {
    let mut state = lock_state();
    start_locked(&mut state);
    0
}

unsafe extern "C" fn ops_stop() -> i32 {
    let mut state = lock_state();
    stop_locked(&mut state);
    0
}

unsafe extern "C" fn ops_set_volume(volume: u8) -> i32 {
    let mut state = lock_state();
    state.volume = volume;
    if !state.ready {
        return 0;
    }
    let atten = attenuation(volume);
    codec_write(&mut state, AK4531_LMASTER, atten);
    codec_write(&mut state, AK4531_RMASTER, atten);
    codec_write(&mut state, AK4531_LVOICE, atten);
    codec_write(&mut state, AK4531_RVOICE, atten);
    0
}

unsafe extern "C" fn ops_get_volume() -> u8 {
    lock_state().volume
}

unsafe extern "C" fn ops_is_streaming() -> i32 {
    lock_state().running as i32
}

unsafe extern "C" fn ops_position() -> u32 {
    let mut state = lock_state();
    if !state.ready || !state.running {
        return 0;
    }
    sample_engine(&mut state) as u32
}

unsafe extern "C" fn ops_quiesce() -> i32 {
    let mut state = lock_state();
    stop_locked(&mut state);
    0
}

unsafe extern "C" fn ops_release() -> i32 {
    let mut state = lock_state();
    release_locked(&mut state);
    0
}

// ---- AudioOpsV1 table ----

static AUDIO_NAME: [u8; 6] = *b"es1370";

static AUDIO_OPS: AudioOpsV1 = AudioOpsV1 {
    version: 1,
    size: AUDIO_OPS_SIZE,
    name: AUDIO_NAME.as_ptr(),
    name_len: AUDIO_NAME.len() as u32,
    caps: 0,
    priority: 60,
    probe: None,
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

// ---- APDRV lifecycle entry points ----

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let ids = dev_id(handle);
    let vendor = (ids[0] & 0xFFFF) as u16;
    let device = (ids[0] >> 16) as u16;
    if vendor != ENSONIQ_VENDOR || device != ES1370_DEVICE {
        return PROBE_NOMATCH;
    }
    if lock_state().ready {
        return PROBE_OK;
    }

    // BAR0 is the 256-port register window and must be port I/O.
    let (kind, addr) = dev_bar(handle, 0);
    if kind != 1 || addr == 0 || addr > u16::MAX as u64 - 0xFF {
        log("ES1370: BAR0 is not a usable I/O aperture\n");
        return -19;
    }
    let loc = dev_loc(handle);
    if loc == 0 {
        return -19;
    }
    enable_bus_mastering(loc);

    let mut dma_phys = 0u64;
    let dma = dma_alloc(DMA_BYTES as u64, &mut dma_phys);
    if dma.is_null() {
        log("ES1370: DMA allocation failed\n");
        return -12;
    }
    if dma_phys > u32::MAX as u64 {
        log("ES1370: DMA buffer above 4 GiB, skipped\n");
        dma_free(dma, DMA_BYTES as u64);
        return -19;
    }

    {
        let mut state = lock_state();
        state.io = addr as u16;
        state.dma = dma;
        state.dma_phys = dma_phys;
        state.write_pos = 0;
        state.queued = 0;
        state.last_pos = 0;
        state.running = false;
        state.codec = [0; 0x20];

        let io = state.io;
        let rate_div = pclk_div(SAMPLE_RATE);
        let control = CTRL_CDC_EN | ((rate_div << CTRL_SH_PCLKDIV) & CTRL_PCLKDIV);
        let serial_ctrl = SCTRL_P2_PAUSE
            | (SCTRL_FMT_16BIT_STEREO << SCTRL_SH_P2FMT)
            | (2 << SCTRL_SH_P2ENDINC);

        // Quiesce both engines and the codec link before programming.
        unsafe {
            outl(io, REG_CONTROL, control);
            outl(io, REG_SERIAL_CONTROL, SCTRL_P2_PAUSE);
        }

        init_codec(&mut state);

        // Clear the ring so an early wrap cannot replay random memory.
        silence_ring(&state);

        // Program the looping DAC2 ring while the channel is paused.
        unsafe {
            outl(io, REG_MEMPAGE, MEMPAGE_DAC);
            outl(io, REG_PAGE_FRAME_ADDR, dma_phys as u32);
            outl(io, REG_PAGE_FRAME_CNT, DMA_DWORDS - 1);
            outl(io, REG_DAC2_SCOUNT, DMA_DWORDS - 1);
            outl(io, REG_SERIAL_CONTROL, serial_ctrl);
            outl(io, REG_CONTROL, control);
        }
        state.ready = true;
    }

    match audio_pcm_register(&AUDIO_OPS) {
        Some(slot) => {
            REGISTERED_SLOT.store(slot, Ordering::Release);
            log("ES1370: registered PCM sink es1370\n");
            PROBE_OK
        }
        None => {
            log("ES1370: audio_register failed\n");
            release_locked(&mut lock_state());
            -5
        }
    }
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    let slot = REGISTERED_SLOT.swap(u32::MAX, Ordering::AcqRel);
    if slot != u32::MAX {
        let _ = audio_pcm_unregister(slot);
    }
    release_locked(&mut lock_state());
    0
}

#[no_mangle]
pub extern "C" fn apdrv_remove(handle: u32) -> i32 {
    let _ = handle;
    driver_fini()
}

#[no_mangle]
pub extern "C" fn apdrv_suspend(handle: u32, state: u32) -> i32 {
    let _ = (handle, state);
    stop_locked(&mut lock_state());
    0
}

#[no_mangle]
pub extern "C" fn apdrv_resume(handle: u32) -> i32 {
    let _ = handle;
    start_locked(&mut lock_state());
    0
}

#[no_mangle]
pub extern "C" fn apdrv_shutdown(handle: u32) -> i32 {
    let _ = handle;
    driver_fini()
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
    matches: [
        (match_vendor_device(0x1274, 0x5000)),
    ],
}
