//! Native Virtio-Serial / Virtio-Console driver.
//!
//! Implements the Virtio console device (device id 3, Virtio specification
//! section 5.3) on the modern virtio-pci transport.  The control queues carry
//! port discovery messages (`VIRTIO_CONSOLE_DEVICE_READY`,
//! `VIRTIO_CONSOLE_PORT_ADD`, `VIRTIO_CONSOLE_PORT_READY`,
//! `VIRTIO_CONSOLE_CONSOLE_PORT`, `VIRTIO_CONSOLE_PORT_OPEN`), while port 0
//! uses `receiveq(port0)` / `transmitq(port0)` for data.
//!
//! Queue order is the one defined by Virtio 5.3.2 and implemented by QEMU's
//! `hw/char/virtio-serial-bus.c`:
//!
//! | index | queue |
//! |-------|-------|
//! | 0 | receiveq(port0) |
//! | 1 | transmitq(port0) |
//! | 2 | control receiveq |
//! | 3 | control transmitq |
//! | 4/5 | receiveq/transmitq(port1) ... |
//!
//! Only port 0 is brought up; additional ports announced by the device are
//! declined with a `VIRTIO_CONSOLE_PORT_READY` value of 0.  The device is
//! driven polled (no MSI-X/INTx handler is installed), so every wait is
//! bounded by the TSC.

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

const VIRTIO_VENDOR: u16 = 0x1af4;

/// Console PCI device IDs, probed in order.
///
/// Virtio 4.1.2 assigns modern PCI IDs as `0x1040 + device_id`; the console
/// device id is 3, so `0x1043` is the modern ID and `0x1003` is the
/// transitional one.  `0x1053` is documented by Linux/QEMU as virtio-vsock
/// ("Virtio 1.0 socket"), but some platform notes label it virtio-serial, so
/// it is kept as a last-resort match.
const CONSOLE_DEVICE_IDS: [u16; 2] = [0x1043, 0x1003];

// ---- Virtio console protocol (Virtio 5.3) ----

/// `VIRTIO_CONSOLE_F_SIZE` (bit 0) and `VIRTIO_CONSOLE_F_EMERG_WRITE` (bit 2)
/// are not negotiated: the console size is not needed and emergency write
/// bypasses the queues this driver is built around.
const VIRTIO_CONSOLE_F_MULTIPORT: u32 = 1;

const PORT0_RX_QUEUE: u16 = 0;
const PORT0_TX_QUEUE: u16 = 1;
const CONTROL_RX_QUEUE: u16 = 2;
const CONTROL_TX_QUEUE: u16 = 3;

const VIRTIO_CONSOLE_DEVICE_READY: u16 = 0;
const VIRTIO_CONSOLE_DEVICE_ADD: u16 = 1;
const VIRTIO_CONSOLE_DEVICE_REMOVE: u16 = 2;
const VIRTIO_CONSOLE_PORT_READY: u16 = 3;
const VIRTIO_CONSOLE_CONSOLE_PORT: u16 = 4;
const VIRTIO_CONSOLE_RESIZE: u16 = 5;
const VIRTIO_CONSOLE_PORT_OPEN: u16 = 6;
const VIRTIO_CONSOLE_PORT_NAME: u16 = 7;

/// Port handled by the data queues; the console port is always port 0.
const CONSOLE_PORT_ID: u32 = 0;

/// `struct virtio_console_control` is `{ le32 id; le16 event; le16 value; }`.
const CONTROL_MESSAGE_BYTES: usize = 8;

/// Device configuration layout of `struct virtio_console_config`.
const CONFIG_MAX_NR_PORTS: u64 = 4;

// ---- Driver resources ----

const QUEUE_BYTES: usize = 4096;
const DATA_QUEUE_SIZE: u16 = 16;
const CONTROL_QUEUE_SIZE: u16 = 8;
const RX_SLOT_BYTES: usize = 4096;
const TX_SLOT_BYTES: usize = 4096;
/// Control receive messages can carry a port name after the 8-byte header, so
/// keep several buffers posted and make each one larger than the header.
/// Eight slots (the control queue size) cover a device announcing every port
/// at once; 8 * 256 bytes still fits one DMA page.
const CONTROL_RX_SLOTS: usize = 8;
const CONTROL_SLOT_BYTES: usize = 256;
const CONTROL_RX_BUFFER_BYTES: usize = CONTROL_RX_SLOTS * CONTROL_SLOT_BYTES;
const CONTROL_TX_BYTES: usize = 64;

const RESET_POLLS: u32 = 100_000;
/// Every wait runs with interrupts disabled, so time out on the TSC instead
/// of the PIT tick counter (~1 s at a few GHz).
const SUBMIT_TIMEOUT_CYCLES: u64 = 2_000_000_000;
/// Port discovery is best effort: after this bound the driver keeps going
/// with port 0 if it was announced.
const DISCOVERY_TIMEOUT_CYCLES: u64 = 1_000_000_000;

#[inline]
fn timestamp() -> u64 {
    // SAFETY: RDTSC is available on every x86_64 CPU this kernel targets.
    unsafe { core::arch::x86_64::_rdtsc() }
}

// ---- Raw memory helpers ----
// All addresses passed here come from this module's DMA allocations or from
// MMIO BARs whose accesses are bounds-checked by `mmio_address`.

fn read_u16(address: u64) -> u16 {
    // SAFETY: the caller guarantees 2 readable bytes at `address`.
    unsafe { core::ptr::read_volatile(address as *const u16) }
}

fn read_u32(address: u64) -> u32 {
    // SAFETY: the caller guarantees 4 readable bytes at `address`.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn write_u16(address: u64, value: u16) {
    // SAFETY: the caller guarantees 2 writable bytes at `address`.
    unsafe { core::ptr::write_volatile(address as *mut u16, value) }
}

fn write_u32(address: u64, value: u32) {
    // SAFETY: the caller guarantees 4 writable bytes at `address`.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

fn write_u64(address: u64, value: u64) {
    // SAFETY: the caller guarantees 8 writable bytes at `address`.
    unsafe { core::ptr::write_volatile(address as *mut u64, value) }
}

fn read_le16(bytes: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let slice = bytes.get(offset..end)?;
    Some(u16::from_le_bytes(slice.try_into().ok()?))
}

fn read_le32(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let slice = bytes.get(offset..end)?;
    Some(u32::from_le_bytes(slice.try_into().ok()?))
}

fn write_le16(bytes: &mut [u8], offset: usize, value: u16) {
    if let Some(end) = offset.checked_add(2) {
        if let Some(slice) = bytes.get_mut(offset..end) {
            slice.copy_from_slice(&value.to_le_bytes());
        }
    }
}

fn write_le32(bytes: &mut [u8], offset: usize, value: u32) {
    if let Some(end) = offset.checked_add(4) {
        if let Some(slice) = bytes.get_mut(offset..end) {
            slice.copy_from_slice(&value.to_le_bytes());
        }
    }
}

fn encode_control(port: u32, event: u16, value: u16) -> [u8; CONTROL_MESSAGE_BYTES] {
    let mut message = [0u8; CONTROL_MESSAGE_BYTES];
    write_le32(&mut message, 0, port);
    write_le16(&mut message, 4, event);
    write_le16(&mut message, 6, value);
    message
}

fn parse_control(bytes: &[u8]) -> Option<(u32, u16, u16)> {
    Some((
        read_le32(bytes, 0)?,
        read_le16(bytes, 4)?,
        read_le16(bytes, 6)?,
    ))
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
    device: VirtioPciCap,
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
            device,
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
        mmio_read32(&self.bars, &self.device, offset)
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

const DESC_BYTES: u64 = 16;

fn write_desc(base: u64, index: u16, address: u64, length: u32, flags: u16, next: u16) -> bool {
    let Some(offset) = u64::from(index).checked_mul(DESC_BYTES) else {
        return false;
    };
    let Some(entry) = base.checked_add(offset) else {
        return false;
    };
    write_u64(entry, address);
    write_u32(entry + 8, length);
    write_u16(entry + 12, flags);
    write_u16(entry + 14, next);
    true
}

/// Publish `head` in the available ring.  Returns false when the queue is not
/// configured.
fn queue_add_avail(queue: &mut Queue, head: u16) -> bool {
    if !queue.enabled || queue.size == 0 {
        return false;
    }
    let slot = u64::from(queue.avail_index % queue.size);
    let Some(entry) = queue.avail.cpu.checked_add(4 + slot * 2) else {
        return false;
    };
    write_u16(entry, head);
    queue.avail_index = queue.avail_index.wrapping_add(1);
    // Publish the descriptor write before the device can observe the index.
    fence(Ordering::SeqCst);
    let Some(index) = queue.avail.cpu.checked_add(2) else {
        return false;
    };
    write_u16(index, queue.avail_index);
    true
}

fn queue_pop_used(queue: &mut Queue) -> Option<(u32, u32)> {
    if !queue.enabled || queue.size == 0 {
        return None;
    }
    if read_u16(queue.used.cpu.checked_add(2)?) == queue.used_seen {
        return None;
    }
    // The device wrote the entry before publishing the index; order our
    // reads after observing it.
    fence(Ordering::SeqCst);
    let slot = u64::from(queue.used_seen % queue.size);
    let id = read_u32(queue.used.cpu.checked_add(4 + slot * 8)?);
    let length = read_u32(queue.used.cpu.checked_add(8 + slot * 8)?);
    queue.used_seen = queue.used_seen.wrapping_add(1);
    Some((id, length))
}

fn queue_has_space(queue: &Queue) -> bool {
    queue.enabled && queue.size != 0 && queue.avail_index.wrapping_sub(queue.used_seen) < queue.size
}

fn configure_queue(
    transport: &Transport,
    queue: &mut Queue,
    index: u16,
    requested: u16,
) -> Result<(), &'static str> {
    if queue.desc.dma == 0 || queue.avail.dma == 0 || queue.used.dma == 0 {
        return Err("queue DMA is not allocated");
    }
    if !transport.write16_common(COMMON_QUEUE_SELECT, index) {
        return Err("queue select write failed");
    }
    let maximum = transport
        .read16_common(COMMON_QUEUE_SIZE)
        .ok_or("queue size read failed")?;
    if maximum == 0 {
        return Err("virtqueue unavailable");
    }
    let size = requested.min(maximum);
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
    queue.notify_offset = transport
        .read16_common(COMMON_QUEUE_NOTIFY_OFF)
        .ok_or("queue notify offset read failed")?;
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
        // SAFETY: page was returned by alloc_dma and is freed once after the
        // device was reset and no longer references it.
        unsafe { dma::free_coherent(page.cpu as *mut u8, bytes) };
    }
}

fn release_queue(queue: &mut Queue) {
    free_dma(queue.desc, QUEUE_BYTES);
    free_dma(queue.avail, QUEUE_BYTES);
    free_dma(queue.used, QUEUE_BYTES);
    *queue = Queue::new();
}

// ---- Driver state ----

struct Console {
    transport: Transport,
    rx: Queue,
    tx: Queue,
    control_rx: Queue,
    control_tx: Queue,
    rx_buffer: DmaPage,
    tx_buffer: DmaPage,
    control_rx_buffers: DmaPage,
    control_tx_buffer: DmaPage,
    /// Bytes in `rx_buffer` reported by the device and how much was consumed.
    rx_length: u32,
    rx_offset: u32,
    rx_posted: bool,
    control_rx_posted: [bool; CONTROL_RX_SLOTS],
    multiport: bool,
    max_ports: u32,
    port0_ready: bool,
    port0_opened: bool,
    console_port: bool,
    control_failed: bool,
    tx_in_flight: bool,
    ready: bool,
}

static CONSOLE: Spinlock<Option<Console>> = Spinlock::new(None);

impl Console {
    fn new(transport: Transport) -> Self {
        Self {
            transport,
            rx: Queue::new(),
            tx: Queue::new(),
            control_rx: Queue::new(),
            control_tx: Queue::new(),
            rx_buffer: DmaPage::empty(),
            tx_buffer: DmaPage::empty(),
            control_rx_buffers: DmaPage::empty(),
            control_tx_buffer: DmaPage::empty(),
            rx_length: 0,
            rx_offset: 0,
            rx_posted: false,
            control_rx_posted: [false; CONTROL_RX_SLOTS],
            multiport: false,
            max_ports: 1,
            port0_ready: false,
            port0_opened: false,
            console_port: false,
            control_failed: false,
            tx_in_flight: false,
            ready: false,
        }
    }

    fn allocate(&mut self) -> Result<(), &'static str> {
        self.rx.desc = alloc_dma(QUEUE_BYTES)?;
        self.rx.avail = alloc_dma(QUEUE_BYTES)?;
        self.rx.used = alloc_dma(QUEUE_BYTES)?;
        self.tx.desc = alloc_dma(QUEUE_BYTES)?;
        self.tx.avail = alloc_dma(QUEUE_BYTES)?;
        self.tx.used = alloc_dma(QUEUE_BYTES)?;
        self.control_rx.desc = alloc_dma(QUEUE_BYTES)?;
        self.control_rx.avail = alloc_dma(QUEUE_BYTES)?;
        self.control_rx.used = alloc_dma(QUEUE_BYTES)?;
        self.control_tx.desc = alloc_dma(QUEUE_BYTES)?;
        self.control_tx.avail = alloc_dma(QUEUE_BYTES)?;
        self.control_tx.used = alloc_dma(QUEUE_BYTES)?;
        self.rx_buffer = alloc_dma(RX_SLOT_BYTES)?;
        self.tx_buffer = alloc_dma(TX_SLOT_BYTES)?;
        self.control_rx_buffers = alloc_dma(CONTROL_RX_BUFFER_BYTES)?;
        self.control_tx_buffer = alloc_dma(CONTROL_TX_BYTES)?;
        Ok(())
    }

    fn release_dma(&mut self) {
        release_queue(&mut self.rx);
        release_queue(&mut self.tx);
        release_queue(&mut self.control_rx);
        release_queue(&mut self.control_tx);
        free_dma(self.rx_buffer, RX_SLOT_BYTES);
        free_dma(self.tx_buffer, TX_SLOT_BYTES);
        free_dma(self.control_rx_buffers, CONTROL_RX_BUFFER_BYTES);
        free_dma(self.control_tx_buffer, CONTROL_TX_BYTES);
        self.rx_buffer = DmaPage::empty();
        self.tx_buffer = DmaPage::empty();
        self.control_rx_buffers = DmaPage::empty();
        self.control_tx_buffer = DmaPage::empty();
    }

    /// Status handshake, queue setup and port-0 discovery.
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

        let device_features = self
            .transport
            .device_features()
            .ok_or("device feature read failed")?;
        if device_features & (1u64 << VIRTIO_F_VERSION_1) == 0 {
            return Err("device is not Virtio 1.0 (VIRTIO_F_VERSION_1 missing)");
        }
        let multiport = device_features & (1u64 << VIRTIO_CONSOLE_F_MULTIPORT) != 0;
        self.multiport = multiport;
        let mut negotiated = 1u64 << VIRTIO_F_VERSION_1;
        if multiport {
            negotiated |= 1u64 << VIRTIO_CONSOLE_F_MULTIPORT;
        }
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

        let queues = self
            .transport
            .read16_common(COMMON_NUM_QUEUES)
            .ok_or("queue count read failed")?;
        if queues < 2 {
            return Err("device exposes fewer than two virtqueues");
        }
        configure_queue(
            &self.transport,
            &mut self.rx,
            PORT0_RX_QUEUE,
            DATA_QUEUE_SIZE,
        )?;
        configure_queue(
            &self.transport,
            &mut self.tx,
            PORT0_TX_QUEUE,
            DATA_QUEUE_SIZE,
        )?;
        if multiport {
            if queues < 4 {
                return Err("multiport device lacks control virtqueues");
            }
            configure_queue(
                &self.transport,
                &mut self.control_rx,
                CONTROL_RX_QUEUE,
                CONTROL_QUEUE_SIZE,
            )?;
            configure_queue(
                &self.transport,
                &mut self.control_tx,
                CONTROL_TX_QUEUE,
                CONTROL_QUEUE_SIZE,
            )?;
            self.max_ports = self
                .transport
                .read_device_config32(CONFIG_MAX_NR_PORTS)
                .unwrap_or(0);
        } else {
            // Without multiport there is no control channel: port 0 is the
            // console and the device considers it connected once DRIVER_OK
            // is set (QEMU virtio-serial-bus `set_status`).
            self.max_ports = 1;
            self.port0_ready = true;
            self.port0_opened = true;
        }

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

        if !self.post_rx() {
            return Err("receive buffer post failed");
        }
        if multiport {
            self.post_control_rx();
            if !self.send_control(CONSOLE_PORT_ID, VIRTIO_CONSOLE_DEVICE_READY, 1) {
                return Err("DEVICE_READY control message failed");
            }
            let start = timestamp();
            while !(self.port0_ready && self.port0_opened) {
                let handled = self.poll_control();
                if self.control_failed {
                    break;
                }
                if timestamp().wrapping_sub(start) > DISCOVERY_TIMEOUT_CYCLES {
                    break;
                }
                if handled == 0 {
                    core::hint::spin_loop();
                }
            }
            if !self.port0_ready {
                return Err("console port 0 was not announced");
            }
        }
        self.ready = true;
        Ok(())
    }

    /// Keep a device-writable buffer in `receiveq(port0)`.
    fn post_rx(&mut self) -> bool {
        if self.rx_posted || !self.rx.enabled || !queue_has_space(&self.rx) {
            return false;
        }
        if !write_desc(
            self.rx.desc.cpu,
            0,
            self.rx_buffer.dma,
            RX_SLOT_BYTES as u32,
            DESC_F_WRITE,
            0,
        ) {
            return false;
        }
        if !queue_add_avail(&mut self.rx, 0) {
            return false;
        }
        self.rx_posted = true;
        let _ = self.transport.notify(PORT0_RX_QUEUE, self.rx.notify_offset);
        true
    }

    fn read(&mut self, out: &mut [u8]) -> usize {
        if !self.ready || out.is_empty() {
            return 0;
        }
        let mut copied = 0usize;
        let mut attempts = usize::from(self.rx.size).max(1);
        while attempts > 0 {
            attempts -= 1;
            if self.rx_offset < self.rx_length {
                let pending = (self.rx_length - self.rx_offset) as usize;
                let count = pending.min(out.len() - copied);
                if count > 0 {
                    // SAFETY: rx_buffer holds RX_SLOT_BYTES bytes, the device
                    // reported at most that length, and `count` is bounded by
                    // both the pending bytes and the caller's buffer.
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            (self.rx_buffer.cpu + u64::from(self.rx_offset)) as *const u8,
                            out.as_mut_ptr().add(copied),
                            count,
                        );
                    }
                    self.rx_offset += count as u32;
                    copied += count;
                }
                if self.rx_offset >= self.rx_length {
                    self.rx_length = 0;
                    self.rx_offset = 0;
                    self.rx_posted = false;
                    self.post_rx();
                }
                if copied == out.len() {
                    break;
                }
                continue;
            }
            match queue_pop_used(&mut self.rx) {
                Some((id, length)) => {
                    if id == 0 {
                        self.rx_posted = false;
                        self.rx_length = length.min(RX_SLOT_BYTES as u32);
                        self.rx_offset = 0;
                        if self.rx_length == 0 {
                            self.post_rx();
                        }
                    } else {
                        // No descriptor other than 0 was ever posted: never
                        // trust the id, just keep the receive path alive.
                        self.rx_posted = false;
                        self.post_rx();
                    }
                }
                None => break,
            }
        }
        copied
    }

    fn write(&mut self, data: &[u8]) -> usize {
        if !self.ready || data.is_empty() || !self.tx.enabled {
            return 0;
        }
        if self.tx_in_flight {
            if queue_pop_used(&mut self.tx).is_some() {
                self.tx_in_flight = false;
            } else {
                return 0;
            }
        }
        if !queue_has_space(&self.tx) {
            return 0;
        }
        let count = data.len().min(TX_SLOT_BYTES);
        // SAFETY: tx_buffer holds TX_SLOT_BYTES bytes and `count` is bounded
        // by both the source length and that capacity.
        unsafe {
            core::ptr::copy_nonoverlapping(data.as_ptr(), self.tx_buffer.cpu as *mut u8, count);
        }
        if !write_desc(self.tx.desc.cpu, 0, self.tx_buffer.dma, count as u32, 0, 0) {
            return 0;
        }
        if !queue_add_avail(&mut self.tx, 0) {
            return 0;
        }
        self.tx_in_flight = true;
        if !self.transport.notify(PORT0_TX_QUEUE, self.tx.notify_offset) {
            return 0;
        }
        let start = timestamp();
        loop {
            if queue_pop_used(&mut self.tx).is_some() {
                self.tx_in_flight = false;
                self.transport.acknowledge_interrupt();
                return count;
            }
            if timestamp().wrapping_sub(start) > SUBMIT_TIMEOUT_CYCLES {
                // The device may still own the descriptor; `tx_in_flight`
                // keeps it from being reused.
                return 0;
            }
            core::hint::spin_loop();
        }
    }

    /// Post every free control receive buffer (up to `CONTROL_RX_SLOTS`).
    fn post_control_rx(&mut self) -> bool {
        if !self.multiport || !self.control_rx.enabled {
            return false;
        }
        let mut posted = false;
        for slot in 0..CONTROL_RX_SLOTS {
            match self.control_rx_posted.get(slot) {
                Some(true) => continue,
                Some(false) => {}
                None => break,
            }
            if !queue_has_space(&self.control_rx) {
                break;
            }
            let offset = (slot as u64).saturating_mul(CONTROL_SLOT_BYTES as u64);
            let Some(address) = self.control_rx_buffers.dma.checked_add(offset) else {
                break;
            };
            if !write_desc(
                self.control_rx.desc.cpu,
                slot as u16,
                address,
                CONTROL_SLOT_BYTES as u32,
                DESC_F_WRITE,
                0,
            ) {
                break;
            }
            if !queue_add_avail(&mut self.control_rx, slot as u16) {
                break;
            }
            if let Some(flag) = self.control_rx_posted.get_mut(slot) {
                *flag = true;
            }
            posted = true;
        }
        if posted {
            let _ = self
                .transport
                .notify(CONTROL_RX_QUEUE, self.control_rx.notify_offset);
        }
        posted
    }

    /// Send one `struct virtio_console_control` on the control transmitq and
    /// wait, bounded, for the device to consume it.
    fn send_control(&mut self, port: u32, event: u16, value: u16) -> bool {
        if !self.multiport || self.control_failed || !self.control_tx.enabled {
            return false;
        }
        if !queue_has_space(&self.control_tx) {
            return false;
        }
        let message = encode_control(port, event, value);
        // SAFETY: control_tx_buffer holds CONTROL_TX_BYTES bytes and the
        // message is CONTROL_MESSAGE_BYTES long.
        unsafe {
            core::ptr::copy_nonoverlapping(
                message.as_ptr(),
                self.control_tx_buffer.cpu as *mut u8,
                message.len(),
            );
        }
        if !write_desc(
            self.control_tx.desc.cpu,
            0,
            self.control_tx_buffer.dma,
            message.len() as u32,
            0,
            0,
        ) || !queue_add_avail(&mut self.control_tx, 0)
        {
            self.control_failed = true;
            return false;
        }
        if !self
            .transport
            .notify(CONTROL_TX_QUEUE, self.control_tx.notify_offset)
        {
            self.control_failed = true;
            return false;
        }
        let start = timestamp();
        loop {
            if queue_pop_used(&mut self.control_tx).is_some() {
                self.transport.acknowledge_interrupt();
                return true;
            }
            if timestamp().wrapping_sub(start) > SUBMIT_TIMEOUT_CYCLES {
                // Never reuse descriptor 0 after an ambiguous completion.
                self.control_failed = true;
                return false;
            }
            core::hint::spin_loop();
        }
    }

    /// Drain up to one queue worth of control messages.
    fn poll_control(&mut self) -> usize {
        if !self.multiport || self.control_failed {
            return 0;
        }
        let mut handled = 0usize;
        let limit = usize::from(self.control_rx.size.max(1));
        for _ in 0..limit {
            let Some((id, length)) = queue_pop_used(&mut self.control_rx) else {
                break;
            };
            let slot = id as usize;
            if let Some(flag) = self.control_rx_posted.get_mut(slot) {
                *flag = false;
            }
            let mut message = [0u8; CONTROL_SLOT_BYTES];
            let length = (length as usize).min(CONTROL_SLOT_BYTES);
            let mut valid = false;
            if slot < CONTROL_RX_SLOTS {
                let offset = (slot as u64).saturating_mul(CONTROL_SLOT_BYTES as u64);
                // SAFETY: the slot's DMA area is CONTROL_SLOT_BYTES and
                // `length` is clamped to it.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        (self.control_rx_buffers.cpu + offset) as *const u8,
                        message.as_mut_ptr(),
                        length,
                    );
                }
                valid = true;
            }
            // Repost before handling: the responses sent below must find a
            // free control receive buffer on the device side.
            self.post_control_rx();
            if valid {
                if let Some(bytes) = message.get(..length) {
                    if let Some((port, event, value)) = parse_control(bytes) {
                        self.handle_control(port, event, value);
                    }
                }
            }
            handled += 1;
        }
        handled
    }

    fn handle_control(&mut self, port: u32, event: u16, value: u16) {
        match event {
            VIRTIO_CONSOLE_DEVICE_ADD => {
                if port == CONSOLE_PORT_ID {
                    self.port0_ready = true;
                    let _ = self.send_control(port, VIRTIO_CONSOLE_PORT_READY, 1);
                    // Open the port so the host may queue data even before
                    // the console-port nomination arrives.
                    if self.send_control(port, VIRTIO_CONSOLE_PORT_OPEN, 1) {
                        self.port0_opened = true;
                    }
                } else {
                    // Decline ports this driver does not service: each port
                    // would need its own pair of virtqueues.
                    let _ = self.send_control(port, VIRTIO_CONSOLE_PORT_READY, 0);
                }
            }
            VIRTIO_CONSOLE_CONSOLE_PORT => {
                if port == CONSOLE_PORT_ID && value != 0 {
                    self.console_port = true;
                    // 5.3.6.2.2: the driver MUST answer a console-port
                    // nomination with PORT_OPEN(1).
                    if self.send_control(port, VIRTIO_CONSOLE_PORT_OPEN, 1) {
                        self.port0_opened = true;
                    }
                }
            }
            VIRTIO_CONSOLE_PORT_OPEN => {
                // Host-side connect/disconnect notification.  Data written
                // while the host is closed is discarded by the device, so no
                // state has to be kept here.
            }
            VIRTIO_CONSOLE_DEVICE_REMOVE => {
                if port == CONSOLE_PORT_ID {
                    self.port0_ready = false;
                    self.port0_opened = false;
                }
            }
            VIRTIO_CONSOLE_RESIZE | VIRTIO_CONSOLE_PORT_NAME => {}
            _ => {}
        }
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        // Quiesce the device before returning queue memory to the allocator:
        // a device that still owns a queue could DMA into freed pages.
        let _ = self.transport.reset(RESET_POLLS);
        self.release_dma();
    }
}

// ---- PCI discovery ----

fn read_pci_config(device: &pci::PciDevice) -> [u8; 256] {
    let mut config = [0u8; 256];
    for (index, chunk) in config.chunks_exact_mut(4).enumerate() {
        let value = pci::read_config_u32(device.bus, device.slot, device.func, (index * 4) as u8);
        chunk.copy_from_slice(&value.to_le_bytes());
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
        if let Some(slot) = bars.get_mut(index) {
            *slot = base;
        }
    }
    Ok(bars)
}

fn bring_up(device: &pci::PciDevice) -> Result<Console, &'static str> {
    pci::enable_bus_mastering(device.bus, device.slot, device.func);
    let config = read_pci_config(device);
    let layout = parse_pci_capabilities(&config);
    if !layout.complete() {
        return Err("modern virtio PCI capabilities incomplete");
    }
    let bars = map_bars(device, &layout)?;
    let transport = Transport::new(bars, layout)?;
    let mut console = Console::new(transport);
    console.allocate()?;
    console.initialize()?;
    Ok(console)
}

// ---- Public API ----

/// Probe the PCI console device, bring up port 0 and register it with
/// PurpleDetect.  A missing or unusable device leaves the driver unavailable
/// without disturbing the rest of the boot.
pub fn init() {
    let mut report: Option<(bool, u32, bool, u64, u8)> = None;
    let mut failure: Option<(u16, &'static str)> = None;
    {
        let mut slot = CONSOLE.lock();
        if slot.as_ref().is_some_and(|console| console.ready) {
            return;
        }
        for device_id in CONSOLE_DEVICE_IDS {
            let Some(device) = pci::find_device(VIRTIO_VENDOR, device_id) else {
                continue;
            };
            match bring_up(&device) {
                Ok(console) => {
                    report = Some((
                        console.multiport,
                        console.max_ports,
                        console.console_port,
                        console.transport.common_bar_address(),
                        device.irq_line,
                    ));
                    *slot = Some(console);
                    break;
                }
                Err(reason) => {
                    disable_bus_mastering(&device);
                    failure = Some((device_id, reason));
                }
            }
        }
    }

    // Log outside the driver lock: serial output may be routed back through
    // this console.
    if let Some((multiport, max_ports, console_port, address, irq)) = report {
        let _ = purple_detect::register(
            purple_detect::DeviceCategory::Serial,
            "Virtio Console",
            "Virtio",
            "virtio-serial console port 0",
            "PCI",
            address,
            irq,
            purple_detect::DeviceState::Active,
        );
        serial::print("Virtio-Console: port 0 online");
        if multiport {
            serial::print(" (multiport, max ports ");
            serial::print_u64(u64::from(max_ports));
            serial::print(")");
        }
        serial::println(if console_port {
            ", console port"
        } else {
            ", generic port"
        });
    } else if let Some((device_id, reason)) = failure {
        serial::print("Virtio-Console: device 0x");
        serial::print_hex(u64::from(device_id));
        serial::print(" unavailable: ");
        serial::println(reason);
    }
}

/// Whether a console port is initialized and usable.
pub fn is_available() -> bool {
    CONSOLE.lock().as_ref().is_some_and(|console| console.ready)
}

/// Read pending console input.  Returns the number of bytes copied (0 when
/// nothing is pending).
pub fn read(buf: &mut [u8]) -> usize {
    let mut slot = CONSOLE.lock();
    match slot.as_mut() {
        Some(console) => {
            console.poll_control();
            console.read(buf)
        }
        None => 0,
    }
}

/// Write to the console port.  Returns the number of bytes accepted (0 when
/// the device is unavailable or the queue did not complete in time).
pub fn write(data: &[u8]) -> usize {
    let mut slot = CONSOLE.lock();
    match slot.as_mut() {
        Some(console) => {
            console.poll_control();
            console.write(data)
        }
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_messages_round_trip() {
        let message = encode_control(7, VIRTIO_CONSOLE_PORT_READY, 1);
        assert_eq!(
            parse_control(&message),
            Some((7, VIRTIO_CONSOLE_PORT_READY, 1))
        );
    }

    #[test]
    fn short_control_messages_are_rejected() {
        assert_eq!(parse_control(&[]), None);
        assert_eq!(parse_control(&[0u8; 7]), None);
    }
}
