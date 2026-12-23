//! Modern virtio-pci sound driver (APDRV ABI v3).
//!
//! Port of the compiled-in `src/drivers/audio_virtio_snd.rs` driver to the
//! APDRV module SDK. It drives the Virtio 1.2 sound device (PCI
//! `1AF4:1059`) over the modern virtio-pci transport: the control queue
//! carries PCM commands, the event queue receives device notifications and
//! the TX queue carries playback I/O messages. Playback is configured as
//! 48 kHz, 16-bit, stereo; volume is applied in software because the
//! optional control-element feature is not negotiated.
//!
//! The module exports the `AudioOpsV1` PCM sink [`VIRTIO_SND_OPS`] and
//! registers it with the kernel audio facade through `audio_pcm_register`
//! (`CAP_AUDIO`) once the device has been probed and initialized. Message
//! layouts follow the Virtio 1.2 specification, section 5.14, and the Linux
//! UAPI header `virtio_snd.h`.

#![no_std]
#![no_main]

use aegis_driver_sdk::*;
use core::ptr;
use core::sync::atomic::{fence, AtomicBool, Ordering};

// ---- PCI identity ----
const VIRTIO_VENDOR: u16 = 0x1AF4;
const VIRTIO_SND_DEVICE: u16 = 0x1059;

// ---- Device status bits (Virtio 1.2, 2.1) ----
const STATUS_ACKNOWLEDGE: u8 = 1;
const STATUS_DRIVER: u8 = 2;
const STATUS_DRIVER_OK: u8 = 4;
const STATUS_FEATURES_OK: u8 = 8;
const STATUS_NEEDS_RESET: u8 = 0x40;
const STATUS_FAILED: u8 = 0x80;

// ---- Descriptor flags ----
const DESC_F_NEXT: u16 = 1;
const DESC_F_WRITE: u16 = 2;

// ---- Modern virtio-pci common configuration (Virtio 1.2, 4.1.4.3) ----
const COMMON_DEVICE_FEATURE_SELECT: usize = 0x00;
const COMMON_DEVICE_FEATURE: usize = 0x04;
const COMMON_DRIVER_FEATURE_SELECT: usize = 0x08;
const COMMON_DRIVER_FEATURE: usize = 0x0C;
const COMMON_NUM_QUEUES: usize = 0x12;
const COMMON_DEVICE_STATUS: usize = 0x14;
const COMMON_QUEUE_SELECT: usize = 0x16;
const COMMON_QUEUE_SIZE: usize = 0x18;
const COMMON_QUEUE_MSIX_VECTOR: usize = 0x1A;
const COMMON_QUEUE_ENABLE: usize = 0x1C;
const COMMON_QUEUE_NOTIFY_OFF: usize = 0x1E;
const COMMON_QUEUE_DESC: usize = 0x20;
const COMMON_QUEUE_DRIVER: usize = 0x28;
const COMMON_QUEUE_DEVICE: usize = 0x30;

/// `VIRTIO_F_VERSION_1` is feature bit 32.
const VIRTIO_F_VERSION_1: u64 = 1 << 32;
const NO_VECTOR: u16 = 0xFFFF;

// ---- Virtio-Sound protocol (Virtio 1.2, 5.14) ----
/// Queue indexes defined by the sound device.
const CONTROL_QUEUE: u16 = 0;
const EVENT_QUEUE: u16 = 1;
const TX_QUEUE: u16 = 2;

/// Device configuration space: `streams` follows `jacks`.
const VIRTIO_SND_CONFIG_STREAMS: usize = 4;

const VIRTIO_SND_R_PCM_INFO: u32 = 0x0100;
const VIRTIO_SND_R_PCM_SET_PARAMS: u32 = 0x0101;
const VIRTIO_SND_R_PCM_PREPARE: u32 = 0x0102;
const VIRTIO_SND_R_PCM_START: u32 = 0x0104;
const VIRTIO_SND_R_PCM_STOP: u32 = 0x0105;
const VIRTIO_SND_S_OK: u32 = 0x8000;

const VIRTIO_SND_D_OUTPUT: u8 = 0;
const VIRTIO_SND_PCM_FMT_S16: u32 = 5;
const VIRTIO_SND_PCM_RATE_48000: u32 = 7;

/// Stream format requested from the device.
const PCM_CHANNELS: u8 = 2;
const PCM_BUFFER_BYTES: u32 = 32_768;
const PCM_PERIOD_BYTES: u32 = 4_096;

/// `sizeof(struct virtio_snd_pcm_info)`.
const PCM_INFO_BYTES: usize = 32;
/// Streams queried in one PCM_INFO request.
const PCM_INFO_MAX: usize = 16;
/// Largest control request we build.
const CTRL_REQ_BYTES: usize = 64;
/// Response buffer: header plus PCM_INFO_MAX stream information records.
const CTRL_RESP_BYTES: usize = 4 + PCM_INFO_MAX * PCM_INFO_BYTES;

// ---- Driver resources ----
const QUEUE_SIZE: u16 = 64;
const QUEUE_PAGE_BYTES: usize = 4096;
/// PCM bytes per TX descriptor chain.
const PCM_CHUNK: usize = 4096;
const MAX_CHAINS: usize = QUEUE_SIZE as usize / 2;
/// One `virtio_snd_pcm_xfer` header followed by PCM data per chain.
const TX_STRIDE: usize = 4 + PCM_CHUNK;
const TX_DATA_BYTES: usize = MAX_CHAINS * TX_STRIDE;
/// One `virtio_snd_pcm_status` per chain.
const TX_STATUS_BYTES: usize = MAX_CHAINS * 8;
/// `sizeof(struct virtio_snd_event)`.
const EVENT_BUFFER_BYTES: usize = 8;

const RESET_POLLS: u32 = 100_000;
/// Bring-up and control requests poll with interrupts disabled, so time out
/// on the TSC instead of a timer tick (~1 s at a few GHz).
const SUBMIT_TIMEOUT_CYCLES: u64 = 2_000_000_000;

const DEFAULT_VOLUME: u8 = 255;

#[inline]
fn timestamp() -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: RDTSC is available on every x86_64 CPU this kernel targets.
        unsafe { core::arch::x86_64::_rdtsc() }
    }
    #[cfg(target_arch = "aarch64")]
    {
        // CNTVCT_EL0 is the AArch64 virtual counter, readable at EL0/EL1.
        let counter: u64;
        // SAFETY: reading the system counter is side-effect free.
        unsafe { core::arch::asm!("mrs {0}, cntvct_el0", out(reg) counter) };
        counter
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        0
    }
}

// ---- Raw memory helpers ----
// All addresses passed here come from our own DMA allocations or mapped BARs
// and are bounds-checked by the callers.

fn read_u32(address: u64) -> u32 {
    // SAFETY: address points at 4 readable bytes of DMA memory or MMIO.
    unsafe { ptr::read_volatile(address as *const u32) }
}

fn write_u32(address: u64, value: u32) {
    // SAFETY: address points at 4 writable bytes of DMA memory or MMIO.
    unsafe { ptr::write_volatile(address as *mut u32, value) }
}

fn read_le32(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let slice = bytes.get(offset..end)?;
    let mut value = 0u32;
    for (index, &byte) in slice.iter().enumerate() {
        value |= u32::from(byte) << (index * 8);
    }
    Some(value)
}

fn read_le64(bytes: &[u8], offset: usize) -> Option<u64> {
    let end = offset.checked_add(8)?;
    let slice = bytes.get(offset..end)?;
    let mut value = 0u64;
    for (index, &byte) in slice.iter().enumerate() {
        value |= u64::from(byte) << (index * 8);
    }
    Some(value)
}

fn write_le32(bytes: &mut [u8], offset: usize, value: u32) {
    let end = match offset.checked_add(4) {
        Some(end) => end,
        None => return,
    };
    if let Some(slice) = bytes.get_mut(offset..end) {
        for (dst, src) in slice.iter_mut().zip(value.to_le_bytes()) {
            *dst = src;
        }
    }
}

// ---- PCI discovery ----

fn disable_bus_mastering(loc: u32) {
    let command = cfg_read_u32(loc, 0x04) & 0xFFFF;
    cfg_write_u32(loc, 0x04, command & !0x4);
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

fn parse_virtio_caps(loc: u32) -> Option<(CapInfo, CapInfo, CapInfo, CapInfo)> {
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

// ---- MMIO register windows ----
// Every access is resolved against the mapped window that describes it, so a
// write can never land outside the range mapped with `mmio_map`.

fn mmio_window(window: &Mmio, offset: usize, width: usize) -> Option<usize> {
    if !window.valid() {
        return None;
    }
    let end = offset.checked_add(width)?;
    if end > window.size {
        return None;
    }
    Some(window.base + offset)
}

// ---- Modern virtio-pci transport ----

struct Transport {
    common: Mmio,
    notify: Mmio,
    isr: Option<Mmio>,
    device: Option<Mmio>,
    notify_multiplier: u32,
}

impl Transport {
    const fn empty() -> Self {
        Self {
            common: Mmio::new(0, 0),
            notify: Mmio::new(0, 0),
            isr: None,
            device: None,
            notify_multiplier: 1,
        }
    }

    fn new(
        common: Mmio,
        notify: Mmio,
        isr: Option<Mmio>,
        device: Mmio,
        notify_multiplier: u32,
    ) -> Result<Self, &'static str> {
        if common.size < 0x38 {
            return Err("common configuration capability too small");
        }
        if notify.size < 2 {
            return Err("notification capability too small");
        }
        if device.size < 8 {
            return Err("device configuration capability too small");
        }
        Ok(Self {
            common,
            notify,
            isr,
            device: Some(device),
            notify_multiplier,
        })
    }

    fn read8_common(&self, offset: usize) -> Option<u8> {
        let address = mmio_window(&self.common, offset, 1)?;
        // SAFETY: mmio_window only returns addresses inside a mapped window.
        Some(unsafe { ptr::read_volatile(address as *const u8) })
    }

    fn read16_common(&self, offset: usize) -> Option<u16> {
        let address = mmio_window(&self.common, offset, 2)?;
        // SAFETY: see read8_common; the width is part of the bounds check.
        Some(unsafe { ptr::read_volatile(address as *const u16) })
    }

    fn read32_common(&self, offset: usize) -> Option<u32> {
        let address = mmio_window(&self.common, offset, 4)?;
        // SAFETY: see read8_common; the width is part of the bounds check.
        Some(unsafe { ptr::read_volatile(address as *const u32) })
    }

    fn write8_common(&self, offset: usize, value: u8) -> bool {
        match mmio_window(&self.common, offset, 1) {
            // SAFETY: mmio_window only returns addresses inside a mapped window.
            Some(address) => unsafe {
                ptr::write_volatile(address as *mut u8, value);
                true
            },
            None => false,
        }
    }

    fn write16_common(&self, offset: usize, value: u16) -> bool {
        match mmio_window(&self.common, offset, 2) {
            // SAFETY: see write8_common; the width is part of the bounds check.
            Some(address) => unsafe {
                ptr::write_volatile(address as *mut u16, value);
                true
            },
            None => false,
        }
    }

    fn write32_common(&self, offset: usize, value: u32) -> bool {
        match mmio_window(&self.common, offset, 4) {
            // SAFETY: see write8_common; the width is part of the bounds check.
            Some(address) => unsafe {
                ptr::write_volatile(address as *mut u32, value);
                true
            },
            None => false,
        }
    }

    /// 64-bit common fields are two 32-bit little-endian accesses (4.1.4.3).
    fn write64_common(&self, offset: usize, value: u64) -> bool {
        self.write32_common(offset, value as u32)
            && self.write32_common(offset + 4, (value >> 32) as u32)
    }

    fn status(&self) -> Option<u8> {
        self.read8_common(COMMON_DEVICE_STATUS)
    }

    fn write_status(&self, status: u8) -> bool {
        self.write8_common(COMMON_DEVICE_STATUS, status)
    }

    /// Reset the device and wait, bounded, for the status to read back zero.
    fn reset(&self, polls: u32) -> bool {
        if !self.write_status(0) {
            return false;
        }
        for _ in 0..polls {
            if self.status() == Some(0) {
                return true;
            }
            core::hint::spin_loop();
        }
        false
    }

    fn device_features(&self) -> Option<u64> {
        if !self.write32_common(COMMON_DEVICE_FEATURE_SELECT, 0) {
            return None;
        }
        let low = u64::from(self.read32_common(COMMON_DEVICE_FEATURE)?);
        if !self.write32_common(COMMON_DEVICE_FEATURE_SELECT, 1) {
            return None;
        }
        let high = u64::from(self.read32_common(COMMON_DEVICE_FEATURE)?);
        Some(low | (high << 32))
    }

    fn set_driver_features(&self, features: u64) -> bool {
        self.write32_common(COMMON_DRIVER_FEATURE_SELECT, 0)
            && self.write32_common(COMMON_DRIVER_FEATURE, features as u32)
            && self.write32_common(COMMON_DRIVER_FEATURE_SELECT, 1)
            && self.write32_common(COMMON_DRIVER_FEATURE, (features >> 32) as u32)
    }

    /// Ring the doorbell: `notify_base + queue_notify_off * multiplier`.
    fn notify(&self, queue_index: u16, notify_offset: u16) -> bool {
        let offset = match (notify_offset as usize).checked_mul(self.notify_multiplier as usize) {
            Some(offset) => offset,
            None => return false,
        };
        match mmio_window(&self.notify, offset, 2) {
            // SAFETY: mmio_window only returns addresses inside a mapped window.
            Some(address) => unsafe {
                ptr::write_volatile(address as *mut u16, queue_index);
                true
            },
            None => false,
        }
    }

    /// Reading the ISR acknowledges the device interrupt; without an IRQ
    /// handler this keeps a polled device from leaving INTx asserted.
    fn acknowledge_interrupt(&self) {
        if let Some(isr) = &self.isr {
            if let Some(address) = mmio_window(isr, 0, 1) {
                // SAFETY: the address is inside the mapped ISR window.
                unsafe { ptr::read_volatile(address as *const u8) };
            }
        }
    }

    fn read_device_config32(&self, offset: usize) -> Option<u32> {
        let device = self.device.as_ref()?;
        let address = mmio_window(device, offset, 4)?;
        // SAFETY: the address is inside the mapped device configuration.
        Some(unsafe { ptr::read_volatile(address as *const u32) })
    }
}

// ---- Split virtqueues ----

#[derive(Copy, Clone)]
struct DmaPage {
    cpu: *mut u8,
    dma: u64,
}

impl DmaPage {
    const fn empty() -> Self {
        Self {
            cpu: ptr::null_mut(),
            dma: 0,
        }
    }
}

#[derive(Copy, Clone)]
struct Queue {
    desc: DmaPage,
    avail: DmaPage,
    used: DmaPage,
    size: u16,
    avail_index: u16,
    used_seen: u16,
    notify_offset: u16,
    enabled: bool,
}

impl Queue {
    const fn new() -> Self {
        Self {
            desc: DmaPage::empty(),
            avail: DmaPage::empty(),
            used: DmaPage::empty(),
            size: 0,
            avail_index: 0,
            used_seen: 0,
            notify_offset: 0,
            enabled: false,
        }
    }
}

fn write_desc(base: *mut u8, index: u16, address: u64, length: u32, flags: u16, next: u16) {
    // SAFETY: callers only pass an enabled queue's allocated descriptor ring.
    unsafe {
        let entry = base.add(usize::from(index) * 16);
        ptr::write_volatile(entry as *mut u64, address);
        ptr::write_volatile(entry.add(8) as *mut u32, length);
        ptr::write_volatile(entry.add(12) as *mut u16, flags);
        ptr::write_volatile(entry.add(14) as *mut u16, next);
    }
}

fn queue_add_avail(queue: &mut Queue, head: u16) {
    if !queue.enabled || queue.size == 0 {
        return;
    }
    let slot = usize::from(queue.avail_index % queue.size);
    // SAFETY: the avail ring was allocated with at least
    // 4 + size * 2 + 2 bytes and slot < size.
    unsafe {
        ptr::write_volatile(queue.avail.cpu.add(4 + slot * 2) as *mut u16, head);
        queue.avail_index = queue.avail_index.wrapping_add(1);
        // Publish the descriptor writes before the device can observe the index.
        fence(Ordering::SeqCst);
        ptr::write_volatile(queue.avail.cpu.add(2) as *mut u16, queue.avail_index);
    }
}

fn queue_pop_used(queue: &mut Queue) -> Option<(u32, u32)> {
    if !queue.enabled || queue.size == 0 {
        return None;
    }
    // SAFETY: the used ring was allocated with at least
    // 4 + size * 8 + 2 bytes and slot < size.
    unsafe {
        let used_index = ptr::read_volatile(queue.used.cpu.add(2) as *const u16);
        if used_index == queue.used_seen {
            return None;
        }
        // The device wrote the entry before publishing the index; order our
        // reads after observing it.
        fence(Ordering::SeqCst);
        let slot = usize::from(queue.used_seen % queue.size);
        let id = ptr::read_volatile(queue.used.cpu.add(4 + slot * 8) as *const u32);
        let length = ptr::read_volatile(queue.used.cpu.add(8 + slot * 8) as *const u32);
        queue.used_seen = queue.used_seen.wrapping_add(1);
        Some((id, length))
    }
}

fn configure_queue(
    transport: &Transport,
    queue: &mut Queue,
    index: u16,
) -> Result<(), &'static str> {
    if queue.desc.dma == 0 || queue.avail.dma == 0 || queue.used.dma == 0 {
        return Err("queue DMA is not allocated");
    }
    if !transport.write16_common(COMMON_QUEUE_SELECT, index) {
        return Err("queue select write failed");
    }
    let maximum = match transport.read16_common(COMMON_QUEUE_SIZE) {
        Some(maximum) => maximum,
        None => return Err("queue size read failed"),
    };
    if maximum == 0 {
        return Err("virtqueue unavailable");
    }
    let size = QUEUE_SIZE.min(maximum);
    if size < 2 || !size.is_power_of_two() {
        return Err("virtqueue size unsupported");
    }
    if !transport.write16_common(COMMON_QUEUE_SIZE, size) {
        return Err("queue size write failed");
    }
    if !transport.write64_common(COMMON_QUEUE_DESC, queue.desc.dma)
        || !transport.write64_common(COMMON_QUEUE_DRIVER, queue.avail.dma)
        || !transport.write64_common(COMMON_QUEUE_DEVICE, queue.used.dma)
    {
        return Err("queue address write failed");
    }
    let _ = transport.write16_common(COMMON_QUEUE_MSIX_VECTOR, NO_VECTOR);
    fence(Ordering::SeqCst);
    if !transport.write16_common(COMMON_QUEUE_ENABLE, 1) {
        return Err("queue enable write failed");
    }
    if transport.read16_common(COMMON_QUEUE_ENABLE) != Some(1) {
        return Err("queue enable was rejected");
    }
    queue.size = size;
    queue.notify_offset = match transport.read16_common(COMMON_QUEUE_NOTIFY_OFF) {
        Some(offset) => offset,
        None => return Err("queue notify offset read failed"),
    };
    queue.enabled = true;
    Ok(())
}

// ---- DMA helpers ----

fn alloc_dma(bytes: usize) -> Result<DmaPage, &'static str> {
    let mut phys = 0u64;
    let cpu = dma_alloc(bytes as u64, &mut phys);
    if cpu.is_null() {
        return Err("DMA allocation failed");
    }
    Ok(DmaPage { cpu, dma: phys })
}

fn free_dma(page: DmaPage, bytes: usize) {
    if !page.cpu.is_null() {
        dma_free(page.cpu, bytes as u64);
    }
}

fn release_queue(queue: &mut Queue) {
    free_dma(queue.desc, QUEUE_PAGE_BYTES);
    free_dma(queue.avail, QUEUE_PAGE_BYTES);
    free_dma(queue.used, QUEUE_PAGE_BYTES);
    *queue = Queue::new();
}

// ---- Driver state ----

struct Dev {
    handle: u32,
    transport: Transport,
    control: Queue,
    event: Queue,
    tx: Queue,
    ctrl_request: DmaPage,
    ctrl_response: DmaPage,
    event_buffer: DmaPage,
    tx_data: DmaPage,
    tx_status: DmaPage,
    tx_chains: usize,
    stream_id: u32,
    ready: bool,
    prepared: bool,
    started: bool,
    start_failed: bool,
    start_error_logged: bool,
    ctrl_failed: bool,
    volume: u8,
    /// Bytes the device has consumed from the TX queue.
    played: u32,
    tx_in_use: [bool; MAX_CHAINS],
    tx_len: [u32; MAX_CHAINS],
    tx_cursor: usize,
    tx_free: usize,
    tx_error_logged: bool,
    event_codes: [u32; 4],
    event_code_count: usize,
    /// Kernel audio-registry slot, `u32::MAX` while unregistered.
    registered_slot: u32,
}

const EMPTY_DEV: Dev = Dev {
    handle: 0,
    transport: Transport::empty(),
    control: Queue::new(),
    event: Queue::new(),
    tx: Queue::new(),
    ctrl_request: DmaPage::empty(),
    ctrl_response: DmaPage::empty(),
    event_buffer: DmaPage::empty(),
    tx_data: DmaPage::empty(),
    tx_status: DmaPage::empty(),
    tx_chains: MAX_CHAINS,
    stream_id: 0,
    ready: false,
    prepared: false,
    started: false,
    start_failed: false,
    start_error_logged: false,
    ctrl_failed: false,
    volume: DEFAULT_VOLUME,
    played: 0,
    tx_in_use: [false; MAX_CHAINS],
    tx_len: [0; MAX_CHAINS],
    tx_cursor: 0,
    tx_free: 0,
    tx_error_logged: false,
    event_codes: [0; 4],
    event_code_count: 0,
    registered_slot: u32::MAX,
};

static mut DEV: Dev = EMPTY_DEV;

fn dev() -> *mut Dev {
    &raw mut DEV
}

// Serializes all access to the shared queues, buffers and indexes.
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

impl Dev {
    fn allocate(&mut self) -> Result<(), &'static str> {
        self.control.desc = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.control.avail = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.control.used = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.event.desc = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.event.avail = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.event.used = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.tx.desc = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.tx.avail = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.tx.used = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.ctrl_request = alloc_dma(CTRL_REQ_BYTES)?;
        self.ctrl_response = alloc_dma(CTRL_RESP_BYTES)?;
        self.event_buffer = alloc_dma(EVENT_BUFFER_BYTES)?;
        self.tx_data = alloc_dma(TX_DATA_BYTES)?;
        self.tx_status = alloc_dma(TX_STATUS_BYTES)?;
        Ok(())
    }

    /// Perform the status handshake, set up the queues and configure a
    /// playback stream. Any failure leaves the device unusable and is
    /// reported to the caller.
    fn initialize(&mut self) -> Result<(), &'static str> {
        if !self.transport.reset(RESET_POLLS) {
            return Err("device reset timed out");
        }
        if !self.transport.write_status(STATUS_ACKNOWLEDGE) {
            return Err("device status write failed");
        }
        if !self
            .transport
            .write_status(STATUS_ACKNOWLEDGE | STATUS_DRIVER)
        {
            return Err("device status write failed");
        }

        let features = match self.transport.device_features() {
            Some(features) => features,
            None => return Err("device feature read failed"),
        };
        if features & VIRTIO_F_VERSION_1 == 0 {
            return Err("device is not Virtio 1.0 (VIRTIO_F_VERSION_1 missing)");
        }
        // Accept only the transport version bit: the sound-specific feature
        // (control elements) is optional and not implemented here.
        if !self.transport.set_driver_features(VIRTIO_F_VERSION_1) {
            return Err("driver feature write failed");
        }
        if !self.transport.write_status(
            STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_FEATURES_OK,
        ) {
            return Err("device status write failed");
        }
        match self.transport.status() {
            Some(status) if status & STATUS_FEATURES_OK != 0 => {}
            _ => return Err("device rejected feature negotiation"),
        }

        let queues = match self.transport.read16_common(COMMON_NUM_QUEUES) {
            Some(queues) => queues,
            None => return Err("queue count read failed"),
        };
        if queues < 3 {
            return Err("device exposes fewer than three virtqueues");
        }
        configure_queue(&self.transport, &mut self.control, CONTROL_QUEUE)?;
        configure_queue(&self.transport, &mut self.event, EVENT_QUEUE)?;
        configure_queue(&self.transport, &mut self.tx, TX_QUEUE)?;

        if !self.transport.write_status(
            STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_FEATURES_OK | STATUS_DRIVER_OK,
        ) {
            return Err("driver ok write failed");
        }
        match self.transport.status() {
            Some(status)
                if status & (STATUS_FAILED | STATUS_NEEDS_RESET) == 0
                    && status & STATUS_DRIVER_OK != 0 => {}
            _ => return Err("device rejected driver ok"),
        }

        self.tx_chains = usize::from(self.tx.size / 2);
        if self.tx_chains == 0 || self.tx_chains > MAX_CHAINS {
            return Err("TX virtqueue too small");
        }
        self.tx_free = self.tx_chains;

        self.setup_stream()?;
        self.post_event();
        self.ready = true;
        Ok(())
    }

    /// One control-queue request/response round trip.
    fn control_request(&mut self, request: &[u8], response: &mut [u8]) -> bool {
        if self.ctrl_failed
            || request.is_empty()
            || request.len() > CTRL_REQ_BYTES
            || response.is_empty()
            || response.len() > CTRL_RESP_BYTES
            || !self.control.enabled
            || self.control.size < 2
        {
            return false;
        }
        // SAFETY: both buffers are driver-owned DMA pages large enough for
        // the bounds checked above.
        unsafe {
            ptr::copy_nonoverlapping(
                request.as_ptr(),
                self.ctrl_request.cpu,
                request.len(),
            );
            ptr::write_bytes(self.ctrl_response.cpu, 0, response.len());
        }
        write_desc(
            self.control.desc.cpu,
            0,
            self.ctrl_request.dma,
            request.len() as u32,
            DESC_F_NEXT,
            1,
        );
        write_desc(
            self.control.desc.cpu,
            1,
            self.ctrl_response.dma,
            response.len() as u32,
            DESC_F_WRITE,
            0,
        );
        queue_add_avail(&mut self.control, 0);
        let notify_offset = self.control.notify_offset;
        if !self.transport.notify(CONTROL_QUEUE, notify_offset) {
            self.ctrl_failed = true;
            self.ready = false;
            return false;
        }

        let started = timestamp();
        loop {
            if let Some((id, length)) = queue_pop_used(&mut self.control) {
                self.transport.acknowledge_interrupt();
                if id != 0 {
                    self.ctrl_failed = true;
                    self.ready = false;
                    return false;
                }
                let copied = (length as usize).min(response.len());
                // SAFETY: the response buffer is a driver-owned DMA page of
                // CTRL_RESP_BYTES and copied is bounded by response.len().
                unsafe {
                    ptr::copy_nonoverlapping(
                        self.ctrl_response.cpu,
                        response.as_mut_ptr(),
                        copied,
                    );
                }
                return true;
            }
            if timestamp().wrapping_sub(started) > SUBMIT_TIMEOUT_CYCLES {
                // The device may still own the descriptors; never reuse them.
                self.ctrl_failed = true;
                self.ready = false;
                return false;
            }
            core::hint::spin_loop();
        }
    }

    /// PCM command carrying just a stream id (`PREPARE`, `START`, `STOP`).
    fn pcm_command(&mut self, code: u32) -> bool {
        let mut request = [0u8; 8];
        write_le32(&mut request, 0, code);
        write_le32(&mut request, 4, self.stream_id);
        let mut response = [0u8; 4];
        if !self.control_request(&request, &mut response) {
            return false;
        }
        read_le32(&response, 0) == Some(VIRTIO_SND_S_OK)
    }

    /// Find an output stream that supports 48 kHz S16 stereo, then program
    /// and prepare it.
    fn setup_stream(&mut self) -> Result<(), &'static str> {
        let streams = self
            .transport
            .read_device_config32(VIRTIO_SND_CONFIG_STREAMS)
            .ok_or("stream count unavailable")?;
        if streams == 0 {
            return Err("device has no PCM streams");
        }
        let count = streams.min(PCM_INFO_MAX as u32) as usize;

        let mut request = [0u8; 16];
        write_le32(&mut request, 0, VIRTIO_SND_R_PCM_INFO);
        write_le32(&mut request, 4, 0);
        write_le32(&mut request, 8, count as u32);
        write_le32(&mut request, 12, PCM_INFO_BYTES as u32);

        let response_len = 4 + count * PCM_INFO_BYTES;
        let mut response = [0u8; CTRL_RESP_BYTES];
        let Some(response_slice) = response.get_mut(..response_len) else {
            return Err("PCM info response too large");
        };
        if !self.control_request(&request, response_slice) {
            return Err("PCM info request failed");
        }
        if read_le32(&response, 0) != Some(VIRTIO_SND_S_OK) {
            return Err("PCM info request rejected");
        }

        let mut stream_id = None;
        for index in 0..count {
            let base = 4 + index * PCM_INFO_BYTES;
            let formats = read_le64(&response, base + 8).unwrap_or(0);
            let rates = read_le64(&response, base + 16).unwrap_or(0);
            let direction = response.get(base + 24).copied().unwrap_or(0xFF);
            let channels_min = response.get(base + 25).copied().unwrap_or(0xFF);
            let channels_max = response.get(base + 26).copied().unwrap_or(0);
            if direction == VIRTIO_SND_D_OUTPUT
                && formats & (1u64 << VIRTIO_SND_PCM_FMT_S16) != 0
                && rates & (1u64 << VIRTIO_SND_PCM_RATE_48000) != 0
                && channels_min <= PCM_CHANNELS
                && channels_max >= PCM_CHANNELS
            {
                stream_id = Some(index as u32);
                break;
            }
        }
        let stream_id = stream_id.ok_or("no 48 kHz S16 stereo output stream")?;
        self.stream_id = stream_id;

        let mut params = [0u8; 24];
        write_le32(&mut params, 0, VIRTIO_SND_R_PCM_SET_PARAMS);
        write_le32(&mut params, 4, stream_id);
        write_le32(&mut params, 8, PCM_BUFFER_BYTES);
        write_le32(&mut params, 12, PCM_PERIOD_BYTES);
        write_le32(&mut params, 16, 0);
        params[20] = PCM_CHANNELS;
        params[21] = VIRTIO_SND_PCM_FMT_S16 as u8;
        params[22] = VIRTIO_SND_PCM_RATE_48000 as u8;
        let mut response = [0u8; 4];
        if !self.control_request(&params, &mut response)
            || read_le32(&response, 0) != Some(VIRTIO_SND_S_OK)
        {
            return Err("PCM set parameters rejected");
        }
        if !self.pcm_command(VIRTIO_SND_R_PCM_PREPARE) {
            return Err("PCM prepare rejected");
        }
        self.prepared = true;
        Ok(())
    }

    fn start(&mut self) -> bool {
        if !self.ready || !self.prepared || self.started {
            return self.started;
        }
        if self.start_failed {
            return false;
        }
        if self.pcm_command(VIRTIO_SND_R_PCM_START) {
            self.started = true;
            true
        } else {
            self.start_failed = true;
            if !self.start_error_logged {
                self.start_error_logged = true;
                log("VSND: PCM START rejected, playback disabled\n");
            }
            false
        }
    }

    fn stop(&mut self) {
        if self.started {
            let _ = self.pcm_command(VIRTIO_SND_R_PCM_STOP);
            self.started = false;
        }
        self.reclaim();
    }

    fn submit(&mut self, data: &[u8]) -> usize {
        if !self.ready || data.is_empty() {
            return 0;
        }
        self.poll_events();
        self.reclaim();
        if !self.started && !self.start() {
            return 0;
        }
        let mut copied = 0usize;
        while copied < data.len() {
            let chain = match self.allocate_chain() {
                Some(chain) => chain,
                None => break,
            };
            let chunk = (data.len() - copied).min(PCM_CHUNK);
            let Some(part) = data.get(copied..copied + chunk) else {
                break;
            };
            let data_cpu = self.tx_data.cpu as u64 + (chain * TX_STRIDE) as u64;
            let data_dma = self.tx_data.dma + (chain * TX_STRIDE) as u64;
            write_u32(data_cpu, self.stream_id);
            copy_with_gain(data_cpu + 4, part, self.volume);
            let Some(in_use) = self.tx_in_use.get_mut(chain) else {
                break;
            };
            if let Some(length) = self.tx_len.get_mut(chain) {
                *length = chunk as u32;
            }
            *in_use = true;
            self.tx_free = self.tx_free.saturating_sub(1);
            let head = (chain * 2) as u16;
            write_desc(
                self.tx.desc.cpu,
                head,
                data_dma,
                4 + chunk as u32,
                DESC_F_NEXT,
                head + 1,
            );
            write_desc(
                self.tx.desc.cpu,
                head + 1,
                self.tx_status.dma + (chain * 8) as u64,
                8,
                DESC_F_WRITE,
                0,
            );
            queue_add_avail(&mut self.tx, head);
            let notify_offset = self.tx.notify_offset;
            if !self.transport.notify(TX_QUEUE, notify_offset) {
                self.log_tx_error();
                break;
            }
            copied += chunk;
        }
        copied
    }

    fn allocate_chain(&mut self) -> Option<usize> {
        if self.tx_chains == 0 {
            return None;
        }
        if self.tx_free == 0 {
            self.reclaim();
        }
        if self.tx_free == 0 {
            return None;
        }
        for step in 0..self.tx_chains {
            let index = (self.tx_cursor + step) % self.tx_chains;
            if self.tx_in_use.get(index) == Some(&false) {
                self.tx_cursor = (index + 1) % self.tx_chains;
                return Some(index);
            }
        }
        None
    }

    fn reclaim(&mut self) {
        let mut completed = false;
        for _ in 0..=self.tx.size {
            let (id, _length) = match queue_pop_used(&mut self.tx) {
                Some(entry) => entry,
                None => break,
            };
            completed = true;
            let chain = id as usize / 2;
            if id as usize % 2 != 0
                || chain >= self.tx_chains
                || self.tx_in_use.get(chain).copied().unwrap_or(true)
            {
                self.log_tx_error();
                continue;
            }
            let status = read_u32(self.tx_status.cpu as u64 + (chain * 8) as u64);
            if status != VIRTIO_SND_S_OK {
                self.log_tx_error();
            }
            let length = self.tx_len.get(chain).copied().unwrap_or(0);
            self.played = self.played.wrapping_add(length);
            if let Some(entry) = self.tx_len.get_mut(chain) {
                *entry = 0;
            }
            if let Some(entry) = self.tx_in_use.get_mut(chain) {
                *entry = false;
            }
            self.tx_free = (self.tx_free + 1).min(self.tx_chains);
        }
        if completed {
            self.transport.acknowledge_interrupt();
        }
    }

    fn post_event(&mut self) {
        if !self.event.enabled || self.event.size == 0 {
            return;
        }
        write_desc(
            self.event.desc.cpu,
            0,
            self.event_buffer.dma,
            EVENT_BUFFER_BYTES as u32,
            DESC_F_WRITE,
            0,
        );
        queue_add_avail(&mut self.event, 0);
        let notify_offset = self.event.notify_offset;
        let _ = self.transport.notify(EVENT_QUEUE, notify_offset);
    }

    fn poll_events(&mut self) {
        let limit = self.event.size.max(1);
        for _ in 0..limit {
            let (id, _length) = match queue_pop_used(&mut self.event) {
                Some(entry) => entry,
                None => break,
            };
            if id == 0 {
                let code = read_u32(self.event_buffer.cpu as u64);
                let data = read_u32(self.event_buffer.cpu as u64 + 4);
                self.log_event(code, data);
            }
            self.post_event();
        }
    }

    fn log_event(&mut self, code: u32, data: u32) {
        let already_logged = self
            .event_codes
            .get(..self.event_code_count)
            .map_or(false, |codes| codes.contains(&code));
        if already_logged || self.event_code_count >= self.event_codes.len() {
            return;
        }
        if let Some(entry) = self.event_codes.get_mut(self.event_code_count) {
            *entry = code;
        }
        self.event_code_count += 1;
        log_u64("VSND: event code=", u64::from(code));
        log_u64("VSND: event data=", u64::from(data));
    }

    fn log_tx_error(&mut self) {
        if !self.tx_error_logged {
            self.tx_error_logged = true;
            log("VSND: TX I/O error (status or used id invalid)\n");
        }
    }

    fn release_dma(&mut self) {
        release_queue(&mut self.control);
        release_queue(&mut self.event);
        release_queue(&mut self.tx);
        free_dma(self.ctrl_request, CTRL_REQ_BYTES);
        free_dma(self.ctrl_response, CTRL_RESP_BYTES);
        free_dma(self.event_buffer, EVENT_BUFFER_BYTES);
        free_dma(self.tx_data, TX_DATA_BYTES);
        free_dma(self.tx_status, TX_STATUS_BYTES);
        self.ctrl_request = DmaPage::empty();
        self.ctrl_response = DmaPage::empty();
        self.event_buffer = DmaPage::empty();
        self.tx_data = DmaPage::empty();
        self.tx_status = DmaPage::empty();
    }
}

/// Stop the device and release every DMA allocation owned by `Dev`.
unsafe fn release_dev(d: &mut Dev) {
    if d.transport.common.valid() {
        // device_status = reset (clears DRIVER_OK)
        d.transport.write_status(0);
        // Wait (bounded) for the reset to take effect before freeing DMA the
        // device could still be writing to.
        for _ in 0..RESET_POLLS {
            if d.transport.status() == Some(0) {
                break;
            }
            core::hint::spin_loop();
        }
    }
    d.release_dma();
    d.ready = false;
    d.prepared = false;
    d.started = false;
    d.transport = Transport::empty();
}

/// Interleaved 16-bit stereo PCM scaled by `volume` (255 = passthrough).
fn copy_with_gain(destination: u64, source: &[u8], volume: u8) {
    let out = destination as *mut u8;
    if volume >= 255 {
        // SAFETY: the TX data buffer is PCM_CHUNK bytes past the 4-byte
        // header and source.len() is bounded by PCM_CHUNK by the caller.
        unsafe { ptr::copy_nonoverlapping(source.as_ptr(), out, source.len()) };
        return;
    }
    let gain = i32::from(volume);
    let mut index = 0usize;
    let mut samples = source.iter();
    while let (Some(&low), Some(&high)) = (samples.next(), samples.next()) {
        let sample = i16::from_le_bytes([low, high]) as i32;
        let bytes = (((sample * gain) / 255) as i16).to_le_bytes();
        // SAFETY: each iteration consumes two source bytes and index grows by
        // one, so the two destination bytes stay within source.len().
        unsafe {
            ptr::write(out.add(index * 2), bytes[0]);
            ptr::write(out.add(index * 2 + 1), bytes[1]);
        }
        index += 1;
    }
    if source.len() % 2 != 0 {
        if let Some(&last) = source.last() {
            // SAFETY: the final odd byte is within the destination buffer.
            unsafe { ptr::write(out.add(source.len() - 1), last) };
        }
    }
}

// ---- Audio PCM sink callbacks (AudioOpsV1) ----

unsafe extern "C" fn snd_submit_pcm(data: *const u8, len: u32) -> i32 {
    if data.is_null() || len == 0 {
        return 0;
    }
    // SAFETY: the kernel passes a valid interleaved PCM buffer of len bytes.
    let pcm = core::slice::from_raw_parts(data, len as usize);
    let _guard = lock_dev();
    let device = &mut *dev();
    device.submit(pcm) as i32
}

unsafe extern "C" fn snd_start() -> i32 {
    let _guard = lock_dev();
    let device = &mut *dev();
    if device.start() {
        0
    } else {
        -5
    }
}

unsafe extern "C" fn snd_stop() -> i32 {
    let _guard = lock_dev();
    let device = &mut *dev();
    device.stop();
    0
}

unsafe extern "C" fn snd_set_volume(volume: u8) -> i32 {
    let _guard = lock_dev();
    let device = &mut *dev();
    device.volume = volume;
    0
}

unsafe extern "C" fn snd_get_volume() -> u8 {
    let _guard = lock_dev();
    let device = &*dev();
    device.volume
}

unsafe extern "C" fn snd_is_streaming() -> i32 {
    let _guard = lock_dev();
    let device = &*dev();
    device.started as i32
}

unsafe extern "C" fn snd_position() -> u32 {
    let _guard = lock_dev();
    let device = &mut *dev();
    device.poll_events();
    device.reclaim();
    device.played
}

/// Stop playback but keep the device (and its DMA) alive.
unsafe extern "C" fn snd_quiesce() -> i32 {
    let _guard = lock_dev();
    let device = &mut *dev();
    if device.started {
        let _ = device.pcm_command(VIRTIO_SND_R_PCM_STOP);
        device.started = false;
    }
    device.reclaim();
    0
}

/// Reset the device and free every DMA allocation; the sink is unusable
/// afterwards until the module is probed again.
unsafe extern "C" fn snd_release() -> i32 {
    let _guard = lock_dev();
    let device = &mut *dev();
    release_dev(device);
    device.registered_slot = u32::MAX;
    0
}

const SND_NAME: &[u8] = b"virtio-snd";

pub static VIRTIO_SND_OPS: AudioOpsV1 = AudioOpsV1 {
    version: 1,
    size: AUDIO_OPS_SIZE,
    name: SND_NAME.as_ptr(),
    name_len: SND_NAME.len() as u32,
    caps: 0,
    priority: 90,
    probe: None,
    submit_pcm: Some(snd_submit_pcm),
    start: Some(snd_start),
    stop: Some(snd_stop),
    set_volume: Some(snd_set_volume),
    get_volume: Some(snd_get_volume),
    is_streaming: Some(snd_is_streaming),
    position: Some(snd_position),
    quiesce: Some(snd_quiesce),
    release: Some(snd_release),
    reserved: [0; 4],
};

// ---- Module entry points ----

#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let ids = dev_id(handle);
    let vendor = (ids[0] & 0xFFFF) as u16;
    let device = (ids[0] >> 16) as u16;
    if vendor != VIRTIO_VENDOR || device != VIRTIO_SND_DEVICE {
        return PROBE_NOMATCH;
    }
    let loc = dev_loc(handle);
    if loc == 0 {
        return -19;
    }
    enable_bus_mastering(loc);
    let _guard = lock_dev();
    let d = unsafe { &mut *dev() };
    if d.ready || d.registered_slot != u32::MAX {
        // Single-instance sink: already serving a device.
        return PROBE_OK;
    }

    let Some((common_cap, notify_cap, isr_cap, device_cap)) = parse_virtio_caps(loc) else {
        log("VSND: missing modern virtio PCI capabilities\n");
        disable_bus_mastering(loc);
        return -19;
    };
    let Some(common) = map_cap(handle, &common_cap) else {
        log("VSND: common config map failed\n");
        disable_bus_mastering(loc);
        return -12;
    };
    let Some(notify) = map_cap(handle, &notify_cap) else {
        log("VSND: notify map failed\n");
        disable_bus_mastering(loc);
        return -12;
    };
    let Some(device_cfg) = map_cap(handle, &device_cap) else {
        log("VSND: device config map failed\n");
        disable_bus_mastering(loc);
        return -12;
    };
    let isr = map_cap(handle, &isr_cap);
    let transport = match Transport::new(common, notify, isr, device_cfg, notify_cap.mult) {
        Ok(transport) => transport,
        Err(reason) => {
            log(reason);
            disable_bus_mastering(loc);
            return -19;
        }
    };

    *d = EMPTY_DEV;
    d.handle = handle;
    d.transport = transport;

    if let Err(reason) = d.allocate() {
        log(reason);
        unsafe { release_dev(d) };
        disable_bus_mastering(loc);
        return -12;
    }
    if let Err(reason) = d.initialize() {
        log(reason);
        unsafe { release_dev(d) };
        disable_bus_mastering(loc);
        return -12;
    }

    let Some(slot) = audio_pcm_register(&VIRTIO_SND_OPS) else {
        log("VSND: audio_register failed\n");
        unsafe { release_dev(d) };
        disable_bus_mastering(loc);
        return -5;
    };
    d.registered_slot = slot;
    log_u64("VSND: stream id=", u64::from(d.stream_id));
    log_u64("VSND: PCM sink registered, slot=", u64::from(slot));
    PROBE_OK
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    // The PCM sink is registered from driver_probe: the AudioOpsV1 table is
    // useless (and would hijack audio routing) before a device exists.
    0
}

fn cleanup() -> i32 {
    let slot = {
        let _guard = lock_dev();
        let device = unsafe { &*dev() };
        device.registered_slot
    };
    if slot != u32::MAX {
        let _ = audio_pcm_unregister(slot);
    } else {
        let _guard = lock_dev();
        unsafe { release_dev(&mut *dev()) };
    }
    0
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    cleanup()
}

#[no_mangle]
pub extern "C" fn apdrv_remove(handle: u32) -> i32 {
    let _ = handle;
    cleanup()
}

#[no_mangle]
pub extern "C" fn apdrv_suspend(handle: u32, state: u32) -> i32 {
    let _ = (handle, state);
    unsafe { snd_quiesce() }
}

#[no_mangle]
pub extern "C" fn apdrv_resume(handle: u32) -> i32 {
    let _ = handle;
    0
}

#[no_mangle]
pub extern "C" fn apdrv_shutdown(handle: u32) -> i32 {
    let _ = handle;
    cleanup()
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
        (match_vendor_device(0x1AF4, 0x1059)),
    ],
}
