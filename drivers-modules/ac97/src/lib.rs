//! Intel AC'97 audio controller driver (APDRV ABI v3).
//!
//! Port of the kernel's native AC'97 backend (`src/drivers/audio_ac97.rs`)
//! into a loadable driver module.  The controller is matched through the
//! ABI v3 match table (the PCI ID list of the kernel driver), the two I/O
//! BARs are resolved through `dev_get_bar`, and the PCM sink is exported to
//! the kernel audio facade through `audio_register` as an `AudioOpsV1`
//! table.
//!
//! The port keeps the kernel driver's register logic: NAM codec access
//! through the AC'97 semaphore, cold reset + codec reset, 48 kHz 16-bit
//! stereo playback with variable-rate audio, and a single-descriptor
//! bus-master PCM-out ring in coherent DMA memory.  Kernel-only services
//! (PurpleDetect registration, serial console, its own spinlock type) are
//! replaced by the module equivalents (log import, atomic spinlock).
//!
//! Capabilities: `CAP_PCI` (device handles and port I/O), `CAP_DMA_COHERENT`
//! (BDL + playback ring) and `CAP_AUDIO` (`audio_register`).

#![no_std]
#![no_main]

use aegis_driver_sdk::*;
use core::ptr;
use core::sync::atomic::{AtomicBool, Ordering};

// ---- Kernel driver ABI imports used directly (not wrapped by the SDK) ----

extern "C" {
    fn port_read_u8(port: u16) -> u8;
    fn port_read_u16(port: u16) -> u16;
    fn port_read_u32(port: u16) -> u32;
    fn port_write_u8(port: u16, value: u8);
    fn port_write_u16(port: u16, value: u16);
    fn port_write_u32(port: u16, value: u32);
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
unsafe fn inl(port: u16) -> u32 {
    port_read_u32(port)
}

#[inline(always)]
unsafe fn outb(port: u16, value: u8) {
    port_write_u8(port, value)
}

#[inline(always)]
unsafe fn outw(port: u16, value: u16) {
    port_write_u16(port, value)
}

#[inline(always)]
unsafe fn outl(port: u16, value: u32) {
    port_write_u32(port, value)
}

// ---- NAM (codec) register offsets ----
const AC97_REG_RESET: u16 = 0x00;
const AC97_REG_MASTER_VOL: u16 = 0x02;
const AC97_REG_PCM_OUT_VOL: u16 = 0x18;
const AC97_REG_EXT_AUDIO_CTRL: u16 = 0x2A;
const AC97_REG_PCM_DAC_RATE: u16 = 0x2C;

/// Variable Rate Audio enable in the Extended Audio Control/Status register.
const AC97_EAC_VRA: u16 = 0x0001;
/// Variable Rate Mic enable.
const AC97_EAC_VRM: u16 = 0x0002;

// ---- NABM (bus master) register offsets ----
const PO_BDBAR: u16 = 0x10;
#[allow(dead_code)] // register-map completeness (same set as the kernel driver)
const PO_CIV: u16 = 0x14;
const PO_LVI: u16 = 0x15;
const PO_SR: u16 = 0x16;
const PO_PICB: u16 = 0x18;
const PO_CR: u16 = 0x1B;
const GLOB_CNT: u16 = 0x2C;
const GLOB_STA: u16 = 0x30;
const ACC_SEMA: u16 = 0x34;

// Control register bits.
const CR_RPBM: u8 = 0x01; // Run / pause bus master
const CR_RR: u8 = 0x02; // Reset registers
#[allow(dead_code)] // register-map completeness (same set as the kernel driver)
const CR_LVBIE: u8 = 0x04; // Last valid buffer interrupt enable
const CR_IOCE: u8 = 0x10; // Interrupt on completion enable

// Status register bits.
const SR_DCH: u16 = 0x01; // DMA controller halted
// The remaining status bits are kept for register-map completeness (same
// set as the kernel driver); completion is polled through SR_DCH.
#[allow(dead_code)]
const SR_CELV: u16 = 0x02; // Current index equals last valid
#[allow(dead_code)]
const SR_LVBCI: u16 = 0x04; // Last valid buffer completion interrupt
#[allow(dead_code)]
const SR_BCIS: u16 = 0x08; // Buffer completion interrupt status
#[allow(dead_code)]
const SR_FIFOE: u16 = 0x10; // FIFO error

// Global control bits.
#[allow(dead_code)] // register-map completeness (same set as the kernel driver)
const GC_WARM_RESET: u32 = 0x04;
const GC_COLD_RESET: u32 = 0x02;

// Global status: primary codec ready.
const GS_PCR: u32 = 0x0000_0100;

/// Bytes of coherent DMA memory used as the buffer descriptor list.
const BDL_BYTES: usize = 4096;
/// Bytes of coherent DMA memory used as the playback ring.
const DMA_BYTES: usize = 64 * 1024;
/// Playback rate configured on the codec.
const SAMPLE_RATE: u16 = 48_000;

/// PCM sink name exposed through `AudioOpsV1`.
const AUDIO_NAME: &[u8] = b"AC'97";

struct Ac97State {
    handle: u32,
    nam: u16,
    nabm: u16,
    bdl: *mut u8,
    bdl_phys: u64,
    dma: *mut u8,
    dma_phys: u64,
    write_pos: usize,
    queued: usize,
    bd_bytes: usize,
    volume: u8,
    running: bool,
    ready: bool,
}

impl Ac97State {
    const fn new() -> Self {
        Self {
            handle: 0,
            nam: 0,
            nabm: 0,
            bdl: ptr::null_mut(),
            bdl_phys: 0,
            dma: ptr::null_mut(),
            dma_phys: 0,
            write_pos: 0,
            queued: 0,
            bd_bytes: 0,
            volume: 255,
            running: false,
            ready: false,
        }
    }
}

static mut STATE: Ac97State = Ac97State::new();

fn state() -> *mut Ac97State {
    &raw mut STATE
}

/// Serializes every access to the codec, the bus-master registers and the
/// shared playback ring state.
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

fn delay_us(us: u32) {
    // Port 0x80 I/O cycles are the historical x86 delay primitive; each
    // cycle is roughly a microsecond on the machines this kernel targets.
    for _ in 0..us {
        unsafe { outb(0x80, 0) }
    }
}

/// Read a 16-bit AC'97 codec register through the NAM window.
///
/// The codec access semaphore (CAS) must be free before touching the codec;
/// on timeout we read register 0 to clear a stuck semaphore (the same
/// recovery the Linux driver uses) and proceed.
fn codec_read(nam: u16, nabm: u16, reg: u16) -> u16 {
    let mut spins = 100_000u32;
    while unsafe { inb(nabm + ACC_SEMA) } & 1 != 0 && spins > 0 {
        spins -= 1;
        core::hint::spin_loop();
    }
    if spins == 0 {
        let _ = unsafe { inw(nam) };
    }
    unsafe { inw(nam + reg) }
}

fn codec_write(nam: u16, nabm: u16, reg: u16, value: u16) {
    let mut spins = 100_000u32;
    while unsafe { inb(nabm + ACC_SEMA) } & 1 != 0 && spins > 0 {
        spins -= 1;
        core::hint::spin_loop();
    }
    if spins == 0 {
        let _ = unsafe { inw(nam) };
    }
    unsafe { outw(nam + reg, value) }
}

/// Map a 0..=255 user volume onto the AC'97 6-bit attenuation field
/// (0 = 0 dB, 0x3F = -94.5 dB) for both channels, mute cleared.
fn volume_word(volume: u8) -> u16 {
    let atten = (((255 - volume as u32) * 0x3F) / 255) as u16;
    let gain = 0x3F - atten; // register value grows with attenuation
    (gain << 8) | gain
}

// ---- Bus-master playback engine (all callers hold `LOCK`) ----

fn start_engine(state: &mut Ac97State) {
    if !state.ready || state.queued == 0 {
        return;
    }
    // Play exactly what has been queued (16-bit samples, 2 bytes each).
    let bd_bytes = state.queued.min(DMA_BYTES) & !1;
    if bd_bytes == 0 {
        return;
    }
    state.bd_bytes = bd_bytes;
    let samples = (bd_bytes / 2) as u32;
    unsafe {
        // One descriptor covering the whole ring.
        let entry = state.bdl as *mut u32;
        ptr::write_volatile(entry, (state.dma_phys & 0xFFFF_FFF0) as u32);
        ptr::write_volatile(entry.add(1), samples & 0xFFFF);
        outl(state.nabm + PO_BDBAR, (state.bdl_phys & 0xFFFF_FFF0) as u32);
        outb(state.nabm + PO_LVI, 0);
        outb(state.nabm + PO_CR, CR_RPBM | CR_IOCE);
    }
    state.running = true;
}

fn stop_engine(state: &mut Ac97State) {
    if !state.ready {
        return;
    }
    unsafe {
        outb(state.nabm + PO_CR, 0);
        // Wait for the DMA engine to halt (bounded).
        let mut spins = 100_000u32;
        while spins > 0 && inw(state.nabm + PO_SR) & SR_DCH == 0 {
            spins -= 1;
            core::hint::spin_loop();
        }
        outb(state.nabm + PO_CR, CR_RR);
    }
    state.running = false;
    state.write_pos = 0;
    state.queued = 0;
}

fn submit_pcm(state: &mut Ac97State, data: &[u8]) -> usize {
    if !state.ready {
        return 0;
    }
    let space = DMA_BYTES - state.queued.min(DMA_BYTES);
    let mut copied = 0usize;
    while copied + 2 <= data.len() && copied < space {
        let dst = state.write_pos;
        unsafe {
            ptr::copy_nonoverlapping(data.as_ptr().add(copied), state.dma.add(dst), 2);
        }
        state.write_pos = (state.write_pos + 2) % DMA_BYTES;
        copied += 2;
        state.queued += 2;
    }

    // Kick the engine when it is idle and we now have data.
    if !state.running && state.queued > 0 {
        start_engine(state);
    } else if state.running {
        // Restart if the engine halted (end of the descriptor). Everything in
        // the descriptor was consumed: compact the still-unplayed tail to the
        // front of the ring so playback resumes with fresh data, never with
        // already-played samples.
        let sr = unsafe { inw(state.nabm + PO_SR) };
        if sr & SR_DCH != 0 {
            state.running = false;
            state.queued = state.queued.saturating_sub(state.bd_bytes);
            if state.queued > 0 {
                let start = (state.write_pos + DMA_BYTES - state.queued) % DMA_BYTES;
                let first = (DMA_BYTES - start).min(state.queued);
                unsafe {
                    ptr::copy(state.dma.add(start), state.dma, first);
                    if first < state.queued {
                        ptr::copy(state.dma, state.dma.add(first), state.queued - first);
                    }
                }
                state.write_pos = state.queued;
            } else {
                state.write_pos = 0;
            }
            if state.queued > 0 {
                start_engine(state);
            }
        }
    }
    copied
}

fn position(state: &Ac97State) -> u32 {
    if !state.ready || !state.running {
        return 0;
    }
    let remaining = unsafe { inw(state.nabm + PO_PICB) } as u32;
    let total_samples = (state.bd_bytes / 2) as u32;
    total_samples.saturating_sub(remaining) * 2
}

/// Stop the engine and release every DMA allocation owned by the state.
unsafe fn release_state(state: &mut Ac97State) {
    if state.ready {
        stop_engine(state);
    }
    if !state.bdl.is_null() {
        dma_free(state.bdl, BDL_BYTES as u64);
        state.bdl = ptr::null_mut();
        state.bdl_phys = 0;
    }
    if !state.dma.is_null() {
        dma_free(state.dma, DMA_BYTES as u64);
        state.dma = ptr::null_mut();
        state.dma_phys = 0;
    }
    state.ready = false;
    state.running = false;
    state.write_pos = 0;
    state.queued = 0;
    state.bd_bytes = 0;
    state.handle = 0;
}

// ---- AudioOpsV1 callbacks (kernel audio facade) ----

unsafe extern "C" fn ops_probe() -> i32 {
    let _guard = lock();
    if (*state()).ready {
        0
    } else {
        -19 // ENODEV
    }
}

unsafe extern "C" fn ops_submit_pcm(data: *const u8, len: u32) -> i32 {
    if data.is_null() || (len as usize) < 2 {
        return 0;
    }
    let slice = core::slice::from_raw_parts(data, len as usize);
    let _guard = lock();
    submit_pcm(&mut *state(), slice) as i32
}

unsafe extern "C" fn ops_start() -> i32 {
    let _guard = lock();
    start_engine(&mut *state());
    0
}

unsafe extern "C" fn ops_stop() -> i32 {
    let _guard = lock();
    stop_engine(&mut *state());
    0
}

unsafe extern "C" fn ops_set_volume(volume: u8) -> i32 {
    let _guard = lock();
    let state = &mut *state();
    state.volume = volume;
    if state.ready {
        let word = volume_word(volume);
        codec_write(state.nam, state.nabm, AC97_REG_MASTER_VOL, word);
        codec_write(state.nam, state.nabm, AC97_REG_PCM_OUT_VOL, word);
    }
    0
}

unsafe extern "C" fn ops_get_volume() -> u8 {
    let _guard = lock();
    (*state()).volume
}

unsafe extern "C" fn ops_is_streaming() -> i32 {
    let _guard = lock();
    (*state()).running as i32
}

unsafe extern "C" fn ops_position() -> u32 {
    let _guard = lock();
    position(&*state())
}

unsafe extern "C" fn ops_quiesce() -> i32 {
    let _guard = lock();
    stop_engine(&mut *state());
    0
}

unsafe extern "C" fn ops_release() -> i32 {
    let _guard = lock();
    release_state(&mut *state());
    0
}

/// PCM sink exported to the kernel audio facade through `audio_register`.
static AUDIO_OPS: AudioOpsV1 = AudioOpsV1 {
    version: 1,
    size: AUDIO_OPS_SIZE,
    name: AUDIO_NAME.as_ptr(),
    name_len: AUDIO_NAME.len() as u32,
    caps: 0,
    priority: 50,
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

/// Audio registry slot returned by `audio_register`, `u32::MAX` when
/// unregistered.
static mut REGISTERED_SLOT: u32 = u32::MAX;

// ---- Hardware bring-up ----

/// Cold-reset the AC link, configure the codec for 48 kHz 16-bit stereo and
/// allocate the BDL + playback ring.  Commits the state only on success.
unsafe fn probe_hw(handle: u32, nam: u16, nabm: u16) -> i32 {
    // Cold-reset the AC-link, then release the reset.
    outl(nabm + GLOB_CNT, GC_COLD_RESET);
    delay_us(2_000);
    outl(nabm + GLOB_CNT, 0);
    delay_us(2_000);

    // Codec reset (NAM register 0) and settle.
    codec_write(nam, nabm, AC97_REG_RESET, 0);
    delay_us(20_000);

    let glob_sta = inl(nabm + GLOB_STA);
    if glob_sta & GS_PCR == 0 {
        log("AC97: codec not ready (no primary codec)\n");
        return -19; // ENODEV
    }

    // Enable variable-rate audio, program 48 kHz, unmute.
    let ext = codec_read(nam, nabm, AC97_REG_EXT_AUDIO_CTRL);
    codec_write(
        nam,
        nabm,
        AC97_REG_EXT_AUDIO_CTRL,
        ext | AC97_EAC_VRA | AC97_EAC_VRM,
    );
    codec_write(nam, nabm, AC97_REG_PCM_DAC_RATE, SAMPLE_RATE);
    codec_write(nam, nabm, AC97_REG_MASTER_VOL, 0x0000);
    codec_write(nam, nabm, AC97_REG_PCM_OUT_VOL, 0x0000);
    delay_us(5_000);

    // Coherent DMA: one buffer-descriptor page plus the playback ring.
    let mut bdl_phys = 0u64;
    let bdl = dma_alloc(BDL_BYTES as u64, &mut bdl_phys);
    if bdl.is_null() {
        log("AC97: buffer descriptor list allocation failed\n");
        return -12; // ENOMEM
    }
    let mut dma_phys = 0u64;
    let dma = dma_alloc(DMA_BYTES as u64, &mut dma_phys);
    if dma.is_null() {
        dma_free(bdl, BDL_BYTES as u64);
        log("AC97: playback ring allocation failed\n");
        return -12;
    }
    // The AC'97 bus-master engines take 32-bit addresses.
    if bdl_phys > u32::MAX as u64 || dma_phys > u32::MAX as u64 {
        dma_free(dma, DMA_BYTES as u64);
        dma_free(bdl, BDL_BYTES as u64);
        log("AC97: DMA buffer above the 32-bit address space\n");
        return -12;
    }
    ptr::write_bytes(bdl, 0, BDL_BYTES);
    ptr::write_bytes(dma, 0, DMA_BYTES);

    let _guard = lock();
    let state = &mut *state();
    state.handle = handle;
    state.nam = nam;
    state.nabm = nabm;
    state.bdl = bdl;
    state.bdl_phys = bdl_phys;
    state.dma = dma;
    state.dma_phys = dma_phys;
    state.write_pos = 0;
    state.queued = 0;
    state.bd_bytes = 0;
    state.running = false;
    state.ready = true;
    0
}

/// Best-effort teardown shared by `driver_fini` and the device lifecycle ops.
fn detach() {
    let slot = unsafe { REGISTERED_SLOT };
    if slot != u32::MAX {
        unsafe { REGISTERED_SLOT = u32::MAX };
        // `audio_unregister` invokes the table's quiesce + release callbacks;
        // it must run without the driver lock held.
        let _ = audio_pcm_unregister(slot);
    }
    let _guard = lock();
    unsafe { release_state(&mut *state()) };
}

fn remove_device(handle: u32) {
    {
        let _guard = lock();
        let state = unsafe { &*state() };
        if state.handle != 0 && state.handle != handle {
            return;
        }
    }
    detach();
}

// ---- APDRV entry points ----

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    // The PCM sink is registered from `driver_probe` once the controller is
    // up: `audio_register` runs `AudioOpsV1::probe` synchronously and rejects
    // the table if the hardware is not ready, and a registered module sink
    // takes precedence over the compiled-in backends.
    0
}

#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let ids = dev_id(handle);
    let vendor = (ids[0] & 0xFFFF) as u16;
    let device = (ids[0] >> 16) as u16;
    if !AC97_IDS.iter().any(|&(v, d)| v == vendor && d == device) {
        return PROBE_NOMATCH;
    }
    let loc = dev_loc(handle);
    if loc == 0 {
        return -19;
    }

    // Both BARs are I/O windows; a memory BAR is not supported.
    let (nam_kind, nam_addr) = dev_bar(handle, 0);
    let (nabm_kind, nabm_addr) = dev_bar(handle, 1);
    if nam_kind != 1 || nabm_kind != 1 {
        log("AC97: controller has unexpected memory BARs, skipped\n");
        return PROBE_NOMATCH;
    }
    let nam = (nam_addr & !3) as u16;
    let nabm = (nabm_addr & !3) as u16;
    if nam == 0 || nabm == 0 {
        return PROBE_NOMATCH;
    }

    {
        let _guard = lock();
        if unsafe { (*state()).ready } {
            // Single instance: a second controller is left alone.
            return PROBE_NOMATCH;
        }
    }

    enable_bus_mastering(loc);

    let rc = unsafe { probe_hw(handle, nam, nabm) };
    if rc != 0 {
        return rc;
    }

    // Register outside the driver lock: `audio_register` calls back into
    // `ops_probe`, which takes the lock.
    match audio_pcm_register(&AUDIO_OPS) {
        Some(slot) => {
            unsafe { REGISTERED_SLOT = slot };
            log_u64("AC97: PCM sink registered, slot=", slot as u64);
            PROBE_OK
        }
        None => {
            log("AC97: audio_register failed\n");
            let _guard = lock();
            unsafe { release_state(&mut *state()) };
            -5 // EIO
        }
    }
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    detach();
    0
}

#[no_mangle]
pub extern "C" fn apdrv_remove(handle: u32) -> i32 {
    remove_device(handle);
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
    remove_device(handle);
    0
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

// ---- ABI v3 metadata + match table ----
//
// One source of truth for the claimed PCI IDs: the same list drives the
// runtime re-check in `driver_probe` and the loader's match table.
macro_rules! ac97_module {
    ($($vendor:literal : $device:literal),* $(,)?) => {
        /// PCI identifiers claimed by this driver (vendor, device).
        const AC97_IDS: &[(u16, u16)] = &[ $( ($vendor, $device) ),* ];

        aegis_driver_sdk::apdrv_module! {
            caps: CAP_PCI | CAP_DMA_COHERENT | CAP_AUDIO,
            flags: 0,
            matches: [
                $( (match_vendor_device($vendor, $device)) ),*
            ],
        }
    };
}

ac97_module! {
    0x8086:0x2415, // Intel 82801AA
    0x8086:0x2425, // Intel 82901AB
    0x8086:0x2445, // Intel 82801BA
    0x8086:0x2485, // Intel ICH3
    0x8086:0x24C5, // Intel ICH4
    0x8086:0x24D5, // Intel ICH5
    0x8086:0x25A6, // Intel ESB
    0x8086:0x266E, // Intel ICH6
    0x8086:0x27DE, // Intel ICH7
    0x8086:0x2698, // Intel ESB2
    0x8086:0x7195, // Intel 440MX
    0x1039:0x7012, // SiS 7012
    0x10DE:0x01B1, // NVIDIA nForce
    0x10DE:0x003A, // NVIDIA nForce
    0x10DE:0x006A, // NVIDIA nForce
    0x10DE:0x0059, // NVIDIA nForce
    0x10DE:0x008A, // NVIDIA MCP
    0x10DE:0x00DA, // NVIDIA MCP
    0x10DE:0x00EA, // NVIDIA MCP
    0x10DE:0x026B, // NVIDIA MCP
    0x1022:0x746D, // AMD8111
    0x1022:0x7445, // AMD768
    0x10B9:0x5455, // Ali 5455
    0x1106:0x3059, // VIA VT82C686 / VT823x
}
