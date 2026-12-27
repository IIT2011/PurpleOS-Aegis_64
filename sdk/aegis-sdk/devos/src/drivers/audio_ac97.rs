//! Native Intel AC'97 audio controller driver.
//!
//! Covers the AC'97 digital controllers: Intel ICH family (82801AA/AB/BA/ICH3-7,
//! ESB, 440MX), SiS 7012, NVIDIA nForce/MCP, AMD8111/768, Ali 5455 and VIA
//! VT82C686/VT823x. The controller exposes two I/O BARs:
//!
//! - BAR0: NAM (Native Audio Mixer) - the AC'97 codec register window.
//! - BAR1: NABM (Native Audio Bus Master) - PCM-in/out/mic DMA engines plus
//!   global control/status.
//!
//! Playback uses the PCM-out bus-master engine with a single buffer
//! descriptor entry covering a coherent ring buffer. The codec is configured
//! for 16-bit stereo at 48 kHz (the AC'97 mandatory rate), with variable-rate
//! audio enabled where the codec supports it.
//!
//! Register semantics were checked against QEMU's `hw/audio/ac97.c` and the
//! Linux `intel8x0` driver.

use crate::arch::x86_64::io::{inb, inl, inw, io_wait, outb, outl, outw};
use crate::drivers::audio_backend::AudioBackend;
use crate::drivers::pci::PciDevice;
use crate::drivers::{dma, pci, purple_detect, serial};
use crate::sync::Spinlock;

// ---- PCI identifiers (vendor, device) ----
const AC97_IDS: &[(u16, u16)] = &[
    // Intel ICH family
    (0x8086, 0x2415), // 82801AA
    (0x8086, 0x2425), // 82901AB
    (0x8086, 0x2445), // 82801BA
    (0x8086, 0x2485), // ICH3
    (0x8086, 0x24C5), // ICH4
    (0x8086, 0x24D5), // ICH5
    (0x8086, 0x25A6), // ESB
    (0x8086, 0x266E), // ICH6
    (0x8086, 0x27DE), // ICH7
    (0x8086, 0x2698), // ESB2
    (0x8086, 0x7195), // 440MX
    // SiS 7012
    (0x1039, 0x7012),
    // NVIDIA nForce / MCP
    (0x10DE, 0x01B1),
    (0x10DE, 0x003A),
    (0x10DE, 0x006A),
    (0x10DE, 0x0059),
    (0x10DE, 0x008A),
    (0x10DE, 0x00DA),
    (0x10DE, 0x00EA),
    (0x10DE, 0x026B),
    // AMD8111 / AMD768
    (0x1022, 0x746D),
    (0x1022, 0x7445),
    // Ali 5455
    (0x10B9, 0x5455),
    // VIA VT82C686 / VT823x
    (0x1106, 0x3059),
];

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
#[allow(dead_code)]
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
#[allow(dead_code)]
const CR_LVBIE: u8 = 0x04; // Last valid buffer interrupt enable
const CR_IOCE: u8 = 0x10; // Interrupt on completion enable

// Status register bits.
const SR_DCH: u16 = 0x01; // DMA controller halted
#[allow(dead_code)]
const SR_CELV: u16 = 0x02; // Current index equals last valid
#[allow(dead_code)]
const SR_LVBCI: u16 = 0x04; // Last valid buffer completion interrupt
#[allow(dead_code)]
const SR_BCIS: u16 = 0x08; // Buffer completion interrupt status
#[allow(dead_code)]
const SR_FIFOE: u16 = 0x10; // FIFO error

// Global control bits.
#[allow(dead_code)]
const GC_WARM_RESET: u32 = 0x04;
const GC_COLD_RESET: u32 = 0x02;

// Global status: primary codec ready.
const GS_PCR: u32 = 0x0000_0100;

/// Bytes of coherent DMA memory used as the playback ring.
const DMA_BYTES: usize = 64 * 1024;
/// Playback rate configured on the codec.
const SAMPLE_RATE: u16 = 48_000;

struct Ac97State {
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

// The DMA pointers are fixed for the lifetime of the driver and all access
// goes through the AC97 spinlock.
unsafe impl Send for Ac97State {}

impl Ac97State {
    const fn new() -> Self {
        Self {
            nam: 0,
            nabm: 0,
            bdl: core::ptr::null_mut(),
            bdl_phys: 0,
            dma: core::ptr::null_mut(),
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

static AC97: Spinlock<Ac97State> = Spinlock::new(Ac97State::new());

fn delay_us(us: u32) {
    // Port 0x80 I/O cycles are the historical x86 delay primitive; each
    // cycle is roughly a microsecond on the machines this kernel targets.
    for _ in 0..us {
        unsafe { io_wait() }
    }
}

/// Read a 16-bit AC'97 codec register through the NAM window.
///
/// The codec access semaphore (CAS) must be free before touching the codec;
/// on timeout we read register 0 to clear a stuck semaphore (the same recovery
/// the Linux driver uses) and proceed.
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

fn find_controller() -> Option<PciDevice> {
    let mut found: Option<PciDevice> = None;
    pci::for_each_device(|dev| {
        if found.is_some() {
            return;
        }
        if AC97_IDS
            .iter()
            .any(|&(v, d)| v == dev.vendor_id && d == dev.device_id)
        {
            found = Some(*dev);
        }
    });
    found
}

fn ac97_probe() -> bool {
    let dev = match find_controller() {
        Some(dev) => dev,
        None => return false,
    };

    // Both BARs are I/O windows (bit 0 set); a memory BAR is not supported.
    if dev.bar0 & 1 == 0 || dev.bar1 & 1 == 0 {
        serial::println("Audio: AC'97 controller has unexpected memory BARs, skipped");
        return false;
    }
    let nam = (dev.bar0 & !3) as u16;
    let nabm = (dev.bar1 & !3) as u16;
    if nam == 0 || nabm == 0 {
        return false;
    }

    pci::enable_bus_mastering(dev.bus, dev.slot, dev.func);

    // Cold-reset the AC-link, then release the reset.
    unsafe { outl(nabm as u16 + GLOB_CNT, GC_COLD_RESET) };
    delay_us(2_000);
    unsafe { outl(nabm as u16 + GLOB_CNT, 0) };
    delay_us(2_000);

    // Codec reset (NAM register 0) and settle.
    codec_write(nam, nabm, AC97_REG_RESET, 0);
    delay_us(20_000);

    let glob_sta = unsafe { inl(nabm as u16 + GLOB_STA) };
    if glob_sta & GS_PCR == 0 {
        serial::println("Audio: AC'97 codec not ready (no primary codec)");
        return false;
    }

    // Enable variable-rate audio, program 48 kHz, unmute.
    let ext = codec_read(nam, nabm, AC97_REG_EXT_AUDIO_CTRL);
    codec_write(nam, nabm, AC97_REG_EXT_AUDIO_CTRL, ext | AC97_EAC_VRA | AC97_EAC_VRM);
    codec_write(nam, nabm, AC97_REG_PCM_DAC_RATE, SAMPLE_RATE);
    codec_write(nam, nabm, AC97_REG_MASTER_VOL, 0x0000);
    codec_write(nam, nabm, AC97_REG_PCM_OUT_VOL, 0x0000);
    delay_us(5_000);

    // Coherent DMA: one buffer-descriptor page plus the playback ring.
    let (bdl, bdl_phys) = match unsafe { dma::alloc_coherent(4096) } {
        Some(region) => region,
        None => return false,
    };
    let (dma_buf, dma_phys) = match unsafe { dma::alloc_coherent(DMA_BYTES) } {
        Some(region) => region,
        None => return false,
    };
    unsafe {
        core::ptr::write_bytes(bdl, 0, 4096);
        core::ptr::write_bytes(dma_buf, 0, DMA_BYTES);
    }

    {
        let mut state = AC97.lock();
        state.nam = nam;
        state.nabm = nabm;
        state.bdl = bdl;
        state.bdl_phys = bdl_phys;
        state.dma = dma_buf;
        state.dma_phys = dma_phys;
        state.write_pos = 0;
        state.queued = 0;
        state.running = false;
        state.ready = true;
    }

    purple_detect::register(
        purple_detect::DeviceCategory::Audio,
        "AC'97 Audio Controller",
        "Intel/AC'97",
        "AC'97 codec",
        "PCI",
        dev.bar0 as u64,
        dev.irq_line,
        purple_detect::DeviceState::Active,
    );

    serial::print("Audio: AC'97 controller initialized at I/O ");
    serial::print_u64(nam as u64);
    serial::print("/");
    serial::print_u64(nabm as u64);
    serial::println(" (16-bit stereo, 48 kHz, bus-master PCM out)");
    true
}

fn ac97_start() {
    let mut state = AC97.lock();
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
        core::ptr::write_volatile(entry, (state.dma_phys & 0xFFFF_FFF0) as u32);
        core::ptr::write_volatile(entry.add(1), samples & 0xFFFF);
        outl(state.nabm + PO_BDBAR, (state.bdl_phys & 0xFFFF_FFF0) as u32);
        outb(state.nabm + PO_LVI, 0);
        outb(state.nabm + PO_CR, CR_RPBM | CR_IOCE);
    }
    state.running = true;
}

fn ac97_stop() {
    let mut state = AC97.lock();
    if !state.ready {
        return;
    }
    unsafe {
        outb(state.nabm as u16 + PO_CR, 0);
        // Wait for the DMA engine to halt (bounded).
        let mut spins = 100_000u32;
        while spins > 0 && inw(state.nabm as u16 + PO_SR) & SR_DCH == 0 {
            spins -= 1;
            core::hint::spin_loop();
        }
        outb(state.nabm as u16 + PO_CR, CR_RR);
    }
    state.running = false;
    state.write_pos = 0;
    state.queued = 0;
}

fn ac97_submit_pcm(data: &[u8]) -> usize {
    let mut state = AC97.lock();
    if !state.ready {
        return 0;
    }
    let space = DMA_BYTES - state.queued.min(DMA_BYTES);
    let mut copied = 0usize;
    while copied + 2 <= data.len() && copied < space {
        let dst = state.write_pos;
        unsafe {
            core::ptr::copy_nonoverlapping(data.as_ptr().add(copied), state.dma.add(dst), 2);
        }
        state.write_pos = (state.write_pos + 2) % DMA_BYTES;
        copied += 2;
        state.queued += 2;
    }

    // Kick the engine when it is idle and we now have data.
    if !state.running && state.queued > 0 {
        drop(state);
        ac97_start();
    } else if state.running {
        // Restart if the engine halted (end of the descriptor). Everything in
        // the descriptor was consumed: compact the still-unplayed tail to the
        // front of the ring so playback resumes with fresh data, never with
        // already-played samples.
        let sr = unsafe { inw(state.nabm as u16 + PO_SR) };
        if sr & SR_DCH != 0 {
            state.running = false;
            state.queued = state.queued.saturating_sub(state.bd_bytes);
            if state.queued > 0 {
                let start = (state.write_pos + DMA_BYTES - state.queued) % DMA_BYTES;
                let first = (DMA_BYTES - start).min(state.queued);
                unsafe {
                    core::ptr::copy(state.dma.add(start), state.dma, first);
                    if first < state.queued {
                        core::ptr::copy(
                            state.dma,
                            state.dma.add(first),
                            state.queued - first,
                        );
                    }
                }
                state.write_pos = state.queued;
            } else {
                state.write_pos = 0;
            }
            if state.queued > 0 {
                drop(state);
                ac97_start();
            }
        }
    }
    copied
}

fn ac97_set_volume(volume: u8) {
    let mut state = AC97.lock();
    state.volume = volume;
    if state.ready {
        let word = volume_word(volume);
        codec_write(state.nam, state.nabm, AC97_REG_MASTER_VOL, word);
        codec_write(state.nam, state.nabm, AC97_REG_PCM_OUT_VOL, word);
    }
}

fn ac97_get_volume() -> u8 {
    AC97.lock().volume
}

fn ac97_available() -> bool {
    AC97.lock().ready
}

fn ac97_streaming() -> bool {
    AC97.lock().running
}

fn ac97_position() -> u32 {
    let state = AC97.lock();
    if !state.ready || !state.running {
        return 0;
    }
    let remaining = unsafe { inw(state.nabm as u16 + PO_PICB) } as u32;
    let total_samples = (state.bd_bytes / 2) as u32;
    total_samples.saturating_sub(remaining) * 2
}

/// Backend descriptor consumed by the audio facade in `audio.rs`.
pub static BACKEND: AudioBackend = AudioBackend {
    name: "AC'97",
    probe: ac97_probe,
    submit_pcm: ac97_submit_pcm,
    start: ac97_start,
    stop: ac97_stop,
    set_volume: ac97_set_volume,
    get_volume: ac97_get_volume,
    is_available: ac97_available,
    is_streaming: ac97_streaming,
    position: ac97_position,
};
