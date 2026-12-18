//! Native Cirrus Logic GD5446 (CL-GD5446) VGA/SVGA display driver.
//!
//! The GD5446 (PCI `1013:00B8`) is the "Alpine"/"Picasso4" family VGA
//! controller that QEMU exposes as `-vga cirrus`. By the time this driver
//! runs, the firmware VGA BIOS has already sized the video DRAM and brought
//! the card up, so the driver only takes over the display pipeline:
//!
//! * unlock the Cirrus extension registers (`SR6 = 0x12`),
//! * program the VGA sequencer, CRTC, graphics and attribute controllers for
//!   a 1024x768 packed-pixel mode,
//! * select the pixel depth through the hidden DAC register (port `0x3C6`
//!   is read four times, which arms the next write to land in the hidden
//!   register) and enable linear addressing with `SR7` bit 4,
//! * map PCI BAR0 and publish the framebuffer.
//!
//! Register programming follows the Cirrus GD54xx programming model used by
//! the Linux `cirrusfb` driver and the XFree86 "Alpine" driver. The pixel
//! format is 16bpp RGB565 when at least 1.5 MiB of video memory is
//! available, otherwise 8bpp palette-indexed (an RGB332 palette is
//! installed).
//!
//! [`framebuffer`] returns `(base, width, height, pitch_bytes)`; use [`bpp`]
//! for the pixel depth. [`flush`] is a documented no-op: the framebuffer is
//! linear and write-combined, so CPU stores are the display contents and
//! there is no staging buffer to push.

use crate::arch::x86_64::io::{inb, io_wait, outb};
use crate::drivers::pci::{
    enable_bus_mastering, find_device, read_config_u32, write_config_u32, PciDevice,
};
use crate::drivers::purple_detect::{self, DeviceCategory, DeviceState};
use crate::drivers::serial;
use crate::sync::Spinlock;

/// Cirrus Logic PCI vendor ID.
pub const CIRRUS_VENDOR_ID: u16 = 0x1013;
/// CL-GD5446 ("Alpine"/"Picasso4") PCI device ID.
pub const CIRRUS_DEVICE_GD5446: u16 = 0x00B8;

/// Visible width of the mode this driver programs.
pub const WIDTH: u32 = 1024;
/// Visible height of the mode this driver programs.
pub const HEIGHT: u32 = 768;
/// Bytes needed by the 8bpp mode.
const BYTES_8BPP: u32 = WIDTH * HEIGHT;
/// Bytes needed by the 16bpp mode.
const BYTES_16BPP: u32 = WIDTH * HEIGHT * 2;

/// PCI command register offset.
const PCI_COMMAND: u8 = 0x04;
/// PCI BAR0 offset (linear framebuffer aperture).
const PCI_BAR0: u8 = 0x10;
/// I/O decode, memory decode and bus mastering.
const PCI_COMMAND_DECODE: u32 = 0x0007;

/// Smallest aperture we are willing to drive.
const MIN_BAR_BYTES: u64 = 1024 * 1024;
/// Largest aperture we are willing to drive (GD5446 boards use 16 or 32 MiB).
const MAX_BAR_BYTES: u64 = 64 * 1024 * 1024;

/// Legacy VGA I/O ports. The miscellaneous output write forces colour
/// addressing, so the 0x3Dx ports are valid afterwards.
const VGA_MISC_WRITE: u16 = 0x3C2;
const VGA_SEQ_INDEX: u16 = 0x3C4;
const VGA_SEQ_DATA: u16 = 0x3C5;
const VGA_DAC_MASK: u16 = 0x3C6;
const VGA_DAC_WRITE_INDEX: u16 = 0x3C8;
const VGA_DAC_DATA: u16 = 0x3C9;
const VGA_GR_INDEX: u16 = 0x3CE;
const VGA_GR_DATA: u16 = 0x3CF;
const VGA_CRTC_INDEX: u16 = 0x3D4;
const VGA_CRTC_DATA: u16 = 0x3D5;
const VGA_IN_STATUS: u16 = 0x3DA;
const VGA_ATTR_INDEX: u16 = 0x3C0;
const VGA_ATTR_DATA_WRITE: u16 = 0x3C0;

/// Miscellaneous output register: colour I/O, video RAM enable, VCLK3 and
/// negative H/V sync (the VESA 1024x768@60 timing).
const MISC_1024X768_60: u8 = 0xEF;
/// VCLK3 numerator: 14.31818 MHz * 118 / 26 = 64.98 MHz (VESA: 65.00 MHz).
const VCLK_NUMERATOR: u8 = 118;
/// VCLK3 denominator (26 in the 5-bit field) with post-scalar 0.
const VCLK_DENOMINATOR: u8 = 26 << 1;

/// VGA CRTC timing for 1024x768@60, derived with the formulas used by the
/// XFree86 `vgaHWInit()` and its `[HV]BlankKGA()` overscan fix. Index `i` is
/// CRi; CR13 (display offset) is patched in at run time for the pixel depth.
const CRTC_1024X768_60: [u8; 25] = [
    0xA3, // CR00 H total          (1344 / 8 - 5)
    0x7F, // CR01 H display end    (1024 / 8 - 1)
    0x7F, // CR02 H blank start    (1024 / 8 - 1)
    0x86, // CR03 H blank end
    0x83, // CR04 H sync start     (1048 / 8)
    0x94, // CR05 H sync end
    0x24, // CR06 V total          (806 - 2)
    0xF5, // CR07 overflow (V total/display/sync/blank bits 8 and 9)
    0x00, // CR08 preset row scan
    0x60, // CR09 max scan line / V blank start bit 9 / line compare bit 9
    0x00, // CR10 cursor start
    0x00, // CR11 cursor end
    0x00, // CR12 start address high
    0x00, // CR13 start address low
    0x00, // CR14 cursor location high
    0x00, // CR15 cursor location low
    0x03, // CR16 V sync start     (771 & 0xff)
    0x29, // CR17 V sync end       (777 & 0xf) | 0x20
    0xFF, // CR18 V display end    (768 - 1)
    0x00, // CR19 offset           (patched: pitch >> 3)
    0x00, // CR20 underline row scan
    0xFF, // CR21 V blank start    (768 - 1)
    0x24, // CR22 V blank end      (KGA-adjusted)
    0xC3, // CR23 mode control     (byte mode, no CGA wrap)
    0xFF, // CR24 line compare
];

/// One packed-pixel mode supported by the driver.
#[derive(Copy, Clone)]
struct Mode {
    bpp: u32,
    pitch: u32,
    /// Bits OR'ed into the Cirrus extended sequencer mode register (SR7).
    sr7_bits: u8,
    /// Value written to the hidden DAC register (0x3C6 after four reads).
    hidden_dac: u8,
}

fn mode_for_bpp(bpp: u32) -> Option<Mode> {
    match bpp {
        16 => Some(Mode {
            bpp: 16,
            pitch: WIDTH * 2,
            // Keep the ISA window bits, enable linear addressing (bit 4)
            // and select the 16bpp SVGA mode (bits 2:1 = 11).
            sr7_bits: 0x17,
            // 16bpp with the XGA 5-6-5 colour ordering.
            hidden_dac: 0xC1,
        }),
        8 => Some(Mode {
            bpp: 8,
            pitch: WIDTH,
            // Linear addressing plus the 8bpp SVGA mode.
            sr7_bits: 0x11,
            hidden_dac: 0x00,
        }),
        _ => None,
    }
}

#[inline]
unsafe fn read_seq(index: u8) -> u8 {
    outb(VGA_SEQ_INDEX, index);
    inb(VGA_SEQ_DATA)
}

#[inline]
unsafe fn write_seq(index: u8, value: u8) {
    outb(VGA_SEQ_INDEX, index);
    outb(VGA_SEQ_DATA, value);
}

#[inline]
unsafe fn read_crtc(index: u8) -> u8 {
    outb(VGA_CRTC_INDEX, index);
    inb(VGA_CRTC_DATA)
}

#[inline]
unsafe fn write_crtc(index: u8, value: u8) {
    outb(VGA_CRTC_INDEX, index);
    outb(VGA_CRTC_DATA, value);
}

#[inline]
unsafe fn read_gr(index: u8) -> u8 {
    outb(VGA_GR_INDEX, index);
    inb(VGA_GR_DATA)
}

#[inline]
unsafe fn write_gr(index: u8, value: u8) {
    outb(VGA_GR_INDEX, index);
    outb(VGA_GR_DATA, value);
}

/// Bounded poll for vertical retrace, so a misprogrammed mode can never hang
/// the boot.
fn wait_for_vblank() {
    let mut spins = 0u32;
    // Bit 3 of the input status register is the vertical retrace flag.
    unsafe {
        while (inb(VGA_IN_STATUS) & 0x08) == 0 && spins < 200_000 {
            core::hint::spin_loop();
            spins += 1;
        }
    }
}

/// Install a deterministic RGB332 palette for the 8bpp mode.
fn load_rgb332_palette() {
    // SAFETY: DAC ports of the probed GD5446.
    unsafe {
        outb(VGA_DAC_WRITE_INDEX, 0x00);
        for index in 0..=255u32 {
            let red = ((index >> 5) & 0x07) as u8 * 9;
            let green = ((index >> 2) & 0x07) as u8 * 9;
            let blue = (index & 0x03) as u8 * 21;
            outb(VGA_DAC_DATA, red);
            outb(VGA_DAC_DATA, green);
            outb(VGA_DAC_DATA, blue);
        }
    }
}

/// Program a packed-pixel mode and turn the display back on.
fn program_mode(mode: &Mode) -> bool {
    if mode.bpp != 8 && mode.bpp != 16 {
        return false;
    }

    // SAFETY: every access is to the legacy VGA ports of the GD5446 found on
    // the PCI bus; no other driver owns them at this point in the boot.
    unsafe {
        // Blank the display and hold the sequencer in reset while the
        // register set is rewritten (xf86 `vgaHWProtect`).
        write_seq(0x00, 0x01);
        write_seq(0x01, 0x21);

        // Colour I/O addressing, video RAM enable, VCLK3, sync polarity.
        outb(VGA_MISC_WRITE, MISC_1024X768_60);
        io_wait();

        // Unlock the Cirrus extension register group.
        write_seq(0x06, 0x12);

        write_seq(0x01, 0x01); // 8-dot clock, full bandwidth
        write_seq(0x02, 0x0F); // all planes writable
        write_seq(0x03, 0x00); // no character map select
        write_seq(0x04, 0x0A); // chain4 + extended memory, odd/even off
        let sr7 = (read_seq(0x07) & 0xE0) | mode.sr7_bits;
        write_seq(0x07, sr7); // linear addressing + pixel depth
        write_seq(0x0E, VCLK_NUMERATOR); // VCLK3 numerator
        write_seq(0x1E, VCLK_DENOMINATOR); // VCLK3 denominator/post-scalar
        write_seq(0x12, 0x00); // hardware cursor off
        write_seq(0x1F, read_seq(0x1F) & !0x40); // use VCLK3, not MCLK

        // Unlock CR0-CR7 before touching the timing registers.
        write_crtc(0x11, read_crtc(0x11) & 0x7F);
        for (index, value) in CRTC_1024X768_60.iter().enumerate() {
            let index = index as u8;
            if index == 0x13 {
                write_crtc(index, (mode.pitch >> 3) as u8);
            } else {
                write_crtc(index, *value);
            }
        }
        write_crtc(0x1A, 0x00); // no interlace
        let cr1b = (read_crtc(0x1B) & 0xA0)
            | (((mode.pitch >> 7) as u8) & 0x10)
            | (((mode.pitch >> 6) as u8) & 0x40)
            | 0x22;
        write_crtc(0x1B, cr1b); // offset extension + extended controls
        write_crtc(0x1D, read_crtc(0x1D) & 0x7F); // start address bit 19 = 0

        // Graphics controller: packed pixels through the linear aperture.
        write_gr(0x00, 0x00);
        write_gr(0x01, 0x00);
        write_gr(0x02, 0x00);
        write_gr(0x03, 0x00);
        write_gr(0x04, 0x00);
        write_gr(0x05, 0x40); // 256-colour shift mode
        write_gr(0x06, 0x05); // A0000 64 KiB graphics window
        write_gr(0x07, 0x0F);
        write_gr(0x08, 0xFF);
        write_gr(0x0B, 0x28); // extended addressing, 16 KiB bank granularity
        write_gr(0x0C, 0xFF);
        write_gr(0x0D, 0x00);
        write_gr(0x0E, 0x00);
        write_gr(0x17, (read_gr(0x17) & !0x04) | 0x08);
        write_gr(0x18, read_gr(0x18) & !0x20); // no VCLK/2
        write_gr(0x31, 0x04); // reset the blitter
        write_gr(0x31, 0x00);

        // Pixel mask, then the hidden DAC register. Four reads of 0x3C6
        // arm the following write to hit the hidden register instead of the
        // pixel mask. ISA I/O delays are used instead of timer sleeps so the
        // sequence also works during early boot.
        outb(VGA_DAC_MASK, 0xFF);
        for _ in 0..4 {
            let _ = inb(VGA_DAC_MASK);
            io_wait();
        }
        outb(VGA_DAC_MASK, mode.hidden_dac);
        io_wait();

        if mode.bpp == 8 {
            load_rgb332_palette();
        }

        // Attribute controller: identity palette, graphics mode, all planes
        // enabled, no panning. Reading the input status resets the
        // index/data flip-flop before each phase.
        let _ = inb(VGA_IN_STATUS);
        for index in 0..0x15u8 {
            let value = match index {
                0x00..=0x0F => index,
                0x10 => 0x41, // graphics mode, 8-bit colour
                0x12 => 0x0F, // all four planes
                _ => 0x00,
            };
            outb(VGA_ATTR_INDEX, index);
            outb(VGA_ATTR_DATA_WRITE, value);
        }
        let _ = inb(VGA_IN_STATUS);
        outb(VGA_ATTR_INDEX, 0x20); // hand palette addressing back to video

        // Re-enable the display.
        write_seq(0x01, 0x01);
        write_seq(0x00, 0x03);
    }

    // Let the CRTC latch the new timing for a couple of frames.
    wait_for_vblank();
    wait_for_vblank();
    true
}

/// PCI aperture description for BAR0.
struct BarInfo {
    base: u64,
    size: u64,
}

/// Validate and size BAR0. Sizing is done with I/O and memory decode
/// disabled, then the original BAR and command register are restored.
fn probe_bar0(device: &PciDevice) -> Option<BarInfo> {
    let (bus, slot, func) = (device.bus, device.slot, device.func);
    let command = read_config_u32(bus, slot, func, PCI_COMMAND);

    write_config_u32(bus, slot, func, PCI_COMMAND, command & !PCI_COMMAND_DECODE);
    let original = read_config_u32(bus, slot, func, PCI_BAR0);
    write_config_u32(bus, slot, func, PCI_BAR0, 0xFFFF_FFFF);
    let mask = read_config_u32(bus, slot, func, PCI_BAR0);
    write_config_u32(bus, slot, func, PCI_BAR0, original);
    write_config_u32(bus, slot, func, PCI_COMMAND, command);

    // The GD5446 uses a 32-bit memory BAR for its linear framebuffer.
    if (original & 0x7) != 0 {
        return None;
    }

    let base = device.bar_addr_64(0) & !0xF;
    let size = u64::from(!(mask & 0xFFFF_FFF0)) + 1;
    if base == 0 || !size.is_power_of_two() || !(MIN_BAR_BYTES..=MAX_BAR_BYTES).contains(&size) {
        return None;
    }
    Some(BarInfo { base, size })
}

/// Read the DRAM configuration registers and return the amount of video
/// memory in KiB, clamped to the firmware-assigned aperture.
fn detect_vram_kib(bar_size: u64) -> u32 {
    // SAFETY: classic VGA I/O ports of the probed GD5446.
    let (sr0f, sr17) = unsafe {
        outb(VGA_SEQ_INDEX, 0x06); // unlock Cirrus extensions
        outb(VGA_SEQ_DATA, 0x12);
        io_wait();
        (read_seq(0x0F), read_seq(0x17))
    };

    // DRAM size decoding for the GD5446 (XFree86 Cirrus driver):
    // SR0F[4:3] = DRAM bandwidth, SR0F[7] = second bank, SR17 = size ext.
    let mut kib: u32 = 1024;
    if (sr0f & 0x18) == 0x18 {
        if (sr0f & 0x80) != 0 {
            if (sr17 & 0x80) != 0 {
                kib = 2048;
            } else if (sr17 & 0x02) != 0 {
                kib = 3072;
            } else {
                kib = 4096;
            }
        } else if (sr17 & 0x50) == 0 {
            kib = 2048;
        }
    }

    let bar_kib = (bar_size / 1024).min(u64::from(u32::MAX)) as u32;
    kib.min(bar_kib)
}

/// Framebuffer geometry reported by a successful bring-up.
struct DisplayInfo {
    base: u64,
    width: u32,
    height: u32,
    pitch: u32,
    bpp: u32,
    vram_kib: u32,
}

fn bring_up(device: &PciDevice) -> Option<DisplayInfo> {
    enable_bus_mastering(device.bus, device.slot, device.func);
    let bar = probe_bar0(device)?;
    let vram_kib = detect_vram_kib(bar.size);

    // 8bpp needs 768 KiB, 16bpp needs exactly 1.5 MiB of video memory.
    if u64::from(vram_kib) * 1024 < u64::from(BYTES_8BPP) {
        return None;
    }
    let bpp = if u64::from(vram_kib) * 1024 >= u64::from(BYTES_16BPP) {
        16
    } else {
        8
    };
    let mode = mode_for_bpp(bpp)?;

    // Map the aperture before touching it; the identity map is write
    // combined for the framebuffer range.
    crate::mm::vmm::map_framebuffer_range(bar.base, (vram_kib as usize) * 1024).ok()?;

    if !program_mode(&mode) {
        return None;
    }

    // Clear the visible area: black in both RGB565 and RGB332.
    let visible_bytes = mode.pitch as usize * HEIGHT as usize;
    // SAFETY: the aperture is mapped for vram_kib KiB and visible_bytes is
    // smaller than that (checked above).
    unsafe {
        core::ptr::write_bytes(bar.base as *mut u8, 0, visible_bytes);
    }

    Some(DisplayInfo {
        base: bar.base,
        width: WIDTH,
        height: HEIGHT,
        pitch: mode.pitch,
        bpp: mode.bpp,
        vram_kib,
    })
}

struct CirrusState {
    ready: bool,
    base: *mut u8,
    width: u32,
    height: u32,
    pitch: u32,
    bpp: u32,
}

impl CirrusState {
    const fn new() -> Self {
        Self {
            ready: false,
            base: core::ptr::null_mut(),
            width: 0,
            height: 0,
            pitch: 0,
            bpp: 0,
        }
    }
}

// SAFETY: the framebuffer pointer is a kernel-owned physical aperture that is
// only accessed through the locked driver state.
unsafe impl Send for CirrusState {}

static STATE: Spinlock<CirrusState> = Spinlock::new(CirrusState::new());

/// Probe the GD5446, program a linear mode and register it with
/// PurpleDetect. Returns `true` when the display is ready (including when it
/// already was).
pub fn init() -> bool {
    let mut state = STATE.lock();
    if state.ready {
        return true;
    }

    let Some(device) = find_device(CIRRUS_VENDOR_ID, CIRRUS_DEVICE_GD5446) else {
        return false;
    };
    let display = match bring_up(&device) {
        Some(display) => display,
        None => {
            drop(state);
            serial::println("Cirrus GD5446: display pipeline not configured");
            return false;
        }
    };

    state.base = display.base as *mut u8;
    state.width = display.width;
    state.height = display.height;
    state.pitch = display.pitch;
    state.bpp = display.bpp;
    state.ready = true;
    drop(state);

    let _ = purple_detect::register(
        DeviceCategory::Display,
        "CIRRUS",
        "Cirrus Logic",
        "GD5446 VGA",
        "PCI",
        ((device.bus as u64) << 16) | ((device.slot as u64) << 11) | ((device.func as u64) << 8),
        device.irq_line,
        DeviceState::Active,
    );

    serial::print("Cirrus GD5446: linear framebuffer online, 1024x768@");
    serial::print_u64(display.bpp as u64);
    serial::print("bpp, ");
    serial::print_u64(display.vram_kib as u64);
    serial::print(" KiB VRAM at 0x");
    serial::print_hex(display.base);
    serial::println("");
    true
}

/// Linear framebuffer as `(base, width, height, pitch_bytes)`.
///
/// The pixel format follows [`bpp`]: 8bpp is palette indexed (RGB332 was
/// installed), 16bpp is RGB565.
pub fn framebuffer() -> Option<(*mut u8, u32, u32, u32)> {
    let state = STATE.lock();
    if state.ready && !state.base.is_null() {
        Some((state.base, state.width, state.height, state.pitch))
    } else {
        None
    }
}

/// Pixel depth of the active mode (8 or 16), or 0 when the display is not
/// ready.
pub fn bpp() -> u32 {
    let state = STATE.lock();
    if state.ready {
        state.bpp
    } else {
        0
    }
}

/// Flush a rectangle to the display.
///
/// The GD5446 framebuffer is linear and write-combined, so CPU stores are
/// already the displayed contents: there is no staging buffer or off-screen
/// surface to push. The rectangle is clamped against the visible area and
/// the call is otherwise a no-op.
pub fn flush(x: u32, y: u32, w: u32, h: u32) {
    let state = STATE.lock();
    if !state.ready {
        return;
    }
    let _end_x = x.saturating_add(w).min(state.width);
    let _end_y = y.saturating_add(h).min(state.height);
    // Intentional no-op, see the doc comment above.
}
