//! Native QXL display driver for PurpleOS / Aegis64.
//!
//! Drives QEMU's `-device qxl` (PCI 1B36:0100), the paravirtual graphics
//! adapter used by SPICE. Register and memory layouts follow
//! `spice-protocol`'s `qxl_dev.h`, the ABI header shared by QEMU and the
//! Linux `qxl` DRM driver. No register offset in this file is guessed.
//!
//! PCI BAR layout (`qxl_dev.h`, `QXL_RAM_RANGE_INDEX` .. `QXL_IO_RANGE_INDEX`):
//! - BAR0 (`QXL_RAM_RANGE_INDEX`): device RAM. The QXL RAM header lives at
//!   `QXLRom::ram_header_offset` inside it and the primary surface
//!   (surface 0) starts at `QXLRom::draw_area_offset`.
//! - BAR1 (`QXL_VRAM_RANGE_INDEX`): 32-bit VRAM window.
//! - BAR2 (`QXL_ROM_RANGE_INDEX`): ROM (`QXLRom`, `QXLModes`, mode table).
//! - BAR3 (`QXL_IO_RANGE_INDEX`): I/O ports (`QXL_IO_*`, one byte each).
//!
//! The driver brings the adapter up in native mode: it picks a 32-bpp mode
//! from the ROM mode table, registers the RAM BAR as a guest memory slot,
//! creates a linear `SPICE_SURFACE_FMT_32_xRGB` primary surface and flushes
//! dirty rectangles through the synchronous `QXL_IO_UPDATE_AREA` port. It
//! deliberately does not use the command ring, DMA or interrupts, so no
//! interrupt handler is needed.
//!
//! Provenance: clean-room pure Rust (`#![no_std]` compatible); `qxl_dev.h`
//! was the only hardware reference.

use crate::arch::x86_64::io::outb;
use crate::drivers::pci::{self, PciDevice};
use crate::drivers::purple_detect::{self, DeviceCategory, DeviceState};
use crate::drivers::serial;
use crate::mm::vmm;
use crate::sync::Spinlock;

/// PCI vendor ID of the QXL device (`REDHAT_PCI_VENDOR_ID`).
pub const QXL_VENDOR_ID: u16 = 0x1b36;
/// PCI device ID of the stable QXL interface (`QXL_DEVICE_ID_STABLE`).
pub const QXL_DEVICE_ID: u16 = 0x0100;

/* BAR indices (qxl_dev.h QXL_*_RANGE_INDEX). */
const QXL_RAM_BAR: usize = 0;
const QXL_VRAM_BAR: usize = 1;
const QXL_ROM_BAR: usize = 2;
const QXL_IO_BAR: usize = 3;

/* I/O port offsets inside BAR3 (qxl_dev.h enum). */
/// Wake the device for a pending command-ring entry.
#[allow(dead_code)] // documented ABI; the ring is not used by this driver
pub const QXL_IO_NOTIFY_CMD: u16 = 0;
/// Ask the device to refresh the area described in the RAM header.
pub const QXL_IO_UPDATE_AREA: u16 = 2;
/// Re-evaluate the PCI interrupt line from `int_pending & int_mask`.
pub const QXL_IO_UPDATE_IRQ: u16 = 3;
/// Reset the device into a known state.
pub const QXL_IO_RESET: u16 = 5;
/// Register the memory slot described in the RAM header.
pub const QXL_IO_MEMSLOT_ADD: u16 = 8;
/// Create the primary surface described in the RAM header.
pub const QXL_IO_CREATE_PRIMARY: u16 = 12;

/* Magic values: "QXRO" / "QXRA" stored little-endian (qxl_dev.h). */
const QXL_ROM_MAGIC: u32 = u32::from_le_bytes(*b"QXRO");
const QXL_RAM_MAGIC: u32 = u32::from_le_bytes(*b"QXRA");

/* Fixed offsets inside QXLRom (byte-packed qxl_dev.h layout). */
const ROM_MODES_OFFSET: usize = 24;
const ROM_DRAW_AREA_OFFSET: usize = 36;
const ROM_SURFACE0_AREA_SIZE: usize = 40;
const ROM_RAM_HEADER_OFFSET: usize = 44;
const ROM_SLOTS_START: usize = 64;
const ROM_SLOTS_END: usize = 65;
const ROM_SLOT_GEN_BITS: usize = 66;
const ROM_SLOT_ID_BITS: usize = 67;
const ROM_SLOT_GENERATION: usize = 68;
/// End of the ROM fields this driver reads.
const ROM_USED_END: usize = 69;

/* QXLMode entry layout: id, x_res, y_res, bits, stride, x_mili, y_mili, orientation. */
const ROM_MODE_SIZE: usize = 32;
const ROM_MODE_X_RES: usize = 4;
const ROM_MODE_Y_RES: usize = 8;
const ROM_MODE_BITS: usize = 12;
const ROM_MODE_STRIDE: usize = 16;
/// Upper bound on the mode-table walk, independent of the ROM-reported count.
const ROM_MAX_MODES: usize = 256;

/* Fixed offsets inside QXLRam (byte-packed qxl_dev.h layout). */
const RAM_MAGIC: usize = 0;
const RAM_INT_PENDING: usize = 4;
const RAM_INT_MASK: usize = 8;
const RAM_UPDATE_AREA: usize = 5256;
const RAM_UPDATE_SURFACE: usize = 5272;
const RAM_MEM_SLOT: usize = 5276;
const RAM_CREATE_SURFACE: usize = 5292;
/// End of the RAM header fields this driver touches (the full header is
/// 5412 bytes; QEMU reserves a full page for it).
const RAM_HEADER_USED_END: usize = 5332;

/* QXLInterrupt bits (qxl_dev.h). */
const QXL_INTERRUPT_ERROR: u32 = 1 << 3;

/* Spice surface ABI (qxl_dev.h). */
const SPICE_SURFACE_FMT_32_XRGB: u32 = 32;
const QXL_SURF_TYPE_PRIMARY: u32 = 0;
const QXL_BYTES_PER_PIXEL: u32 = 4;

/// Bounded poll budget for host-side header updates.
const RAM_MAGIC_POLL_LIMIT: usize = 100_000;

/// Live QXL device state. Addresses are identity-mapped physical addresses,
/// so the state stays plain-old-data and can be made `Send`.
struct QxlState {
    ready: bool,
    io_base: u16,
    io_size: u32,
    ram_header: *mut u8,
    fb_ptr: *mut u8,
    vram_ptr: *mut u8,
    vram_size: usize,
    width: u32,
    height: u32,
    /// Bytes between the starts of two scanlines.
    pitch: u32,
}

// SAFETY: the raw pointers are identity-mapped device apertures that stay
// valid for the lifetime of the kernel; the state is only reached through
// the spinlock.
unsafe impl Send for QxlState {}

impl QxlState {
    const fn new() -> Self {
        Self {
            ready: false,
            io_base: 0,
            io_size: 0,
            ram_header: core::ptr::null_mut(),
            fb_ptr: core::ptr::null_mut(),
            vram_ptr: core::ptr::null_mut(),
            vram_size: 0,
            width: 0,
            height: 0,
            pitch: 0,
        }
    }

    /// Poke one QXL I/O register. QEMU's I/O BAR only accepts single-byte
    /// accesses (`valid.max_access_size = 1`), hence `outb` everywhere.
    fn io_write(&self, index: u16, value: u8) -> bool {
        if self.io_base == 0 || u32::from(index) >= self.io_size {
            return false;
        }
        // SAFETY: `index` was validated against the probed I/O BAR size and
        // the base was validated as a 16-bit port address.
        unsafe { outb(self.io_base.wrapping_add(index), value) };
        true
    }

    /// Publish one dirty rectangle of surface 0 through `QXL_IO_UPDATE_AREA`.
    fn update_area(&self, x: u32, y: u32, w: u32, h: u32) {
        if self.ram_header.is_null()
            || w == 0
            || h == 0
            || x >= self.width
            || y >= self.height
            || u32::from(QXL_IO_UPDATE_AREA) >= self.io_size
        {
            return;
        }
        let right = x.saturating_add(w).min(self.width);
        let bottom = y.saturating_add(h).min(self.height);
        if right <= x || bottom <= y {
            return;
        }

        // SAFETY: BAR0 covers the whole RAM header (validated in `init`) and
        // every offset below is 4-byte aligned. `qxl_rect` is
        // { top, left, bottom, right }.
        unsafe {
            write_u32(self.ram_header, RAM_UPDATE_AREA, y);
            write_u32(self.ram_header, RAM_UPDATE_AREA + 4, x);
            write_u32(self.ram_header, RAM_UPDATE_AREA + 8, bottom);
            write_u32(self.ram_header, RAM_UPDATE_AREA + 12, right);
            write_u32(self.ram_header, RAM_UPDATE_SURFACE, 0);
        }
        memory_barrier();
        let _ = self.io_write(QXL_IO_UPDATE_AREA, 0);
    }
}

static QXL: Spinlock<QxlState> = Spinlock::new(QxlState::new());

#[inline]
unsafe fn read_u32(base: *const u8, offset: usize) -> u32 {
    // SAFETY: callers guarantee `offset` is 4-byte aligned and in bounds.
    unsafe { core::ptr::read_volatile(base.add(offset) as *const u32) }
}

#[inline]
unsafe fn read_u8(base: *const u8, offset: usize) -> u8 {
    // SAFETY: callers guarantee `offset` is in bounds.
    unsafe { core::ptr::read_volatile(base.add(offset)) }
}

#[inline]
unsafe fn write_u32(base: *mut u8, offset: usize, value: u32) {
    // SAFETY: callers guarantee `offset` is 4-byte aligned and in bounds.
    unsafe { core::ptr::write_volatile(base.add(offset) as *mut u32, value) };
}

#[inline]
unsafe fn write_u64(base: *mut u8, offset: usize, value: u64) {
    // QXLRam is byte-packed, so 64-bit fields are not 8-byte aligned. Split
    // them into two aligned 32-bit volatile accesses (x86-64, little-endian).
    // SAFETY: `offset` and `offset + 4` are 4-byte aligned and in bounds.
    unsafe {
        write_u32(base, offset, value as u32);
        write_u32(base, offset + 4, (value >> 32) as u32);
    }
}

/// Order prior MMIO writes before the following I/O port access (x86-64
/// write-combining memory is weakly ordered).
#[inline]
fn memory_barrier() {
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
}

/// Size encoded by an I/O BAR address mask.
fn io_bar_size(address_mask: u32) -> u64 {
    let mask = address_mask & 0xFFFF_FFFC;
    if mask == 0 {
        return 0;
    }
    u64::from((!mask).wrapping_add(1))
}

/// Size encoded by a 32-bit memory BAR address mask.
fn mem_bar_size(address_mask: u32) -> u64 {
    let mask = address_mask & 0xFFFF_FFF0;
    if mask == 0 {
        return 0;
    }
    u64::from((!mask).wrapping_add(1))
}

/// Non-destructively size a PCI BAR (write all ones, read the mask, restore).
/// 64-bit memory BARs are skipped because sizing them would require touching
/// the upper dword; QXL's BAR0..BAR3 are 32-bit memory or I/O BARs.
fn probe_bar_size(device: &PciDevice, index: usize) -> u64 {
    if index >= 6 {
        return 0;
    }
    let offset = 0x10u8 + (index as u8) * 4;
    let original = pci::read_config_u32(device.bus, device.slot, device.func, offset);
    if original == 0 || original == u32::MAX {
        return 0;
    }
    pci::write_config_u32(device.bus, device.slot, device.func, offset, u32::MAX);
    let mask = pci::read_config_u32(device.bus, device.slot, device.func, offset);
    pci::write_config_u32(device.bus, device.slot, device.func, offset, original);
    if original & 1 != 0 {
        io_bar_size(mask)
    } else if original & 0x6 == 0x4 {
        0
    } else {
        mem_bar_size(mask)
    }
}

fn checked_usize(value: u64) -> Option<usize> {
    match usize::try_from(value) {
        Ok(size) if size != 0 => Some(size),
        _ => None,
    }
}

/// Pick a 32-bpp mode from the ROM mode table. Prefers 1024x768, then
/// 800x600, then the first usable entry; falls back to 1024x768 when the
/// table has no 32-bpp entry (native mode does not require a listed mode).
fn select_mode(rom: *const u8, rom_size: usize, modes_offset: usize) -> (u32, u32) {
    const DEFAULT: (u32, u32) = (1024, 768);

    let Some(table_bytes) = rom_size
        .checked_sub(modes_offset)
        .and_then(|n| n.checked_sub(4))
    else {
        return DEFAULT;
    };
    // SAFETY: `modes_offset + 4` was just shown to be within the ROM BAR.
    let reported = unsafe { read_u32(rom, modes_offset) } as usize;
    let count = reported.min(table_bytes / ROM_MODE_SIZE).min(ROM_MAX_MODES);

    let mut best: Option<(u32, u32)> = None;
    let mut best_rank = u32::MAX;
    for i in 0..count {
        let Some(base) = modes_offset
            .checked_add(4)
            .and_then(|b| b.checked_add(i * ROM_MODE_SIZE))
        else {
            break;
        };
        // SAFETY: `base` is inside the mode table, which was bounded to the
        // mapped ROM BAR above.
        let x = unsafe { read_u32(rom, base + ROM_MODE_X_RES) };
        let y = unsafe { read_u32(rom, base + ROM_MODE_Y_RES) };
        let bits = unsafe { read_u32(rom, base + ROM_MODE_BITS) };
        let stride = unsafe { read_u32(rom, base + ROM_MODE_STRIDE) };
        if bits != 32 || x == 0 || y == 0 || stride < x.saturating_mul(QXL_BYTES_PER_PIXEL) {
            continue;
        }
        let rank = if (x, y) == (1024, 768) {
            0
        } else if (x, y) == (800, 600) {
            1
        } else {
            2
        };
        if rank < best_rank {
            best_rank = rank;
            best = Some((x, y));
        }
        if rank == 0 {
            break;
        }
    }

    match best {
        Some(mode) => mode,
        None => DEFAULT,
    }
}

/// Wait a bounded time for the device to publish the RAM header magic.
fn wait_for_ram_magic(ram_header: *const u8) -> bool {
    if ram_header.is_null() {
        return false;
    }
    for _ in 0..RAM_MAGIC_POLL_LIMIT {
        // SAFETY: `ram_header` points at the start of the validated header.
        if unsafe { read_u32(ram_header, RAM_MAGIC) } == QXL_RAM_MAGIC {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// Clear the visible primary surface through its linear mapping.
fn clear_framebuffer(fb: *mut u8, pitch: u32, height: u32) {
    if fb.is_null() {
        return;
    }
    let Some(bytes) = (pitch as usize).checked_mul(height as usize) else {
        return;
    };
    let words = bytes / 4;
    for i in 0..words {
        // SAFETY: `words * 4` never exceeds the validated surface size.
        unsafe { core::ptr::write_volatile(fb.add(i * 4) as *mut u32, 0) };
    }
    memory_barrier();
}

/// Probe, map and bring up the QXL adapter.
///
/// Returns `true` when a primary surface is live and `framebuffer()`/`flush()`
/// can be used.
pub fn init() -> bool {
    let mut state = QXL.lock();
    if state.ready {
        return true;
    }

    let Some(device) = pci::find_device(QXL_VENDOR_ID, QXL_DEVICE_ID) else {
        return false;
    };
    pci::enable_bus_mastering(device.bus, device.slot, device.func);

    let ram_base = device.bar_addr_64(QXL_RAM_BAR);
    let vram_base = device.bar_addr_64(QXL_VRAM_BAR);
    let rom_base = device.bar_addr_64(QXL_ROM_BAR);
    let io_base = device.bar_addr_64(QXL_IO_BAR);
    if ram_base == 0 || rom_base == 0 || io_base == 0 || io_base > u64::from(u16::MAX) {
        serial::println("QXL: required PCI BAR is missing");
        return false;
    }
    if device.bar0 & 1 != 0 || device.bar2 & 1 != 0 || device.bar3 & 1 == 0 {
        serial::println("QXL: unexpected PCI BAR types (want RAM/ROM mem, IO bar)");
        return false;
    }
    let io_base = io_base as u16;

    let io_size = probe_bar_size(&device, QXL_IO_BAR);
    if io_size > u64::from(u32::MAX) || io_size <= u64::from(QXL_IO_CREATE_PRIMARY) {
        serial::println("QXL: I/O BAR is too small for the QXL registers");
        return false;
    }
    let io_size = io_size as u32;

    let Some(ram_size) = checked_usize(probe_bar_size(&device, QXL_RAM_BAR)) else {
        serial::println("QXL: RAM BAR size is unusable");
        return false;
    };
    let Some(rom_size) = checked_usize(probe_bar_size(&device, QXL_ROM_BAR)) else {
        serial::println("QXL: ROM BAR size is unusable");
        return false;
    };
    if rom_size < ROM_USED_END {
        serial::println("QXL: ROM BAR is too small for QXLRom");
        return false;
    }
    let vram_size = match checked_usize(probe_bar_size(&device, QXL_VRAM_BAR)) {
        Some(size) => size,
        None => 0,
    };

    if vmm::map_framebuffer_range(ram_base, ram_size).is_err() {
        serial::println("QXL: RAM BAR could not be mapped");
        return false;
    }
    let ram_ptr = ram_base as *mut u8;

    if vmm::map_mmio_range(rom_base, rom_size).is_err() {
        serial::println("QXL: ROM BAR could not be mapped");
        return false;
    }
    let rom_ptr = rom_base as *const u8;

    let mut vram_ptr = core::ptr::null_mut();
    let mut vram_size = vram_size;
    if vram_base != 0 && vram_size != 0 && vmm::map_framebuffer_range(vram_base, vram_size).is_ok()
    {
        vram_ptr = vram_base as *mut u8;
    } else {
        vram_size = 0;
        serial::println("QXL: VRAM BAR unavailable; continuing without offscreen VRAM");
    }

    // SAFETY: BAR2 was validated to be at least ROM_USED_END bytes long.
    if unsafe { read_u32(rom_ptr, 0) } != QXL_ROM_MAGIC {
        serial::println("QXL: ROM BAR does not expose the QXLRom magic");
        return false;
    }

    // SAFETY: every offset below is inside ROM_USED_END, which fits BAR2.
    let modes_offset = unsafe { read_u32(rom_ptr, ROM_MODES_OFFSET) } as usize;
    let draw_area_offset = unsafe { read_u32(rom_ptr, ROM_DRAW_AREA_OFFSET) };
    let surface0_area_size = unsafe { read_u32(rom_ptr, ROM_SURFACE0_AREA_SIZE) };
    let ram_header_offset = unsafe { read_u32(rom_ptr, ROM_RAM_HEADER_OFFSET) } as usize;
    let slots_start = unsafe { read_u8(rom_ptr, ROM_SLOTS_START) };
    let slots_end = unsafe { read_u8(rom_ptr, ROM_SLOTS_END) };
    let slot_gen_bits = u32::from(unsafe { read_u8(rom_ptr, ROM_SLOT_GEN_BITS) });
    let slot_id_bits = u32::from(unsafe { read_u8(rom_ptr, ROM_SLOT_ID_BITS) });

    if ram_header_offset & 3 != 0 {
        serial::println("QXL: RAM header offset is not dword aligned");
        return false;
    }
    let Some(ram_header_end) = ram_header_offset.checked_add(RAM_HEADER_USED_END) else {
        serial::println("QXL: RAM header offset overflows");
        return false;
    };
    if ram_header_end > ram_size {
        serial::println("QXL: RAM header lies outside BAR0");
        return false;
    }
    if slots_start >= slots_end {
        serial::println("QXL: ROM reports an empty memory-slot range");
        return false;
    }
    let total_slot_bits = slot_gen_bits + slot_id_bits;
    if total_slot_bits == 0 || total_slot_bits > 64 || slot_gen_bits >= 64 {
        serial::println("QXL: ROM reports an invalid memslot address encoding");
        return false;
    }
    if modes_offset < ROM_USED_END || modes_offset >= rom_size {
        serial::println("QXL: ROM mode table offset is invalid");
        return false;
    }

    let (width, height) = select_mode(rom_ptr, rom_size, modes_offset);
    let Some(pitch) = width.checked_mul(QXL_BYTES_PER_PIXEL) else {
        return false;
    };
    let Some(fb_bytes) = pitch.checked_mul(height) else {
        return false;
    };
    let fb_bytes = fb_bytes as usize;
    let draw_offset = draw_area_offset as usize;
    let Some(fb_end) = draw_offset.checked_add(fb_bytes) else {
        serial::println("QXL: primary surface range overflows");
        return false;
    };
    let area_limit = if surface0_area_size != 0 {
        surface0_area_size as usize
    } else {
        ram_header_offset
    };
    if fb_end > area_limit || fb_end > ram_header_offset {
        serial::println("QXL: selected mode does not fit the draw area");
        return false;
    }

    state.io_base = io_base;
    state.io_size = io_size;
    // SAFETY: `ram_header_offset + RAM_HEADER_USED_END <= ram_size`, so the
    // header pointer stays inside the mapped BAR0.
    state.ram_header = unsafe { ram_ptr.add(ram_header_offset) };

    if !state.io_write(QXL_IO_RESET, 0) {
        serial::println("QXL: I/O BAR cannot reach QXL_IO_RESET");
        return false;
    }
    if !wait_for_ram_magic(state.ram_header) {
        serial::println("QXL: RAM header magic (QXRA) not found after reset");
        return false;
    }

    // No IRQ handler is installed, so keep the PCI interrupt line silent.
    // SAFETY: the RAM header is mapped and `int_mask` is an aligned field.
    unsafe { write_u32(state.ram_header, RAM_INT_MASK, 0) };
    memory_barrier();
    let _ = state.io_write(QXL_IO_UPDATE_IRQ, 0);

    // Register the RAM BAR as a guest memory slot. QXLPHYSICAL addresses are
    // BAR-relative when the slot starts at the BAR base (delta = 0 in QEMU).
    let slot_id = slots_start;
    let Some(slot_end) = ram_base.checked_add(ram_header_offset as u64) else {
        serial::println("QXL: memory slot range overflows");
        return false;
    };
    if slot_end <= ram_base {
        serial::println("QXL: memory slot range is empty");
        return false;
    }
    // SAFETY: `mem_slot` is an aligned field of the mapped RAM header.
    unsafe {
        write_u64(state.ram_header, RAM_MEM_SLOT, ram_base);
        write_u64(state.ram_header, RAM_MEM_SLOT + 8, slot_end);
    }
    memory_barrier();
    if !state.io_write(QXL_IO_MEMSLOT_ADD, slot_id) {
        serial::println("QXL: I/O BAR cannot reach QXL_IO_MEMSLOT_ADD");
        return false;
    }

    // QXLPHYSICAL = slot/generation bits | offset inside the slot
    // (qxl_dev.h, same encoding as the Linux qxl driver).
    let generation = u64::from(unsafe { read_u8(rom_ptr, ROM_SLOT_GENERATION) });
    let mut high_bits = (u64::from(slot_id) << slot_gen_bits) | generation;
    high_bits <<= 64 - total_slot_bits;
    let surface_mem = high_bits | u64::from(draw_area_offset);

    // qxl_surface_create, primary surface 0 in the RAM BAR.
    // SAFETY: `create_surface` is an aligned field inside the mapped header.
    unsafe {
        write_u32(state.ram_header, RAM_CREATE_SURFACE, width);
        write_u32(state.ram_header, RAM_CREATE_SURFACE + 4, height);
        write_u32(state.ram_header, RAM_CREATE_SURFACE + 8, pitch);
        write_u32(
            state.ram_header,
            RAM_CREATE_SURFACE + 12,
            SPICE_SURFACE_FMT_32_XRGB,
        );
        write_u32(state.ram_header, RAM_CREATE_SURFACE + 16, 0); // position
        write_u32(state.ram_header, RAM_CREATE_SURFACE + 20, 1); // mouse_mode
        write_u32(state.ram_header, RAM_CREATE_SURFACE + 24, 0); // flags
        write_u32(
            state.ram_header,
            RAM_CREATE_SURFACE + 28,
            QXL_SURF_TYPE_PRIMARY,
        );
        write_u64(state.ram_header, RAM_CREATE_SURFACE + 32, surface_mem);
    }
    memory_barrier();
    if !state.io_write(QXL_IO_CREATE_PRIMARY, 0) {
        serial::println("QXL: I/O BAR cannot reach QXL_IO_CREATE_PRIMARY");
        return false;
    }

    // The device reports protocol errors through QXL_INTERRUPT_ERROR.
    // SAFETY: `int_pending` is an aligned field of the mapped header.
    let pending = unsafe { read_u32(state.ram_header, RAM_INT_PENDING) };
    if pending & QXL_INTERRUPT_ERROR != 0 {
        serial::println("QXL: device rejected the primary surface configuration");
        return false;
    }

    // SAFETY: `draw_offset + fb_bytes <= ram_header_offset <= ram_size`.
    state.fb_ptr = unsafe { ram_ptr.add(draw_offset) };
    state.width = width;
    state.height = height;
    state.pitch = pitch;
    state.vram_ptr = vram_ptr;
    state.vram_size = vram_size;
    clear_framebuffer(state.fb_ptr, pitch, height);
    state.update_area(0, 0, width, height);
    state.ready = true;

    serial::print("QXL: paravirtual display online (PCI 1b36:0100) ");
    serial::print_u64(u64::from(width));
    serial::print("x");
    serial::print_u64(u64::from(height));
    serial::print("@32bpp, pitch ");
    serial::print_u64(u64::from(pitch));
    serial::print(", RAM 0x");
    serial::print_hex(ram_base);
    serial::print(" (header at +0x");
    serial::print_hex(ram_header_offset as u64);
    serial::print("), VRAM 0x");
    serial::print_hex(vram_base);
    serial::print(", ROM 0x");
    serial::print_hex(rom_base);
    serial::print(", IO 0x");
    serial::print_hex(u64::from(io_base));
    serial::println("");

    let _ = purple_detect::register(
        DeviceCategory::Display,
        "QXL",
        "Red Hat / QEMU",
        "QXL Paravirtual Graphics",
        "PCI",
        ram_base,
        device.irq_line,
        DeviceState::Active,
    );
    true
}

/// Linear primary framebuffer as `(pointer, width, height, pitch)`, where
/// `pitch` is the number of bytes between two scanlines.
///
/// The pointer stays valid once returned; the surface is never unmapped.
pub fn framebuffer() -> Option<(*mut u8, u32, u32, u32)> {
    let state = QXL.lock();
    if state.ready && !state.fb_ptr.is_null() {
        Some((state.fb_ptr, state.width, state.height, state.pitch))
    } else {
        None
    }
}

/// Ask the device to redraw one rectangle of the primary surface.
pub fn flush(x: u32, y: u32, w: u32, h: u32) {
    let state = QXL.lock();
    if !state.ready {
        return;
    }
    state.update_area(x, y, w, h);
}

/// Offscreen VRAM window mapped from BAR1 as `(pointer, size)`, when present.
pub fn vram() -> Option<(*mut u8, usize)> {
    let state = QXL.lock();
    if state.ready && !state.vram_ptr.is_null() && state.vram_size != 0 {
        Some((state.vram_ptr, state.vram_size))
    } else {
        None
    }
}

/// Whether a QXL primary surface is live.
pub fn is_available() -> bool {
    QXL.lock().ready
}
