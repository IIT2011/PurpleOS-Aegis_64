//! Native Virtio-9P transport (9P2000.L).
//!
//! Implements the virtio-9p PCI device on the modern virtio-pci transport
//! (`1AF4:1049` = `0x1040 + VIRTIO_ID_9P`; the legacy id `1AF4:1009` has no
//! modern capabilities and is reported as unsupported) with the single
//! request virtqueue the device defines.  Requests are marshalled into
//! coherent DMA memory, the queue is rung through the notify capability, and
//! replies are parsed with explicit bounds checks: every length and count
//! coming back from the device is validated before it is used.
//!
//! Wire layouts follow the 9P2000.L protocol as implemented by Linux
//! (`include/net/9p/9p.h`, `net/9p/client.c`) and QEMU's 9pfs server.
//! Device configuration and feature bits follow the Virtio specification
//! section 5.11 and `include/uapi/linux/virtio_9p.h`:
//!
//! * feature 0 `VIRTIO_9P_MOUNT_TAG`: the mount tag is in device config,
//! * config: `tag_len[2]` followed by `tag_len` non-NUL-terminated bytes,
//! * one request queue (index 0); each request is an out descriptor (the 9P
//!   message) chained to an in descriptor (the reply buffer).

use ::aegis3d::virtio_gpu::{
    parse_pci_capabilities, VirtioPciCap, VirtioPciLayout, COMMON_DEVICE_FEATURE,
    COMMON_DEVICE_FEATURE_SELECT, COMMON_DEVICE_STATUS, COMMON_DRIVER_FEATURE,
    COMMON_DRIVER_FEATURE_SELECT, COMMON_NUM_QUEUES, COMMON_QUEUE_DESC, COMMON_QUEUE_DEVICE,
    COMMON_QUEUE_DRIVER, COMMON_QUEUE_ENABLE, COMMON_QUEUE_NOTIFY_OFF, COMMON_QUEUE_SELECT,
    COMMON_QUEUE_SIZE, DESC_F_NEXT, DESC_F_WRITE, VIRTIO_F_VERSION_1,
    VIRTIO_PCI_STATUS_ACKNOWLEDGE, VIRTIO_PCI_STATUS_DRIVER, VIRTIO_PCI_STATUS_DRIVER_OK,
    VIRTIO_PCI_STATUS_FAILED, VIRTIO_PCI_STATUS_FEATURES_OK, VIRTIO_PCI_STATUS_NEEDS_RESET,
};

use crate::drivers::{dma, pci, purple_detect, serial};
use crate::mm::vmm;
use crate::sync::Spinlock;
use core::sync::atomic::{fence, Ordering};

// ---- PCI identity ----

const VIRTIO_VENDOR: u16 = 0x1AF4;
/// Modern virtio-pci id: `0x1040 + VIRTIO_ID_9P` (9).
const VIRTIO_9P_MODERN: u16 = 0x1049;
const VIRTIO_9P_LEGACY: u16 = 0x1009;

// ---- Virtio-9P device ----

/// Feature bit 0: the mount tag is exposed in device configuration space.
const VIRTIO_9P_MOUNT_TAG: u32 = 0;
/// The device has exactly one virtqueue, the request queue.
const REQUEST_QUEUE: u16 = 0;
const MAX_MOUNT_TAG: usize = 64;

// ---- 9P2000.L protocol ----

/// `size[4] type[1] tag[2]`.
const P9_HEADER: usize = 7;
const P9_NOTAG: u16 = 0xFFFF;
const P9_NOFID: u32 = 0xFFFF_FFFF;
const P9_VERSION: &[u8] = b"9P2000.L";
const P9_QID_BYTES: usize = 13;
/// Ample room for a Tread/Rread header (Linux `P9_IOHDRSZ`), reserved from
/// the negotiated msize when sizing read requests.
const P9_IO_HEADER: usize = 24;

// Message types (`enum p9_msg_t`).
const P9_TLOPEN: u8 = 12;
const P9_RLOPEN: u8 = 13;
const P9_TVERSION: u8 = 100;
const P9_RVERSION: u8 = 101;
const P9_TATTACH: u8 = 104;
const P9_RATTACH: u8 = 105;
const P9_TWALK: u8 = 110;
const P9_RWALK: u8 = 111;
const P9_TREAD: u8 = 116;
const P9_RREAD: u8 = 117;
const P9_TCLUNK: u8 = 120;
const P9_RCLUNK: u8 = 121;

// ---- Driver resources ----

const QUEUE_SIZE: u16 = 64;
const QUEUE_PAGE_BYTES: usize = 4096;
/// Request and reply share one DMA allocation, each side msize-sized.
const MAX_MSIZE: u32 = 8192;
/// Linux refuses to mount below 4096; the server must not undercut it.
const MIN_MSIZE: u32 = 4096;
const REQUEST_BYTES: usize = MAX_MSIZE as usize;
const RESPONSE_OFFSET: u64 = REQUEST_BYTES as u64;
const RESPONSE_BYTES: usize = MAX_MSIZE as usize;
const BUFFER_BYTES: usize = REQUEST_BYTES + RESPONSE_BYTES;

const RESET_POLLS: u32 = 100_000;
/// Requests poll with interrupts disabled, so time out on the TSC rather
/// than the IRQ-driven PIT tick (~1 s at a few GHz).
const SUBMIT_TIMEOUT_CYCLES: u64 = 2_000_000_000;

#[inline]
fn timestamp() -> u64 {
    // SAFETY: RDTSC is available on every x86_64 CPU this kernel targets.
    unsafe { core::arch::x86_64::_rdtsc() }
}

// ---- Raw memory helpers ----
// All addresses passed here come from our own DMA allocations or mapped BARs.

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
// Every access is resolved against the capability that describes it, so a
// read or write can never land outside the range mapped by `map_mmio_range`.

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
        // SAFETY: mmio_address only returns addresses inside a mapped BAR.
        Some(address) => unsafe {
            core::ptr::write_volatile(address as *mut u16, value);
            true
        },
        None => false,
    }
}

fn mmio_write32(bars: &[u64; 6], cap: &VirtioPciCap, offset: u64, value: u32) -> bool {
    match mmio_address(bars, cap, offset, 4) {
        // SAFETY: see mmio_write16; the width is part of the bounds check.
        Some(address) => unsafe {
            core::ptr::write_volatile(address as *mut u32, value);
            true
        },
        None => false,
    }
}

// ---- Modern virtio-pci transport ----

/// Mapped BARs plus the capabilities that place each virtio region.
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
        // Queue device address is a 64-bit field at 0x30.
        if common.length < 0x38 {
            return Err("common configuration capability too small");
        }
        if notify.length < 2 {
            return Err("notification capability too small");
        }
        if device.length < 2 {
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

    /// Reading the ISR acknowledges the device interrupt.
    fn acknowledge_interrupt(&self) {
        if let Some(isr) = self.isr {
            let _ = mmio_read8(&self.bars, &isr, 0);
        }
    }

    fn read_device_config8(&self, offset: u64) -> Option<u8> {
        let device = self.device?;
        mmio_read8(&self.bars, &device, offset)
    }
}

// ---- Split virtqueue ----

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
    // The request chain needs at least two descriptors.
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

// ---- 9P message marshalling ----

/// Appends little-endian fields to a message buffer.  Every helper returns
/// false instead of writing past the end of the buffer.
struct Writer<'a> {
    buffer: &'a mut [u8],
    position: usize,
}

impl<'a> Writer<'a> {
    fn begin(buffer: &'a mut [u8], kind: u8, tag: u16) -> Option<Self> {
        if buffer.len() < P9_HEADER {
            return None;
        }
        buffer[0..4].fill(0);
        buffer[4] = kind;
        buffer[5..7].copy_from_slice(&tag.to_le_bytes());
        Some(Self {
            buffer,
            position: P9_HEADER,
        })
    }

    fn bytes(&mut self, value: &[u8]) -> bool {
        let end = match self.position.checked_add(value.len()) {
            Some(end) => end,
            None => return false,
        };
        if end > self.buffer.len() {
            return false;
        }
        self.buffer[self.position..end].copy_from_slice(value);
        self.position = end;
        true
    }

    fn u16(&mut self, value: u16) -> bool {
        self.bytes(&value.to_le_bytes())
    }

    fn u32(&mut self, value: u32) -> bool {
        self.bytes(&value.to_le_bytes())
    }

    fn u64(&mut self, value: u64) -> bool {
        self.bytes(&value.to_le_bytes())
    }

    fn string(&mut self, value: &[u8]) -> bool {
        if value.len() > u16::MAX as usize {
            return false;
        }
        self.u16(value.len() as u16) && self.bytes(value)
    }

    /// Fill in the total size and return the message length.
    fn finish(self) -> Option<usize> {
        let size = self.position;
        if size > u32::MAX as usize {
            return None;
        }
        self.buffer[0..4].copy_from_slice(&(size as u32).to_le_bytes());
        Some(size)
    }
}

/// Bounds-checked reader over a reply message.
struct Reader<'a> {
    buffer: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    /// Validate `size[4] type[1] tag[2]` and position after the header.
    fn header(buffer: &'a [u8], kind: u8, tag: u16) -> Option<Self> {
        if buffer.len() < P9_HEADER {
            return None;
        }
        let size = u32::from_le_bytes([buffer[0], buffer[1], buffer[2], buffer[3]]) as usize;
        if size < P9_HEADER || size > buffer.len() {
            return None;
        }
        let reply_tag = u16::from_le_bytes([buffer[5], buffer[6]]);
        if buffer[4] != kind || reply_tag != tag {
            return None;
        }
        Some(Self {
            buffer: &buffer[..size],
            position: P9_HEADER,
        })
    }

    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let end = self.position.checked_add(count)?;
        let slice = self.buffer.get(self.position..end)?;
        self.position = end;
        Some(slice)
    }

    fn u16(&mut self) -> Option<u16> {
        let bytes = self.bytes(2)?;
        Some(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Option<u32> {
        let bytes = self.bytes(4)?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn string(&mut self) -> Option<&'a [u8]> {
        let length = self.u16()? as usize;
        self.bytes(length)
    }

    /// Consume one qid: `type[1] version[4] path[8]`.
    fn qid(&mut self) -> Option<()> {
        self.bytes(P9_QID_BYTES)?;
        Some(())
    }

    fn qids(&mut self, count: u16) -> Option<()> {
        let total = usize::from(count).checked_mul(P9_QID_BYTES)?;
        self.bytes(total)?;
        Some(())
    }

    fn remaining(&self) -> usize {
        self.buffer.len() - self.position
    }
}

// ---- DMA helpers ----

fn allocate_dma(bytes: usize) -> Result<DmaPage, &'static str> {
    // SAFETY: the kernel DMA helper returns a zeroed, page-aligned,
    // kernel-owned coherent allocation.
    let (pointer, dma) = unsafe { dma::alloc_coherent(bytes) }.ok_or("DMA allocation failed")?;
    Ok(DmaPage {
        cpu: pointer as u64,
        dma,
    })
}

fn free_dma(page: DmaPage, bytes: usize) {
    if page.cpu != 0 {
        // SAFETY: page was returned by allocate_dma and is freed once, after
        // the device was reset and no longer references it.
        unsafe { dma::free_coherent(page.cpu as *mut u8, bytes) };
    }
}

// ---- Driver state ----

struct Virtio9p {
    transport: Transport,
    queue: Queue,
    buffer: DmaPage,
    msize: u32,
    version_ok: bool,
    tag: [u8; MAX_MOUNT_TAG],
    tag_len: usize,
    attached: Option<u32>,
    next_fid: u32,
    next_tag: u16,
    broken: bool,
}

static VIRTIO_9P: Spinlock<Option<Virtio9p>> = Spinlock::new(None);
static MOUNT_TAG: Spinlock<Option<&'static str>> = Spinlock::new(None);

impl Virtio9p {
    fn new(transport: Transport) -> Self {
        Self {
            transport,
            queue: Queue::new(),
            buffer: DmaPage::empty(),
            msize: MAX_MSIZE,
            version_ok: false,
            tag: [0; MAX_MOUNT_TAG],
            tag_len: 0,
            attached: None,
            next_fid: 0,
            next_tag: 1,
            broken: false,
        }
    }

    fn allocate(&mut self) -> Result<(), &'static str> {
        self.queue.desc = allocate_dma(QUEUE_PAGE_BYTES)?;
        self.queue.avail = allocate_dma(QUEUE_PAGE_BYTES)?;
        self.queue.used = allocate_dma(QUEUE_PAGE_BYTES)?;
        self.buffer = allocate_dma(BUFFER_BYTES)?;
        Ok(())
    }

    /// Status handshake, queue setup and mount-tag read.  On failure the
    /// device stays unusable and `Drop` resets it before freeing DMA.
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
        let mut negotiated = 1u64 << VIRTIO_F_VERSION_1;
        if features & (1u64 << VIRTIO_9P_MOUNT_TAG) != 0 {
            negotiated |= 1u64 << VIRTIO_9P_MOUNT_TAG;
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
        if queues == 0 {
            return Err("device exposes no virtqueues");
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

        if negotiated & (1u64 << VIRTIO_9P_MOUNT_TAG) != 0 {
            self.read_mount_tag()?;
        }
        Ok(())
    }

    /// Config space: `tag_len[2]` then the non-NUL-terminated tag bytes.
    fn read_mount_tag(&mut self) -> Result<(), &'static str> {
        let length_low = self
            .transport
            .read_device_config8(0)
            .ok_or("mount tag length unavailable")?;
        let length_high = self
            .transport
            .read_device_config8(1)
            .ok_or("mount tag length unavailable")?;
        let length = usize::from(u16::from_le_bytes([length_low, length_high]));
        if length == 0 {
            return Ok(());
        }
        if length > MAX_MOUNT_TAG {
            return Err("mount tag exceeds driver limit");
        }
        for index in 0..length {
            self.tag[index] = self
                .transport
                .read_device_config8(2 + index as u64)
                .ok_or("mount tag read failed")?;
        }
        if core::str::from_utf8(&self.tag[..length]).is_err() {
            return Err("mount tag is not valid UTF-8");
        }
        self.tag_len = length;
        Ok(())
    }

    fn allocate_fid(&mut self) -> u32 {
        if self.next_fid == P9_NOFID {
            self.next_fid = 0;
        }
        let fid = self.next_fid;
        self.next_fid = self.next_fid.wrapping_add(1);
        fid
    }

    fn allocate_tag(&mut self) -> u16 {
        let tag = self.next_tag;
        // NOTAG is reserved for Tversion.
        self.next_tag = if tag >= P9_NOTAG - 1 { 1 } else { tag + 1 };
        tag
    }

    fn response(&self, length: usize) -> Option<&[u8]> {
        if length > RESPONSE_BYTES {
            return None;
        }
        let address = self.buffer.cpu.checked_add(RESPONSE_OFFSET)?;
        // SAFETY: the reply area is a kernel-owned DMA region of
        // RESPONSE_BYTES and `length` is the device-reported used length,
        // bounded above by that capacity.
        Some(unsafe { core::slice::from_raw_parts(address as *const u8, length) })
    }

    /// Marshal one request into DMA memory, submit it and wait for the used
    /// entry.  Returns the number of bytes the device wrote into the reply.
    fn round_trip<F>(&mut self, kind: u8, tag: u16, build: F) -> Option<usize>
    where
        F: FnOnce(&mut Writer<'_>) -> bool,
    {
        if self.broken || !self.queue.enabled {
            return None;
        }
        let request_length = {
            // SAFETY: the request area is a kernel-owned DMA allocation that
            // is not aliased while the message is marshalled.  The slice is
            // dropped before the device is notified, so the device never sees
            // a partially written message.
            let request = unsafe {
                core::slice::from_raw_parts_mut(self.buffer.cpu as *mut u8, REQUEST_BYTES)
            };
            let mut writer = Writer::begin(request, kind, tag)?;
            if !build(&mut writer) {
                return None;
            }
            writer.finish()?
        };
        self.submit(request_length, RESPONSE_BYTES)
    }

    /// Place the two-descriptor chain (request out, reply in) on the queue
    /// and poll the used ring with a TSC-bounded wait.
    fn submit(&mut self, request_length: usize, response_capacity: usize) -> Option<usize> {
        if self.broken
            || !self.queue.enabled
            || self.queue.size < 2
            || request_length == 0
            || request_length > REQUEST_BYTES
            || response_capacity == 0
            || response_capacity > RESPONSE_BYTES
        {
            return None;
        }
        write_desc(
            self.queue.desc.cpu,
            0,
            self.buffer.dma,
            request_length as u32,
            DESC_F_NEXT,
            1,
        );
        write_desc(
            self.queue.desc.cpu,
            1,
            self.buffer.dma + RESPONSE_OFFSET,
            response_capacity as u32,
            DESC_F_WRITE,
            0,
        );
        // Clear stale reply bytes so a device that reports a used length
        // larger than what it actually wrote cannot be parsed as a valid
        // message.
        // SAFETY: the reply area is kernel-owned DMA memory of RESPONSE_BYTES
        // and response_capacity was bounded above.
        unsafe {
            core::ptr::write_bytes(
                (self.buffer.cpu + RESPONSE_OFFSET) as *mut u8,
                0,
                response_capacity,
            );
        }
        queue_add_avail(&mut self.queue, 0);
        let notify_offset = self.queue.notify_offset;
        if !self.transport.notify(REQUEST_QUEUE, notify_offset) {
            self.broken = true;
            return None;
        }

        let started = timestamp();
        loop {
            if let Some((id, length)) = queue_pop_used(&mut self.queue) {
                self.transport.acknowledge_interrupt();
                let length = length as usize;
                if id != 0 || length > response_capacity {
                    // A corrupt used entry means the ring can no longer be
                    // trusted; never reuse it.
                    self.broken = true;
                    return None;
                }
                return Some(length);
            }
            if timestamp().wrapping_sub(started) > SUBMIT_TIMEOUT_CYCLES {
                // The device may still own the descriptors; never reuse them.
                self.broken = true;
                return None;
            }
            core::hint::spin_loop();
        }
    }

    /// Negotiate `9P2000.L` and the message size once per session.
    fn ensure_version(&mut self) -> Option<()> {
        if self.version_ok {
            return Some(());
        }
        let response_length = self.round_trip(P9_TVERSION, P9_NOTAG, |w| {
            w.u32(MAX_MSIZE) && w.string(P9_VERSION)
        })?;
        let (server_msize, accepted) = {
            let response = self.response(response_length)?;
            let mut reader = Reader::header(response, P9_RVERSION, P9_NOTAG)?;
            let msize = reader.u32()?;
            let version = reader.string()?;
            (msize, version == P9_VERSION)
        };
        if !accepted || server_msize < MIN_MSIZE {
            return None;
        }
        self.msize = server_msize.min(MAX_MSIZE);
        self.version_ok = true;
        Some(())
    }

    fn attach(&mut self) -> Option<u32> {
        if let Some(fid) = self.attached {
            return Some(fid);
        }
        self.ensure_version()?;
        let fid = self.allocate_fid();
        let tag = self.allocate_tag();
        let response_length = self.round_trip(P9_TATTACH, tag, |w| {
            w.u32(fid) && w.u32(P9_NOFID) && w.string(b"root") && w.string(b"") && w.u32(0)
        })?;
        let parsed = (|| -> Option<()> {
            let response = self.response(response_length)?;
            let mut reader = Reader::header(response, P9_RATTACH, tag)?;
            reader.qid()?;
            Some(())
        })();
        if parsed.is_none() {
            // The server may have created the fid even though the reply was
            // unusable; release it rather than leaking it.
            self.clunk_fid(fid);
            return None;
        }
        self.attached = Some(fid);
        Some(fid)
    }

    fn walk(&mut self, fid: u32, newfid: u32, names: &[&str]) -> bool {
        if !self.version_ok
            || fid == P9_NOFID
            || newfid == P9_NOFID
            || names.len() > u16::MAX as usize
        {
            return false;
        }
        let tag = self.allocate_tag();
        let response_length = match self.round_trip(P9_TWALK, tag, |w| {
            if !w.u32(fid) || !w.u32(newfid) || !w.u16(names.len() as u16) {
                return false;
            }
            for name in names {
                if !w.string(name.as_bytes()) {
                    return false;
                }
            }
            true
        }) {
            Some(length) => length,
            None => return false,
        };
        let walked = (|| -> Option<u16> {
            let response = self.response(response_length)?;
            let mut reader = Reader::header(response, P9_RWALK, tag)?;
            let count = reader.u16()?;
            if usize::from(count) > names.len() {
                return None;
            }
            reader.qids(count)?;
            Some(count)
        })();
        match walked {
            Some(count) if usize::from(count) == names.len() => true,
            Some(count) if count != 0 => {
                // A partial walk leaves `newfid` bound to the walked prefix;
                // release it so the caller does not leak a fid it never
                // learns about.
                self.clunk_fid(newfid);
                false
            }
            _ => false,
        }
    }

    /// `Tlopen`: `fid[4] flags[4]` -> `qid[13] iounit[4]`.
    fn open(&mut self, fid: u32, flags: u32) -> bool {
        if !self.version_ok || fid == P9_NOFID {
            return false;
        }
        let tag = self.allocate_tag();
        let response_length = match self.round_trip(P9_TLOPEN, tag, |w| w.u32(fid) && w.u32(flags))
        {
            Some(length) => length,
            None => return false,
        };
        (|| -> Option<()> {
            let response = self.response(response_length)?;
            let mut reader = Reader::header(response, P9_RLOPEN, tag)?;
            reader.qid()?;
            // iounit is advisory; reads are bounded by msize below.
            reader.u32()?;
            Some(())
        })()
        .is_some()
    }

    /// `Tread`: `fid[4] offset[8] count[4]` -> `count[4] data[count]`.
    fn read(&mut self, fid: u32, offset: u64, buf: &mut [u8]) -> Option<usize> {
        if buf.is_empty() {
            return Some(0);
        }
        if !self.version_ok || fid == P9_NOFID {
            return None;
        }
        let count = buf
            .len()
            .min((self.msize as usize).saturating_sub(P9_IO_HEADER));
        if count == 0 || count > u32::MAX as usize {
            return None;
        }
        let tag = self.allocate_tag();
        let response_length = self.round_trip(P9_TREAD, tag, |w| {
            w.u32(fid) && w.u64(offset) && w.u32(count as u32)
        })?;
        let response = self.response(response_length)?;
        let mut reader = Reader::header(response, P9_RREAD, tag)?;
        let received = reader.u32()? as usize;
        if received > count {
            return None;
        }
        let data = reader.bytes(received)?;
        let copied = received.min(buf.len());
        buf[..copied].copy_from_slice(&data[..copied]);
        Some(copied)
    }

    fn clunk_fid(&mut self, fid: u32) -> bool {
        if !self.version_ok || fid == P9_NOFID {
            return false;
        }
        let tag = self.allocate_tag();
        let response_length = match self.round_trip(P9_TCLUNK, tag, |w| w.u32(fid)) {
            Some(length) => length,
            None => return false,
        };
        let valid = (|| -> Option<()> {
            let response = self.response(response_length)?;
            let reader = Reader::header(response, P9_RCLUNK, tag)?;
            if reader.remaining() != 0 {
                return None;
            }
            Some(())
        })()
        .is_some();
        if self.attached == Some(fid) {
            self.attached = None;
        }
        valid
    }
}

impl Drop for Virtio9p {
    fn drop(&mut self) {
        // Quiesce the device before returning DMA memory to the allocator: a
        // device that still owns the queue could DMA into freed pages.
        let _ = self.transport.reset(RESET_POLLS);
        free_dma(self.queue.desc, QUEUE_PAGE_BYTES);
        free_dma(self.queue.avail, QUEUE_PAGE_BYTES);
        free_dma(self.queue.used, QUEUE_PAGE_BYTES);
        free_dma(self.buffer, BUFFER_BYTES);
        self.queue = Queue::new();
        self.buffer = DmaPage::empty();
    }
}

// ---- PCI discovery and bring-up ----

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

fn bring_up(device: &pci::PciDevice) -> Result<Virtio9p, &'static str> {
    if device.device_id != VIRTIO_9P_MODERN {
        return Err("legacy virtio-9p (1AF4:1009) has no modern transport");
    }
    pci::enable_bus_mastering(device.bus, device.slot, device.func);
    let config = read_pci_config(device);
    let layout = parse_pci_capabilities(&config);
    if !layout.complete() {
        return Err("modern virtio PCI capabilities incomplete");
    }
    let bars = map_bars(device, &layout)?;
    let transport = Transport::new(bars, layout)?;
    let mut filesystem = Virtio9p::new(transport);
    filesystem.allocate()?;
    filesystem.initialize()?;
    Ok(filesystem)
}

fn find_device() -> Option<pci::PciDevice> {
    pci::find_device(VIRTIO_VENDOR, VIRTIO_9P_MODERN)
        .or_else(|| pci::find_device(VIRTIO_VENDOR, VIRTIO_9P_LEGACY))
}

// ---- Public interface ----

/// Probe and initialize the virtio-9p transport.  Returns true when the
/// device is online (also when it already was).
pub fn init() -> bool {
    let already_ready = VIRTIO_9P.lock().is_some();
    if already_ready {
        return true;
    }
    let Some(device) = find_device() else {
        return false;
    };
    if device.device_id != VIRTIO_9P_MODERN {
        serial::println("Virtio-9P: legacy transport (1AF4:1009) is not supported");
        return false;
    }
    match bring_up(&device) {
        Ok(filesystem) => {
            // The tag never changes after initialization, so leaking it once
            // lets `mount_tag` hand out a `&'static str` without a lock.
            if filesystem.tag_len != 0 {
                if let Ok(tag) = core::str::from_utf8(&filesystem.tag[..filesystem.tag_len]) {
                    let leaked: &'static str =
                        alloc::boxed::Box::leak(alloc::string::String::from(tag).into_boxed_str());
                    *MOUNT_TAG.lock() = Some(leaked);
                }
            }
            let address = ((device.bus as u64) << 16)
                | ((device.slot as u64) << 11)
                | ((device.func as u64) << 8);
            let _ = purple_detect::register(
                purple_detect::DeviceCategory::Filesystem,
                "Virtio 9P",
                "Virtio",
                "virtio-9p (9P2000.L)",
                "PCI",
                address,
                device.irq_line,
                purple_detect::DeviceState::Active,
            );
            serial::print("Virtio-9P: transport online, queue size ");
            serial::print_u64(u64::from(filesystem.queue.size));
            serial::print(", msize limit ");
            serial::print_u64(u64::from(MAX_MSIZE));
            serial::print(", mount tag '");
            let tag = *MOUNT_TAG.lock();
            if let Some(tag) = tag {
                serial::print(tag);
            }
            serial::println("'");
            *VIRTIO_9P.lock() = Some(filesystem);
            true
        }
        Err(reason) => {
            disable_bus_mastering(&device);
            serial::print("Virtio-9P: unavailable: ");
            serial::println(reason);
            false
        }
    }
}

/// The mount tag read from device configuration space, if the device
/// offered `VIRTIO_9P_MOUNT_TAG` and init ran.
pub fn mount_tag() -> Option<&'static str> {
    *MOUNT_TAG.lock()
}

/// Attach to the export root and return the root fid.
pub fn attach() -> Option<u32> {
    VIRTIO_9P.lock().as_mut()?.attach()
}

/// Walk `names` from `fid` into `newfid`.  True only when every name was
/// walked; a partial walk is clunked and reported as false.
pub fn walk(fid: u32, newfid: u32, names: &[&str]) -> bool {
    match VIRTIO_9P.lock().as_mut() {
        Some(filesystem) => filesystem.walk(fid, newfid, names),
        None => false,
    }
}

/// Open `fid` with Linux open flags through `Tlopen`.
pub fn open(fid: u32, flags: u32) -> bool {
    match VIRTIO_9P.lock().as_mut() {
        Some(filesystem) => filesystem.open(fid, flags),
        None => false,
    }
}

/// Read at most `buf.len()` bytes at `offset` from an open `fid`.
pub fn read(fid: u32, offset: u64, buf: &mut [u8]) -> Option<usize> {
    VIRTIO_9P.lock().as_mut()?.read(fid, offset, buf)
}

/// Release `fid` on the server (best effort).
pub fn clunk(fid: u32) {
    if let Some(filesystem) = VIRTIO_9P.lock().as_mut() {
        filesystem.clunk_fid(fid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trips_through_writer_and_reader() {
        let mut buffer = [0u8; 64];
        let mut writer = Writer::begin(&mut buffer, P9_TVERSION, 7).unwrap();
        assert!(writer.u32(8192));
        assert!(writer.string(P9_VERSION));
        let length = writer.finish().unwrap();

        let mut reader = Reader::header(&buffer[..length], P9_TVERSION, 7).unwrap();
        assert_eq!(reader.u32(), Some(8192));
        assert_eq!(reader.string(), Some(P9_VERSION));
        assert_eq!(reader.u32(), None);
    }

    #[test]
    fn reader_rejects_truncated_and_mismatched_replies() {
        let mut buffer = [0u8; 64];
        let mut writer = Writer::begin(&mut buffer, P9_RATTACH, 3).unwrap();
        assert!(writer.bytes(&[0u8; P9_QID_BYTES]));
        let length = writer.finish().unwrap();

        // The size prefix claims more bytes than the slice provides.
        assert!(Reader::header(&buffer[..length - 1], P9_RATTACH, 3).is_none());
        // Wrong tag and wrong type are both rejected.
        assert!(Reader::header(&buffer[..length], P9_RATTACH, 4).is_none());
        assert!(Reader::header(&buffer[..length], P9_RWALK, 3).is_none());
        // A header whose declared size hides a short qid is rejected rather
        // than read past the end of the message.
        buffer[0..4].copy_from_slice(&12u32.to_le_bytes());
        let mut reader = Reader::header(&buffer[..length], P9_RATTACH, 3).unwrap();
        assert_eq!(reader.qid(), None);
    }
}
