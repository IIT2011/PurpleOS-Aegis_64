//! Modern virtio-pci network driver (APDRV ABI v3).
//!
//! Implements the virtio 1.0 split-ring transport for virtio-net using the
//! modern PCI capability layout, optional MSI/MSI-X interrupt allocation
//! (handler notes completion; queues also poll), and exports the kernel
//! `net_send`/`net_recv`/`net_mac`/`net_ready` surface.

#![no_std]
#![no_main]

use aegis_driver_sdk::*;
use core::ffi::c_void;
use core::ptr;
use core::sync::atomic::{fence, AtomicBool, AtomicUsize, Ordering};

const VIRTIO_VENDOR: u16 = 0x1AF4;
const DEV_MODERN_NET: u16 = 0x1041;
const DEV_TRANSITIONAL_NET: u16 = 0x1000;

const STATUS_ACKNOWLEDGE: u8 = 1;
const STATUS_DRIVER: u8 = 2;
const STATUS_FEATURES_OK: u8 = 8;
const STATUS_DRIVER_OK: u8 = 4;

const DESC_F_NEXT: u16 = 1;
const DESC_F_WRITE: u16 = 2;

const NET_MAX_FRAME: usize = 1536;
const RX_BUF_SIZE: usize = 2048;
const TX_REQ_SIZE: u64 = 4096;
// virtio_net_hdr prepended by the device to every received frame.
const NET_HDR_LEN: usize = 12;

// ISR status MMIO base (virtio-pci ISR capability). Reading the status byte
// acknowledges the device's pending interrupt; without this the level-style
// legacy ISR would keep firing. The local APIC EOI is issued by the kernel's
// interrupt exit path for MSI/MSI-X, so no controller ack is needed here.
static ISR_BASE: AtomicUsize = AtomicUsize::new(0);

extern "C" fn on_irq(_ctx: *mut c_void) {
    let base = ISR_BASE.load(Ordering::Acquire);
    if base != 0 {
        unsafe { ptr::read_volatile(base as *const u8) };
    }
}

struct Queue {
    qsize: u16,
    desc: *mut u8,
    desc_phys: u64,
    avail: *mut u8,
    avail_phys: u64,
    used: *mut u8,
    used_phys: u64,
    avail_idx: u16,
    last_used: u16,
    notify_off: u16,
}

const EMPTY_QUEUE: Queue = Queue {
    qsize: 0,
    desc: ptr::null_mut(),
    desc_phys: 0,
    avail: ptr::null_mut(),
    avail_phys: 0,
    used: ptr::null_mut(),
    used_phys: 0,
    avail_idx: 0,
    last_used: 0,
    notify_off: 0,
};

struct Dev {
    handle: u32,
    common: Mmio,
    notify: Mmio,
    device_cfg: Mmio,
    notify_mult: u32,
    rx: Queue,
    tx: Queue,
    rx_buf: *mut u8,
    rx_phys: u64,
    rx_outstanding: bool,
    tx_buf: *mut u8,
    tx_phys: u64,
    mac: [u8; 6],
    ready: bool,
    irq_vector: u16,
    msix: bool,
}

const EMPTY_DEV: Dev = Dev {
    handle: 0,
    common: Mmio::new(0, 0),
    notify: Mmio::new(0, 0),
    device_cfg: Mmio::new(0, 0),
    notify_mult: 1,
    rx: EMPTY_QUEUE,
    tx: EMPTY_QUEUE,
    rx_buf: ptr::null_mut(),
    rx_phys: 0,
    rx_outstanding: false,
    tx_buf: ptr::null_mut(),
    tx_phys: 0,
    mac: [0; 6],
    ready: false,
    irq_vector: 0,
    msix: false,
};

static mut DEV: Dev = EMPTY_DEV;

fn dev() -> *mut Dev {
    &raw mut DEV
}

// Serializes all access to the shared queues, buffers and indices.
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
            let mult = if cfg_type == 2 { cfg_read_u32(loc, cap + 16) } else { 1 };
            let info = CapInfo { present: true, bar, offset, length, mult };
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

unsafe fn init_queue(d: &Dev, qidx: u16, vec: u16, msix: bool) -> Queue {
    common_w16(d, 0x16, qidx);
    let max = common_r16(d, 0x18);
    if max == 0 {
        return EMPTY_QUEUE;
    }
    let mut qsize = max.min(64);
    while qsize & (qsize - 1) != 0 {
        qsize -= 1;
    }
    if qsize < 8 {
        return EMPTY_QUEUE;
    }
    common_w16(d, 0x18, qsize);
    let desc_bytes = (qsize as u64) * 16;
    let avail_bytes = 4 + (qsize as u64) * 2 + 2;
    let used_bytes = 4 + (qsize as u64) * 8 + 2;
    let mut phys = 0u64;
    let desc = dma_alloc(desc_bytes, &mut phys);
    if desc.is_null() {
        return EMPTY_QUEUE;
    }
    let desc_phys = phys;
    let avail = dma_alloc(avail_bytes, &mut phys);
    if avail.is_null() {
        dma_free(desc, desc_bytes);
        return EMPTY_QUEUE;
    }
    let avail_phys = phys;
    let used = dma_alloc(used_bytes, &mut phys);
    if used.is_null() {
        dma_free(avail, avail_bytes);
        dma_free(desc, desc_bytes);
        return EMPTY_QUEUE;
    }
    let used_phys = phys;
    let qmsix = if msix { vec } else { 0xFFFF };
    common_w16(d, 0x1A, qmsix);
    common_w64(d, 0x20, desc_phys);
    common_w64(d, 0x28, avail_phys);
    common_w64(d, 0x30, used_phys);
    fence(Ordering::SeqCst);
    common_w16(d, 0x1C, 1);
    let notify_off = common_r16(d, 0x1E);
    Queue {
        qsize,
        desc,
        desc_phys,
        avail,
        avail_phys,
        used,
        used_phys,
        avail_idx: 0,
        last_used: 0,
        notify_off,
    }
}

unsafe fn free_queue(q: &mut Queue) {
    if !q.desc.is_null() {
        dma_free(q.desc, (q.qsize as u64) * 16);
    }
    if !q.avail.is_null() {
        dma_free(q.avail, 4 + (q.qsize as u64) * 2 + 2);
    }
    if !q.used.is_null() {
        dma_free(q.used, 4 + (q.qsize as u64) * 8 + 2);
    }
    *q = EMPTY_QUEUE;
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
    free_queue(&mut d.rx);
    free_queue(&mut d.tx);
    if !d.rx_buf.is_null() {
        dma_free(d.rx_buf, RX_BUF_SIZE as u64);
        d.rx_buf = ptr::null_mut();
        d.rx_phys = 0;
    }
    if !d.tx_buf.is_null() {
        dma_free(d.tx_buf, TX_REQ_SIZE);
        d.tx_buf = ptr::null_mut();
        d.tx_phys = 0;
    }
    if d.irq_vector != 0 {
        let _ = irq_clear_handler(d.irq_vector);
        d.irq_vector = 0;
    }
    ISR_BASE.store(0, Ordering::Release);
    d.rx_outstanding = false;
    d.ready = false;
}

unsafe fn notify_addr(base: usize, mult: u32, off: u16) {
    let addr = base as u64 + (off as u64) * (mult as u64);
    ptr::write_volatile(addr as *mut u16, 0u16);
    fence(Ordering::SeqCst);
}

unsafe fn post_rx(d: &mut Dev) {
    // Only one RX buffer exists, so never hand it to the device twice: the
    // next post happens after the used entry has been consumed and copied.
    if d.rx_outstanding {
        return;
    }
    let nbase = d.notify.base;
    let nmult = d.notify_mult;
    let q = &mut d.rx;
    if q.qsize == 0 {
        return;
    }
    // Descriptor 0 always points at the single RX buffer.
    ptr::write_volatile(q.desc as *mut u64, d.rx_phys);
    ptr::write_volatile(q.desc.add(8) as *mut u32, RX_BUF_SIZE as u32);
    ptr::write_volatile(q.desc.add(12) as *mut u16, DESC_F_WRITE);
    ptr::write_volatile(q.desc.add(14) as *mut u16, 0);
    let slot = (q.avail_idx & (q.qsize - 1)) as usize;
    ptr::write_volatile(q.avail.add(4 + slot * 2) as *mut u16, 0);
    fence(Ordering::SeqCst);
    q.avail_idx = q.avail_idx.wrapping_add(1);
    ptr::write_volatile(q.avail.add(2) as *mut u16, q.avail_idx);
    fence(Ordering::SeqCst);
    notify_addr(nbase, nmult, q.notify_off);
    d.rx_outstanding = true;
}

unsafe fn do_send(d: &mut Dev, data: *const u8, len: usize) -> i32 {
    if d.tx.qsize == 0 || data.is_null() || len == 0 || len > NET_MAX_FRAME {
        return -22;
    }
    // 12-byte zeroed virtio_net_hdr at tx_buf[0..12], payload at tx_buf+512.
    ptr::write_bytes(d.tx_buf, 0, 12);
    ptr::copy_nonoverlapping(data, d.tx_buf.add(512), len);
    let nbase = d.notify.base;
    let nmult = d.notify_mult;
    let q = &mut d.tx;
    let desc = q.desc;
    ptr::write_volatile(desc as *mut u64, d.tx_phys);
    ptr::write_volatile(desc.add(8) as *mut u32, 12);
    ptr::write_volatile(desc.add(12) as *mut u16, DESC_F_NEXT);
    ptr::write_volatile(desc.add(14) as *mut u16, 1);
    ptr::write_volatile(desc.add(16) as *mut u64, d.tx_phys + 512);
    ptr::write_volatile(desc.add(24) as *mut u32, len as u32);
    ptr::write_volatile(desc.add(28) as *mut u16, 0);
    ptr::write_volatile(desc.add(30) as *mut u16, 0);
    let slot = (q.avail_idx & (q.qsize - 1)) as usize;
    ptr::write_volatile(q.avail.add(4 + slot * 2) as *mut u16, 0);
    fence(Ordering::SeqCst);
    q.avail_idx = q.avail_idx.wrapping_add(1);
    ptr::write_volatile(q.avail.add(2) as *mut u16, q.avail_idx);
    fence(Ordering::SeqCst);
    notify_addr(nbase, nmult, q.notify_off);
    let mut spins = 0u64;
    loop {
        let used_idx = ptr::read_volatile(q.used.add(2) as *const u16);
        if used_idx != q.last_used {
            break;
        }
        spins += 1;
        if spins > 200_000_000 {
            return -110;
        }
        core::hint::spin_loop();
    }
    fence(Ordering::SeqCst);
    q.last_used = q.last_used.wrapping_add(1);
    0
}

#[no_mangle]
pub extern "C" fn net_ready() -> i32 {
    let _guard = lock_dev();
    unsafe { (*dev()).ready as i32 }
}

#[no_mangle]
pub extern "C" fn net_mac(out: *mut u8) -> i32 {
    if out.is_null() {
        return -1;
    }
    let _guard = lock_dev();
    let mac = unsafe { (*dev()).mac };
    unsafe { ptr::copy_nonoverlapping(mac.as_ptr(), out, 6) };
    0
}

#[no_mangle]
pub extern "C" fn net_send(data: *const u8, len: usize) -> i32 {
    let _guard = lock_dev();
    unsafe { do_send(&mut *dev(), data, len) }
}

#[no_mangle]
pub extern "C" fn net_recv(out: *mut u8, cap: usize) -> i32 {
    if out.is_null() || cap == 0 {
        return 0;
    }
    let _guard = lock_dev();
    unsafe {
        let d = &mut *dev();
        let q = &mut d.rx;
        if q.qsize == 0 {
            return 0;
        }
        let used_idx = ptr::read_volatile(q.used.add(2) as *const u16);
        if used_idx == q.last_used {
            return 0;
        }
        fence(Ordering::Acquire);
        let slot = (q.last_used & (q.qsize - 1)) as usize;
        let id = ptr::read_volatile(q.used.add(4 + slot * 8) as *const u32);
        let len = ptr::read_volatile(q.used.add(4 + slot * 8 + 4) as *const u32) as usize;
        q.last_used = q.last_used.wrapping_add(1);
        // The descriptor is back in driver ownership now; only mark it free
        // after the used entry has been consumed.
        d.rx_outstanding = false;
        let mut n = 0usize;
        if id == 0 && len >= NET_HDR_LEN {
            let payload = len - NET_HDR_LEN;
            n = payload.min(RX_BUF_SIZE - NET_HDR_LEN).min(cap);
            ptr::copy_nonoverlapping(d.rx_buf.add(NET_HDR_LEN), out, n);
        }
        // Re-post the RX buffer for the next frame.
        post_rx(d);
        n as i32
    }
}

fn log_hex(label: &str, value: usize) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 96];
    let mut n = 0usize;
    for &b in label.as_bytes() {
        if n < 80 {
            buf[n] = b;
            n += 1;
        }
    }
    let mut shift = (core::mem::size_of::<usize>() * 2 - 1) * 4;
    loop {
        let digit = (value >> shift) & 0xF;
        if n < 95 {
            buf[n] = HEX[digit];
            n += 1;
        }
        if shift == 0 {
            break;
        }
        shift -= 4;
    }
    if n < 96 {
        buf[n] = b'\n';
        n += 1;
    }
    unsafe { log_str_raw(buf.as_ptr(), n) }
}

extern "C" {
    fn log_str(ptr: *const u8, len: usize);
}

unsafe fn log_str_raw(p: *const u8, n: usize) {
    log_str(p, n);
}

#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let ids = dev_id(handle);
    let vendor = (ids[0] & 0xFFFF) as u16;
    let device = (ids[0] >> 16) as u16;
    if vendor != VIRTIO_VENDOR || (device != DEV_MODERN_NET && device != DEV_TRANSITIONAL_NET) {
        return PROBE_NOMATCH;
    }
    let loc = dev_loc(handle);
    if loc == 0 {
        return -19;
    }
    enable_bus_mastering(loc);
    let _guard = lock_dev();
    let Some((common_cap, notify_cap, isr_cap, device_cap)) =
        (unsafe { parse_virtio_caps(loc) })
    else {
        log("VNET: missing modern virtio PCI capabilities\n");
        disable_bus_mastering(loc);
        return -19;
    };
    let Some(common) = map_cap(handle, &common_cap) else {
        log("VNET: common config map failed\n");
        disable_bus_mastering(loc);
        return -12;
    };
    let Some(notify) = map_cap(handle, &notify_cap) else {
        log("VNET: notify map failed\n");
        disable_bus_mastering(loc);
        return -12;
    };
    let Some(device_cfg) = map_cap(handle, &device_cap) else {
        log("VNET: device config map failed\n");
        disable_bus_mastering(loc);
        return -12;
    };
    // ISR status is read (and thereby acknowledged) by the IRQ handler.
    if let Some(isr) = map_cap(handle, &isr_cap) {
        ISR_BASE.store(isr.base, Ordering::Release);
    }

    let d = unsafe { &mut *dev() };
    *d = EMPTY_DEV;
    d.handle = handle;
    d.common = common;
    d.notify = notify;
    d.device_cfg = device_cfg;
    d.notify_mult = notify_cap.mult;

    // Attempt MSI-X (single vector) then MSI; polling remains the fallback.
    // Only request interrupts when we have an ISR aperture to acknowledge.
    let mut vec = 0u16;
    if ISR_BASE.load(Ordering::Acquire) != 0 {
        if let Some(v) = irq_msix(handle, 1) {
            vec = v;
            d.msix = true;
        } else if let Some(v) = irq_msi(handle, 1) {
            vec = v;
            d.msix = false;
        }
    }
    if vec != 0 && irq_set_handler(vec, on_irq, ptr::null_mut()) == 0 {
        d.irq_vector = vec;
    }

    unsafe {
        common_w8(d, 0x14, 0);
        for _ in 0..1000 {
            core::hint::spin_loop();
        }
        let mut status = STATUS_ACKNOWLEDGE | STATUS_DRIVER;
        common_w8(d, 0x14, status);
        common_w32(d, 0x00, 1);
        let high = common_r32(d, 0x04);
        if high & 1 == 0 {
            log("VNET: device lacks VIRTIO_F_VERSION_1\n");
            release_dev(d);
            disable_bus_mastering(loc);
            return -95;
        }
        common_w32(d, 0x00, 0);
        let low_offered = common_r32(d, 0x04);
        let mac_feature = 1u32 << 5; // VIRTIO_NET_F_MAC
        let guest_low = low_offered & mac_feature;
        common_w32(d, 0x08, 0);
        common_w32(d, 0x0C, guest_low);
        common_w32(d, 0x08, 1);
        common_w32(d, 0x0C, 1);
        status |= STATUS_FEATURES_OK;
        common_w8(d, 0x14, status);
        if common_r8(d, 0x14) & STATUS_FEATURES_OK == 0 {
            log("VNET: FEATURES_OK rejected\n");
            release_dev(d);
            disable_bus_mastering(loc);
            return -95;
        }
        let vec_u16 = if d.irq_vector != 0 {
            d.irq_vector
        } else {
            0xFFFF
        };
        let msix = d.msix && d.irq_vector != 0;
        d.rx = init_queue(d, 0, vec_u16, msix);
        d.tx = init_queue(d, 1, vec_u16, msix);
        if d.rx.qsize == 0 || d.tx.qsize == 0 {
            log("VNET: queue setup failed\n");
            release_dev(d);
            disable_bus_mastering(loc);
            return -12;
        }
        let mut phys = 0u64;
        let rx_buf = dma_alloc(RX_BUF_SIZE as u64, &mut phys);
        if rx_buf.is_null() {
            log("VNET: rx buffer alloc failed\n");
            release_dev(d);
            disable_bus_mastering(loc);
            return -12;
        }
        d.rx_buf = rx_buf;
        d.rx_phys = phys;
        let tx_buf = dma_alloc(TX_REQ_SIZE, &mut phys);
        if tx_buf.is_null() {
            log("VNET: tx buffer alloc failed\n");
            release_dev(d);
            disable_bus_mastering(loc);
            return -12;
        }
        d.tx_buf = tx_buf;
        d.tx_phys = phys;
        for i in 0..6 {
            d.mac[i] = d.device_cfg.read_u8(i);
        }
        common_w8(d, 0x14, status | STATUS_DRIVER_OK);
        d.ready = true;
        post_rx(d);
        let mac = d.mac;
        let mac_lo = (mac[0] as u32) | ((mac[1] as u32) << 8) | ((mac[2] as u32) << 16);
        let mac_hi = (mac[3] as u32) | ((mac[4] as u32) << 8) | ((mac[5] as u32) << 16);
        log_u64("VNET: mac_lo=", mac_lo as u64);
        log_u64("VNET: mac_hi=", mac_hi as u64);
        log_u64("VNET: irq_vector=", d.irq_vector as u64);
        log_hex("VNET: ready handle=", handle as usize);
    }
    PROBE_OK
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    let _guard = lock_dev();
    unsafe {
        release_dev(&mut *dev());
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
    caps: CAP_PCI | CAP_MMIO | CAP_DMA_COHERENT | CAP_NET_EXPORTS | CAP_IRQ,
    flags: 0,
    matches: [
        (match_vendor_device(0x1AF4, 0x1041)),
        (match_vendor_device(0x1AF4, 0x1000)),
    ],
}
