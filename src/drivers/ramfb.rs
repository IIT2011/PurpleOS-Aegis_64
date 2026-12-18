//! Native QEMU `ramfb` display driver.
//!
//! `ramfb` (`-device ramfb`) is a linear framebuffer living in guest RAM that
//! is programmed through QEMU's firmware configuration (fw_cfg) device. The
//! guest locates the `etc/ramfb` item in the fw_cfg file directory and writes
//! a 28-byte record (framebuffer address, fourcc, flags, width, height,
//! stride) through the fw_cfg DMA interface; QEMU then scans the buffer out to
//! the display.
//!
//! x86 fw_cfg registers (QEMU `docs/specs/fw_cfg.rst`):
//!   - 0x510: 16-bit selector (little-endian on the I/O port)
//!   - 0x511: 8-bit data port
//!   - 0x514: 64-bit DMA address register (big-endian; write the high half
//!     first, the low half triggers the transfer)
//!
//! The DMA descriptor and the ramfb configuration record share one
//! page-aligned scratch page. Every directory offset and length is validated
//! and the DMA completion wait is bounded.

use core::sync::atomic::{compiler_fence, Ordering};

use crate::arch::x86_64::io::{inb, outl, outw};
use crate::drivers::purple_detect::{self, DeviceCategory, DeviceState};
use crate::drivers::{dma, serial};
use crate::mm::pmm::PAGE_SIZE;
use crate::sync::Spinlock;

/* fw_cfg x86 I/O ports */
const FW_CFG_CTL: u16 = 0x510;
const FW_CFG_DATA: u16 = 0x511;
const FW_CFG_DMA_HIGH: u16 = 0x514;
const FW_CFG_DMA_LOW: u16 = 0x518;

/* Well-known fw_cfg selector keys */
const FW_CFG_SIGNATURE: u16 = 0x0000;
const FW_CFG_ID: u16 = 0x0001;
const FW_CFG_FILE_DIR: u16 = 0x0019;
const FW_CFG_FILE_FIRST: u16 = 0x0020;

/* FW_CFG_ID feature bits */
const FW_CFG_VERSION_DMA: u32 = 1 << 1;

/* fw_cfg DMA access control bits (FWCfgDmaAccess.control) */
const FW_CFG_DMA_CTL_ERROR: u32 = 0x01;
const FW_CFG_DMA_CTL_SELECT: u32 = 0x08;
const FW_CFG_DMA_CTL_WRITE: u32 = 0x10;

/* `etc/ramfb` payload: struct RAMFBCfg from QEMU hw/display/ramfb.c */
const RAMFB_ITEM_NAME: &str = "etc/ramfb";
const RAMFB_CFG_LEN: u32 = 28;
/// DRM_FORMAT_XRGB8888, spelled 'X' 'R' '2' '4'.
const FOURCC_XRGB8888: u32 = 0x3432_5258;

pub const RAMFB_WIDTH: u32 = 1024;
pub const RAMFB_HEIGHT: u32 = 768;
pub const RAMFB_BPP: u32 = 32;
pub const RAMFB_STRIDE: u32 = RAMFB_WIDTH * (RAMFB_BPP / 8);

/* Scratch page layout: DMA descriptor first, then the configuration. */
const DMA_DESC_OFF: usize = 0;
const DMA_CFG_OFF: usize = 16;

/// Bound for the file-directory scan (each entry is 64 bytes).
const MAX_DIR_ENTRIES: u32 = 1024;
/// Bound for polling the DMA control word after a transfer is kicked.
const DMA_POLL_LIMIT: u32 = 1_000_000;

struct RamfbState {
    fb_phys: usize,
    width: u32,
    height: u32,
    stride: u32,
    ready: bool,
}

static RAMFB: Spinlock<RamfbState> = Spinlock::new(RamfbState {
    fb_phys: 0,
    width: 0,
    height: 0,
    stride: 0,
    ready: false,
});

unsafe fn fw_cfg_select(key: u16) {
    outw(FW_CFG_CTL, key);
}

unsafe fn fw_cfg_read(buffer: &mut [u8]) {
    for byte in buffer.iter_mut() {
        *byte = inb(FW_CFG_DATA);
    }
}

/// Probes the fw_cfg signature and the DMA feature bit (`FW_CFG_ID` bit 1).
fn fw_cfg_dma_available() -> bool {
    unsafe {
        fw_cfg_select(FW_CFG_SIGNATURE);
        let mut signature = [0u8; 4];
        fw_cfg_read(&mut signature);
        if &signature != b"QEMU" {
            return false;
        }

        fw_cfg_select(FW_CFG_ID);
        let mut id = [0u8; 4];
        fw_cfg_read(&mut id);
        (u32::from_le_bytes(id) & FW_CFG_VERSION_DMA) != 0
    }
}

/// Walks the fw_cfg file directory and returns `(selector, size)` for
/// `etc/ramfb`. The directory is `u32 count` (big-endian) followed by
/// `count` entries of `{ u32 size; u16 select; u16 reserved; char name[56] }`,
/// all big-endian.
fn find_ramfb_item() -> Option<(u16, u32)> {
    unsafe {
        fw_cfg_select(FW_CFG_FILE_DIR);

        let mut raw_count = [0u8; 4];
        fw_cfg_read(&mut raw_count);
        let count = u32::from_be_bytes(raw_count);
        if count == 0 || count > MAX_DIR_ENTRIES {
            return None;
        }

        for _ in 0..count {
            let mut entry = [0u8; 64];
            fw_cfg_read(&mut entry);

            let size = u32::from_be_bytes([entry[0], entry[1], entry[2], entry[3]]);
            let select = u16::from_be_bytes([entry[4], entry[5]]);
            let name = &entry[8..64];
            let name_len = name
                .iter()
                .position(|&byte| byte == 0)
                .unwrap_or(name.len());

            if name.get(..name_len) == Some(RAMFB_ITEM_NAME.as_bytes()) {
                if select < FW_CFG_FILE_FIRST || size != RAMFB_CFG_LEN {
                    return None;
                }
                return Some((select, size));
            }
        }
        None
    }
}

/// Writes the `RAMFBCfg` record. All fields are big-endian on the wire.
unsafe fn write_ramfb_config(cfg: *mut u8, fb_phys: u64) {
    core::ptr::write_volatile(cfg as *mut u64, fb_phys.to_be());
    core::ptr::write_volatile(cfg.add(8) as *mut u32, FOURCC_XRGB8888.to_be());
    core::ptr::write_volatile(cfg.add(12) as *mut u32, 0u32);
    core::ptr::write_volatile(cfg.add(16) as *mut u32, RAMFB_WIDTH.to_be());
    core::ptr::write_volatile(cfg.add(20) as *mut u32, RAMFB_HEIGHT.to_be());
    core::ptr::write_volatile(cfg.add(24) as *mut u32, RAMFB_STRIDE.to_be());
}

/// Requests a DMA write of `len` bytes at physical `src_phys` into fw_cfg item
/// `key`. Returns true only when the transfer completed without the error bit.
unsafe fn dma_write(desc_phys: u64, key: u16, src_phys: u64, len: u32) -> bool {
    if desc_phys == 0 || src_phys == 0 || len == 0 {
        return false;
    }

    let desc = desc_phys as *mut u32;
    let control = ((key as u32) << 16) | FW_CFG_DMA_CTL_SELECT | FW_CFG_DMA_CTL_WRITE;
    core::ptr::write_volatile(desc, control.to_be());
    core::ptr::write_volatile(desc.add(1), len.to_be());
    core::ptr::write_volatile(desc.add(2) as *mut u64, src_phys.to_be());
    compiler_fence(Ordering::SeqCst);

    outl(FW_CFG_DMA_HIGH, ((desc_phys >> 32) as u32).to_be());
    outl(FW_CFG_DMA_LOW, (desc_phys as u32).to_be());

    for _ in 0..DMA_POLL_LIMIT {
        let status = u32::from_be(core::ptr::read_volatile(desc));
        if status & FW_CFG_DMA_CTL_ERROR != 0 {
            return false;
        }
        if status == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// Paints a red/green gradient so the first frames are visibly non-blank.
fn fill_test_pattern(fb: *mut u8, width: u32, height: u32, stride: u32) {
    if fb.is_null() || width == 0 || height == 0 {
        return;
    }
    let pixels_per_row = (stride / 4) as usize;
    if pixels_per_row == 0 {
        return;
    }
    let rows = height as usize;
    let columns = (width as usize).min(pixels_per_row);
    let max_x = (width - 1).max(1) as usize;
    let max_y = (height - 1).max(1) as usize;
    let Some(len) = pixels_per_row.checked_mul(rows) else {
        return;
    };

    let pixels = unsafe { core::slice::from_raw_parts_mut(fb as *mut u32, len) };
    for (y, row) in pixels.chunks_mut(pixels_per_row).enumerate().take(rows) {
        for (x, pixel) in row.iter_mut().enumerate().take(columns) {
            let red = (x * 255 / max_x) as u32;
            let green = (y * 255 / max_y) as u32;
            *pixel = (red << 16) | (green << 8) | 0x40;
        }
    }
}

/// Brings up the QEMU ramfb display at 1024x768 XRGB8888.
///
/// Returns false when fw_cfg, its DMA interface, the `etc/ramfb` item or the
/// framebuffer/DMA allocations are unavailable; the caller then keeps the
/// existing VBE/software display path.
pub fn init() -> bool {
    let already_ready = RAMFB.lock().ready;
    if already_ready {
        return true;
    }

    if !fw_cfg_dma_available() {
        serial::println("RAMFB: fw_cfg DMA interface not available");
        return false;
    }

    let Some((key, size)) = find_ramfb_item() else {
        serial::println("RAMFB: fw_cfg item etc/ramfb not found");
        return false;
    };
    if size != RAMFB_CFG_LEN {
        serial::println("RAMFB: unexpected etc/ramfb configuration size");
        return false;
    }

    let Some(fb_bytes) = (RAMFB_STRIDE as usize).checked_mul(RAMFB_HEIGHT as usize) else {
        return false;
    };
    if fb_bytes < PAGE_SIZE {
        return false;
    }

    let Some((fb_ptr, fb_phys)) = (unsafe { dma::alloc_coherent(fb_bytes) }) else {
        serial::println("RAMFB: unable to allocate the framebuffer");
        return false;
    };
    let Some((dma_ptr, dma_phys)) = (unsafe { dma::alloc_coherent(PAGE_SIZE) }) else {
        unsafe { dma::free_coherent(fb_ptr, fb_bytes) };
        serial::println("RAMFB: unable to allocate the fw_cfg DMA page");
        return false;
    };

    fill_test_pattern(fb_ptr, RAMFB_WIDTH, RAMFB_HEIGHT, RAMFB_STRIDE);

    let cfg_phys = dma_phys + DMA_CFG_OFF as u64;
    unsafe { write_ramfb_config(dma_ptr.add(DMA_CFG_OFF), fb_phys) };

    if !unsafe { dma_write(dma_phys + DMA_DESC_OFF as u64, key, cfg_phys, RAMFB_CFG_LEN) } {
        unsafe {
            dma::free_coherent(dma_ptr, PAGE_SIZE);
            dma::free_coherent(fb_ptr, fb_bytes);
        }
        serial::println("RAMFB: fw_cfg DMA write of the ramfb configuration failed");
        return false;
    }

    {
        let mut state = RAMFB.lock();
        state.fb_phys = fb_phys as usize;
        state.width = RAMFB_WIDTH;
        state.height = RAMFB_HEIGHT;
        state.stride = RAMFB_STRIDE;
        state.ready = true;
    }

    serial::print("RAMFB: QEMU ramfb display online (fw_cfg #");
    serial::print_u64(key as u64);
    serial::print(", FB: 0x");
    serial::print_hex(fb_phys);
    serial::print(", ");
    serial::print_u64(RAMFB_WIDTH as u64);
    serial::print("x");
    serial::print_u64(RAMFB_HEIGHT as u64);
    serial::print("@");
    serial::print_u64(RAMFB_BPP as u64);
    serial::println("bpp, XRGB8888)");

    if purple_detect::register(
        DeviceCategory::Display,
        "RAMFB",
        "QEMU",
        "fw_cfg Early Framebuffer",
        "fw_cfg",
        fb_phys,
        0,
        DeviceState::Active,
    )
    .is_none()
    {
        serial::println("RAMFB: PurpleDetect registry full; device not registered");
    }

    true
}

/// Returns `(base, width, height, stride_bytes)` once `init()` succeeded.
pub fn framebuffer() -> Option<(*mut u8, u32, u32, u32)> {
    let state = RAMFB.lock();
    if state.ready && state.fb_phys != 0 {
        Some((
            state.fb_phys as *mut u8,
            state.width,
            state.height,
            state.stride,
        ))
    } else {
        None
    }
}

pub fn is_ready() -> bool {
    RAMFB.lock().ready
}
