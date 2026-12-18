//! Native Virtio-Sound (`virtio-snd`) playback driver.
//!
//! Implements the Virtio 1.2 sound device (PCI `1AF4:1059`) on the modern
//! virtio-pci transport: the control queue carries PCM commands, the event
//! queue receives device notifications, and the TX queue carries playback I/O
//! messages. Playback is configured as 48 kHz, 16-bit, stereo. Volume is
//! applied in software because the optional control-element feature is not
//! negotiated (and QEMU's device does not implement control elements).
//!
//! Message layouts follow the Virtio 1.2 specification, section 5.14, and the
//! Linux UAPI header `virtio_snd.h`; device behaviour was checked against
//! QEMU's `hw/audio/virtio-snd.c`.

use ::aegis3d::virtio_gpu::{
    parse_pci_capabilities, VirtioPciCap, VirtioPciLayout, COMMON_DEVICE_FEATURE,
    COMMON_DEVICE_FEATURE_SELECT, COMMON_DEVICE_STATUS, COMMON_DRIVER_FEATURE,
    COMMON_DRIVER_FEATURE_SELECT, COMMON_NUM_QUEUES, COMMON_QUEUE_DESC, COMMON_QUEUE_DEVICE,
    COMMON_QUEUE_DRIVER, COMMON_QUEUE_ENABLE, COMMON_QUEUE_NOTIFY_OFF, COMMON_QUEUE_SELECT,
    COMMON_QUEUE_SIZE, DESC_F_NEXT, DESC_F_WRITE, VIRTIO_F_VERSION_1,
    VIRTIO_PCI_STATUS_ACKNOWLEDGE, VIRTIO_PCI_STATUS_DRIVER, VIRTIO_PCI_STATUS_DRIVER_OK,
    VIRTIO_PCI_STATUS_FAILED, VIRTIO_PCI_STATUS_FEATURES_OK, VIRTIO_PCI_STATUS_NEEDS_RESET,
};

use crate::drivers::audio_backend::AudioBackend;
use crate::drivers::{dma, pci, purple_detect, serial};
use crate::mm::vmm;
use crate::sync::Spinlock;
use core::sync::atomic::{fence, Ordering};

// ---- PCI identity ----
const VIRTIO_VENDOR: u16 = 0x1AF4;
const VIRTIO_SND_DEVICE: u16 = 0x1059;

// ---- Virtio-Sound protocol (Virtio 1.2, 5.14) ----
/// Queue indexes defined by the sound device.
const CONTROL_QUEUE: u16 = 0;
const EVENT_QUEUE: u16 = 1;
const TX_QUEUE: u16 = 2;

/// Device configuration space: `streams` follows `jacks`.
const VIRTIO_SND_CONFIG_STREAMS: u64 = 4;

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
/// on the TSC instead of the PIT tick counter (~1 s at a few GHz).
const SUBMIT_TIMEOUT_CYCLES: u64 = 2_000_000_000;

const DEFAULT_VOLUME: u8 = 255;

#[inline]
fn timestamp() -> u64 {
    // SAFETY: RDTSC is available on every x86_64 CPU this kernel targets.
    unsafe { core::arch::x86_64::_rdtsc() }
}

// ---- Raw memory helpers ----
// All addresses passed here come from our own DMA allocations or mapped BARs
// and are bounds-checked by the callers.

fn read_u16(address: u64) -> u16 {
    // SAFETY: address points at 2 readable bytes of DMA memory or MMIO.
    unsafe { core::ptr::read_volatile(address as *const u16) }
}

fn read_u32(address: u64) -> u32 {
    // SAFETY: address points at 4 readable bytes of DMA memory or MMIO.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn write_u16(address: u64, value: u16) {
    // SAFETY: address points at 2 writable bytes of DMA memory or MMIO.
    unsafe { core::ptr::write_volatile(address as *mut u16, value) }
}

fn write_u32(address: u64, value: u32) {
    // SAFETY: address points at 4 writable bytes of DMA memory or MMIO.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

fn write_u64(address: u64, value: u64) {
    // SAFETY: address points at 8 writable bytes of DMA memory or MMIO.
    unsafe { core::ptr::write_volatile(address as *mut u64, value) }
}

fn read_le32(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let slice = bytes.get(offset..end)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_le64(bytes: &[u8], offset: usize) -> Option<u64> {
    let end = offset.checked_add(8)?;
    let slice = bytes.get(offset..end)?;
    Some(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn write_le32(bytes: &mut [u8], offset: usize, value: u32) {
    let end = match offset.checked_add(4) {
        Some(end) => end,
        None => return,
    };
    if let Some(slice) = bytes.get_mut(offset..end) {
        slice.copy_from_slice(&value.to_le_bytes());
    }
}

// ---- MMIO access ----
// Every access is resolved against the PCI capability that describes it, so
// a write can never land outside the range mapped with `map_mmio_range`.

fn mmio_address(bars: &[u64; 6], cap: &VirtioPciCap, offset: u64, width: u64) -> Option<u64> {
    let base = *bars.get(cap.bar as usize)?;
    if base == 0 {
        return None;
    }
    let end = offset.checked_add(width)?;
    if end > u64::from(cap.length) {
        return None;
    }
    base.checked_add(u64::from(cap.offset))?.checked_add(offset)
}

fn mmio_read8(bars: &[u64; 6], cap: &VirtioPciCap, offset: u64) -> Option<u8> {
    let address = mmio_address(bars, cap, offset, 1)?;
    // SAFETY: mmio_address only returns addresses inside a mapped BAR range.
    Some(unsafe { core::ptr::read_volatile(address as *const u8) })
}

fn mmio_read16(bars: &[u64; 6], cap: &VirtioPciCap, offset: u64) -> Option<u16> {
    let address = mmio_address(bars, cap, offset, 2)?;
    // SAFETY: see mmio_read8; the width is part of the bounds check.
    Some(unsafe { core::ptr::read_volatile(address as *const u16) })
}

fn mmio_read32(bars: &[u64; 6], cap: &VirtioPciCap, offset: u64) -> Option<u32> {
    let address = mmio_address(bars, cap, offset, 4)?;
    // SAFETY: see mmio_read8; the width is part of the bounds check.
    Some(unsafe { core::ptr::read_volatile(address as *const u32) })
}

fn mmio_write8(bars: &[u64; 6], cap: &VirtioPciCap, offset: u64, value: u8) -> bool {
    match mmio_address(bars, cap, offset, 1) {
        // SAFETY: mmio_address only returns addresses inside a mapped BAR.
        Some(address) => unsafe {
            core::ptr::write_volatile(address as *mut u8, value);
            true
        },
        None => false,
    }
}

fn mmio_write16(bars: &[u64; 6], cap: &VirtioPciCap, offset: u64, value: u16) -> bool {
    match mmio_address(bars, cap, offset, 2) {
        // SAFETY: see mmio_write8; the width is part of the bounds check.
        Some(address) => unsafe {
            core::ptr::write_volatile(address as *mut u16, value);
            true
        },
        None => false,
    }
}

fn mmio_write32(bars: &[u64; 6], cap: &VirtioPciCap, offset: u64, value: u32) -> bool {
    match mmio_address(bars, cap, offset, 4) {
        // SAFETY: see mmio_write8; the width is part of the bounds check.
        Some(address) => unsafe {
            core::ptr::write_volatile(address as *mut u32, value);
            true
        },
        None => false,
    }
}

// ---- Modern virtio-pci transport ----

/// The mapped BARs plus the capabilities that place each virtio region.
struct Transport {
    bars: [u64; 6],
    common: VirtioPciCap,
    notify: VirtioPciCap,
    isr: Option<VirtioPciCap>,
    device: Option<VirtioPciCap>,
    notify_multiplier: u32,
}

impl Transport {
    fn new(bars: [u64; 6], layout: VirtioPciLayout) -> Result<Self, &'static str> {
        let common = layout.common.ok_or("missing common capability")?;
        let notify = layout.notify.ok_or("missing notify capability")?;
        let device = layout.device.ok_or("missing device capability")?;
        if common.length < 0x38 {
            return Err("common configuration capability too small");
        }
        if notify.length < 2 {
            return Err("notification capability too small");
        }
        if device.length < 8 {
            return Err("device configuration capability too small");
        }
        Ok(Self {
            bars,
            common,
            notify,
            isr: layout.isr,
            device: Some(device),
            notify_multiplier: layout.notify_off_multiplier,
        })
    }

    fn read8_common(&self, offset: u64) -> Option<u8> {
        mmio_read8(&self.bars, &self.common, offset)
    }

    fn read16_common(&self, offset: u64) -> Option<u16> {
        mmio_read16(&self.bars, &self.common, offset)
    }

    fn read32_common(&self, offset: u64) -> Option<u32> {
        mmio_read32(&self.bars, &self.common, offset)
    }

    fn write8_common(&self, offset: u64, value: u8) -> bool {
        mmio_write8(&self.bars, &self.common, offset, value)
    }

    fn write16_common(&self, offset: u64, value: u16) -> bool {
        mmio_write16(&self.bars, &self.common, offset, value)
    }

    fn write32_common(&self, offset: u64, value: u32) -> bool {
        mmio_write32(&self.bars, &self.common, offset, value)
    }

    /// 64-bit common fields are two 32-bit little-endian accesses (4.1.4.3).
    fn write64_common(&self, offset: u64, value: u64) -> bool {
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
        let offset = match (notify_offset as u64).checked_mul(self.notify_multiplier as u64) {
            Some(offset) => offset,
            None => return false,
        };
        mmio_write16(&self.bars, &self.notify, offset, queue_index)
    }

    /// Reading the ISR acknowledges the device interrupt; without an IRQ
    /// handler this keeps a polled device from leaving INTx asserted.
    fn acknowledge_interrupt(&self) {
        if let Some(isr) = self.isr {
            let _ = mmio_read8(&self.bars, &isr, 0);
        }
    }

    fn read_device_config32(&self, offset: u64) -> Option<u32> {
        let device = self.device?;
        mmio_read32(&self.bars, &device, offset)
    }

    fn common_bar_address(&self) -> u64 {
        self.bars
            .get(self.common.bar as usize)
            .copied()
            .unwrap_or(0)
    }
}

// ---- Split virtqueues ----

#[derive(Copy, Clone)]
struct DmaPage {
    cpu: u64,
    dma: u64,
}

impl DmaPage {
    const fn empty() -> Self {
        Self { cpu: 0, dma: 0 }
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

fn write_desc(base: u64, index: u16, address: u64, length: u32, flags: u16, next: u16) {
    let entry = base + u64::from(index) * 16;
    write_u64(entry, address);
    write_u32(entry + 8, length);
    write_u16(entry + 12, flags);
    write_u16(entry + 14, next);
}

fn queue_add_avail(queue: &mut Queue, head: u16) {
    if !queue.enabled || queue.size == 0 {
        return;
    }
    let slot = u64::from(queue.avail_index % queue.size);
    write_u16(queue.avail.cpu + 4 + slot * 2, head);
    queue.avail_index = queue.avail_index.wrapping_add(1);
    // Publish the descriptor writes before the device can observe the index.
    fence(Ordering::SeqCst);
    write_u16(queue.avail.cpu + 2, queue.avail_index);
}

fn queue_pop_used(queue: &mut Queue) -> Option<(u32, u32)> {
    if !queue.enabled || queue.size == 0 {
        return None;
    }
    let used_index = read_u16(queue.used.cpu + 2);
    if used_index == queue.used_seen {
        return None;
    }
    // The device wrote the entry before publishing the index; order our
    // reads after observing it.
    fence(Ordering::SeqCst);
    let slot = u64::from(queue.used_seen % queue.size);
    let id = read_u32(queue.used.cpu + 4 + slot * 8);
    let length = read_u32(queue.used.cpu + 8 + slot * 8);
    queue.used_seen = queue.used_seen.wrapping_add(1);
    Some((id, length))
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
    // SAFETY: the kernel DMA helper returns a zeroed, page-aligned,
    // kernel-owned coherent allocation.
    let (pointer, dma_address) =
        unsafe { dma::alloc_coherent(bytes) }.ok_or("DMA allocation failed")?;
    Ok(DmaPage {
        cpu: pointer as u64,
        dma: dma_address,
    })
}

fn free_dma(page: DmaPage, bytes: usize) {
    if page.cpu != 0 {
        // SAFETY: page was returned by alloc_dma and is freed once, after the
        // device was reset and no longer references it.
        unsafe { dma::free_coherent(page.cpu as *mut u8, bytes) };
    }
}

// ---- Driver state ----

struct SndDevice {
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
}

static SND: Spinlock<Option<SndDevice>> = Spinlock::new(None);

impl SndDevice {
    fn new(transport: Transport) -> Self {
        Self {
            transport,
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
        }
    }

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
        if !self.transport.write_status(VIRTIO_PCI_STATUS_ACKNOWLEDGE) {
            return Err("device status write failed");
        }
        if !self
            .transport
            .write_status(VIRTIO_PCI_STATUS_ACKNOWLEDGE | VIRTIO_PCI_STATUS_DRIVER)
        {
            return Err("device status write failed");
        }

        let features = match self.transport.device_features() {
            Some(features) => features,
            None => return Err("device feature read failed"),
        };
        if features & (1u64 << VIRTIO_F_VERSION_1) == 0 {
            return Err("device is not Virtio 1.0 (VIRTIO_F_VERSION_1 missing)");
        }
        // Accept only the transport version bit: the sound-specific feature
        // (control elements) is optional and not implemented here.
        let negotiated = 1u64 << VIRTIO_F_VERSION_1;
        if !self.transport.set_driver_features(negotiated) {
            return Err("driver feature write failed");
        }
        if !self.transport.write_status(
            VIRTIO_PCI_STATUS_ACKNOWLEDGE
                | VIRTIO_PCI_STATUS_DRIVER
                | VIRTIO_PCI_STATUS_FEATURES_OK,
        ) {
            return Err("device status write failed");
        }
        match self.transport.status() {
            Some(status) if status & VIRTIO_PCI_STATUS_FEATURES_OK != 0 => {}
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
            VIRTIO_PCI_STATUS_ACKNOWLEDGE
                | VIRTIO_PCI_STATUS_DRIVER
                | VIRTIO_PCI_STATUS_FEATURES_OK
                | VIRTIO_PCI_STATUS_DRIVER_OK,
        ) {
            return Err("driver ok write failed");
        }
        match self.transport.status() {
            Some(status)
                if status & (VIRTIO_PCI_STATUS_FAILED | VIRTIO_PCI_STATUS_NEEDS_RESET) == 0
                    && status & VIRTIO_PCI_STATUS_DRIVER_OK != 0 => {}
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
        // SAFETY: both buffers are kernel-owned DMA pages large enough for
        // the bounds checked above.
        unsafe {
            core::ptr::copy_nonoverlapping(
                request.as_ptr(),
                self.ctrl_request.cpu as *mut u8,
                request.len(),
            );
            core::ptr::write_bytes(self.ctrl_response.cpu as *mut u8, 0, response.len());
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
                // SAFETY: the response buffer is a kernel-owned DMA page of
                // CTRL_RESP_BYTES and copied is bounded by response.len().
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        self.ctrl_response.cpu as *const u8,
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
        if !self.control_request(&request, &mut response[..response_len]) {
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
                serial::println("Audio: virtio-snd PCM START rejected, playback disabled");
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
            let data_cpu = self.tx_data.cpu + chain as u64 * TX_STRIDE as u64;
            let data_dma = self.tx_data.dma + chain as u64 * TX_STRIDE as u64;
            write_u32(data_cpu, self.stream_id);
            copy_with_gain(data_cpu + 4, &data[copied..copied + chunk], self.volume);
            self.tx_len[chain] = chunk as u32;
            self.tx_in_use[chain] = true;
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
                self.tx_status.dma + chain as u64 * 8,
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
            if !self.tx_in_use[index] {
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
            if id as usize % 2 != 0 || chain >= self.tx_chains || !self.tx_in_use[chain] {
                self.log_tx_error();
                continue;
            }
            let status = read_u32(self.tx_status.cpu + chain as u64 * 8);
            if status != VIRTIO_SND_S_OK {
                self.log_tx_error();
            }
            self.played = self.played.wrapping_add(self.tx_len[chain]);
            self.tx_len[chain] = 0;
            self.tx_in_use[chain] = false;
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
            8,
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
                let code = read_u32(self.event_buffer.cpu);
                let data = read_u32(self.event_buffer.cpu + 4);
                self.log_event(code, data);
            }
            self.post_event();
        }
    }

    fn log_event(&mut self, code: u32, data: u32) {
        if self.event_codes[..self.event_code_count].contains(&code) {
            return;
        }
        if self.event_code_count >= self.event_codes.len() {
            return;
        }
        self.event_codes[self.event_code_count] = code;
        self.event_code_count += 1;
        serial::print("Audio: virtio-snd event ");
        serial::print_hex(u64::from(code));
        serial::print(" data ");
        serial::print_u64(u64::from(data));
        serial::println("");
    }

    fn log_tx_error(&mut self) {
        if !self.tx_error_logged {
            self.tx_error_logged = true;
            serial::println("Audio: virtio-snd TX I/O error (status or used id invalid)");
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

impl Drop for SndDevice {
    fn drop(&mut self) {
        // Quiesce the device before returning queue memory to the allocator:
        // a device that still owns a queue could DMA into freed pages.
        let _ = self.transport.reset(RESET_POLLS);
        self.release_dma();
    }
}

fn release_queue(queue: &mut Queue) {
    free_dma(queue.desc, QUEUE_PAGE_BYTES);
    free_dma(queue.avail, QUEUE_PAGE_BYTES);
    free_dma(queue.used, QUEUE_PAGE_BYTES);
    *queue = Queue::new();
}

/// Interleaved 16-bit stereo PCM scaled by `volume` (255 = passthrough).
fn copy_with_gain(destination: u64, source: &[u8], volume: u8) {
    let out = destination as *mut u8;
    if volume >= 255 {
        // SAFETY: the TX data buffer is PCM_CHUNK bytes past the 4-byte
        // header and source.len() is bounded by PCM_CHUNK by the caller.
        unsafe { core::ptr::copy_nonoverlapping(source.as_ptr(), out, source.len()) };
        return;
    }
    let gain = i32::from(volume);
    let pairs = source.len() / 2;
    for index in 0..pairs {
        let sample = i16::from_le_bytes([source[index * 2], source[index * 2 + 1]]) as i32;
        let bytes = (((sample * gain) / 255) as i16).to_le_bytes();
        // SAFETY: index < pairs <= source.len() / 2 and the destination is
        // at least source.len() bytes.
        unsafe {
            core::ptr::write(out.add(index * 2), bytes[0]);
            core::ptr::write(out.add(index * 2 + 1), bytes[1]);
        }
    }
    if source.len() % 2 != 0 {
        // SAFETY: the final odd byte is within the destination buffer.
        unsafe { core::ptr::write(out.add(source.len() - 1), source[source.len() - 1]) };
    }
}

// ---- PCI discovery ----

fn find_controller() -> Option<pci::PciDevice> {
    let mut found: Option<pci::PciDevice> = None;
    pci::for_each_device(|device| {
        if found.is_some() {
            return;
        }
        if device.vendor_id == VIRTIO_VENDOR && device.device_id == VIRTIO_SND_DEVICE {
            found = Some(*device);
        }
    });
    found
}

fn read_pci_config(device: &pci::PciDevice) -> [u8; 256] {
    let mut config = [0u8; 256];
    let mut offset = 0usize;
    while offset < config.len() {
        let value = pci::read_config_u32(device.bus, device.slot, device.func, offset as u8);
        config[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        offset += 4;
    }
    config
}

fn raw_bar(device: &pci::PciDevice, index: usize) -> u32 {
    match index {
        0 => device.bar0,
        1 => device.bar1,
        2 => device.bar2,
        3 => device.bar3,
        4 => device.bar4,
        5 => device.bar5,
        _ => u32::MAX,
    }
}

/// Clear bus-master enable after a failed bring-up (only the command word is
/// written, so error status bits are left untouched).
fn disable_bus_mastering(device: &pci::PciDevice) {
    let command = pci::read_config_u32(device.bus, device.slot, device.func, 0x04) as u16;
    pci::write_config_u32(
        device.bus,
        device.slot,
        device.func,
        0x04,
        u32::from(command & !0x0004),
    );
}

/// Map every BAR referenced by a virtio capability as cache-disabled MMIO.
fn map_bars(device: &pci::PciDevice, layout: &VirtioPciLayout) -> Result<[u64; 6], &'static str> {
    let mut bars = [0u64; 6];
    for capability in [layout.common, layout.notify, layout.isr, layout.device]
        .into_iter()
        .flatten()
    {
        let index = capability.bar as usize;
        if index >= 6 {
            return Err("virtio capability references an invalid BAR");
        }
        if raw_bar(device, index) & 1 != 0 {
            return Err("virtio capability is in an I/O BAR");
        }
        let base = device.bar_addr_64(index);
        if base == 0 || capability.length == 0 {
            return Err("virtio MMIO BAR is unavailable");
        }
        let start = base
            .checked_add(u64::from(capability.offset))
            .ok_or("virtio MMIO offset overflow")?;
        vmm::map_mmio_range(start, capability.length as usize)?;
        bars[index] = base;
    }
    Ok(bars)
}

fn bring_up(device: &pci::PciDevice) -> Result<SndDevice, &'static str> {
    pci::enable_bus_mastering(device.bus, device.slot, device.func);
    let config = read_pci_config(device);
    let layout = parse_pci_capabilities(&config);
    if !layout.complete() {
        return Err("modern virtio PCI capabilities incomplete");
    }
    let bars = map_bars(device, &layout)?;
    let transport = Transport::new(bars, layout)?;
    let mut sound = SndDevice::new(transport);
    sound.allocate()?;
    sound.initialize()?;
    Ok(sound)
}

// ---- Backend entry points ----

fn snd_probe() -> bool {
    let mut state = SND.lock();
    if state.is_some() {
        return true;
    }
    let device = match find_controller() {
        Some(device) => device,
        None => return false,
    };
    match bring_up(&device) {
        Ok(sound) => {
            let stream_id = sound.stream_id;
            let address = sound.transport.common_bar_address();
            let irq = device.irq_line;
            *state = Some(sound);
            let _ = purple_detect::register(
                purple_detect::DeviceCategory::Audio,
                "Virtio Sound",
                "Virtio",
                "virtio-snd",
                "PCI",
                address,
                irq,
                purple_detect::DeviceState::Active,
            );
            serial::print("Audio: virtio-snd initialized (48 kHz 16-bit stereo, stream ");
            serial::print_u64(u64::from(stream_id));
            serial::println(")");
            true
        }
        Err(reason) => {
            disable_bus_mastering(&device);
            serial::print("Audio: virtio-snd unavailable: ");
            serial::println(reason);
            false
        }
    }
}

fn snd_submit_pcm(data: &[u8]) -> usize {
    if data.is_empty() {
        return 0;
    }
    let mut state = SND.lock();
    match state.as_mut() {
        Some(device) => device.submit(data),
        None => 0,
    }
}

fn snd_start() {
    let mut state = SND.lock();
    if let Some(device) = state.as_mut() {
        device.start();
    }
}

fn snd_stop() {
    let mut state = SND.lock();
    if let Some(device) = state.as_mut() {
        device.stop();
    }
}

fn snd_set_volume(volume: u8) {
    let mut state = SND.lock();
    if let Some(device) = state.as_mut() {
        device.volume = volume;
    }
}

fn snd_get_volume() -> u8 {
    match SND.lock().as_ref() {
        Some(device) => device.volume,
        None => DEFAULT_VOLUME,
    }
}

fn snd_available() -> bool {
    match SND.lock().as_ref() {
        Some(device) => device.ready,
        None => false,
    }
}

fn snd_streaming() -> bool {
    match SND.lock().as_ref() {
        Some(device) => device.started,
        None => false,
    }
}

fn snd_position() -> u32 {
    let mut state = SND.lock();
    match state.as_mut() {
        Some(device) => {
            device.poll_events();
            device.reclaim();
            device.played
        }
        None => 0,
    }
}

/// Backend descriptor consumed by the audio facade in `audio.rs`.
pub static BACKEND: AudioBackend = AudioBackend {
    name: "virtio-snd",
    probe: snd_probe,
    submit_pcm: snd_submit_pcm,
    start: snd_start,
    stop: snd_stop,
    set_volume: snd_set_volume,
    get_volume: snd_get_volume,
    is_available: snd_available,
    is_streaming: snd_streaming,
    position: snd_position,
};
