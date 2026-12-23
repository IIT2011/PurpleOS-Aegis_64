//! Intel High Definition Audio (HDA) PCM sink (APDRV ABI v3).
//!
//! Port of the `HdaController` half of the kernel audio facade
//! (`src/drivers/audio.rs`) to the module ABI:
//!
//! - HDA register access through the SDK's `Mmio` window (BAR0),
//! - controller reset (CRST) and codec discovery via `STATESTS`,
//! - CORB/RIRB command rings and verb helpers,
//! - codec node configuration (AFG, DAC, pin complex),
//! - one output stream descriptor with a two-entry BDL over a 64 KiB
//!   circular PCM buffer,
//! - `AudioOpsV1` registration with `audio_pcm_register` so the kernel
//!   audio facade routes PCM to this module.
//!
//! Deliberate limits (see REPORT.md):
//! - A controller already driven by the compiled-in HDA path is declined,
//!   not reset: there is no kernel-side audio handoff protocol yet.
//! - The driver is polled (no IRQ import); the kernel driver is polled too.
//! - One controller and one output stream per module instance.

#![no_std]
#![no_main]
#![allow(dead_code)]

use aegis_driver_sdk::*;
use core::ptr;
use core::sync::atomic::{fence, AtomicBool, Ordering};

// ---- PCI identity ----

const HDA_VENDOR_INTEL: u16 = 0x8086;
const HDA_DEV_ICH6: u16 = 0x2668;
const HDA_DEV_ICH7: u16 = 0x27D8;
const HDA_DEV_ICH8: u16 = 0x284B;
const HDA_DEV_ICH9: u16 = 0x293E;
const HDA_CLASS: u8 = 0x04;
const HDA_SUBCLASS: u8 = 0x03;
const HDA_MMIO_SIZE: u64 = 16384;

/* Register Offsets (HDA Spec Table 1) */
const HDA_REG_GCAP: usize = 0x00; /* Global Capabilities (16-bit) */
const HDA_REG_VMIN: usize = 0x02; /* Minor Version (8-bit) */
const HDA_REG_VMAJ: usize = 0x03; /* Major Version (8-bit) */
const HDA_REG_OUTPAY: usize = 0x04; /* Output Payload (16-bit) */
const HDA_REG_INPAY: usize = 0x06; /* Input Payload (16-bit) */
const HDA_REG_GCTL: usize = 0x08; /* Global Control (32-bit) */
const HDA_REG_WAKEEN: usize = 0x0C; /* Wake Enable (16-bit) */
const HDA_REG_STATESTS: usize = 0x0E; /* State Change Status (16-bit) */
const HDA_REG_INTCTL: usize = 0x20; /* Interrupt Control (32-bit) */
const HDA_REG_INTSTS: usize = 0x24; /* Interrupt Status (32-bit) */

/* CORB (Command Outbound Ring Buffer) Registers */
const HDA_REG_CORBLBASE: usize = 0x40; /* Lower Base Address (32-bit) */
const HDA_REG_CORBUBASE: usize = 0x44; /* Upper Base Address (32-bit) */
const HDA_REG_CORBWP: usize = 0x48; /* Write Pointer (16-bit) */
const HDA_REG_CORBRP: usize = 0x4A; /* Read Pointer (16-bit) */
const HDA_REG_CORBCTL: usize = 0x4C; /* Control (8-bit) */
const HDA_REG_CORBSTS: usize = 0x4D; /* Status (8-bit) */
const HDA_REG_CORBSIZE: usize = 0x4E; /* Size (8-bit) */

/* RIRB (Response Inbound Ring Buffer) Registers */
const HDA_REG_RIRBLBASE: usize = 0x50; /* Lower Base Address (32-bit) */
const HDA_REG_RIRBUBASE: usize = 0x54; /* Upper Base Address (32-bit) */
const HDA_REG_RIRBWP: usize = 0x58; /* Write Pointer (16-bit) */
const HDA_REG_RINTCNT: usize = 0x5A; /* Response Interrupt Count (16-bit) */
const HDA_REG_RIRBCTL: usize = 0x5C; /* Control (8-bit) */
const HDA_REG_RIRBSTS: usize = 0x5D; /* Status (8-bit) */
const HDA_REG_RIRBSIZE: usize = 0x5E; /* Size (8-bit) */

/* Stream Descriptor Registers (relative to the first output stream) */
const HDA_SD0_OFFSET: usize = 0x80;
const HDA_SD_CTL: usize = 0x00; /* Stream Control (24-bit) */
const HDA_SD_STS: usize = 0x03; /* Stream Status (8-bit) */
const HDA_SD_LPIB: usize = 0x04; /* Link Position (32-bit) */
const HDA_SD_CBL: usize = 0x08; /* Cyclic Buffer Length (32-bit) */
const HDA_SD_LVI: usize = 0x0C; /* Last Valid Index (16-bit) */
const HDA_SD_FIFOD: usize = 0x10; /* FIFO Size (16-bit) */
const HDA_SD_FMT: usize = 0x12; /* Stream Format (16-bit) */
const HDA_SD_BDPL: usize = 0x18; /* BDL Base Lower (32-bit) */
const HDA_SD_BDPU: usize = 0x1C; /* BDL Base Upper (32-bit) */

/* Global Control Register Bits */
const HDA_GCTL_CRST: u32 = 0x0000_0001; /* Controller Reset */

/* CORB / RIRB Constants */
const CORB_ENTRIES: usize = 256;
const RIRB_ENTRIES: usize = 256;

const HDA_DMA_BUFFER_SIZE: usize = 65536;
const BDL_ENTRY_BYTES: u32 = 32768;
const CORB_BYTES: u64 = 1024;
const RIRB_BYTES: u64 = 2048;
const BDL_BYTES: u64 = 1024;

/// One BDL entry: 64-bit buffer address, 32-bit length, 32-bit flags
/// (bit 0 = IOC).
#[repr(C, packed)]
#[derive(Copy, Clone, Default)]
struct HdaBdlEntry {
    addr: u64,
    length: u32,
    ioc: u32,
}

struct Dev {
    handle: u32,
    mmio: Mmio,
    stream: Mmio,
    stream_base: usize,
    is_ready: bool,
    is_streaming: bool,
    num_codecs: u8,
    volume: u8,
    write_pos: usize,
    corb: *mut u32,
    corb_phys: u64,
    corb_wp: u16,
    rirb: *mut u64,
    rirb_phys: u64,
    rirb_rp: u16,
    bdl: *mut HdaBdlEntry,
    bdl_phys: u64,
    audio_buf: *mut u8,
    audio_buf_phys: u64,
    /// Audio registry slot returned by `audio_register`, `u32::MAX` = none.
    slot: u32,
}

const EMPTY_DEV: Dev = Dev {
    handle: 0,
    mmio: Mmio::new(0, 0),
    stream: Mmio::new(0, 0),
    stream_base: 0,
    is_ready: false,
    is_streaming: false,
    num_codecs: 0,
    volume: 80,
    write_pos: 0,
    corb: ptr::null_mut(),
    corb_phys: 0,
    corb_wp: 0,
    rirb: ptr::null_mut(),
    rirb_phys: 0,
    rirb_rp: 0,
    bdl: ptr::null_mut(),
    bdl_phys: 0,
    audio_buf: ptr::null_mut(),
    audio_buf_phys: 0,
    slot: u32::MAX,
};

static mut DEV: Dev = EMPTY_DEV;

fn dev() -> *mut Dev {
    &raw mut DEV
}

// Serializes DAC/codec commands and the shared stream state: the CORB/RIRB
// pointers, write position and DMA buffer are single-instance state.
static LOCK: AtomicBool = AtomicBool::new(false);

struct DevGuard;

impl Drop for DevGuard {
    fn drop(&mut self) {
        LOCK.store(false, Ordering::Release);
    }
}

fn lock_dev() -> DevGuard {
    while LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    DevGuard
}

/// Allocate one coherent DMA block, returning `(cpu_ptr, phys)`.
fn alloc_dma(size: u64) -> Option<(*mut u8, u64)> {
    let mut phys = 0u64;
    let ptr = dma_alloc(size, &mut phys);
    if ptr.is_null() {
        None
    } else {
        Some((ptr, phys))
    }
}

impl Dev {
    #[inline(always)]
    unsafe fn write32(&self, reg: usize, val: u32) {
        self.mmio.write_u32(reg, val)
    }

    #[inline(always)]
    unsafe fn read32(&self, reg: usize) -> u32 {
        self.mmio.read_u32(reg)
    }

    #[inline(always)]
    unsafe fn write16(&self, reg: usize, val: u16) {
        self.mmio.write_u16(reg, val)
    }

    #[inline(always)]
    unsafe fn read16(&self, reg: usize) -> u16 {
        self.mmio.read_u16(reg)
    }

    #[inline(always)]
    unsafe fn write8(&self, reg: usize, val: u8) {
        self.mmio.write_u8(reg, val)
    }

    #[inline(always)]
    unsafe fn read8(&self, reg: usize) -> u8 {
        self.mmio.read_u8(reg)
    }

    fn init_hw(&mut self) -> Result<(), &'static str> {
        unsafe {
            // 1. Controller Hardware Reset Sequence (CRST)
            // Clear CRST bit 0 to place controller in reset.
            let mut gctl = self.read32(HDA_REG_GCTL);
            self.write32(HDA_REG_GCTL, gctl & !HDA_GCTL_CRST);

            // Poll until CRST bit reads 0.
            let mut timeout = 10000;
            while (self.read32(HDA_REG_GCTL) & HDA_GCTL_CRST) != 0 && timeout > 0 {
                core::hint::spin_loop();
                timeout -= 1;
            }

            // Bring out of reset: set CRST bit to 1.
            gctl = self.read32(HDA_REG_GCTL);
            self.write32(HDA_REG_GCTL, gctl | HDA_GCTL_CRST);

            // Wait until CRST reads 1.
            timeout = 10000;
            while (self.read32(HDA_REG_GCTL) & HDA_GCTL_CRST) == 0 && timeout > 0 {
                core::hint::spin_loop();
                timeout -= 1;
            }

            // Small delay for codecs to initialize and signal STATESTS.
            for _ in 0..50000 {
                core::hint::spin_loop();
            }

            // 2. Discover Codecs via STATESTS.
            let statests = self.read16(HDA_REG_STATESTS);
            self.num_codecs = 0;
            for i in 0..15 {
                if (statests & (1 << i)) != 0 {
                    self.num_codecs += 1;
                }
            }

            // 3. CORB (256 * 4 bytes = 1024 bytes).
            let (corb_ptr, corb_phys) = alloc_dma(CORB_BYTES).ok_or("Failed to alloc CORB")?;
            self.corb = corb_ptr as *mut u32;
            self.corb_phys = corb_phys;

            // Stop CORB before programming.
            self.write8(HDA_REG_CORBCTL, 0);
            self.write32(HDA_REG_CORBLBASE, (corb_phys & 0xFFFF_FFFF) as u32);
            self.write32(HDA_REG_CORBUBASE, (corb_phys >> 32) as u32);
            self.write8(HDA_REG_CORBSIZE, 0x02); // 256 entries

            // Reset CORB read pointer.
            self.write16(HDA_REG_CORBRP, 0x8000);
            let mut corb_timeout = 100_000u32;
            while (self.read16(HDA_REG_CORBRP) & 0x8000) == 0 && corb_timeout > 0 {
                corb_timeout -= 1;
                core::hint::spin_loop();
            }
            if corb_timeout == 0 {
                return Err("HDA CORB reset timed out");
            }
            self.write16(HDA_REG_CORBRP, 0);

            // Reset CORB write pointer.
            self.write16(HDA_REG_CORBWP, 0);
            self.corb_wp = 0;

            // Start CORB DMA engine.
            self.write8(HDA_REG_CORBCTL, 0x02);

            // 4. RIRB (256 * 8 bytes = 2048 bytes).
            let (rirb_ptr, rirb_phys) = alloc_dma(RIRB_BYTES).ok_or("Failed to alloc RIRB")?;
            self.rirb = rirb_ptr as *mut u64;
            self.rirb_phys = rirb_phys;

            // Stop RIRB before programming.
            self.write8(HDA_REG_RIRBCTL, 0);
            self.write32(HDA_REG_RIRBLBASE, (rirb_phys & 0xFFFF_FFFF) as u32);
            self.write32(HDA_REG_RIRBUBASE, (rirb_phys >> 32) as u32);
            self.write8(HDA_REG_RIRBSIZE, 0x02); // 256 entries

            // Reset RIRB write pointer.
            self.write16(HDA_REG_RIRBWP, 0x8000);

            // Reset RIRB read pointer.
            self.rirb_rp = 0;

            // Maximum interrupt count so the controller does not stall
            // CORB processing when no IRQ handler consumes responses.
            self.write16(HDA_REG_RINTCNT, 255);

            // Clear RIRB status.
            self.write8(HDA_REG_RIRBSTS, 0x05);

            // Start RIRB DMA engine (RIRBDMAEN = bit 1).
            self.write8(HDA_REG_RIRBCTL, 0x02);

            // 5. BDL for audio output stream 0 + 64 KiB circular PCM buffer.
            let (bdl_ptr, bdl_phys) = alloc_dma(BDL_BYTES).ok_or("Failed to alloc BDL")?;
            self.bdl = bdl_ptr as *mut HdaBdlEntry;
            self.bdl_phys = bdl_phys;

            let (buf_ptr, buf_phys) =
                alloc_dma(HDA_DMA_BUFFER_SIZE as u64).ok_or("Failed to alloc Audio DMA Buf")?;
            self.audio_buf = buf_ptr;
            self.audio_buf_phys = buf_phys;

            // Two BDL entries for double buffering (32 KiB each).
            let e0 = self.bdl.add(0);
            (*e0).addr = buf_phys;
            (*e0).length = BDL_ENTRY_BYTES;
            (*e0).ioc = 1;

            let e1 = self.bdl.add(1);
            (*e1).addr = buf_phys + BDL_ENTRY_BYTES as u64;
            (*e1).length = BDL_ENTRY_BYTES;
            (*e1).ioc = 1;

            // Determine output stream offset from GCAP (skip input streams).
            let gcap = self.read16(HDA_REG_GCAP);
            let num_iss = ((gcap >> 8) & 0x0F) as usize;
            self.stream_base = self.mmio.base + HDA_SD0_OFFSET + (num_iss * 0x20);
            self.stream = Mmio::new(self.stream_base as u64, 0x20);

            // Reset stream.
            self.stream.write_u32(HDA_SD_CTL, 0x01); // SRST = 1
            let mut srst_timeout = 100_000u32;
            while (self.stream.read_u32(HDA_SD_CTL) & 0x01) == 0 && srst_timeout > 0 {
                srst_timeout -= 1;
                core::hint::spin_loop();
            }
            if srst_timeout == 0 {
                return Err("HDA stream reset assert timed out");
            }
            self.stream.write_u32(HDA_SD_CTL, 0x00); // Clear SRST
            srst_timeout = 100_000;
            while (self.stream.read_u32(HDA_SD_CTL) & 0x01) != 0 && srst_timeout > 0 {
                srst_timeout -= 1;
                core::hint::spin_loop();
            }
            if srst_timeout == 0 {
                return Err("HDA stream reset clear timed out");
            }

            // Program the stream descriptor.
            self.stream
                .write_u32(HDA_SD_BDPL, (bdl_phys & 0xFFFF_FFFF) as u32);
            self.stream.write_u32(HDA_SD_BDPU, (bdl_phys >> 32) as u32);
            self.stream
                .write_u32(HDA_SD_CBL, HDA_DMA_BUFFER_SIZE as u32);
            // Last valid index: 2 BDL entries.
            self.stream.write_u16(HDA_SD_LVI, 1);
            // 44.1 kHz, 16-bit, 2 channels: bit 14 base rate
            // (1 = 44.1 kHz), bits 6:4 sample size (001 = 16-bit),
            // bits 3:0 channels-1 (1 = stereo).
            let format = (1 << 14) | (1 << 4) | 1;
            self.stream.write_u16(HDA_SD_FMT, format);

            // Zero the DMA buffer.
            ptr::write_bytes(self.audio_buf, 0, HDA_DMA_BUFFER_SIZE);
        }

        self.is_ready = true;

        // Configure codec 0 nodes.
        let gain = (self.volume as u16 * 127) / 100;
        // 1. Node 1: Audio Function Group (AFG) - power state D0.
        self.send_verb(0, 1, 0x705, 0x00);

        // 2. Node 2: Audio Output Converter (DAC) - power state D0.
        self.send_verb(0, 2, 0x705, 0x00);
        // Converter format: 44.1 kHz, 16-bit, stereo.
        self.send_verb16(0, 2, 0x2, (1 << 14) | (1 << 4) | 1);
        // Converter stream/channel: stream tag 1, channel 0.
        self.send_verb(0, 2, 0x706, 0x10);
        // Amp gain: unmute, left+right, current gain.
        self.send_verb(0, 2, 0x3B0, gain as u8);

        // 3. Node 3: Audio Output Pin Complex - power state D0.
        self.send_verb(0, 3, 0x705, 0x00);
        // Pin widget control: output enable + headphone amp enable.
        self.send_verb(0, 3, 0x707, 0xC0);
        // Amp gain: unmute, left+right, current gain.
        self.send_verb(0, 3, 0x3B0, gain as u8);

        Ok(())
    }

    /// Send a 32-bit raw verb and wait for the 64-bit response.
    fn send_verb_raw(&mut self, cmd: u32) -> u64 {
        if self.corb.is_null() || self.rirb.is_null() {
            return 0;
        }

        unsafe {
            // Clear pending RIRB status flags before sending.
            self.write8(HDA_REG_RIRBSTS, 0x05);

            // Next write pointer.
            let wp = (self.corb_wp + 1) % (CORB_ENTRIES as u16);
            *self.corb.add(wp as usize) = cmd;
            fence(Ordering::SeqCst);
            self.write16(HDA_REG_CORBWP, wp);
            self.corb_wp = wp;

            // Wait for the response in RIRB.
            let mut timeout = 20000;
            while timeout > 0 {
                let rirb_wp = self.read16(HDA_REG_RIRBWP) & 0x00FF;
                if rirb_wp != self.rirb_rp {
                    self.rirb_rp = (self.rirb_rp + 1) % (RIRB_ENTRIES as u16);
                    let resp = *self.rirb.add(self.rirb_rp as usize);
                    // Clear RIRB status and refresh RINTCNT so the
                    // controller accepts the next response.
                    self.write8(HDA_REG_RIRBSTS, 0x05);
                    self.write16(HDA_REG_RINTCNT, 255);
                    return resp;
                }
                timeout -= 1;
                core::hint::spin_loop();
            }
        }
        0
    }

    /// Send a 12-bit verb with an 8-bit payload.
    fn send_verb(&mut self, codec: u8, nid: u8, verb: u16, payload: u8) -> u64 {
        let cmd =
            ((codec as u32) << 28) | ((nid as u32) << 20) | ((verb as u32) << 8) | (payload as u32);
        self.send_verb_raw(cmd)
    }

    /// Send a 4-bit verb with a 16-bit payload (e.g. Set Converter Format).
    fn send_verb16(&mut self, codec: u8, nid: u8, verb4: u8, payload16: u16) -> u64 {
        let cmd = ((codec as u32) << 28)
            | ((nid as u32) << 20)
            | (((verb4 & 0x0F) as u32) << 16)
            | (payload16 as u32);
        self.send_verb_raw(cmd)
    }

    fn set_volume(&mut self, vol: u8) {
        let clamped = vol.min(100);
        self.volume = clamped;
        let gain = (clamped as u16 * 127) / 100;
        // Dispatch amplifier verbs to DAC (node 2) and pin (node 3).
        self.send_verb(0, 2, 0x3B0, gain as u8);
        self.send_verb(0, 3, 0x3B0, gain as u8);
    }

    fn start_stream(&mut self) {
        if self.stream_base == 0 || !self.stream.valid() {
            return;
        }
        unsafe {
            let cur = self.stream.read_u32(HDA_SD_CTL) & 0x00FF_FFFF;
            // Bits 23:20 = stream tag 1, bit 2 = IOCE, bit 1 = RUN.
            self.stream
                .write_u32(HDA_SD_CTL, (cur & !(0x0F << 20)) | (1 << 20) | 0x06);
        }
        self.is_streaming = true;
    }

    fn stop_stream(&mut self) {
        if self.stream_base == 0 || !self.stream.valid() {
            return;
        }
        unsafe {
            let cur = self.stream.read_u32(HDA_SD_CTL) & 0x00FF_FFFF;
            self.stream.write_u32(HDA_SD_CTL, cur & !0x02);
        }
        self.is_streaming = false;
        self.write_pos = 0;
    }

    fn submit_pcm(&mut self, data: &[u8]) -> usize {
        if !self.is_ready || self.audio_buf.is_null() {
            return 0;
        }
        let len = data.len();
        if len == 0 {
            return 0;
        }
        let copy_len = len.min(HDA_DMA_BUFFER_SIZE);
        let start_pos = self.write_pos;
        if start_pos + copy_len <= HDA_DMA_BUFFER_SIZE {
            unsafe {
                ptr::copy_nonoverlapping(data.as_ptr(), self.audio_buf.add(start_pos), copy_len);
            }
        } else {
            let first = HDA_DMA_BUFFER_SIZE - start_pos;
            let second = copy_len - first;
            unsafe {
                ptr::copy_nonoverlapping(data.as_ptr(), self.audio_buf.add(start_pos), first);
                ptr::copy_nonoverlapping(data.as_ptr().add(first), self.audio_buf, second);
            }
        }
        self.write_pos = (self.write_pos + copy_len) % HDA_DMA_BUFFER_SIZE;

        if !self.is_streaming {
            self.start_stream();
        }

        copy_len
    }

    fn position(&self) -> u32 {
        if !self.is_ready || self.stream_base == 0 || !self.stream.valid() {
            return 0;
        }
        unsafe { self.stream.read_u32(HDA_SD_LPIB) }
    }

    /// Stop DMA, reset the controller and free every DMA allocation.
    /// Idempotent: `mmio` is cleared so a second call is a no-op.
    unsafe fn release(&mut self) {
        if self.stream.valid() {
            let cur = self.stream.read_u32(HDA_SD_CTL) & 0x00FF_FFFF;
            self.stream.write_u32(HDA_SD_CTL, cur & !0x02);
        }
        if self.mmio.valid() {
            // Stop both rings, mask interrupts and put the controller in reset.
            self.write8(HDA_REG_CORBCTL, 0);
            self.write8(HDA_REG_RIRBCTL, 0);
            self.write32(HDA_REG_INTCTL, 0);
            let gctl = self.read32(HDA_REG_GCTL);
            self.write32(HDA_REG_GCTL, gctl & !HDA_GCTL_CRST);
            for _ in 0..10_000 {
                if (self.read32(HDA_REG_GCTL) & HDA_GCTL_CRST) == 0 {
                    break;
                }
                core::hint::spin_loop();
            }
        }
        if !self.corb.is_null() {
            dma_free(self.corb as *mut u8, CORB_BYTES);
            self.corb = ptr::null_mut();
        }
        if !self.rirb.is_null() {
            dma_free(self.rirb as *mut u8, RIRB_BYTES);
            self.rirb = ptr::null_mut();
        }
        if !self.bdl.is_null() {
            dma_free(self.bdl as *mut u8, BDL_BYTES);
            self.bdl = ptr::null_mut();
        }
        if !self.audio_buf.is_null() {
            dma_free(self.audio_buf, HDA_DMA_BUFFER_SIZE as u64);
            self.audio_buf = ptr::null_mut();
        }
        self.corb_phys = 0;
        self.corb_wp = 0;
        self.rirb_phys = 0;
        self.rirb_rp = 0;
        self.bdl_phys = 0;
        self.audio_buf_phys = 0;
        self.stream = Mmio::new(0, 0);
        self.stream_base = 0;
        self.mmio = Mmio::new(0, 0);
        self.handle = 0;
        self.num_codecs = 0;
        self.is_ready = false;
        self.is_streaming = false;
        self.write_pos = 0;
    }
}

// ---- AudioOpsV1 callbacks (no context: one controller per module) ----

unsafe extern "C" fn hda_audio_probe() -> i32 {
    let d = unsafe { &*dev() };
    if d.is_ready {
        0
    } else {
        -19 // ENODEV
    }
}

unsafe extern "C" fn hda_submit_pcm(data: *const u8, len: u32) -> i32 {
    if data.is_null() {
        return -22;
    }
    let _guard = lock_dev();
    let d = unsafe { &mut *dev() };
    let slice = unsafe { core::slice::from_raw_parts(data, len as usize) };
    d.submit_pcm(slice) as i32
}

unsafe extern "C" fn hda_start() -> i32 {
    let _guard = lock_dev();
    let d = unsafe { &mut *dev() };
    if !d.is_ready {
        return -19;
    }
    d.start_stream();
    0
}

unsafe extern "C" fn hda_stop() -> i32 {
    let _guard = lock_dev();
    let d = unsafe { &mut *dev() };
    d.stop_stream();
    0
}

unsafe extern "C" fn hda_set_volume(volume: u8) -> i32 {
    let _guard = lock_dev();
    let d = unsafe { &mut *dev() };
    if !d.is_ready {
        return -19;
    }
    d.set_volume(volume);
    0
}

unsafe extern "C" fn hda_get_volume() -> u8 {
    let _guard = lock_dev();
    unsafe { (*dev()).volume }
}

unsafe extern "C" fn hda_is_streaming() -> i32 {
    let _guard = lock_dev();
    unsafe { (*dev()).is_streaming as i32 }
}

unsafe extern "C" fn hda_position() -> u32 {
    let _guard = lock_dev();
    unsafe { (*dev()).position() }
}

unsafe extern "C" fn hda_quiesce() -> i32 {
    let _guard = lock_dev();
    unsafe { (*dev()).stop_stream() };
    0
}

unsafe extern "C" fn hda_release() -> i32 {
    let _guard = lock_dev();
    unsafe { (*dev()).release() };
    0
}

static HDA_NAME: &[u8] = b"hda0";

static AUDIO_OPS: AudioOpsV1 = AudioOpsV1 {
    version: 1,
    size: AUDIO_OPS_SIZE,
    name: HDA_NAME.as_ptr(),
    name_len: 4,
    caps: 0,
    priority: 100,
    probe: Some(hda_audio_probe),
    submit_pcm: Some(hda_submit_pcm),
    start: Some(hda_start),
    stop: Some(hda_stop),
    set_volume: Some(hda_set_volume),
    get_volume: Some(hda_get_volume),
    is_streaming: Some(hda_is_streaming),
    position: Some(hda_position),
    quiesce: Some(hda_quiesce),
    release: Some(hda_release),
    reserved: [0; 4],
};

// ---- APDRV entry points ----

#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let ids = dev_id(handle);
    let vendor = (ids[0] & 0xFFFF) as u16;
    let device = (ids[0] >> 16) as u16;
    let class = ((ids[1] >> 16) & 0xFF) as u8;
    let subclass = ((ids[1] >> 8) & 0xFF) as u8;
    let known = vendor == HDA_VENDOR_INTEL
        && (device == HDA_DEV_ICH6
            || device == HDA_DEV_ICH7
            || device == HDA_DEV_ICH8
            || device == HDA_DEV_ICH9);
    let hda_class = class == HDA_CLASS && subclass == HDA_SUBCLASS;
    if !known && !hda_class {
        return PROBE_NOMATCH;
    }
    let loc = dev_loc(handle);
    if loc == 0 {
        return -19;
    }
    if unsafe { (*dev()).mmio.valid() || (*dev()).is_ready } {
        log("HDA: module already owns a controller\n");
        return -16; // EBUSY
    }
    let (kind, bar) = dev_bar(handle, 0);
    if kind != 0 || bar == 0 {
        log("HDA: BAR0 is not an MMIO BAR\n");
        return -19;
    }
    if mmio_map(bar, HDA_MMIO_SIZE) == 0 {
        log("HDA: register map failed\n");
        return -12;
    }
    let regs = Mmio::new(bar, HDA_MMIO_SIZE as usize);
    // Never reset a controller the compiled-in HDA path already drives:
    // the kernel has no audio handoff (quiesce + registry repoint) yet.
    let gctl = unsafe { regs.read_u32(HDA_REG_GCTL) };
    let corbctl = unsafe { regs.read_u8(HDA_REG_CORBCTL) };
    let rirbctl = unsafe { regs.read_u8(HDA_REG_RIRBCTL) };
    if (gctl & HDA_GCTL_CRST) != 0 && ((corbctl & 0x02) != 0 || (rirbctl & 0x02) != 0) {
        log("HDA: controller in use by boot core; handoff unsupported\n");
        return PROBE_NOMATCH;
    }
    enable_bus_mastering(loc);
    unsafe {
        (*dev()).handle = handle;
        (*dev()).mmio = regs;
    }
    if let Err(err) = unsafe { (*dev()).init_hw() } {
        log("HDA: ");
        log(err);
        log("\n");
        unsafe { (*dev()).release() };
        return -5;
    }
    let slot = match audio_pcm_register(&AUDIO_OPS) {
        Some(slot) => slot,
        None => {
            log("HDA: audio_pcm_register failed\n");
            unsafe { (*dev()).release() };
            return -5;
        }
    };
    unsafe { (*dev()).slot = slot };
    log("HDA: registered PCM sink hda0\n");
    PROBE_OK
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    0
}

/// Unregister the PCM sink; `audio_unregister` runs the ops table's
/// quiesce + release callbacks, which tear the controller down.
fn teardown() {
    let slot = unsafe { (*dev()).slot };
    if slot != u32::MAX {
        unsafe { (*dev()).slot = u32::MAX };
        let _ = audio_pcm_unregister(slot);
    }
    let _guard = lock_dev();
    unsafe {
        let d = &mut *dev();
        if d.mmio.valid() || d.is_ready {
            d.release();
        }
    }
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    teardown();
    0
}

#[no_mangle]
pub extern "C" fn apdrv_remove(handle: u32) -> i32 {
    if unsafe { (*dev()).handle } != handle {
        return -19;
    }
    teardown();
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
    caps: CAP_PCI | CAP_MMIO | CAP_DMA_COHERENT | CAP_AUDIO,
    flags: 0,
    matches: [
        (match_vendor_device(0x8086, 0x2668)),
        (match_vendor_device(0x8086, 0x27D8)),
        (match_vendor_device(0x8086, 0x284B)),
        (match_vendor_device(0x8086, 0x293E)),
        // High Definition Audio controller: PCI class 04h / subclass 03h.
        (match_pci(0, 0, 0x04, 0x03, 0, MATCH_CLASS | MATCH_SUBCLASS)),
    ],
}
