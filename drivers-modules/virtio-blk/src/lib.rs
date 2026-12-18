//! Modern virtio-pci block driver (APDRV ABI v3).
//!
//! Implements the virtio 1.0 split-queue transport over PCI modern
//! capabilities (common/notify/device config), registers the resulting
//! device through `blk_register` (BlockOpsV1), and performs synchronous
//! sector I/O using coherent DMA bounce buffers.

#![no_std]
#![no_main]

use aegis_driver_sdk::*;
use core::ptr;
use core::sync::atomic::{fence, AtomicBool, Ordering};

const VIRTIO_VENDOR: u16 = 0x1AF4;
const DEV_MODERN_BLK: u16 = 0x1042;
const DEV_TRANSITIONAL_BLK: u16 = 0x1001;

const STATUS_ACKNOWLEDGE: u8 = 1;
const STATUS_DRIVER: u8 = 2;
const STATUS_FEATURES_OK: u8 = 8;
const STATUS_DRIVER_OK: u8 = 4;

const DESC_F_NEXT: u16 = 1;
const DESC_F_WRITE: u16 = 2;

const SECTOR_SIZE: u32 = 512;
const REQ_BUF_SIZE: u64 = 4096;

struct Dev {
    handle: u32,
    common: Mmio,
    notify: Mmio,
    device_cfg: Mmio,
    notify_mult: u32,
    notify_off: u16,
    qsize: u16,
    desc: *mut u8,
    desc_phys: u64,
    avail: *mut u8,
    avail_phys: u64,
    used: *mut u8,
    used_phys: u64,
    req: *mut u8,
    req_phys: u64,
    avail_idx: u16,
    last_used: u16,
    capacity: u64,
    ready: bool,
}

const EMPTY_DEV: Dev = Dev {
    handle: 0,
    common: Mmio::new(0, 0),
    notify: Mmio::new(0, 0),
    device_cfg: Mmio::new(0, 0),
    notify_mult: 1,
    notify_off: 0,
    qsize: 0,
    desc: ptr::null_mut(),
    desc_phys: 0,
    avail: ptr::null_mut(),
    avail_phys: 0,
    used: ptr::null_mut(),
    used_phys: 0,
    req: ptr::null_mut(),
    req_phys: 0,
    avail_idx: 0,
    last_used: 0,
    capacity: 0,
    ready: false,
};

static mut DEV: Dev = EMPTY_DEV;

fn dev() -> *mut Dev {
    &raw mut DEV
}

// Serializes request submission/completion: the request buffer, descriptor
// chain, avail index and used index are all shared single-instance state.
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

fn disable_bus_mastering(loc: u32) {
    let cmd = cfg_read_u32(loc, 0x04) & 0xFFFF;
    cfg_write_u32(loc, 0x04, cmd & !0x4);
}

#[repr(C)]
struct CapInfo {
    present: bool,
    bar: u8,
    offset: u32,
    length: u32,
    mult: u32,
}

impl CapInfo {
    const fn none() -> Self {
        Self {
            present: false,
            bar: 0,
            offset: 0,
            length: 0,
            mult: 0,
        }
    }
}

unsafe fn parse_virtio_caps(loc: u32) -> Option<(CapInfo, CapInfo, CapInfo, CapInfo)> {
    let status = cfg_read_u32(loc, 0x04) >> 16;
    if (status & 0x10) == 0 {
        return None;
    }
    let mut cap = (cfg_read_u32(loc, 0x34) & 0xFC) as u32;
    if cap < 0x40 || cap > 0xFC {
        return None;
    }
    let mut common = CapInfo::none();
    let mut notify = CapInfo::none();
    let mut isr = CapInfo::none();
    let mut device = CapInfo::none();
    for _ in 0..48 {
        let id = cfg_read_u8(loc, cap);
        let next = (cfg_read_u8(loc, cap + 1) & 0xFC) as u32;
        if id == 0x09 {
            let cfg_type = cfg_read_u8(loc, cap + 3);
            let bar = cfg_read_u8(loc, cap + 4);
            let offset = cfg_read_u32(loc, cap + 8);
            let length = cfg_read_u32(loc, cap + 12);
            let mult = if cfg_type == 2 {
                cfg_read_u32(loc, cap + 16)
            } else {
                1
            };
            let info = CapInfo {
                present: true,
                bar,
                offset,
                length,
                mult,
            };
            match cfg_type {
                1 => common = info,
                2 => notify = info,
                3 => isr = info,
                4 => device = info,
                _ => {}
            }
        }
        if next == 0 || next == cap {
            break;
        }
        cap = next;
    }
    if common.present && notify.present && device.present {
        Some((common, notify, isr, device))
    } else {
        None
    }
}

fn map_cap(handle: u32, cap: &CapInfo) -> Option<Mmio> {
    if !cap.present || cap.bar > 5 || cap.length == 0 {
        return None;
    }
    let (kind, bar_addr) = dev_bar(handle, cap.bar as u32);
    if kind != 0 || bar_addr == 0 {
        return None;
    }
    let off = cap.offset as u64;
    let page_off = off & 0xFFF;
    let map_start = bar_addr.wrapping_add(off & !0xFFF);
    let map_len = (page_off + cap.length as u64 + 0xFFF) & !0xFFF;
    if mmio_map(map_start, map_len) == 0 {
        return None;
    }
    Some(Mmio::new(bar_addr.wrapping_add(off), cap.length as usize))
}

unsafe fn common_r8(d: &Dev, off: usize) -> u8 {
    d.common.read_u8(off)
}
unsafe fn common_r16(d: &Dev, off: usize) -> u16 {
    d.common.read_u16(off)
}
unsafe fn common_r32(d: &Dev, off: usize) -> u32 {
    d.common.read_u32(off)
}
unsafe fn common_w8(d: &Dev, off: usize, v: u8) {
    d.common.write_u8(off, v)
}
unsafe fn common_w16(d: &Dev, off: usize, v: u16) {
    d.common.write_u16(off, v)
}
unsafe fn common_w32(d: &Dev, off: usize, v: u32) {
    d.common.write_u32(off, v)
}
unsafe fn common_w64(d: &Dev, off: usize, v: u64) {
    d.common.write_u64(off, v)
}

unsafe fn init_queue(d: &mut Dev) -> bool {
    common_w16(d, 0x16, 0); // queue_select = 0
    let max = common_r16(d, 0x18);
    if max == 0 {
        return false;
    }
    let mut qsize = max.min(64);
    // Round down to a power of two.
    while qsize & (qsize - 1) != 0 {
        qsize -= 1;
    }
    if qsize < 8 {
        return false;
    }
    common_w16(d, 0x18, qsize);
    let desc_bytes = (qsize as u64) * 16;
    let avail_bytes = 4 + (qsize as u64) * 2 + 2;
    let used_bytes = 4 + (qsize as u64) * 8 + 2;
    let mut phys = 0u64;
    let desc = dma_alloc(desc_bytes, &mut phys);
    if desc.is_null() {
        return false;
    }
    let desc_phys = phys;
    let avail = dma_alloc(avail_bytes, &mut phys);
    if avail.is_null() {
        dma_free(desc, desc_bytes);
        return false;
    }
    let avail_phys = phys;
    let used = dma_alloc(used_bytes, &mut phys);
    if used.is_null() {
        dma_free(avail, avail_bytes);
        dma_free(desc, desc_bytes);
        return false;
    }
    let used_phys = phys;
    d.desc = desc;
    d.desc_phys = desc_phys;
    d.avail = avail;
    d.avail_phys = avail_phys;
    d.used = used;
    d.used_phys = used_phys;
    d.qsize = qsize;
    d.avail_idx = 0;
    d.last_used = 0;
    common_w16(d, 0x1A, 0xFFFF); // queue_msix_vector = NO_VECTOR
    common_w64(d, 0x20, d.desc_phys);
    common_w64(d, 0x28, d.avail_phys);
    common_w64(d, 0x30, d.used_phys);
    fence(Ordering::SeqCst);
    common_w16(d, 0x1C, 1); // queue_enable = 1
    d.notify_off = common_r16(d, 0x1E);
    true
}

/// Stop the device and release every DMA allocation owned by `Dev`.
unsafe fn release_dev(d: &mut Dev) {
    if d.common.valid() {
        common_w8(d, 0x14, 0); // device_status = reset (clears DRIVER_OK)
        // Wait (bounded) for the reset to take effect before freeing DMA the
        // device could still be writing to.
        for _ in 0..100_000 {
            if common_r8(d, 0x14) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
    }
    if !d.desc.is_null() {
        dma_free(d.desc, (d.qsize as u64) * 16);
        d.desc = ptr::null_mut();
    }
    if !d.avail.is_null() {
        dma_free(d.avail, 4 + (d.qsize as u64) * 2 + 2);
        d.avail = ptr::null_mut();
    }
    if !d.used.is_null() {
        dma_free(d.used, 4 + (d.qsize as u64) * 8 + 2);
        d.used = ptr::null_mut();
    }
    if !d.req.is_null() {
        dma_free(d.req, REQ_BUF_SIZE);
        d.req = ptr::null_mut();
    }
    d.qsize = 0;
    d.ready = false;
}

unsafe fn submit(d: &mut Dev, req_type: u32, sector: u64, buf_off: u64, len: u32, is_write: bool) -> i32 {
    if d.req.is_null() || d.desc.is_null() || d.avail.is_null() || d.used.is_null() {
        return -19;
    }
    if (buf_off + len as u64) > REQ_BUF_SIZE || buf_off < 32 {
        return -22;
    }
    let req = d.req;
    // Request header: type u32, reserved u32, sector u64.
    ptr::write_volatile(req as *mut u32, req_type);
    ptr::write_volatile(req.add(4) as *mut u32, 0);
    ptr::write_volatile(req.add(8) as *mut u64, sector);
    let status_off = 16usize;
    ptr::write_volatile(req.add(status_off), 0xFFu8);

    let desc = d.desc;
    let write_desc = |idx: usize, addr: u64, len: u32, flags: u16, next: u16| {
        let base = desc.add(idx * 16);
        ptr::write_volatile(base as *mut u64, addr);
        ptr::write_volatile(base.add(8) as *mut u32, len);
        ptr::write_volatile(base.add(12) as *mut u16, flags);
        ptr::write_volatile(base.add(14) as *mut u16, next);
    };
    write_desc(0, d.req_phys, 16, DESC_F_NEXT, 1);
    let data_flags = DESC_F_NEXT | if is_write { 0 } else { DESC_F_WRITE };
    write_desc(1, d.req_phys + buf_off, len, data_flags, 2);
    write_desc(2, d.req_phys + status_off as u64, 1, DESC_F_WRITE, 0);

    let avail = d.avail;
    let slot = (d.avail_idx & (d.qsize - 1)) as usize;
    ptr::write_volatile(avail.add(4 + slot * 2) as *mut u16, 0);
    fence(Ordering::SeqCst);
    d.avail_idx = d.avail_idx.wrapping_add(1);
    ptr::write_volatile(avail.add(2) as *mut u16, d.avail_idx);
    fence(Ordering::SeqCst);
    let notify_addr = d.notify.base as u64 + (d.notify_off as u64) * (d.notify_mult as u64);
    ptr::write_volatile(notify_addr as *mut u16, 0u16);
    fence(Ordering::SeqCst);

    let used = d.used;
    let mut spins = 0u64;
    loop {
        let used_idx = ptr::read_volatile(used.add(2) as *const u16);
        if used_idx != d.last_used {
            break;
        }
        spins += 1;
        if spins > 200_000_000 {
            // The avail index was already advanced, so the descriptor chain
            // may still be owned by the device. Never reuse it: mark the
            // device failed so every later request is rejected.
            d.ready = false;
            return -110;
        }
        core::hint::spin_loop();
    }
    fence(Ordering::SeqCst);
    d.last_used = d.last_used.wrapping_add(1);
    let status = ptr::read_volatile(req.add(status_off));
    if status == 0 {
        0
    } else {
        -5
    }
}

unsafe fn do_read_sector(lba: u64, dst: *mut u8) -> i32 {
    let d = &mut *dev();
    if !d.ready || lba >= d.capacity {
        return -22;
    }
    let rc = submit(d, 0, lba, 512, SECTOR_SIZE, false);
    if rc == 0 {
        ptr::copy_nonoverlapping(d.req.add(512), dst, SECTOR_SIZE as usize);
    }
    rc
}

unsafe fn do_write_sector(lba: u64, src: *const u8) -> i32 {
    let d = &mut *dev();
    if !d.ready || lba >= d.capacity {
        return -22;
    }
    ptr::copy_nonoverlapping(src, d.req.add(512), SECTOR_SIZE as usize);
    submit(d, 1, lba, 512, SECTOR_SIZE, true)
}

extern "C" fn blk_read(
    _ctx: *mut core::ffi::c_void,
    lba: u64,
    count: u32,
    buf: *mut u8,
    len: usize,
) -> i32 {
    if count == 0 || buf.is_null() || len < (count as usize) * (SECTOR_SIZE as usize) {
        return -22;
    }
    let _guard = lock_dev();
    let capacity = unsafe { (*dev()).capacity };
    if lba.checked_add(count as u64).is_none_or(|end| end > capacity) {
        return -22;
    }
    let mut i = 0u32;
    while i < count {
        let rc = unsafe { do_read_sector(lba + i as u64, buf.add((i as usize) * 512)) };
        if rc != 0 {
            return rc;
        }
        i += 1;
    }
    0
}

extern "C" fn blk_write(
    _ctx: *mut core::ffi::c_void,
    lba: u64,
    count: u32,
    buf: *const u8,
    len: usize,
) -> i32 {
    if count == 0 || buf.is_null() || len < (count as usize) * (SECTOR_SIZE as usize) {
        return -22;
    }
    let _guard = lock_dev();
    let capacity = unsafe { (*dev()).capacity };
    if lba.checked_add(count as u64).is_none_or(|end| end > capacity) {
        return -22;
    }
    let mut i = 0u32;
    while i < count {
        let rc = unsafe { do_write_sector(lba + i as u64, buf.add((i as usize) * 512)) };
        if rc != 0 {
            return rc;
        }
        i += 1;
    }
    0
}

extern "C" fn blk_block_size(_ctx: *mut core::ffi::c_void) -> u32 {
    SECTOR_SIZE
}

extern "C" fn blk_total_blocks(_ctx: *mut core::ffi::c_void) -> u64 {
    unsafe { (*dev()).capacity }
}

const BLK_NAME: &[u8] = b"vblk0";

static BLK_OPS: BlockOpsV1 = BlockOpsV1 {
    size: BLOCK_OPS_SIZE,
    version: 1,
    read: Some(blk_read),
    write: Some(blk_write),
    flush: None,
    block_size: Some(blk_block_size),
    total_blocks: Some(blk_total_blocks),
    quiesce: None,
    release: None,
    name: BLK_NAME.as_ptr(),
    name_len: 5,
    category: 0,
    reserved: 0,
};

static mut REGISTERED_SLOT: u32 = u32::MAX;

#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let ids = dev_id(handle);
    let vendor = (ids[0] & 0xFFFF) as u16;
    let device = (ids[0] >> 16) as u16;
    if vendor != VIRTIO_VENDOR || (device != DEV_MODERN_BLK && device != DEV_TRANSITIONAL_BLK) {
        return PROBE_NOMATCH;
    }
    let loc = dev_loc(handle);
    if loc == 0 {
        return -19;
    }
    enable_bus_mastering(loc);
    let Some((common_cap, notify_cap, _isr_cap, device_cap)) =
        (unsafe { parse_virtio_caps(loc) })
    else {
        log("VBLK: missing modern virtio PCI capabilities\n");
        disable_bus_mastering(loc);
        return -19;
    };
    let Some(common) = map_cap(handle, &common_cap) else {
        log("VBLK: common config map failed\n");
        disable_bus_mastering(loc);
        return -12;
    };
    let Some(notify) = map_cap(handle, &notify_cap) else {
        log("VBLK: notify map failed\n");
        disable_bus_mastering(loc);
        return -12;
    };
    let Some(device_cfg) = map_cap(handle, &device_cap) else {
        log("VBLK: device config map failed\n");
        disable_bus_mastering(loc);
        return -12;
    };

    let d = unsafe { &mut *dev() };
    *d = EMPTY_DEV;
    d.handle = handle;
    d.common = common;
    d.notify = notify;
    d.device_cfg = device_cfg;
    d.notify_mult = notify_cap.mult;

    unsafe {
        common_w8(d, 0x14, 0); // device_status = reset
        for _ in 0..1000 {
            core::hint::spin_loop();
        }
        let mut status = STATUS_ACKNOWLEDGE | STATUS_DRIVER;
        common_w8(d, 0x14, status);

        // VIRTIO_F_VERSION_1 is feature bit 32 (high word bit 0).
        common_w32(d, 0x00, 1);
        let high = common_r32(d, 0x04);
        if high & 1 == 0 {
            log("VBLK: device lacks VIRTIO_F_VERSION_1\n");
            release_dev(d);
            disable_bus_mastering(loc);
            return -95;
        }
        common_w32(d, 0x08, 0);
        common_w32(d, 0x0C, 0);
        common_w32(d, 0x08, 1);
        common_w32(d, 0x0C, 1);

        status |= STATUS_FEATURES_OK;
        common_w8(d, 0x14, status);
        if common_r8(d, 0x14) & STATUS_FEATURES_OK == 0 {
            log("VBLK: FEATURES_OK rejected\n");
            release_dev(d);
            disable_bus_mastering(loc);
            return -95;
        }
        if !init_queue(d) {
            log("VBLK: queue 0 init failed\n");
            release_dev(d);
            disable_bus_mastering(loc);
            return -12;
        }
        // Notify multiplier lookup uses queue_notify_off * multiplier.
        let mut phys = 0u64;
        let req = dma_alloc(REQ_BUF_SIZE, &mut phys);
        if req.is_null() {
            log("VBLK: request buffer alloc failed\n");
            release_dev(d);
            disable_bus_mastering(loc);
            return -12;
        }
        d.req = req;
        d.req_phys = phys;

        // Capacity is the first u64 of virtio_blk_config.
        let lo = d.device_cfg.read_u32(0) as u64;
        let hi = d.device_cfg.read_u32(4) as u64;
        d.capacity = lo | (hi << 32);
        if d.capacity == 0 {
            log("VBLK: zero capacity\n");
            release_dev(d);
            disable_bus_mastering(loc);
            return -19;
        }

        common_w8(d, 0x14, status | STATUS_DRIVER_OK);
        d.ready = true;
        // Smoke read of sector 0.
        let mut sector = [0u8; 512];
        let rc = do_read_sector(0, sector.as_mut_ptr());
        if rc != 0 {
            log_u64("VBLK: sector0 read rc=", rc as i64 as u64);
            release_dev(d);
            disable_bus_mastering(loc);
            return rc;
        }
        let magic = u32::from_le_bytes([sector[0], sector[1], sector[2], sector[3]]);
        log_u64("VBLK: capacity sectors=", d.capacity);
        log_u64("VBLK: sector0 magic=", magic as u64);
    }
    let slot = match block_register(&BLK_OPS, ptr::null_mut()) {
        Some(s) => s,
        None => {
            log("VBLK: blk_register failed\n");
            unsafe {
                release_dev(&mut *dev());
            }
            disable_bus_mastering(loc);
            return -5;
        }
    };
    unsafe {
        REGISTERED_SLOT = slot;
    }
    log("VBLK: registered block device vblk0\n");
    PROBE_OK
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    let slot = unsafe { REGISTERED_SLOT };
    if slot != u32::MAX {
        let _ = block_unregister(slot);
        unsafe { REGISTERED_SLOT = u32::MAX };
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

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

aegis_driver_sdk::apdrv_module! {
    caps: CAP_PCI | CAP_MMIO | CAP_DMA_COHERENT | CAP_BLOCK,
    flags: 0,
    matches: [
        (match_vendor_device(0x1AF4, 0x1042)),
        (match_vendor_device(0x1AF4, 0x1001)),
    ],
}
