//! Legacy IDE/PATA controller driver as an APDRV ABI v3 module.
//!
//! Ported from the kernel-resident storage path:
//! - `src/drivers/storage/ata_pio.rs` (ATA PIO identify/read/write/flush)
//! - `src/drivers/storage/atapi.rs` (ATAPI packet CD-ROM on the same
//!   legacy channel)
//!
//! The `BlockDevice` trait and the static registry of the kernel are
//! replaced by `BlockOpsV1` tables registered through `blk_register`.  All
//! register access uses the APDRV `port_*` imports; the PIT delay is
//! reproduced locally with port I/O (see `pio.rs`).
//!
//! Known boot-core interaction: the compiled-in ATA path already registers
//! `ata0..ata3` before modules load (`kernel::storage::init` runs before
//! `apdrv::init`).  Takeover/handoff for those entries is not wired in the
//! kernel yet, so on an IDE root this module currently registers a second
//! set of block devices rather than replacing the boot-core ones.  See
//! `REPORT.md`.

#![no_std]
#![no_main]

use aegis_driver_sdk::*;
use core::ffi::c_void;

mod ata_pio;
mod atapi;
mod pio;

use ata_pio::{AtaDevice, ATA_PRIMARY_CTRL, ATA_PRIMARY_IO, ATA_SECONDARY_CTRL, ATA_SECONDARY_IO};

// A module must not pull in non-inlined `core` functions (the APDRV import
// allowlist has no `core` symbols), so runtime strings are logged as raw
// bytes through `log_str` instead of going through `str::from_utf8`.
extern "C" {
    fn log_str(ptr: *const u8, len: usize);
}

fn log_bytes(bytes: &[u8]) {
    unsafe { log_str(bytes.as_ptr(), bytes.len()) }
}

fn ata_name(slot: usize) -> &'static [u8] {
    match slot {
        0 => b"ata0",
        1 => b"ata1",
        2 => b"ata2",
        _ => b"ata3",
    }
}

fn cd_name(slot: usize) -> &'static [u8] {
    match slot {
        0 => b"cd0",
        1 => b"cd1",
        2 => b"cd2",
        _ => b"cd3",
    }
}

/// One identified ATA drive plus its block-registry slot.
#[derive(Copy, Clone)]
struct AtaDrive {
    dev: AtaDevice,
    slot: u32,
}

static mut ATA_DRIVES: [Option<AtaDrive>; 4] = [None; 4];
static mut ATAPI_DRIVES: [Option<atapi::AtapiCd>; 4] = [None; 4];
/// Which legacy channels have been probed already (primary, secondary).
/// Several PCI functions can belong to one IDE controller.
static mut CHANNEL_PROBED: [bool; 2] = [false, false];

// ---- Logging helpers ---------------------------------------------------

pub(crate) fn log_hex(label: &str, value: u64) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 96];
    let mut n = 0usize;
    let label = label.as_bytes();
    let mut i = 0usize;
    while i < label.len() && n < 70 {
        // SAFETY: n < 70 and buf is 96 bytes; i < label.len().
        unsafe { *buf.get_unchecked_mut(n) = *label.get_unchecked(i) };
        n += 1;
        i += 1;
    }
    // SAFETY: worst case 70 + 2 + 16 + 1 = 89 <= 96 bytes are written.
    unsafe {
        *buf.get_unchecked_mut(n) = b'0';
        n += 1;
        *buf.get_unchecked_mut(n) = b'x';
        n += 1;
        let mut started = false;
        let mut shift = 16;
        while shift > 0 {
            shift -= 1;
            let digit = ((value >> (shift * 4)) & 0xF) as usize;
            if digit != 0 || started || shift == 0 {
                started = true;
                *buf.get_unchecked_mut(n) = *HEX.get_unchecked(digit);
                n += 1;
            }
        }
        *buf.get_unchecked_mut(n) = b'\n';
        n += 1;
        log_str(buf.as_ptr(), n);
    }
}

fn log_model(name: &[u8], model: &[u8]) {
    log_bytes(b"IDE: ");
    log_bytes(name);
    log_bytes(b" ");
    log_bytes(atapi::trim_ascii(model));
    log_bytes(b"\n");
}

fn log_cd(name: &[u8], cd: &atapi::AtapiCd) {
    log_bytes(b"IDE: ");
    log_bytes(name);
    log_bytes(b" on ");
    log_bytes(cd.channel.describe().as_bytes());
    log_bytes(b": ");
    log_bytes(atapi::trim_ascii(&cd.model));
    log_bytes(b"\n");
}

// ---- ATA block ops -----------------------------------------------------

extern "C" fn ata_read(
    ctx: *mut c_void,
    lba: u64,
    count: u32,
    buf: *mut u8,
    len: usize,
) -> i32 {
    if count == 0 {
        return ata_pio::BLOCK_DEV_OK;
    }
    if ctx.is_null() || buf.is_null() {
        return ata_pio::BLOCK_DEV_ERR_BOUNDS;
    }
    let drive = unsafe { &mut *(ctx as *mut AtaDrive) };
    let out = unsafe { core::slice::from_raw_parts_mut(buf, len) };
    drive.dev.read_blocks(lba, count, out)
}

extern "C" fn ata_write(
    ctx: *mut c_void,
    lba: u64,
    count: u32,
    buf: *const u8,
    len: usize,
) -> i32 {
    if count == 0 {
        return ata_pio::BLOCK_DEV_OK;
    }
    if ctx.is_null() || buf.is_null() {
        return ata_pio::BLOCK_DEV_ERR_BOUNDS;
    }
    let drive = unsafe { &mut *(ctx as *mut AtaDrive) };
    let data = unsafe { core::slice::from_raw_parts(buf, len) };
    drive.dev.write_blocks(lba, count, data)
}

extern "C" fn ata_flush(ctx: *mut c_void) -> i32 {
    if ctx.is_null() {
        return ata_pio::BLOCK_DEV_ERR_IO;
    }
    unsafe { (*(ctx as *mut AtaDrive)).dev.flush() }
}

extern "C" fn ata_block_size(_ctx: *mut c_void) -> u32 {
    512
}

extern "C" fn ata_total_blocks(ctx: *mut c_void) -> u64 {
    if ctx.is_null() {
        return 0;
    }
    unsafe { (*(ctx as *mut AtaDrive)).dev.total_sectors }
}

// ---- ATAPI (read-only CD) block ops ------------------------------------

extern "C" fn atapi_read(
    ctx: *mut c_void,
    lba: u64,
    count: u32,
    buf: *mut u8,
    len: usize,
) -> i32 {
    if count == 0 {
        return atapi::BLOCK_DEV_OK;
    }
    if ctx.is_null() || buf.is_null() {
        return atapi::BLOCK_DEV_ERR_BOUNDS;
    }
    let cd = unsafe { &mut *(ctx as *mut atapi::AtapiCd) };
    let out = unsafe { core::slice::from_raw_parts_mut(buf, len) };
    atapi::read_blocks(cd, lba, count, out)
}

extern "C" fn atapi_block_size(ctx: *mut c_void) -> u32 {
    if ctx.is_null() {
        return atapi::CD_BLOCK_SIZE;
    }
    unsafe { (*(ctx as *mut atapi::AtapiCd)).block_size }
}

extern "C" fn atapi_total_blocks(ctx: *mut c_void) -> u64 {
    if ctx.is_null() {
        return 0;
    }
    unsafe { (*(ctx as *mut atapi::AtapiCd)).total_blocks }
}

// ---- Static vtable instances ------------------------------------------

const fn make_ata_ops(name: &'static [u8]) -> BlockOpsV1 {
    BlockOpsV1 {
        size: BLOCK_OPS_SIZE,
        version: 1,
        read: Some(ata_read),
        write: Some(ata_write),
        flush: Some(ata_flush),
        block_size: Some(ata_block_size),
        total_blocks: Some(ata_total_blocks),
        quiesce: None,
        release: None,
        name: name.as_ptr(),
        name_len: name.len() as u32,
        category: 1, // StorageCategory::Hdd
        reserved: 0,
    }
}

const fn make_atapi_ops(name: &'static [u8]) -> BlockOpsV1 {
    BlockOpsV1 {
        size: BLOCK_OPS_SIZE,
        version: 1,
        read: Some(atapi_read),
        write: None, // CD-ROM media is read-only.
        flush: None,
        block_size: Some(atapi_block_size),
        total_blocks: Some(atapi_total_blocks),
        quiesce: None,
        release: None,
        name: name.as_ptr(),
        name_len: name.len() as u32,
        category: 1,
        reserved: 0,
    }
}

static ATA_OPS0: BlockOpsV1 = make_ata_ops(b"ata0");
static ATA_OPS1: BlockOpsV1 = make_ata_ops(b"ata1");
static ATA_OPS2: BlockOpsV1 = make_ata_ops(b"ata2");
static ATA_OPS3: BlockOpsV1 = make_ata_ops(b"ata3");
static ATAPI_OPS0: BlockOpsV1 = make_atapi_ops(b"cd0");
static ATAPI_OPS1: BlockOpsV1 = make_atapi_ops(b"cd1");
static ATAPI_OPS2: BlockOpsV1 = make_atapi_ops(b"cd2");
static ATAPI_OPS3: BlockOpsV1 = make_atapi_ops(b"cd3");

fn ata_ops_for(slot: usize) -> &'static BlockOpsV1 {
    match slot {
        0 => &ATA_OPS0,
        1 => &ATA_OPS1,
        2 => &ATA_OPS2,
        _ => &ATA_OPS3,
    }
}

fn atapi_ops_for(slot: usize) -> &'static BlockOpsV1 {
    match slot {
        0 => &ATAPI_OPS0,
        1 => &ATAPI_OPS1,
        2 => &ATAPI_OPS2,
        _ => &ATAPI_OPS3,
    }
}

// ---- Device registration ----------------------------------------------

unsafe fn register_ata(slot: usize, dev: AtaDevice) {
    let base = core::ptr::addr_of_mut!(ATA_DRIVES) as *mut Option<AtaDrive>;
    let entry = base.add(slot);
    *entry = Some(AtaDrive {
        dev,
        slot: u32::MAX,
    });
    let ctx = match (*entry).as_mut() {
        Some(drive) => drive as *mut AtaDrive,
        None => return,
    };
    log_model(
        atapi::trim_ascii(&(*ctx).dev.name),
        &(*ctx).dev.model,
    );
    match block_register(ata_ops_for(slot), ctx as *mut c_void) {
        Some(id) => {
            (*ctx).slot = id;
            log_u64("IDE: ATA registered, sectors=", (*ctx).dev.total_sectors);
        }
        None => {
            *entry = None;
            log("IDE: blk_register failed for ATA drive\n");
        }
    }
}

unsafe fn register_atapi(slot: usize, cd: atapi::AtapiCd) {
    log_cd(cd_name(slot), &cd);
    log_u64("IDE: ATAPI irq=", cd.channel.irq() as u64);

    let base = core::ptr::addr_of_mut!(ATAPI_DRIVES) as *mut Option<atapi::AtapiCd>;
    let entry = base.add(slot);
    *entry = Some(cd);

    if cd.total_blocks == 0 {
        log("IDE: no CD media ready, block device not registered\n");
        return;
    }
    if cd.block_size != atapi::CD_BLOCK_SIZE {
        log_u64("IDE: unsupported CD block size=", cd.block_size as u64);
        return;
    }
    let ctx = match (*entry).as_mut() {
        Some(device) => device as *mut atapi::AtapiCd,
        None => return,
    };
    match block_register(atapi_ops_for(slot), ctx as *mut c_void) {
        Some(id) => {
            (*ctx).slot = id;
            log_u64("IDE: CD registered, blocks=", (*ctx).total_blocks);
        }
        None => log("IDE: blk_register failed for CD-ROM\n"),
    }
}

unsafe fn probe_channel(slot: usize, io: u16, ctrl: u16, slave: bool) {
    let mut dev = AtaDevice::new(ata_name(slot), io, ctrl, slave);
    match dev.identify() {
        Ok(()) => register_ata(slot, dev),
        Err(err) => {
            if err == ata_pio::ERR_ATAPI_SIGNATURE {
                if let Some(cd) = atapi::probe(atapi::AtapiChannel::new(io, ctrl, slave)) {
                    register_atapi(slot, cd);
                }
            }
        }
    }
}

// ---- PCI plumbing ------------------------------------------------------

/// Resolve PCI BAR `idx` as a 16-bit I/O port base, if it is an I/O BAR.
fn io_bar(handle: u32, idx: u32) -> Option<u16> {
    let (kind, addr) = dev_bar(handle, idx);
    if kind == 1 && addr != 0 && addr <= u64::from(u16::MAX) {
        Some(addr as u16)
    } else {
        None
    }
}

/// Command/control bases for one IDE channel.
///
/// Native-capable channels use their I/O BARs; compatibility-only channels
/// fall back to the legacy fixed ports when the BAR is absent.  A channel in
/// native mode without a BAR belongs to another PCI function, so it is
/// skipped here.
fn channel_bases(handle: u32, prog_if: u8, primary: bool) -> Option<(u16, u16)> {
    let (cmd_idx, ctrl_idx, native, legacy_io, legacy_ctrl) = if primary {
        (
            0,
            1,
            prog_if & 0x01 != 0,
            ATA_PRIMARY_IO,
            ATA_PRIMARY_CTRL,
        )
    } else {
        (
            2,
            3,
            prog_if & 0x04 != 0,
            ATA_SECONDARY_IO,
            ATA_SECONDARY_CTRL,
        )
    };
    match (io_bar(handle, cmd_idx), io_bar(handle, ctrl_idx)) {
        (Some(io), Some(ctrl)) => Some((io, ctrl)),
        _ if !native => Some((legacy_io, legacy_ctrl)),
        _ => None,
    }
}

#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let ids = dev_id(handle);
    if ids[3] != 1 {
        // Not a PCI device.
        return PROBE_NOMATCH;
    }
    let class = ((ids[1] >> 16) & 0xFF) as u8;
    let subclass = ((ids[1] >> 8) & 0xFF) as u8;
    let prog_if = (ids[1] & 0xFF) as u8;
    if class != 0x01 || subclass != 0x01 {
        // Not an IDE interface.
        return PROBE_NOMATCH;
    }
    if dev_loc(handle) == 0 {
        return -19;
    }

    let mut probed = false;
    unsafe {
        if !CHANNEL_PROBED[0] {
            if let Some((io, ctrl)) = channel_bases(handle, prog_if, true) {
                CHANNEL_PROBED[0] = true;
                probe_channel(0, io, ctrl, false);
                probe_channel(1, io, ctrl, true);
                probed = true;
            }
        }
        if !CHANNEL_PROBED[1] {
            if let Some((io, ctrl)) = channel_bases(handle, prog_if, false) {
                CHANNEL_PROBED[1] = true;
                probe_channel(2, io, ctrl, false);
                probe_channel(3, io, ctrl, true);
                probed = true;
            }
        }
    }

    if probed {
        PROBE_OK
    } else {
        PROBE_NOMATCH
    }
}

// ---- Lifecycle ---------------------------------------------------------

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    unsafe {
        let ata = core::ptr::addr_of_mut!(ATA_DRIVES) as *mut Option<AtaDrive>;
        for i in 0..4 {
            if let Some(drive) = (*ata.add(i)).as_mut() {
                if drive.slot != u32::MAX {
                    let _ = block_unregister(drive.slot);
                    drive.slot = u32::MAX;
                }
            }
        }
        let atapi = core::ptr::addr_of_mut!(ATAPI_DRIVES) as *mut Option<atapi::AtapiCd>;
        for i in 0..4 {
            if let Some(cd) = (*atapi.add(i)).as_mut() {
                if cd.slot != u32::MAX {
                    let _ = block_unregister(cd.slot);
                    cd.slot = u32::MAX;
                }
            }
        }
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
    0
}

// ---- Tray control exports ---------------------------------------------

unsafe fn first_atapi() -> Option<*mut atapi::AtapiCd> {
    let base = core::ptr::addr_of_mut!(ATAPI_DRIVES) as *mut Option<atapi::AtapiCd>;
    for i in 0..4 {
        if (*base.add(i)).is_some() {
            return (*base.add(i)).as_mut().map(|cd| cd as *mut atapi::AtapiCd);
        }
    }
    None
}

#[no_mangle]
pub extern "C" fn atapi_eject() -> i32 {
    match unsafe { first_atapi() } {
        Some(cd) => atapi::eject(unsafe { &mut *cd }),
        None => atapi::BLOCK_DEV_ERR_IO,
    }
}

#[no_mangle]
pub extern "C" fn atapi_load_tray() -> i32 {
    match unsafe { first_atapi() } {
        Some(cd) => atapi::load_tray(unsafe { &mut *cd }),
        None => atapi::BLOCK_DEV_ERR_IO,
    }
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

aegis_driver_sdk::apdrv_module! {
    caps: CAP_PCI | CAP_BLOCK,
    flags: 0,
    matches: [
        // PCI class 01h (mass storage) / subclass 01h (IDE interface).
        (match_pci(0, 0, 0x01, 0x01, 0, MATCH_CLASS | MATCH_SUBCLASS)),
    ],
}
