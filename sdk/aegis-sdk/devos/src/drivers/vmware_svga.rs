//! Native VMware SVGA II display driver for PurpleOS / Aegis64.
//!
//! Drives the VMware SVGA II adapter (PCI 15AD:0405) as emulated by QEMU
//! (`-device vmware-svga`), by VMware products and by VirtualBox's VMSVGA.
//! BAR0 is the index/value register window, BAR1 the linear framebuffer and
//! BAR2 the command FIFO. Register indices, FIFO protocol and command IDs
//! follow VMware's published `svga_reg.h` and the SVGA device interface
//! specification.
//!
//! Provenance: clean-room pure Rust implementation (`#![no_std]` compatible);
//! the public SVGA register specification was the only hardware reference.

use crate::arch::x86_64::io::{inl, outl};
use crate::drivers::pci::{self, PciDevice};
use crate::drivers::purple_detect::{self, DeviceCategory, DeviceState};
use crate::drivers::serial;
use crate::mm::vmm;
use crate::sync::Spinlock;

/// PCI vendor ID of the VMware SVGA device.
pub const SVGA_VENDOR_ID: u16 = 0x15AD;
/// PCI device ID of the VMware SVGA II device.
pub const SVGA_DEVICE_ID: u16 = 0x0405;

/* PCI BAR assignment on the SVGA II device. */
const SVGA_IO_BAR: usize = 0;
const SVGA_FB_BAR: usize = 1;
const SVGA_FIFO_BAR: usize = 2;

/* Register ports, relative to BAR0 (svga_reg.h). */
const SVGA_INDEX_PORT: u16 = 0;
const SVGA_VALUE_PORT: u16 = 1;

/* Device version IDs (svga_reg.h). */
const SVGA_MAGIC: u32 = 0x0090_0000;
const SVGA_ID_0: u32 = SVGA_MAGIC << 8;
const SVGA_ID_1: u32 = (SVGA_MAGIC << 8) | 1;
const SVGA_ID_2: u32 = (SVGA_MAGIC << 8) | 2;

/* Register indices (svga_reg.h). */
const SVGA_REG_ID: u32 = 0;
const SVGA_REG_ENABLE: u32 = 1;
const SVGA_REG_WIDTH: u32 = 2;
const SVGA_REG_HEIGHT: u32 = 3;
const SVGA_REG_MAX_WIDTH: u32 = 4;
const SVGA_REG_MAX_HEIGHT: u32 = 5;
const SVGA_REG_BITS_PER_PIXEL: u32 = 7;
const SVGA_REG_BYTES_PER_LINE: u32 = 12;
const SVGA_REG_FB_START: u32 = 13;
const SVGA_REG_FB_OFFSET: u32 = 14;
const SVGA_REG_VRAM_SIZE: u32 = 15;
const SVGA_REG_FB_SIZE: u32 = 16;
const SVGA_REG_CAPABILITIES: u32 = 17;
const SVGA_REG_MEM_START: u32 = 18;
const SVGA_REG_MEM_SIZE: u32 = 19;
const SVGA_REG_CONFIG_DONE: u32 = 20;
const SVGA_REG_SYNC: u32 = 21;
const SVGA_REG_BUSY: u32 = 22;

/* SVGA_REG_ENABLE values (svga_reg.h). */
const SVGA_REG_ENABLE_ENABLE: u32 = 1;

/* FIFO register indices, in 32-bit words from the start of BAR2. */
const SVGA_FIFO_MIN_REG: usize = 0;
const SVGA_FIFO_MAX_REG: usize = 1;
const SVGA_FIFO_NEXT_CMD_REG: usize = 2;
const SVGA_FIFO_STOP_REG: usize = 3;
const SVGA_FIFO_BASIC_REGS: u32 = 4;
/* The device requires at least 10 KiB between SVGA_FIFO_MIN and _MAX. */
const SVGA_FIFO_MIN_BYTES: u32 = 10 * 1024;

/* FIFO command IDs (svga_reg.h). */
const SVGA_CMD_UPDATE: u32 = 1;

/* Boot display mode requested by this driver. */
const SVGA_DEFAULT_WIDTH: u32 = 1024;
const SVGA_DEFAULT_HEIGHT: u32 = 768;
const SVGA_DEFAULT_BPP: u32 = 32;
const SVGA_BYTES_PER_PIXEL: u32 = 4;

/* Bounded waits: the boot path runs with interrupts disabled. */
const SYNC_POLL_LIMIT: usize = 100_000;
const FIFO_SYNC_RETRIES: usize = 8;

/// Live SVGA device state. Addresses are the identity-mapped physical
/// addresses, so the structure stays plain-old-data and `Send`.
struct SvgaState {
    io_base: u16,
    fb_addr: u64,
    width: u32,
    height: u32,
    /// Bytes between the starts of two scanlines.
    pitch: u32,
    bpp: u32,
    fifo_addr: u64,
    fifo_size: u32,
    enabled: bool,
}

impl SvgaState {
    const fn new() -> Self {
        Self {
            io_base: 0,
            fb_addr: 0,
            width: 0,
            height: 0,
            pitch: 0,
            bpp: 0,
            fifo_addr: 0,
            fifo_size: 0,
            enabled: false,
        }
    }
}

static SVGA: Spinlock<SvgaState> = Spinlock::new(SvgaState::new());

fn svga_read(io_base: u16, index: u32) -> u32 {
    let Some(index_port) = io_base.checked_add(SVGA_INDEX_PORT) else {
        return 0;
    };
    let Some(value_port) = io_base.checked_add(SVGA_VALUE_PORT) else {
        return 0;
    };
    // SAFETY: BAR0 was validated as an I/O window covering both register
    // ports; index/value dword accesses are the documented interface.
    unsafe {
        outl(index_port, index);
        inl(value_port)
    }
}

fn svga_write(io_base: u16, index: u32, value: u32) {
    let Some(index_port) = io_base.checked_add(SVGA_INDEX_PORT) else {
        return;
    };
    let Some(value_port) = io_base.checked_add(SVGA_VALUE_PORT) else {
        return;
    };
    // SAFETY: see `svga_read`.
    unsafe {
        outl(index_port, index);
        outl(value_port, value);
    }
}

fn fifo_reg_address(state: &SvgaState, index: usize) -> Option<u64> {
    if index >= SVGA_FIFO_BASIC_REGS as usize || state.fifo_addr == 0 {
        return None;
    }
    let end = (index as u64).checked_add(1)?.checked_mul(4)?;
    if end > u64::from(state.fifo_size) {
        return None;
    }
    state.fifo_addr.checked_add(index as u64 * 4)
}

fn fifo_read_reg(state: &SvgaState, index: usize) -> u32 {
    let Some(address) = fifo_reg_address(state, index) else {
        return 0;
    };
    // SAFETY: `fifo_reg_address` bounds the access to the mapped FIFO window
    // and keeps it dword aligned.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn fifo_write_reg(state: &SvgaState, index: usize, value: u32) {
    let Some(address) = fifo_reg_address(state, index) else {
        return;
    };
    // SAFETY: see `fifo_read_reg`.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) };
}

/// Sanity-check the FIFO ring registers against the mapped FIFO size.
fn fifo_layout_valid(min: u32, max: u32, next: u32, stop: u32, size: u32) -> bool {
    if (min | max | next | stop) & 3 != 0 {
        return false;
    }
    if min < SVGA_FIFO_BASIC_REGS * 4 || min >= max || max > size {
        return false;
    }
    if max - min < SVGA_FIFO_MIN_BYTES {
        return false;
    }
    next >= min && next < max && stop >= min && stop < max
}

/// Free bytes in the FIFO ring. One dword is always kept free by callers so
/// a full ring stays distinguishable from an empty one.
fn fifo_free_bytes(min: u32, max: u32, next: u32, stop: u32) -> u32 {
    let ring = max - min;
    // Data is queued in ring order from STOP (consumer) to NEXT_CMD (producer).
    let used = if next >= stop {
        next - stop
    } else {
        (max - stop) + (next - min)
    };
    ring - used
}

fn legacy_sync(io_base: u16) -> bool {
    svga_write(io_base, SVGA_REG_SYNC, 1);
    for _ in 0..SYNC_POLL_LIMIT {
        if svga_read(io_base, SVGA_REG_BUSY) == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// Append one command to the FIFO, waiting a bounded time for space.
fn fifo_write(state: &SvgaState, words: &[u32]) -> bool {
    if state.fifo_addr == 0 || state.fifo_size == 0 {
        return false;
    }
    let Some(bytes) = (words.len() as u32).checked_mul(4) else {
        return false;
    };
    if bytes == 0 {
        return true;
    }
    for _ in 0..FIFO_SYNC_RETRIES {
        let min = fifo_read_reg(state, SVGA_FIFO_MIN_REG);
        let max = fifo_read_reg(state, SVGA_FIFO_MAX_REG);
        let next = fifo_read_reg(state, SVGA_FIFO_NEXT_CMD_REG);
        let stop = fifo_read_reg(state, SVGA_FIFO_STOP_REG);
        if !fifo_layout_valid(min, max, next, stop, state.fifo_size) {
            return false;
        }
        let free = fifo_free_bytes(min, max, next, stop);
        if free > 4 && bytes <= free - 4 {
            let mut offset = next;
            for &word in words {
                let Some(address) = state.fifo_addr.checked_add(u64::from(offset)) else {
                    return false;
                };
                // SAFETY: `offset` is dword aligned and stays within
                // [min, max), which lies inside the mapped FIFO window.
                unsafe { core::ptr::write_volatile(address as *mut u32, word) };
                offset += 4;
                if offset >= max {
                    offset = min;
                }
            }
            // Publish the command words before advancing NEXT_CMD.
            core::sync::atomic::fence(core::sync::atomic::Ordering::Release);
            fifo_write_reg(state, SVGA_FIFO_NEXT_CMD_REG, offset);
            return true;
        }
        // FIFO full: drain it with the legacy SYNC/BUSY handshake, bounded.
        if !legacy_sync(state.io_base) {
            return false;
        }
    }
    false
}

fn clamp_rect(
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    screen_w: u32,
    screen_h: u32,
) -> Option<(u32, u32, u32, u32)> {
    if screen_w == 0 || screen_h == 0 || x >= screen_w || y >= screen_h {
        return None;
    }
    let w = w.min(screen_w - x);
    let h = h.min(screen_h - y);
    if w == 0 || h == 0 {
        return None;
    }
    Some((x, y, w, h))
}

fn negotiate_id(io_base: u16) -> Option<u32> {
    let mut id = SVGA_ID_2;
    loop {
        svga_write(io_base, SVGA_REG_ID, id);
        if svga_read(io_base, SVGA_REG_ID) == id {
            return Some(id);
        }
        if id <= SVGA_ID_0 {
            return None;
        }
        id -= 1;
    }
}

/// Program the preferred (e.g. UEFI GOP) or 1024x768x32 mode.
fn program_mode(io_base: u16, pref_w: u32, pref_h: u32) -> Option<(u32, u32, u32)> {
    let max_width = svga_read(io_base, SVGA_REG_MAX_WIDTH);
    let max_height = svga_read(io_base, SVGA_REG_MAX_HEIGHT);
    let mut width = if pref_w >= 640 { pref_w } else { SVGA_DEFAULT_WIDTH };
    let mut height = if pref_h >= 480 { pref_h } else { SVGA_DEFAULT_HEIGHT };
    if max_width != 0 && max_width != u32::MAX {
        width = width.min(max_width);
    }
    if max_height != 0 && max_height != u32::MAX {
        height = height.min(max_height);
    }
    if width == 0 || height == 0 {
        return None;
    }

    let current_width = svga_read(io_base, SVGA_REG_WIDTH);
    let current_height = svga_read(io_base, SVGA_REG_HEIGHT);
    let current_bpp = svga_read(io_base, SVGA_REG_BITS_PER_PIXEL);
    if current_width != width || current_height != height || current_bpp != SVGA_DEFAULT_BPP {
        svga_write(io_base, SVGA_REG_WIDTH, width);
        svga_write(io_base, SVGA_REG_HEIGHT, height);
        svga_write(io_base, SVGA_REG_BITS_PER_PIXEL, SVGA_DEFAULT_BPP);
    }

    let width = svga_read(io_base, SVGA_REG_WIDTH);
    let height = svga_read(io_base, SVGA_REG_HEIGHT);
    let bpp = svga_read(io_base, SVGA_REG_BITS_PER_PIXEL);
    if width == 0 || height == 0 || bpp != SVGA_DEFAULT_BPP {
        return None;
    }
    Some((width, height, bpp))
}

fn io_bar_size(mask: u32) -> u64 {
    if mask & 1 == 0 {
        return 0;
    }
    let address_mask = (mask & 0xFFFF) as u16 & !0x3;
    if address_mask == 0 {
        return 0;
    }
    u64::from((!address_mask).wrapping_add(1))
}

fn mem_bar_size(mask: u32) -> u64 {
    let address_mask = mask & 0xFFFF_FFF0;
    if address_mask == 0 {
        return 0;
    }
    u64::from((!address_mask).wrapping_add(1))
}

/// Non-destructively size a PCI BAR (write all ones, read the mask, restore).
/// 64-bit memory BARs are skipped because sizing them would require touching
/// the upper dword as well.
fn probe_bar_size(device: &PciDevice, index: usize) -> u64 {
    if index >= 6 {
        return 0;
    }
    let offset = 0x10u8 + (index as u8) * 4;
    let original = pci::read_config_u32(device.bus, device.slot, device.func, offset);
    if original == 0 || original == u32::MAX {
        return 0;
    }
    if original & 1 != 0 {
        pci::write_config_u32(device.bus, device.slot, device.func, offset, u32::MAX);
        let mask = pci::read_config_u32(device.bus, device.slot, device.func, offset);
        pci::write_config_u32(device.bus, device.slot, device.func, offset, original);
        return io_bar_size(mask);
    }
    if original & 0x6 == 0x4 {
        return 0;
    }
    pci::write_config_u32(device.bus, device.slot, device.func, offset, u32::MAX);
    let mask = pci::read_config_u32(device.bus, device.slot, device.func, offset);
    pci::write_config_u32(device.bus, device.slot, device.func, offset, original);
    mem_bar_size(mask)
}

fn bring_up(device: &PciDevice, pref_w: u32, pref_h: u32) -> Option<SvgaState> {
    pci::enable_bus_mastering(device.bus, device.slot, device.func);

    if device.bar0 == 0 || device.bar0 == u32::MAX || (device.bar0 & 1) == 0 {
        serial::println("VMware SVGA: BAR0 is not an I/O register window");
        return None;
    }
    let io_base = device.bar_addr_64(SVGA_IO_BAR);
    if io_base == 0 || io_base > u16::MAX as u64 {
        serial::println("VMware SVGA: BAR0 I/O base is invalid");
        return None;
    }
    let io_base = io_base as u16;
    if io_base.checked_add(SVGA_VALUE_PORT).is_none() {
        serial::println("VMware SVGA: BAR0 cannot host the register ports");
        return None;
    }
    let io_window = probe_bar_size(device, SVGA_IO_BAR);
    if io_window != 0 && io_window < 8 {
        serial::println("VMware SVGA: BAR0 I/O window is too small");
        return None;
    }

    let Some(version) = negotiate_id(io_base) else {
        serial::println("VMware SVGA: device ID negotiation failed");
        return None;
    };
    if version < SVGA_ID_1 {
        serial::println("VMware SVGA: device does not expose the FIFO registers");
        return None;
    }
    let capabilities = svga_read(io_base, SVGA_REG_CAPABILITIES);
    serial::print("VMware SVGA: negotiated device ID 0x");
    serial::print_hex(u64::from(version));
    serial::print(", capabilities 0x");
    serial::print_hex(u64::from(capabilities));
    serial::println("");

    // Leave SVGA mode while the mode registers are reprogrammed.
    if svga_read(io_base, SVGA_REG_ENABLE) != 0 {
        svga_write(io_base, SVGA_REG_ENABLE, 0);
    }

    let Some((width, height, bpp)) = program_mode(io_base, pref_w, pref_h) else {
        serial::println("VMware SVGA: could not program a 32-bit-per-pixel mode");
        return None;
    };

    let fb_start_reg = u64::from(svga_read(io_base, SVGA_REG_FB_START));
    let fb_offset = u64::from(svga_read(io_base, SVGA_REG_FB_OFFSET));
    let fb_size = svga_read(io_base, SVGA_REG_FB_SIZE);
    let vram_size = svga_read(io_base, SVGA_REG_VRAM_SIZE);
    let pitch = svga_read(io_base, SVGA_REG_BYTES_PER_LINE);
    let bar1 = device.bar_addr_64(SVGA_FB_BAR);
    let bar1_window = probe_bar_size(device, SVGA_FB_BAR);

    let fb_start = if fb_start_reg != 0 {
        fb_start_reg
    } else {
        bar1
    };
    if bar1 != 0 && fb_start != bar1 {
        serial::print("VMware SVGA: BAR1 0x");
        serial::print_hex(bar1);
        serial::print(" differs from SVGA_REG_FB_START 0x");
        serial::print_hex(fb_start);
        serial::println("; trusting the device register");
    }
    let Some(fb_addr) = fb_start.checked_add(fb_offset) else {
        serial::println("VMware SVGA: framebuffer address overflow");
        return None;
    };
    if fb_addr == 0 || fb_addr & 3 != 0 || fb_size == 0 || pitch == 0 {
        serial::println("VMware SVGA: framebuffer geometry is incomplete");
        return None;
    }
    if pitch % SVGA_BYTES_PER_PIXEL != 0 || pitch < width.saturating_mul(SVGA_BYTES_PER_PIXEL) {
        serial::println("VMware SVGA: framebuffer pitch is too small for the mode");
        return None;
    }
    let Some(visible_bytes) = u64::from(pitch).checked_mul(u64::from(height)) else {
        serial::println("VMware SVGA: framebuffer size overflow");
        return None;
    };
    let Some(visible_end) = fb_offset.checked_add(visible_bytes) else {
        serial::println("VMware SVGA: framebuffer size overflow");
        return None;
    };
    if visible_bytes == 0 || visible_end > u64::from(fb_size) {
        serial::println("VMware SVGA: visible framebuffer exceeds SVGA_REG_FB_SIZE");
        return None;
    }
    if bar1_window != 0 {
        let Some(bar1_end) = bar1.checked_add(bar1_window) else {
            serial::println("VMware SVGA: BAR1 range overflow");
            return None;
        };
        let Some(fb_end) = fb_addr.checked_add(visible_bytes) else {
            serial::println("VMware SVGA: framebuffer range overflow");
            return None;
        };
        if fb_start < bar1 || fb_addr < bar1 || fb_end > bar1_end {
            serial::println("VMware SVGA: framebuffer region is outside BAR1");
            return None;
        }
    }
    if vmm::map_framebuffer_range(fb_addr, visible_bytes as usize).is_err() {
        serial::println("VMware SVGA: framebuffer aperture could not be mapped");
        return None;
    }

    let mem_start_reg = u64::from(svga_read(io_base, SVGA_REG_MEM_START));
    let mem_size = svga_read(io_base, SVGA_REG_MEM_SIZE);
    let bar2 = device.bar_addr_64(SVGA_FIFO_BAR);
    let bar2_window = probe_bar_size(device, SVGA_FIFO_BAR);
    let fifo_start = if mem_start_reg != 0 {
        mem_start_reg
    } else {
        bar2
    };
    if bar2 != 0 && fifo_start != bar2 {
        serial::print("VMware SVGA: BAR2 0x");
        serial::print_hex(bar2);
        serial::print(" differs from SVGA_REG_MEM_START 0x");
        serial::print_hex(fifo_start);
        serial::println("; trusting the device register");
    }
    if fifo_start == 0
        || fifo_start & 3 != 0
        || mem_size < SVGA_FIFO_MIN_BYTES + SVGA_FIFO_BASIC_REGS * 4
    {
        serial::println("VMware SVGA: command FIFO geometry is unusable");
        return None;
    }
    let Some(fifo_end) = fifo_start.checked_add(u64::from(mem_size)) else {
        serial::println("VMware SVGA: command FIFO range overflow");
        return None;
    };
    if bar2_window != 0 {
        let Some(bar2_end) = bar2.checked_add(bar2_window) else {
            serial::println("VMware SVGA: BAR2 range overflow");
            return None;
        };
        if fifo_start < bar2 || fifo_end > bar2_end {
            serial::println("VMware SVGA: command FIFO is outside BAR2");
            return None;
        }
    }
    if vmm::map_mmio_range(fifo_start, mem_size as usize).is_err() {
        serial::println("VMware SVGA: command FIFO could not be mapped");
        return None;
    }

    let mut state = SvgaState {
        io_base,
        fb_addr,
        width,
        height,
        pitch,
        bpp,
        fifo_addr: fifo_start,
        fifo_size: mem_size,
        enabled: false,
    };

    // Enable the SVGA display, then hand the command FIFO to the device.
    svga_write(io_base, SVGA_REG_CONFIG_DONE, 0);
    svga_write(io_base, SVGA_REG_ENABLE, SVGA_REG_ENABLE_ENABLE);
    let fifo_min = SVGA_FIFO_BASIC_REGS * 4;
    fifo_write_reg(&state, SVGA_FIFO_MIN_REG, fifo_min);
    fifo_write_reg(&state, SVGA_FIFO_MAX_REG, mem_size);
    fifo_write_reg(&state, SVGA_FIFO_NEXT_CMD_REG, fifo_min);
    fifo_write_reg(&state, SVGA_FIFO_STOP_REG, fifo_min);
    svga_write(io_base, SVGA_REG_CONFIG_DONE, 1);

    // Only trust the FIFO once the device preserved the ring registers.
    let min = fifo_read_reg(&state, SVGA_FIFO_MIN_REG);
    let max = fifo_read_reg(&state, SVGA_FIFO_MAX_REG);
    let next = fifo_read_reg(&state, SVGA_FIFO_NEXT_CMD_REG);
    let stop = fifo_read_reg(&state, SVGA_FIFO_STOP_REG);
    if !fifo_layout_valid(min, max, next, stop, mem_size) {
        serial::println("VMware SVGA: command FIFO did not initialize");
        svga_write(io_base, SVGA_REG_CONFIG_DONE, 0);
        svga_write(io_base, SVGA_REG_ENABLE, 0);
        return None;
    }

    serial::print("VMware SVGA: VRAM ");
    serial::print_u64(u64::from(vram_size));
    serial::print(" bytes, FIFO ");
    serial::print_u64(u64::from(mem_size));
    serial::println(" bytes");

    state.enabled = true;
    Some(state)
}

/// Probe and initialize the VMware SVGA II adapter.
///
/// Returns `true` when the framebuffer and command FIFO are usable. The
/// display is left in 1024x768x32, or in the current mode when that mode is
/// already active and 32 bits per pixel.
pub fn init() -> bool {
    init_with_preferred(0, 0)
}

/// Probe and initialize VMware SVGA II, honoring a preferred boot resolution
/// (such as UEFI GOP 1280x800) when supported by the adapter.
pub fn init_with_preferred(pref_w: u32, pref_h: u32) -> bool {
    if SVGA.lock().enabled {
        return true;
    }
    let Some(device) = pci::find_device(SVGA_VENDOR_ID, SVGA_DEVICE_ID) else {
        return false;
    };
    let Some(state) = bring_up(&device, pref_w, pref_h) else {
        return false;
    };

    serial::print("VMware SVGA: display online ");
    serial::print_u64(u64::from(state.width));
    serial::print("x");
    serial::print_u64(u64::from(state.height));
    serial::print("@");
    serial::print_u64(u64::from(state.bpp));
    serial::print("bpp, framebuffer 0x");
    serial::print_hex(state.fb_addr);
    serial::print(", FIFO 0x");
    serial::print_hex(state.fifo_addr);
    serial::print(", pitch ");
    serial::print_u64(u64::from(state.pitch));
    serial::println(" bytes/line");

    let fb_addr = state.fb_addr;
    let irq = device.irq_line;
    *SVGA.lock() = state;
    let _ = purple_detect::register(
        DeviceCategory::Display,
        "VMWARE_SVGA",
        "VMware",
        "SVGA II Display",
        "PCI",
        fb_addr,
        irq,
        DeviceState::Active,
    );
    true
}

/// Linear framebuffer as `(pointer, width, height, pitch)`, where `pitch` is
/// the number of bytes between two scanlines.
pub fn framebuffer() -> Option<(*mut u8, u32, u32, u32)> {
    let state = SVGA.lock();
    if !state.enabled {
        return None;
    }
    Some((
        state.fb_addr as *mut u8,
        state.width,
        state.height,
        state.pitch,
    ))
}

/// Ask the device to redraw the given rectangle from the framebuffer.
pub fn flush(x: u32, y: u32, w: u32, h: u32) {
    let state = SVGA.lock();
    if !state.enabled {
        return;
    }
    let Some((x, y, w, h)) = clamp_rect(x, y, w, h, state.width, state.height) else {
        return;
    };
    let command = [SVGA_CMD_UPDATE, x, y, w, h];
    let _ = fifo_write(&state, &command);
}

#[cfg(test)]
mod tests {
    use super::{clamp_rect, fifo_free_bytes, fifo_layout_valid, io_bar_size, mem_bar_size};

    #[test]
    fn fifo_layout_requires_the_basic_registers_and_a_10k_window() {
        assert!(fifo_layout_valid(16, 0x10000, 16, 16, 0x10000));
        assert!(!fifo_layout_valid(0, 0x10000, 0, 0, 0x10000));
        assert!(!fifo_layout_valid(16, 16 + 0x1000, 16, 16, 0x10000));
        assert!(!fifo_layout_valid(16, 0x10000, 16, 16, 0x8000));
        assert!(!fifo_layout_valid(18, 0x10000, 18, 18, 0x10000));
        assert!(!fifo_layout_valid(16, 0x10000, 0x10000, 16, 0x10000));
    }

    #[test]
    fn fifo_free_bytes_reports_the_whole_ring_when_empty() {
        assert_eq!(fifo_free_bytes(16, 0x10000, 16, 16), 0x10000 - 16);
        assert_eq!(
            fifo_free_bytes(16, 0x10000, 0x8000, 0x4000),
            0x10000 - 16 - 0x4000
        );
        assert_eq!(fifo_free_bytes(16, 0x10000, 0x4000, 0x8000), 0x4000);
    }

    #[test]
    fn clamp_rect_clips_to_the_screen_and_rejects_empty_rects() {
        assert_eq!(clamp_rect(0, 0, 10, 10, 1024, 768), Some((0, 0, 10, 10)));
        assert_eq!(
            clamp_rect(1020, 760, 10, 10, 1024, 768),
            Some((1020, 760, 4, 8))
        );
        assert_eq!(clamp_rect(1024, 0, 10, 10, 1024, 768), None);
        assert_eq!(clamp_rect(0, 0, 0, 10, 1024, 768), None);
        assert_eq!(clamp_rect(0, 0, 10, 10, 0, 0), None);
    }

    #[test]
    fn bar_size_masks_decode_power_of_two_windows() {
        assert_eq!(io_bar_size(0xFFFF_FFF1), 0x10);
        assert_eq!(io_bar_size(0xFFFF_FE01), 0x200);
        assert_eq!(io_bar_size(0), 0);
        assert_eq!(mem_bar_size(0xFF00_0000), 16 * 1024 * 1024);
        assert_eq!(mem_bar_size(0xFFFF_0000), 0x1_0000);
        assert_eq!(mem_bar_size(0), 0);
    }
}
