//! Native Ensoniq AudioPCI ES1370 playback driver.
//!
//! The ES1370 (PCI 1274:5000) exposes a single 256-byte port-I/O BAR. Playback
//! uses the DAC2 engine, the general-purpose PCM output channel, in looping
//! mode over a coherent ring buffer. DAC2 accepts a continuous sample rate
//! through the PCLKDIV field of the control register (`1411200 / rate - 2`).
//!
//! The codec interface on this chip is an AK4531 - AC'97-like, but not
//! register compatible with real AC'97. Register 0x10 carries an 8-bit codec
//! register index in bits 15:8 and 8-bit data in bits 7:0, and the status
//! register reports when a write may be issued. The DAC2/ADC sample-rate field
//! is shared, so only the playback path is configured here.
//!
//! ES1371/ES1373/CT5880 share the channel register layout but move the codec
//! interface to 0x14 and derive the sample rate from the SRC block at 0x10;
//! this driver therefore only claims the ES1370.
//!
//! Playback is a 64 KiB coherent ring played by DAC2 in loop mode. The frame
//! counter is the only position source, so the driver folds its deltas into
//! the queue accounting and, when the engine drains or overruns the queue,
//! silences the ring and realigns the write pointer with the play head so a
//! wrap cannot replay stale samples. A full lap between two position samples
//! is indistinguishable from no progress; callers should poll `position`
//! more often than once per ring duration (~340 ms at 48 kHz).
//!
//! Register semantics were checked against QEMU's `hw/audio/es1370.c` and the
//! Linux `ens1370.c` / `ak4531_codec.c` drivers.

use crate::arch::x86_64::io::{inl, io_wait, outl, outw};
use crate::drivers::audio_backend::AudioBackend;
use crate::drivers::pci::PciDevice;
use crate::drivers::{dma, pci, purple_detect, serial};
use crate::sync::Spinlock;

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
// through the ES1370 spinlock.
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

static ES1370: Spinlock<Es1370State> = Spinlock::new(Es1370State::new());

fn delay_us(us: u32) {
    // Port 0x80 I/O cycles are the historical x86 delay primitive.
    for _ in 0..us {
        unsafe { io_wait() }
    }
}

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
        if unsafe { inl(state.io + REG_STATUS) } & STAT_CSTAT == 0 {
            break;
        }
        spins -= 1;
        core::hint::spin_loop();
    }
    if spins == 0 {
        return;
    }
    unsafe { outw(state.io + REG_CODEC, ((reg as u16) << 8) | value as u16) };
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

fn find_controller() -> Option<PciDevice> {
    let mut found: Option<PciDevice> = None;
    pci::for_each_device(|dev| {
        if found.is_none() && dev.vendor_id == ENSONIQ_VENDOR && dev.device_id == ES1370_DEVICE {
            found = Some(*dev);
        }
    });
    found
}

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
        outl(state.io + REG_MEMPAGE, MEMPAGE_DAC);
        let frame = inl(state.io + REG_PAGE_FRAME_CNT);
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
    let rate_div = pclk_div(SAMPLE_RATE);
    let control = unsafe { inl(state.io + REG_CONTROL) };
    let serial_ctrl = unsafe { inl(state.io + REG_SERIAL_CONTROL) };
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
        outl(state.io + REG_CONTROL, control & !CTRL_DAC2_EN);
        outl(state.io + REG_MEMPAGE, MEMPAGE_DAC);
        outl(state.io + REG_PAGE_FRAME_ADDR, state.dma_phys as u32);
        outl(state.io + REG_PAGE_FRAME_CNT, DMA_DWORDS - 1);
        outl(state.io + REG_DAC2_SCOUNT, DMA_DWORDS - 1);
        outl(state.io + REG_SERIAL_CONTROL, serial_ctrl);
        outl(
            state.io + REG_CONTROL,
            (control & !CTRL_PCLKDIV) | (rate_div << CTRL_SH_PCLKDIV) | CTRL_DAC2_EN,
        );
    }
    state.running = true;
    state.last_pos = 0;
}

fn es1370_probe() -> bool {
    if ES1370.lock().ready {
        return true;
    }
    let dev = match find_controller() {
        Some(dev) => dev,
        None => return false,
    };

    // BAR0 is the register window and must be port I/O.
    if dev.bar0 & 1 == 0 {
        serial::println("Audio: ES1370 has a memory BAR, skipped");
        return false;
    }
    // The BAR spans 256 ports; keep the whole window inside 16-bit I/O space
    // so register offsets can never overflow the port arithmetic below.
    let io_addr = dev.bar0 & !3;
    if io_addr == 0 || io_addr > u32::from(u16::MAX) - 0xFF {
        return false;
    }
    let io = io_addr as u16;

    pci::enable_bus_mastering(dev.bus, dev.slot, dev.func);

    let (dma_buf, dma_phys) = match unsafe { dma::alloc_coherent(DMA_BYTES) } {
        Some(region) => region,
        None => {
            serial::println("Audio: ES1370 DMA allocation failed");
            return false;
        }
    };
    if dma_phys > u32::MAX as u64 {
        serial::println("Audio: ES1370 DMA buffer above 4 GiB, skipped");
        unsafe { dma::free_coherent(dma_buf, DMA_BYTES) };
        return false;
    }

    let rate_div = pclk_div(SAMPLE_RATE);
    let control = CTRL_CDC_EN | ((rate_div << CTRL_SH_PCLKDIV) & CTRL_PCLKDIV);
    let serial_ctrl =
        SCTRL_P2_PAUSE | (SCTRL_FMT_16BIT_STEREO << SCTRL_SH_P2FMT) | (2 << SCTRL_SH_P2ENDINC);

    {
        let mut state = ES1370.lock();
        state.io = io;

        // Quiesce both engines and the codec link before programming.
        unsafe {
            outl(io + REG_CONTROL, control);
            outl(io + REG_SERIAL_CONTROL, SCTRL_P2_PAUSE);
        }

        init_codec(&mut state);

        state.dma = dma_buf;
        state.dma_phys = dma_phys;
        state.write_pos = 0;
        state.queued = 0;
        state.last_pos = 0;
        state.running = false;

        // Program the looping DAC2 ring while the channel is paused.
        unsafe {
            outl(io + REG_MEMPAGE, MEMPAGE_DAC);
            outl(io + REG_PAGE_FRAME_ADDR, dma_phys as u32);
            outl(io + REG_PAGE_FRAME_CNT, DMA_DWORDS - 1);
            outl(io + REG_DAC2_SCOUNT, DMA_DWORDS - 1);
            outl(io + REG_SERIAL_CONTROL, serial_ctrl);
            outl(io + REG_CONTROL, control);
        }
        state.ready = true;
    }

    purple_detect::register(
        purple_detect::DeviceCategory::Audio,
        "ES1370 Audio",
        "Ensoniq",
        "AudioPCI ES1370",
        "PCI",
        dev.bar0 as u64,
        dev.irq_line,
        purple_detect::DeviceState::Active,
    );

    serial::print("Audio: Ensoniq ES1370 initialized at I/O ");
    serial::print_u64(io as u64);
    serial::println(" (DAC2, 16-bit stereo, ~48 kHz, looping DMA ring)");
    true
}

fn es1370_start() {
    let mut state = ES1370.lock();
    start_locked(&mut state);
}

fn es1370_stop() {
    let mut state = ES1370.lock();
    if !state.ready {
        return;
    }
    unsafe {
        let control = inl(state.io + REG_CONTROL);
        outl(state.io + REG_CONTROL, control & !CTRL_DAC2_EN);
        let serial_ctrl = inl(state.io + REG_SERIAL_CONTROL);
        outl(state.io + REG_SERIAL_CONTROL, serial_ctrl | SCTRL_P2_PAUSE);
    }
    // Bounded wait until the enable bit reads back clear.
    let mut spins = CTRL_SPINS;
    while spins > 0 && unsafe { inl(state.io + REG_CONTROL) } & CTRL_DAC2_EN != 0 {
        spins -= 1;
        core::hint::spin_loop();
    }
    silence_ring(&state);
    state.write_pos = 0;
    state.queued = 0;
    state.last_pos = 0;
    state.running = false;
}

fn es1370_submit_pcm(data: &[u8]) -> usize {
    let mut state = ES1370.lock();
    if !state.ready || data.is_empty() {
        return 0;
    }
    if state.running {
        sample_engine(&mut state);
    }
    let space = DMA_BYTES.saturating_sub(state.queued);
    let mut copied = 0usize;
    while copied + 2 <= data.len() && copied < space {
        unsafe {
            core::ptr::copy_nonoverlapping(
                data.as_ptr().add(copied),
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
    copied
}

fn es1370_set_volume(volume: u8) {
    let mut state = ES1370.lock();
    state.volume = volume;
    if !state.ready {
        return;
    }
    let atten = attenuation(volume);
    codec_write(&mut state, AK4531_LMASTER, atten);
    codec_write(&mut state, AK4531_RMASTER, atten);
    codec_write(&mut state, AK4531_LVOICE, atten);
    codec_write(&mut state, AK4531_RVOICE, atten);
}

fn es1370_get_volume() -> u8 {
    ES1370.lock().volume
}

fn es1370_available() -> bool {
    ES1370.lock().ready
}

fn es1370_streaming() -> bool {
    ES1370.lock().running
}

fn es1370_position() -> u32 {
    let mut state = ES1370.lock();
    if !state.ready || !state.running {
        return 0;
    }
    sample_engine(&mut state) as u32
}

/// Backend descriptor consumed by the audio facade in `audio.rs`.
pub static BACKEND: AudioBackend = AudioBackend {
    name: "ES1370",
    probe: es1370_probe,
    submit_pcm: es1370_submit_pcm,
    start: es1370_start,
    stop: es1370_stop,
    set_volume: es1370_set_volume,
    get_volume: es1370_get_volume,
    is_available: es1370_available,
    is_streaming: es1370_streaming,
    position: es1370_position,
};
