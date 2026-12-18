//! Native Virtio-RNG entropy driver.
//!
//! Implements the Virtio 1.2 entropy device (PCI `1AF4:1044` modern,
//! `1AF4:1005` transitional id) on the modern virtio-pci transport: the
//! common, notification and optional ISR capabilities are parsed from PCI
//! config space, the single request queue is set up as a split virtqueue, and
//! every request posts one device-writable buffer the device fills with
//! entropy.
//!
//! Protocol reference: Virtio 1.2, section 5.4 ("Entropy Device"); device
//! behaviour was checked against QEMU's `hw/virtio/virtio-rng.c`.  The spec
//! forbids device-readable buffers on the request queue, so a request is a
//! single writable descriptor.
//!
//! Every wait is bounded and every MMIO access is resolved against a mapped
//! PCI capability, so a failed or misbehaving device can neither hang the
//! kernel nor make the driver touch unmapped memory.

use ::aegis3d::virtio_gpu::{
    parse_pci_capabilities, VirtioPciCap, VirtioPciLayout, COMMON_DEVICE_FEATURE,
    COMMON_DEVICE_FEATURE_SELECT, COMMON_DEVICE_STATUS, COMMON_DRIVER_FEATURE,
    COMMON_DRIVER_FEATURE_SELECT, COMMON_NUM_QUEUES, COMMON_QUEUE_DESC, COMMON_QUEUE_DEVICE,
    COMMON_QUEUE_DRIVER, COMMON_QUEUE_ENABLE, COMMON_QUEUE_NOTIFY_OFF, COMMON_QUEUE_SELECT,
    COMMON_QUEUE_SIZE, DESC_F_WRITE, VIRTIO_F_VERSION_1, VIRTIO_PCI_STATUS_ACKNOWLEDGE,
    VIRTIO_PCI_STATUS_DRIVER, VIRTIO_PCI_STATUS_DRIVER_OK, VIRTIO_PCI_STATUS_FAILED,
    VIRTIO_PCI_STATUS_FEATURES_OK, VIRTIO_PCI_STATUS_NEEDS_RESET,
};

use crate::drivers::{dma, pci, purple_detect, serial};
use crate::mm::vmm;
use crate::sync::Spinlock;
use core::sync::atomic::{fence, Ordering};

// ---- PCI identity ----
const VIRTIO_VENDOR: u16 = 0x1AF4;
/// Modern virtio-rng device id (`0x1040 + 4`).
const VIRTIO_RNG_MODERN_DEVICE: u16 = 0x1044;
/// Transitional/legacy virtio-rng device id.
const VIRTIO_RNG_LEGACY_DEVICE: u16 = 0x1005;

// ---- Entropy device (Virtio 1.2, 5.4) ----
/// The entropy device has exactly one virtqueue: the request queue.
const REQUEST_QUEUE: u16 = 0;

// ---- Driver resources ----
/// QEMU exposes 8 descriptors; use the device maximum if it is smaller.
const QUEUE_SIZE: u16 = 8;
const QUEUE_PAGE_BYTES: usize = 4096;
/// One entropy request buffer; longer fills are split into submissions.
const REQUEST_BUFFER_BYTES: usize = 4096;
const RESET_POLLS: u32 = 100_000;
/// Bring-up and requests poll with interrupts disabled, so time out on the
/// TSC instead of the PIT tick counter (~1 s at a few GHz).
const SUBMIT_TIMEOUT_CYCLES: u64 = 2_000_000_000;
/// The device MUST return at least one byte; consecutive empty completions
/// mean it is not behaving, so give up instead of spinning forever.
const MAX_EMPTY_COMPLETIONS: u32 = 8;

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
///
/// The entropy device has no device-specific configuration space, so the
/// device capability is optional (the spec only requires it when the device
/// has configuration fields).
struct Transport {
    bars: [u64; 6],
    common: VirtioPciCap,
    notify: VirtioPciCap,
    isr: Option<VirtioPciCap>,
    notify_multiplier: u32,
}

impl Transport {
    fn new(bars: [u64; 6], layout: VirtioPciLayout) -> Result<Self, &'static str> {
        let common = layout.common.ok_or("missing common capability")?;
        let notify = layout.notify.ok_or("missing notify capability")?;
        if common.length < 0x38 {
            return Err("common configuration capability too small");
        }
        if notify.length < 2 {
            return Err("notification capability too small");
        }
        Ok(Self {
            bars,
            common,
            notify,
            isr: layout.isr,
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
    // Publish the descriptor and ring writes before the device sees the index.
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

struct RngDevice {
    transport: Transport,
    queue: Queue,
    buffer: DmaPage,
    ready: bool,
    /// Set when the device misbehaved (timeout, bad used id).  Descriptors it
    /// may still own are never reused afterwards.
    failed: bool,
}

/// The single piece of driver state; all access is serialized by this lock.
static RNG: Spinlock<Option<RngDevice>> = Spinlock::new(None);

impl RngDevice {
    fn new(transport: Transport) -> Self {
        Self {
            transport,
            queue: Queue::new(),
            buffer: DmaPage::empty(),
            ready: false,
            failed: false,
        }
    }

    fn allocate(&mut self) -> Result<(), &'static str> {
        self.queue.desc = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.queue.avail = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.queue.used = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.buffer = alloc_dma(REQUEST_BUFFER_BYTES)?;
        Ok(())
    }

    /// Status handshake, feature negotiation and request-queue setup.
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

        let features = self
            .transport
            .device_features()
            .ok_or("device feature read failed")?;
        if features & (1u64 << VIRTIO_F_VERSION_1) == 0 {
            return Err("device is not Virtio 1.0 (VIRTIO_F_VERSION_1 missing)");
        }
        // The entropy device defines no device-specific feature bits; accept
        // only the transport version bit.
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
            Some(status)
                if status & VIRTIO_PCI_STATUS_FEATURES_OK != 0
                    && status & VIRTIO_PCI_STATUS_FAILED == 0 => {}
            _ => return Err("device rejected feature negotiation"),
        }

        let queues = self
            .transport
            .read16_common(COMMON_NUM_QUEUES)
            .ok_or("queue count read failed")?;
        if queues < 1 {
            return Err("device exposes no virtqueue");
        }
        configure_queue(&self.transport, &mut self.queue, REQUEST_QUEUE)?;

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
        self.ready = true;
        Ok(())
    }

    /// Fill `out` completely, splitting it across bounded requests.
    fn fill(&mut self, out: &mut [u8]) -> bool {
        if self.failed || !self.ready {
            return false;
        }
        if out.is_empty() {
            return true;
        }
        let mut offset = 0usize;
        let mut empty = 0u32;
        while offset < out.len() {
            let chunk = (out.len() - offset).min(REQUEST_BUFFER_BYTES);
            let received = match self.request(chunk) {
                Some(received) => received,
                None => {
                    self.failed = true;
                    self.ready = false;
                    return false;
                }
            };
            if received == 0 {
                empty += 1;
                if empty >= MAX_EMPTY_COMPLETIONS {
                    self.failed = true;
                    self.ready = false;
                    return false;
                }
                continue;
            }
            empty = 0;
            let received = received.min(chunk);
            // SAFETY: the request buffer is a kernel-owned DMA allocation of
            // REQUEST_BUFFER_BYTES and received <= chunk <= remaining space.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    self.buffer.cpu as *const u8,
                    out.as_mut_ptr().add(offset),
                    received,
                );
            }
            offset += received;
        }
        true
    }

    /// One request: a single device-writable descriptor, then a bounded wait
    /// for its used entry.  Returns the number of bytes the device wrote.
    fn request(&mut self, length: usize) -> Option<usize> {
        if length == 0
            || length > REQUEST_BUFFER_BYTES
            || self.buffer.dma == 0
            || !self.queue.enabled
            || self.queue.size == 0
        {
            return None;
        }
        write_desc(
            self.queue.desc.cpu,
            0,
            self.buffer.dma,
            length as u32,
            DESC_F_WRITE,
            0,
        );
        queue_add_avail(&mut self.queue, 0);
        let notify_offset = self.queue.notify_offset;
        if !self.transport.notify(REQUEST_QUEUE, notify_offset) {
            return None;
        }

        let started = timestamp();
        loop {
            if let Some((id, used_length)) = queue_pop_used(&mut self.queue) {
                self.transport.acknowledge_interrupt();
                if id != 0 {
                    return None;
                }
                return Some((used_length as usize).min(length));
            }
            if timestamp().wrapping_sub(started) > SUBMIT_TIMEOUT_CYCLES {
                return None;
            }
            core::hint::spin_loop();
        }
    }
}

impl Drop for RngDevice {
    fn drop(&mut self) {
        // Quiesce the device before returning queue memory to the allocator:
        // a device that still owns a queue could DMA into freed pages.
        let _ = self.transport.reset(RESET_POLLS);
        free_dma(self.queue.desc, QUEUE_PAGE_BYTES);
        free_dma(self.queue.avail, QUEUE_PAGE_BYTES);
        free_dma(self.queue.used, QUEUE_PAGE_BYTES);
        free_dma(self.buffer, REQUEST_BUFFER_BYTES);
        self.queue = Queue::new();
        self.buffer = DmaPage::empty();
    }
}

// ---- PCI discovery ----

fn find_controller() -> Option<pci::PciDevice> {
    let mut modern: Option<pci::PciDevice> = None;
    let mut legacy: Option<pci::PciDevice> = None;
    pci::for_each_device(|device| {
        if device.vendor_id != VIRTIO_VENDOR {
            return;
        }
        match device.device_id {
            VIRTIO_RNG_MODERN_DEVICE => {
                if modern.is_none() {
                    modern = Some(*device);
                }
            }
            VIRTIO_RNG_LEGACY_DEVICE => {
                if legacy.is_none() {
                    legacy = Some(*device);
                }
            }
            _ => {}
        }
    });
    // A transitional device keeps the legacy id but may still expose the
    // modern capability set; bring_up rejects it if it is legacy-only.
    modern.or(legacy)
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

fn bring_up(device: &pci::PciDevice) -> Result<RngDevice, &'static str> {
    pci::enable_bus_mastering(device.bus, device.slot, device.func);
    let config = read_pci_config(device);
    let layout = parse_pci_capabilities(&config);
    if layout.common.is_none() || layout.notify.is_none() {
        return Err("modern virtio PCI capabilities missing (legacy-only transport)");
    }
    let bars = map_bars(device, &layout)?;
    let transport = Transport::new(bars, layout)?;
    let mut rng = RngDevice::new(transport);
    rng.allocate()?;
    rng.initialize()?;
    Ok(rng)
}

// ---- Public API ----

/// Probe and initialize the Virtio-RNG device.  Idempotent; returns whether a
/// usable entropy device is ready.
pub fn init() -> bool {
    let mut state = RNG.lock();
    if state.as_ref().is_some_and(|device| device.ready) {
        return true;
    }
    let Some(device) = find_controller() else {
        return false;
    };
    match bring_up(&device) {
        Ok(rng) => {
            let address = rng.transport.common_bar_address();
            let irq = device.irq_line;
            *state = Some(rng);
            let _ = purple_detect::register(
                purple_detect::DeviceCategory::Unknown,
                "Virtio RNG",
                "Virtio",
                "virtio-rng",
                "PCI",
                address,
                irq,
                purple_detect::DeviceState::Active,
            );
            serial::println("Virtio-RNG: entropy device online (requestq ready)");
            true
        }
        Err(reason) => {
            disable_bus_mastering(&device);
            serial::print("Virtio-RNG: unavailable: ");
            serial::println(reason);
            false
        }
    }
}

/// Fill `buf` with entropy from the Virtio-RNG device.  Returns `false` when
/// no device is ready or it failed; `buf` must then not be used.
pub fn fill_random(buf: &mut [u8]) -> bool {
    if buf.is_empty() {
        return true;
    }
    match RNG.lock().as_mut() {
        Some(device) => device.fill(buf),
        None => false,
    }
}

/// Whether a Virtio-RNG device is initialized and usable.
pub fn is_ready() -> bool {
    RNG.lock().as_ref().is_some_and(|device| device.ready)
}

/// Whether hardware entropy from Virtio-RNG is available (alias of
/// [`is_ready`] for callers that ask about the hardware source).
pub fn hw_rng_available() -> bool {
    is_ready()
}

/// Pull 32 bytes of hardware entropy and return them for seeding.
///
/// `crate::crypto` keeps no mixable RNG state and exposes no public API to
/// absorb external entropy (its `fill_random`/`fill_random_crypto` only read
/// the CPU RNG), so the bytes are returned to the caller rather than mixed
/// here.  Callers that maintain their own CSPRNG state should absorb them.
pub fn seed_kernel_rng() -> Option<[u8; 32]> {
    let mut seed = [0u8; 32];
    if fill_random(&mut seed) {
        Some(seed)
    } else {
        None
    }
}
