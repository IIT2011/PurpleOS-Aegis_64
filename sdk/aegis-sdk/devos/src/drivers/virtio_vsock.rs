//! Native Virtio-Vsock (socket) driver.
//!
//! Implements the Virtio 1.2 socket device (section 5.10) on the modern
//! virtio-pci transport.  The device exposes three split virtqueues:
//! RX (0), TX (1) and event (2).  The guest CID is read from device
//! configuration space and is used as the source CID of every packet.
//!
//! PCI identity: the virtio socket device is device id 19 (Virtio 1.2,
//! 5.10.1) and QEMU computes modern virtio PCI ids as
//! `PCI_DEVICE_ID_VIRTIO_10_BASE (0x1040) + virtio id` (QEMU
//! `include/hw/pci/pci.h`), so virtio-vsock is `1AF4:1053`.  `1AF4:1012`
//! is the legacy vsock id and is deliberately not driven by this
//! modern-only implementation.
//!
//! Every wait is bounded by the TSC, all virtqueue accesses are checked
//! against the negotiated queue size, and vsock headers are parsed from
//! raw bytes with bounds checks: a failed or malicious device can neither
//! hang the kernel nor make it read out of bounds.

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
/// Modern virtio-vsock id: `0x1040 + 19`.
const VIRTIO_VSOCK_MODERN_DEVICE: u16 = 0x1053;
/// Legacy/transitional virtio-vsock id; not driven by this driver.
const VIRTIO_VSOCK_LEGACY_DEVICE: u16 = 0x1012;

// ---- Socket device (Virtio 1.2, 5.10) ----

/// Stream socket type is supported without any feature bit; negotiate it
/// when offered so the device knows we only speak stream framing.
const VIRTIO_VSOCK_F_STREAM: u32 = 0;

const RX_QUEUE: u16 = 0;
const TX_QUEUE: u16 = 1;
const EVENT_QUEUE: u16 = 2;

const VIRTIO_VSOCK_TYPE_STREAM: u16 = 1;

const VIRTIO_VSOCK_EVENT_TRANSPORT_RESET: u32 = 0;

const SHUTDOWN_F_RECEIVE: u32 = 1 << 0;
const SHUTDOWN_F_SEND: u32 = 1 << 1;

/// Operation codes from `struct virtio_vsock_hdr` (Virtio 1.2, 5.10.6).
pub mod op {
    pub const INVALID: u16 = 0;
    /// Connect operations.
    pub const REQUEST: u16 = 1;
    pub const RESPONSE: u16 = 2;
    pub const RST: u16 = 3;
    pub const SHUTDOWN: u16 = 4;
    /// Payload transfer.
    pub const RW: u16 = 5;
    /// Buffer-space management.
    pub const CREDIT_UPDATE: u16 = 6;
    pub const CREDIT_REQUEST: u16 = 7;
}

// ---- Driver resources ----

/// Queue size used when the device supports it (QEMU supports up to 1024).
const QUEUE_SIZE: u16 = 64;
const MAX_QUEUE_SIZE: u16 = QUEUE_SIZE;
/// One page per split-virtqueue area: 64 descriptors need 1 KiB, the rings
/// need 134 and 518 bytes, so a page covers all three with room to spare.
const QUEUE_PAGE_BYTES: usize = 4096;
/// Posted receive buffers.  Descriptor `n` always carries buffer `n`.
const RX_BUFFER_COUNT: usize = 8;
const RX_BUFFER_BYTES: usize = 4096;
const TX_BUFFER_BYTES: usize = 4096;
const EVENT_BUFFER_BYTES: usize = 16;
const MAX_CONNECTIONS: usize = 16;
/// First ephemeral local port handed out by `connect`.
const LOCAL_PORT_BASE: u32 = 1024;
/// Receive window advertised per flow: one packet payload (the driver hands
/// data to the caller immediately and keeps no queued receive data).
const LOCAL_BUF_ALLOC: u32 = (RX_BUFFER_BYTES - VIRTIO_VSOCK_HDR_BYTES) as u32;

const RESET_POLLS: u32 = 100_000;
/// Bring-up and packet submission run with interrupts disabled, so waits
/// time out on the TSC (~1 s at a few GHz) instead of the PIT tick counter.
const SUBMIT_TIMEOUT_CYCLES: u64 = 2_000_000_000;

#[inline]
fn timestamp() -> u64 {
    // SAFETY: RDTSC is available on every x86_64 CPU this kernel targets.
    unsafe { core::arch::x86_64::_rdtsc() }
}

// ---- Raw memory helpers ----
// Addresses come from this driver's DMA allocations or from mapped PCI BARs
// and are bounds-checked by the callers.

fn read_u16(address: u64) -> u16 {
    // SAFETY: address points at 2 readable bytes of DMA memory.
    unsafe { core::ptr::read_volatile(address as *const u16) }
}

fn read_u32(address: u64) -> u32 {
    // SAFETY: address points at 4 readable bytes of DMA memory.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn write_u16(address: u64, value: u16) {
    // SAFETY: address points at 2 writable bytes of DMA memory.
    unsafe { core::ptr::write_volatile(address as *mut u16, value) }
}

fn write_u32(address: u64, value: u32) {
    // SAFETY: address points at 4 writable bytes of DMA memory.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

fn write_u64(address: u64, value: u64) {
    // SAFETY: address points at 8 writable bytes of DMA memory.
    unsafe { core::ptr::write_volatile(address as *mut u64, value) }
}

// ---- virtio_vsock_hdr ----

/// On-the-wire size of `struct virtio_vsock_hdr` (packed, all fields little
/// endian).
pub const VIRTIO_VSOCK_HDR_BYTES: usize = 44;

/// Decoded `struct virtio_vsock_hdr`.
///
/// The wire structure is packed, so this type is a plain decoded value:
/// [`VirtioVsockHdr::parse`] and [`VirtioVsockHdr::write_to`] are the only
/// ways in and out and both bounds-check every field.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct VirtioVsockHdr {
    pub src_cid: u64,
    pub dst_cid: u64,
    pub src_port: u32,
    pub dst_port: u32,
    pub len: u32,
    pub type_: u16,
    pub op: u16,
    pub flags: u32,
    pub buf_alloc: u32,
    pub fwd_cnt: u32,
}

impl VirtioVsockHdr {
    /// Parse a header from the front of `bytes`; `None` when truncated.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < VIRTIO_VSOCK_HDR_BYTES {
            return None;
        }
        Some(Self {
            src_cid: read_le64(bytes, 0)?,
            dst_cid: read_le64(bytes, 8)?,
            src_port: read_le32(bytes, 16)?,
            dst_port: read_le32(bytes, 20)?,
            len: read_le32(bytes, 24)?,
            type_: read_le16(bytes, 28)?,
            op: read_le16(bytes, 30)?,
            flags: read_le32(bytes, 32)?,
            buf_alloc: read_le32(bytes, 36)?,
            fwd_cnt: read_le32(bytes, 40)?,
        })
    }

    /// Encode into `out`; returns the number of bytes written or `None`
    /// when `out` cannot hold a whole header.
    pub fn write_to(&self, out: &mut [u8]) -> Option<usize> {
        if out.len() < VIRTIO_VSOCK_HDR_BYTES {
            return None;
        }
        write_le64(out, 0, self.src_cid)?;
        write_le64(out, 8, self.dst_cid)?;
        write_le32(out, 16, self.src_port)?;
        write_le32(out, 20, self.dst_port)?;
        write_le32(out, 24, self.len)?;
        write_le16(out, 28, self.type_)?;
        write_le16(out, 30, self.op)?;
        write_le32(out, 32, self.flags)?;
        write_le32(out, 36, self.buf_alloc)?;
        write_le32(out, 40, self.fwd_cnt)?;
        Some(VIRTIO_VSOCK_HDR_BYTES)
    }
}

fn read_le16(bytes: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let field: [u8; 2] = bytes.get(offset..end)?.try_into().ok()?;
    Some(u16::from_le_bytes(field))
}

fn read_le32(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let field: [u8; 4] = bytes.get(offset..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(field))
}

fn read_le64(bytes: &[u8], offset: usize) -> Option<u64> {
    let end = offset.checked_add(8)?;
    let field: [u8; 8] = bytes.get(offset..end)?.try_into().ok()?;
    Some(u64::from_le_bytes(field))
}

fn write_le16(bytes: &mut [u8], offset: usize, value: u16) -> Option<()> {
    let end = offset.checked_add(2)?;
    bytes
        .get_mut(offset..end)?
        .copy_from_slice(&value.to_le_bytes());
    Some(())
}

fn write_le32(bytes: &mut [u8], offset: usize, value: u32) -> Option<()> {
    let end = offset.checked_add(4)?;
    bytes
        .get_mut(offset..end)?
        .copy_from_slice(&value.to_le_bytes());
    Some(())
}

fn write_le64(bytes: &mut [u8], offset: usize, value: u64) -> Option<()> {
    let end = offset.checked_add(8)?;
    bytes
        .get_mut(offset..end)?
        .copy_from_slice(&value.to_le_bytes());
    Some(())
}

// ---- DMA allocation ----

#[derive(Copy, Clone)]
struct DmaPage {
    cpu: u64,
    dma: u64,
}

/// A coherent DMA allocation that is returned to the allocator exactly once,
/// on drop, unless disarmed.  Held by the queues and buffers of a live
/// device, so an error path can never leak or double-free device memory.
struct DmaBuffer {
    page: DmaPage,
    bytes: usize,
    armed: bool,
}

impl DmaBuffer {
    fn allocate(bytes: usize) -> Result<Self, &'static str> {
        // SAFETY: the kernel DMA helper returns a zeroed, page-aligned,
        // kernel-owned coherent allocation.
        let (pointer, dma_address) =
            unsafe { dma::alloc_coherent(bytes) }.ok_or("DMA allocation failed")?;
        Ok(Self {
            page: DmaPage {
                cpu: pointer as u64,
                dma: dma_address,
            },
            bytes,
            armed: true,
        })
    }

    fn cpu(&self) -> u64 {
        self.page.cpu
    }

    fn dma(&self) -> u64 {
        self.page.dma
    }
}

impl Drop for DmaBuffer {
    fn drop(&mut self) {
        if self.armed && self.page.cpu != 0 {
            // SAFETY: the page came from `dma::alloc_coherent` with exactly
            // this length and is freed once.
            unsafe { dma::free_coherent(self.page.cpu as *mut u8, self.bytes) };
        }
    }
}

// ---- Split virtqueues ----

struct Queue {
    desc: DmaBuffer,
    avail: DmaBuffer,
    used: DmaBuffer,
    size: u16,
    avail_index: u16,
    used_seen: u16,
    notify_offset: u16,
}

impl Queue {
    fn allocate(size: u16) -> Result<Self, &'static str> {
        if size == 0 || !size.is_power_of_two() || size > MAX_QUEUE_SIZE {
            return Err("invalid virtqueue size");
        }
        Ok(Self {
            desc: DmaBuffer::allocate(QUEUE_PAGE_BYTES)?,
            avail: DmaBuffer::allocate(QUEUE_PAGE_BYTES)?,
            used: DmaBuffer::allocate(QUEUE_PAGE_BYTES)?,
            size,
            avail_index: 0,
            used_seen: 0,
            notify_offset: 0,
        })
    }

    /// Fill one descriptor with a single-buffer chain.
    fn write_descriptor(&self, index: u16, address: u64, length: u32, flags: u16) -> bool {
        if index >= self.size || length == 0 || address == 0 {
            return false;
        }
        let entry = match u64::from(index).checked_mul(16) {
            Some(offset) => self.desc.cpu() + offset,
            None => return false,
        };
        write_u64(entry, address);
        write_u32(entry + 8, length);
        write_u16(entry + 12, flags);
        write_u16(entry + 14, 0);
        true
    }

    /// Publish a descriptor head in the available ring.
    fn add_available(&mut self, head: u16) -> bool {
        if head >= self.size {
            return false;
        }
        let slot = u64::from(self.avail_index % self.size);
        write_u16(self.avail.cpu() + 4 + slot * 2, head);
        self.avail_index = self.avail_index.wrapping_add(1);
        // Ring entry before index: the device must never see a new index
        // pointing at a stale entry.
        fence(Ordering::SeqCst);
        write_u16(self.avail.cpu() + 2, self.avail_index);
        true
    }

    /// Consume one used-ring element, if the device published one.
    fn pop_used(&mut self) -> Option<(u32, u32)> {
        if self.size == 0 {
            return None;
        }
        let used_index = read_u16(self.used.cpu() + 2);
        if used_index == self.used_seen {
            return None;
        }
        // The device wrote the element before publishing the index; order
        // our reads after observing it.
        fence(Ordering::SeqCst);
        let slot = u64::from(self.used_seen % self.size);
        let id = read_u32(self.used.cpu() + 4 + slot * 8);
        let length = read_u32(self.used.cpu() + 8 + slot * 8);
        self.used_seen = self.used_seen.wrapping_add(1);
        Some((id, length))
    }

    /// Bounded wait for one used-ring element.
    fn wait_used(&mut self, limit: u64) -> Option<(u32, u32)> {
        let start = timestamp();
        loop {
            if let Some(entry) = self.pop_used() {
                return Some(entry);
            }
            if timestamp().wrapping_sub(start) > limit {
                return None;
            }
            core::hint::spin_loop();
        }
    }
}

/// Program a queue through the modern common configuration capability.
fn configure_queue(
    transport: &Transport,
    queue: &mut Queue,
    index: u16,
) -> Result<(), &'static str> {
    if queue.desc.dma() == 0 || queue.avail.dma() == 0 || queue.used.dma() == 0 {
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
    let size = QUEUE_SIZE.min(maximum);
    if size < 2 || !size.is_power_of_two() {
        return Err("virtqueue size unsupported");
    }
    if !transport.write16_common(COMMON_QUEUE_SIZE, size)
        || !transport.write64_common(COMMON_QUEUE_DESC, queue.desc.dma())
        || !transport.write64_common(COMMON_QUEUE_DRIVER, queue.avail.dma())
        || !transport.write64_common(COMMON_QUEUE_DEVICE, queue.used.dma())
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
    Ok(())
}

// ---- Modern virtio-pci transport ----

/// One BAR window of the device, backed by a mapped PCI memory BAR.
struct Transport {
    bars: [u64; 6],
    common: VirtioPciCap,
    notify: VirtioPciCap,
    device: VirtioPciCap,
    notify_multiplier: u32,
}

impl Transport {
    fn new(bars: [u64; 6], layout: VirtioPciLayout) -> Result<Self, &'static str> {
        let common = layout.common.ok_or("missing common capability")?;
        let notify = layout.notify.ok_or("missing notify capability")?;
        let device = layout.device.ok_or("missing device capability")?;
        // The fields used here end at QUEUE_USED_HI (offset 0x34 + 4).
        if common.length < 0x38 {
            return Err("common configuration capability too small");
        }
        if notify.length < 2 {
            return Err("notification capability too small");
        }
        if device.length < 8 {
            return Err("device configuration capability too small for guest_cid");
        }
        Ok(Self {
            bars,
            common,
            notify,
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
        mmio_write8(&self.bars, &self.common, offset, value).is_some()
    }

    fn write16_common(&self, offset: u64, value: u16) -> bool {
        mmio_write16(&self.bars, &self.common, offset, value).is_some()
    }

    fn write32_common(&self, offset: u64, value: u32) -> bool {
        mmio_write32(&self.bars, &self.common, offset, value).is_some()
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
    fn reset(&self, polls: u32) -> Result<(), &'static str> {
        if !self.write_status(0) {
            return Err("device status is not writable");
        }
        for _ in 0..polls {
            if self.status() == Some(0) {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("device reset timed out")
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
        let offset = match u64::from(notify_offset).checked_mul(u64::from(self.notify_multiplier)) {
            Some(offset) => offset,
            None => return false,
        };
        mmio_write16(&self.bars, &self.notify, offset, queue_index).is_some()
    }

    /// The guest context ID from the device configuration space.
    fn read_guest_cid(&self) -> Option<u64> {
        let low = u64::from(mmio_read32(&self.bars, &self.device, 0)?);
        let high = u64::from(mmio_read32(&self.bars, &self.device, 4)?);
        Some(low | (high << 32))
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        // Quiesce the device before any queue memory can be released.  This
        // runs before the queues (declared after the transport) are dropped.
        let _ = self.reset(RESET_POLLS);
    }
}

/// Resolve a capability-relative MMIO access against a mapped BAR.
fn capability_address(
    bars: &[u64; 6],
    capability: &VirtioPciCap,
    offset: u64,
    length: u64,
) -> Option<u64> {
    let base = *bars.get(capability.bar as usize)?;
    if base == 0 {
        return None;
    }
    let end = offset.checked_add(length)?;
    if end > u64::from(capability.length) {
        return None;
    }
    base.checked_add(offset)
}

fn mmio_read8(bars: &[u64; 6], capability: &VirtioPciCap, offset: u64) -> Option<u8> {
    let address = capability_address(bars, capability, offset, 1)?;
    // SAFETY: the address is inside a BAR mapped as MMIO by
    // `map_virtio_bars` and was bounds-checked against the capability.
    Some(unsafe { core::ptr::read_volatile(address as *const u8) })
}

fn mmio_read16(bars: &[u64; 6], capability: &VirtioPciCap, offset: u64) -> Option<u16> {
    let address = capability_address(bars, capability, offset, 2)?;
    // SAFETY: see `mmio_read8`; 16-bit access is aligned by the Virtio layout.
    Some(unsafe { core::ptr::read_volatile(address as *const u16) })
}

fn mmio_read32(bars: &[u64; 6], capability: &VirtioPciCap, offset: u64) -> Option<u32> {
    let address = capability_address(bars, capability, offset, 4)?;
    // SAFETY: see `mmio_read8`; 32-bit access is aligned by the Virtio layout.
    Some(unsafe { core::ptr::read_volatile(address as *const u32) })
}

fn mmio_write8(bars: &[u64; 6], capability: &VirtioPciCap, offset: u64, value: u8) -> Option<()> {
    let address = capability_address(bars, capability, offset, 1)?;
    // SAFETY: see `mmio_read8`.
    unsafe { core::ptr::write_volatile(address as *mut u8, value) };
    Some(())
}

fn mmio_write16(bars: &[u64; 6], capability: &VirtioPciCap, offset: u64, value: u16) -> Option<()> {
    let address = capability_address(bars, capability, offset, 2)?;
    // SAFETY: see `mmio_read8`.
    unsafe { core::ptr::write_volatile(address as *mut u16, value) };
    Some(())
}

fn mmio_write32(bars: &[u64; 6], capability: &VirtioPciCap, offset: u64, value: u32) -> Option<()> {
    let address = capability_address(bars, capability, offset, 4)?;
    // SAFETY: see `mmio_read8`.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) };
    Some(())
}

// ---- Driver state ----

#[derive(Copy, Clone)]
struct Connection {
    in_use: bool,
    local_port: u32,
    dst_cid: u64,
    dst_port: u32,
    connected: bool,
    peer_buf_alloc: u32,
    peer_fwd_cnt: u32,
    tx_cnt: u32,
    fwd_cnt: u32,
}

impl Connection {
    const EMPTY: Self = Self {
        in_use: false,
        local_port: 0,
        dst_cid: 0,
        dst_port: 0,
        connected: false,
        peer_buf_alloc: 0,
        peer_fwd_cnt: 0,
        tx_cnt: 0,
        fwd_cnt: 0,
    };
}

struct VsockDevice {
    // Declared first: dropping the device resets the transport before the
    // DMA buffers below are returned to the allocator.
    transport: Transport,
    guest_cid: u64,
    rx: Queue,
    tx: Queue,
    event: Queue,
    rx_buffers: DmaBuffer,
    tx_buffer: DmaBuffer,
    event_buffer: DmaBuffer,
    connections: [Connection; MAX_CONNECTIONS],
    next_port: u32,
    /// Set when the device misbehaved (timeout, corrupt used ring).  A buffer
    /// the device may still own is never reused afterwards.
    broken: bool,
}

/// The single piece of driver state; all access is serialized by this lock.
static VSOCK: Spinlock<Option<VsockDevice>> = Spinlock::new(None);

impl VsockDevice {
    /// Post receive buffer `slot` on the RX queue.
    fn post_rx(&mut self, slot: usize) -> bool {
        if slot >= RX_BUFFER_COUNT || slot >= self.rx.size as usize {
            return false;
        }
        let offset = match slot.checked_mul(RX_BUFFER_BYTES) {
            Some(offset) => offset as u64,
            None => return false,
        };
        let buffer_dma = match self.rx_buffers.dma().checked_add(offset) {
            Some(address) => address,
            None => return false,
        };
        if !self.rx.write_descriptor(
            slot as u16,
            buffer_dma,
            RX_BUFFER_BYTES as u32,
            DESC_F_WRITE,
        ) {
            return false;
        }
        if !self.rx.add_available(slot as u16) {
            return false;
        }
        self.transport.notify(RX_QUEUE, self.rx.notify_offset)
    }

    /// Post the single event buffer.
    fn post_event(&mut self) -> bool {
        if !self.event.write_descriptor(
            0,
            self.event_buffer.dma(),
            EVENT_BUFFER_BYTES as u32,
            DESC_F_WRITE,
        ) {
            return false;
        }
        if !self.event.add_available(0) {
            return false;
        }
        self.transport.notify(EVENT_QUEUE, self.event.notify_offset)
    }

    /// Hand the contents of the TX buffer to the device and wait, bounded,
    /// for it to be returned.
    fn submit_tx(&mut self, length: usize) -> bool {
        if self.broken || length == 0 || length > TX_BUFFER_BYTES {
            return false;
        }
        if !self
            .tx
            .write_descriptor(0, self.tx_buffer.dma(), length as u32, 0)
        {
            return false;
        }
        if !self.tx.add_available(0) {
            return false;
        }
        if !self.transport.notify(TX_QUEUE, self.tx.notify_offset) {
            self.broken = true;
            return false;
        }
        match self.tx.wait_used(SUBMIT_TIMEOUT_CYCLES) {
            Some((0, _)) => true,
            Some(_) => {
                // A used element for an id we never submitted: the ring is
                // corrupt, so never touch the buffer again.
                self.broken = true;
                false
            }
            None => {
                // The device may still own the TX buffer.
                self.broken = true;
                false
            }
        }
    }

    /// Copy a header plus payload into the TX buffer and submit it.
    fn tx_packet(&mut self, header: &VirtioVsockHdr, payload: &[u8]) -> bool {
        let total = match VIRTIO_VSOCK_HDR_BYTES.checked_add(payload.len()) {
            Some(total) if total <= TX_BUFFER_BYTES => total,
            _ => return false,
        };
        let mut header_bytes = [0u8; VIRTIO_VSOCK_HDR_BYTES];
        if header.write_to(&mut header_bytes) != Some(VIRTIO_VSOCK_HDR_BYTES) {
            return false;
        }
        let base = self.tx_buffer.cpu();
        // SAFETY: the TX buffer is a kernel-owned DMA allocation of
        // TX_BUFFER_BYTES and `total` was bounds-checked above.
        unsafe {
            core::ptr::copy_nonoverlapping(
                header_bytes.as_ptr(),
                base as *mut u8,
                VIRTIO_VSOCK_HDR_BYTES,
            );
            if !payload.is_empty() {
                core::ptr::copy_nonoverlapping(
                    payload.as_ptr(),
                    (base as *mut u8).add(VIRTIO_VSOCK_HDR_BYTES),
                    payload.len(),
                );
            }
        }
        self.submit_tx(total)
    }

    /// Drain completed event buffers and react to transport resets.
    fn poll_events(&mut self) {
        let mut rounds = 0u16;
        while rounds < self.event.size {
            rounds = rounds.saturating_add(1);
            let Some((id, length)) = self.event.pop_used() else {
                break;
            };
            if id != 0 {
                // The event queue only ever carries descriptor 0; anything
                // else means the device ring is corrupt.
                self.broken = true;
                break;
            }
            if length >= 4 {
                let event_id = read_u32(self.event_buffer.cpu());
                if event_id == VIRTIO_VSOCK_EVENT_TRANSPORT_RESET {
                    self.handle_transport_reset();
                }
            }
            let _ = self.post_event();
        }
    }

    fn handle_transport_reset(&mut self) {
        for connection in self.connections.iter_mut() {
            *connection = Connection::EMPTY;
        }
        if let Some(cid) = self.transport.read_guest_cid() {
            if valid_guest_cid(cid) {
                self.guest_cid = cid;
            }
        }
        serial::println("Virtio-Vsock: transport reset event, connections dropped");
    }

    fn connection_mut(&mut self, port: u32) -> Option<&mut Connection> {
        self.connections
            .iter_mut()
            .find(|connection| connection.in_use && connection.local_port == port)
    }

    fn connection_for(
        &mut self,
        src_cid: u64,
        src_port: u32,
        dst_port: u32,
    ) -> Option<&mut Connection> {
        self.connections.iter_mut().find(|connection| {
            connection.in_use
                && connection.local_port == dst_port
                && connection.dst_cid == src_cid
                && connection.dst_port == src_port
        })
    }

    fn allocate_port(&mut self) -> Option<u32> {
        for _ in 0..MAX_CONNECTIONS.saturating_mul(2) {
            let port = self.next_port;
            self.next_port = if port >= u32::MAX - 1 {
                LOCAL_PORT_BASE
            } else {
                port + 1
            };
            if port < LOCAL_PORT_BASE {
                continue;
            }
            if !self
                .connections
                .iter()
                .any(|connection| connection.in_use && connection.local_port == port)
            {
                return Some(port);
            }
        }
        None
    }

    fn send_credit_update(&mut self, port: u32) {
        if self.broken {
            return;
        }
        let guest_cid = self.guest_cid;
        let header = {
            let Some(connection) = self.connection_mut(port) else {
                return;
            };
            if !connection.in_use {
                return;
            }
            VirtioVsockHdr {
                src_cid: guest_cid,
                dst_cid: connection.dst_cid,
                src_port: connection.local_port,
                dst_port: connection.dst_port,
                len: 0,
                type_: VIRTIO_VSOCK_TYPE_STREAM,
                op: op::CREDIT_UPDATE,
                flags: 0,
                buf_alloc: LOCAL_BUF_ALLOC,
                fwd_cnt: connection.fwd_cnt,
            }
        };
        let _ = self.tx_packet(&header, &[]);
    }

    /// Handle one received packet.  Returns `Some(bytes)` when payload was
    /// copied into `out`.
    fn handle_rx_packet(
        &mut self,
        packet: &[u8],
        used_length: usize,
        out: &mut [u8],
    ) -> Option<usize> {
        let length = used_length.min(packet.len());
        let header = VirtioVsockHdr::parse(packet.get(..length)?)?;
        if header.dst_cid != self.guest_cid || header.type_ != VIRTIO_VSOCK_TYPE_STREAM {
            return None;
        }
        let payload_length = header.len as usize;
        if VIRTIO_VSOCK_HDR_BYTES.checked_add(payload_length)? > length {
            // The device claimed more payload than it wrote.
            return None;
        }
        match header.op {
            op::RW => {
                let (local_port, copied) = {
                    let connection =
                        self.connection_for(header.src_cid, header.src_port, header.dst_port)?;
                    connection.peer_buf_alloc = header.buf_alloc;
                    connection.peer_fwd_cnt = header.fwd_cnt;
                    let copied = payload_length.min(out.len());
                    let payload = packet
                        .get(VIRTIO_VSOCK_HDR_BYTES..VIRTIO_VSOCK_HDR_BYTES.checked_add(copied)?)?;
                    out.get_mut(..copied)?.copy_from_slice(payload);
                    // Reclaim the whole payload, even when the caller's
                    // buffer was too small and the tail was discarded.
                    connection.fwd_cnt = connection.fwd_cnt.wrapping_add(payload_length as u32);
                    (connection.local_port, copied)
                };
                self.send_credit_update(local_port);
                if copied == 0 {
                    None
                } else {
                    Some(copied)
                }
            }
            op::RESPONSE => {
                if let Some(connection) =
                    self.connection_for(header.src_cid, header.src_port, header.dst_port)
                {
                    connection.connected = true;
                    connection.peer_buf_alloc = header.buf_alloc;
                    connection.peer_fwd_cnt = header.fwd_cnt;
                }
                None
            }
            op::REQUEST => {
                // No listening socket API exists, so refuse the connection
                // the way the spec requires: RST with the addresses swapped.
                let reply = VirtioVsockHdr {
                    src_cid: self.guest_cid,
                    dst_cid: header.src_cid,
                    src_port: header.dst_port,
                    dst_port: header.src_port,
                    len: 0,
                    type_: VIRTIO_VSOCK_TYPE_STREAM,
                    op: op::RST,
                    flags: 0,
                    buf_alloc: LOCAL_BUF_ALLOC,
                    fwd_cnt: 0,
                };
                let _ = self.tx_packet(&reply, &[]);
                None
            }
            op::RST => {
                if let Some(connection) =
                    self.connection_for(header.src_cid, header.src_port, header.dst_port)
                {
                    *connection = Connection::EMPTY;
                }
                None
            }
            op::SHUTDOWN => {
                if let Some(connection) =
                    self.connection_for(header.src_cid, header.src_port, header.dst_port)
                {
                    connection.connected = false;
                }
                None
            }
            op::CREDIT_UPDATE | op::CREDIT_REQUEST => {
                let local_port = {
                    let connection =
                        self.connection_for(header.src_cid, header.src_port, header.dst_port)?;
                    connection.peer_buf_alloc = header.buf_alloc;
                    connection.peer_fwd_cnt = header.fwd_cnt;
                    connection.local_port
                };
                if header.op == op::CREDIT_REQUEST {
                    self.send_credit_update(local_port);
                }
                None
            }
            _ => None,
        }
    }

    fn recv(&mut self, out: &mut [u8]) -> Option<usize> {
        if self.broken {
            return None;
        }
        self.poll_events();
        let mut rounds = 0u16;
        while rounds < self.rx.size {
            rounds = rounds.saturating_add(1);
            let Some((id, used_length)) = self.rx.pop_used() else {
                break;
            };
            let slot = id as usize;
            if slot >= RX_BUFFER_COUNT || slot >= self.rx.size as usize {
                // A descriptor we never posted means the used ring is
                // corrupt; stop trusting device DMA ownership.
                self.broken = true;
                break;
            }
            let offset = match slot.checked_mul(RX_BUFFER_BYTES) {
                Some(offset) => offset as u64,
                None => continue,
            };
            let base = match self.rx_buffers.cpu().checked_add(offset) {
                Some(address) => address,
                None => continue,
            };
            // SAFETY: slot is inside the RX buffer allocation and the device
            // just returned this buffer through the used ring, so it no
            // longer writes to it.  The slice is used only in this iteration.
            let packet = unsafe { core::slice::from_raw_parts(base as *const u8, RX_BUFFER_BYTES) };
            let result = self.handle_rx_packet(packet, used_length as usize, out);
            let _ = self.post_rx(slot);
            if result.is_some() {
                return result;
            }
        }
        None
    }

    fn connect(&mut self, cid: u64, port: u32) -> Option<u32> {
        // The upper 32 CID bits are reserved and zeroed (Virtio 1.2, 5.10.6).
        if self.broken || cid == 0 || cid >> 32 != 0 || port == 0 {
            return None;
        }
        self.poll_events();
        let local_port = self.allocate_port()?;
        let slot = self
            .connections
            .iter()
            .position(|connection| !connection.in_use)?;
        self.connections[slot] = Connection {
            in_use: true,
            local_port,
            dst_cid: cid,
            dst_port: port,
            connected: false,
            peer_buf_alloc: 0,
            peer_fwd_cnt: 0,
            tx_cnt: 0,
            fwd_cnt: 0,
        };
        let header = VirtioVsockHdr {
            src_cid: self.guest_cid,
            dst_cid: cid,
            src_port: local_port,
            dst_port: port,
            len: 0,
            type_: VIRTIO_VSOCK_TYPE_STREAM,
            op: op::REQUEST,
            flags: 0,
            buf_alloc: LOCAL_BUF_ALLOC,
            fwd_cnt: 0,
        };
        if !self.tx_packet(&header, &[]) {
            self.connections[slot] = Connection::EMPTY;
            return None;
        }
        Some(local_port)
    }

    fn send(&mut self, port: u32, data: &[u8]) -> usize {
        if self.broken || data.is_empty() {
            return 0;
        }
        let guest_cid = self.guest_cid;
        let (header, payload) = {
            let Some(connection) = self.connection_mut(port) else {
                return 0;
            };
            if !connection.connected {
                return 0;
            }
            // peer_free = peer_buf_alloc - (tx_cnt - peer_fwd_cnt)
            let free = connection
                .peer_buf_alloc
                .wrapping_sub(connection.tx_cnt.wrapping_sub(connection.peer_fwd_cnt))
                as usize;
            let payload = data
                .len()
                .min(free)
                .min(TX_BUFFER_BYTES - VIRTIO_VSOCK_HDR_BYTES);
            if payload == 0 {
                return 0;
            }
            let header = VirtioVsockHdr {
                src_cid: guest_cid,
                dst_cid: connection.dst_cid,
                src_port: connection.local_port,
                dst_port: connection.dst_port,
                len: payload as u32,
                type_: VIRTIO_VSOCK_TYPE_STREAM,
                op: op::RW,
                flags: 0,
                buf_alloc: LOCAL_BUF_ALLOC,
                fwd_cnt: connection.fwd_cnt,
            };
            (header, payload)
        };
        if !self.tx_packet(&header, &data[..payload]) {
            return 0;
        }
        if let Some(connection) = self.connection_mut(port) {
            connection.tx_cnt = connection.tx_cnt.wrapping_add(payload as u32);
        }
        payload
    }

    fn close(&mut self, port: u32) {
        if self.broken {
            return;
        }
        let guest_cid = self.guest_cid;
        let header = {
            let Some(connection) = self.connection_mut(port) else {
                return;
            };
            VirtioVsockHdr {
                src_cid: guest_cid,
                dst_cid: connection.dst_cid,
                src_port: connection.local_port,
                dst_port: connection.dst_port,
                len: 0,
                type_: VIRTIO_VSOCK_TYPE_STREAM,
                op: if connection.connected {
                    op::SHUTDOWN
                } else {
                    op::RST
                },
                flags: if connection.connected {
                    SHUTDOWN_F_RECEIVE | SHUTDOWN_F_SEND
                } else {
                    0
                },
                buf_alloc: LOCAL_BUF_ALLOC,
                fwd_cnt: connection.fwd_cnt,
            }
        };
        let _ = self.tx_packet(&header, &[]);
        if let Some(connection) = self.connection_mut(port) {
            *connection = Connection::EMPTY;
        }
    }
}

fn valid_guest_cid(cid: u64) -> bool {
    // The upper 32 bits are reserved and zeroed, and 0/1/2/0xffffffff are
    // reserved CIDs (Virtio 1.2, 5.10.4).
    cid >> 32 == 0 && !matches!(cid as u32, 0 | 1 | 2 | u32::MAX)
}

// ---- PCI bring-up ----

fn read_pci_config(device: &pci::PciDevice) -> [u8; 256] {
    let mut config = [0u8; 256];
    let mut offset = 0usize;
    while offset < config.len() {
        let value = pci::read_config_u32(device.bus, device.slot, device.func, offset as u8);
        match config.get_mut(offset..offset + 4) {
            Some(field) => field.copy_from_slice(&value.to_le_bytes()),
            None => break,
        }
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

fn map_virtio_bars(
    device: &pci::PciDevice,
    layout: VirtioPciLayout,
) -> Result<[u64; 6], &'static str> {
    let mut bars = [0u64; 6];
    for capability in [layout.common, layout.notify, layout.device]
        .into_iter()
        .flatten()
    {
        let index = capability.bar as usize;
        if index >= bars.len() || raw_bar(device, index) & 1 != 0 {
            return Err("Virtio capability is not in an MMIO BAR");
        }
        let base = device.bar_addr_64(index);
        if base == 0 || capability.length == 0 {
            return Err("Virtio MMIO BAR is unavailable");
        }
        let start = base
            .checked_add(capability.offset as u64)
            .ok_or("Virtio MMIO offset overflow")?;
        vmm::map_mmio_range(start, capability.length as usize)?;
        bars[index] = base;
    }
    Ok(bars)
}

/// Clear PCI bus-master enable after a failed bring-up.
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

fn bring_up(device: &pci::PciDevice) -> Result<VsockDevice, &'static str> {
    match bring_up_inner(device) {
        Ok(vsock) => Ok(vsock),
        Err(reason) => {
            disable_bus_mastering(device);
            Err(reason)
        }
    }
}

fn bring_up_inner(device: &pci::PciDevice) -> Result<VsockDevice, &'static str> {
    pci::enable_bus_mastering(device.bus, device.slot, device.func);
    let config = read_pci_config(device);
    let layout = parse_pci_capabilities(&config);
    if !layout.complete() {
        return Err("Virtio modern PCI capabilities incomplete");
    }
    let bars = map_virtio_bars(device, layout)?;
    let transport = Transport::new(bars, layout)?;

    transport.reset(RESET_POLLS)?;
    if !transport.write_status(VIRTIO_PCI_STATUS_ACKNOWLEDGE) {
        return Err("device status write failed");
    }
    if !transport.write_status(VIRTIO_PCI_STATUS_ACKNOWLEDGE | VIRTIO_PCI_STATUS_DRIVER) {
        return Err("device status write failed");
    }

    let offered = transport
        .device_features()
        .ok_or("device feature read failed")?;
    if offered & (1u64 << VIRTIO_F_VERSION_1) == 0 {
        return Err("device is not a modern virtio device");
    }
    let mut wanted = 1u64 << VIRTIO_F_VERSION_1;
    if offered & (1u64 << VIRTIO_VSOCK_F_STREAM) != 0 {
        wanted |= 1u64 << VIRTIO_VSOCK_F_STREAM;
    }
    // SEQPACKET is deliberately not accepted: this driver only frames
    // stream packets.
    if !transport.set_driver_features(wanted) {
        return Err("driver feature write failed");
    }
    let status = transport.status().ok_or("device status read failed")?;
    if !transport.write_status(status | VIRTIO_PCI_STATUS_FEATURES_OK) {
        return Err("FEATURES_OK write failed");
    }
    if transport.status().ok_or("device status read failed")? & VIRTIO_PCI_STATUS_FEATURES_OK == 0 {
        return Err("device rejected the negotiated features");
    }
    if transport
        .read16_common(COMMON_NUM_QUEUES)
        .ok_or("queue count read failed")?
        < 3
    {
        return Err("device does not expose the three vsock virtqueues");
    }

    let mut rx = Queue::allocate(QUEUE_SIZE)?;
    let mut tx = Queue::allocate(QUEUE_SIZE)?;
    let mut event = Queue::allocate(QUEUE_SIZE)?;
    let rx_buffers = DmaBuffer::allocate(RX_BUFFER_COUNT * RX_BUFFER_BYTES)?;
    let tx_buffer = DmaBuffer::allocate(TX_BUFFER_BYTES)?;
    let event_buffer = DmaBuffer::allocate(EVENT_BUFFER_BYTES)?;

    configure_queue(&transport, &mut rx, RX_QUEUE)?;
    configure_queue(&transport, &mut tx, TX_QUEUE)?;
    configure_queue(&transport, &mut event, EVENT_QUEUE)?;
    if rx.size < RX_BUFFER_COUNT as u16 {
        return Err("RX virtqueue is too small for the receive pool");
    }

    let guest_cid = transport
        .read_guest_cid()
        .ok_or("guest CID is not readable")?;
    if !valid_guest_cid(guest_cid) {
        return Err("device reported a reserved guest CID");
    }

    let status = transport.status().ok_or("device status read failed")?;
    if !transport.write_status(status | VIRTIO_PCI_STATUS_DRIVER_OK) {
        return Err("DRIVER_OK write failed");
    }
    let final_status = transport.status().ok_or("device status read failed")?;
    if final_status & (VIRTIO_PCI_STATUS_FAILED | VIRTIO_PCI_STATUS_NEEDS_RESET) != 0 {
        return Err("device failed after DRIVER_OK");
    }

    let mut vsock = VsockDevice {
        transport,
        guest_cid,
        rx,
        tx,
        event,
        rx_buffers,
        tx_buffer,
        event_buffer,
        connections: [Connection::EMPTY; MAX_CONNECTIONS],
        next_port: LOCAL_PORT_BASE,
        broken: false,
    };
    for slot in 0..RX_BUFFER_COUNT {
        if !vsock.post_rx(slot) {
            return Err("RX buffer could not be posted");
        }
    }
    if !vsock.post_event() {
        return Err("event buffer could not be posted");
    }
    Ok(vsock)
}

// ---- Public device API ----

/// Probe and initialize the virtio-vsock device, if present.
pub fn init() {
    if VSOCK.lock().is_some() {
        return;
    }
    let Some(device) = pci::find_device(VIRTIO_VENDOR, VIRTIO_VSOCK_MODERN_DEVICE) else {
        if pci::find_device(VIRTIO_VENDOR, VIRTIO_VSOCK_LEGACY_DEVICE).is_some() {
            serial::println("Virtio-Vsock: legacy transport is not supported");
        }
        return;
    };
    match bring_up(&device) {
        Ok(vsock) => {
            let address = ((device.bus as u64) << 16)
                | ((device.slot as u64) << 11)
                | ((device.func as u64) << 8);
            serial::print("Virtio-Vsock: socket device online, guest CID ");
            serial::print_u64(vsock.guest_cid);
            serial::print(", PCI ");
            serial::print_hex(address);
            serial::println(", RX/TX/event queues ready");
            // A socket device is a communication endpoint; Network is the
            // closest existing PurpleDetect category.
            let _ = purple_detect::register(
                purple_detect::DeviceCategory::Network,
                "VSOCK",
                "Red Hat",
                "Virtio Socket Device",
                "PCI",
                address,
                device.irq_line,
                purple_detect::DeviceState::Active,
            );
            *VSOCK.lock() = Some(vsock);
        }
        Err(reason) => {
            serial::print("Virtio-Vsock: unavailable: ");
            serial::println(reason);
        }
    }
}

pub fn is_ready() -> bool {
    VSOCK.lock().is_some()
}

/// Connect a stream socket to `cid:port`.
///
/// Sends `VIRTIO_VSOCK_OP_REQUEST` and returns the local port allocated for
/// the flow, or `None` when the device is unavailable or the request could
/// not be transmitted.  The peer's `RESPONSE`/`RST` is processed by
/// [`recv`]; [`send`] only accepts data once the connection is established.
pub fn connect(cid: u64, port: u32) -> Option<u32> {
    VSOCK.lock().as_mut()?.connect(cid, port)
}

/// Send `data` on the flow identified by local `port`.  Returns the number
/// of payload bytes accepted (0 when the flow is unknown, not yet connected,
/// out of peer buffer space, or the device failed).  At most one packet is
/// sent per call; retry with the remaining slice to send more.
pub fn send(port: u32, data: &[u8]) -> usize {
    let mut guard = VSOCK.lock();
    match guard.as_mut() {
        Some(vsock) => vsock.send(port, data),
        None => 0,
    }
}

/// Receive one packet payload into `buf`.
///
/// Returns `Some(bytes)` when payload was copied, or `None` when no payload
/// is pending.  Control packets (`RESPONSE`, `RST`, credit updates, events)
/// are processed as a side effect even when `None` is returned, so an empty
/// buffer can be used to pump the connection state.
pub fn recv(buf: &mut [u8]) -> Option<usize> {
    VSOCK.lock().as_mut()?.recv(buf)
}

/// Shut down the flow identified by local `port` and release its slot.
pub fn close(port: u32) {
    if let Some(vsock) = VSOCK.lock().as_mut() {
        vsock.close(port);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_header() -> VirtioVsockHdr {
        VirtioVsockHdr {
            src_cid: 3,
            dst_cid: 2,
            src_port: 1024,
            dst_port: 5000,
            len: 7,
            type_: VIRTIO_VSOCK_TYPE_STREAM,
            op: op::RW,
            flags: 0,
            buf_alloc: 4096,
            fwd_cnt: 11,
        }
    }

    #[test]
    fn header_round_trips_through_the_wire_format() {
        let header = sample_header();
        let mut bytes = [0u8; VIRTIO_VSOCK_HDR_BYTES];
        assert_eq!(header.write_to(&mut bytes), Some(VIRTIO_VSOCK_HDR_BYTES));
        assert_eq!(VirtioVsockHdr::parse(&bytes), Some(header));
    }

    #[test]
    fn truncated_headers_and_buffers_are_rejected() {
        assert_eq!(VirtioVsockHdr::parse(&[]), None);
        assert_eq!(
            VirtioVsockHdr::parse(&[0u8; VIRTIO_VSOCK_HDR_BYTES - 1]),
            None
        );
        let mut short = [0u8; VIRTIO_VSOCK_HDR_BYTES - 1];
        assert_eq!(sample_header().write_to(&mut short), None);
    }

    #[test]
    fn reserved_guest_cids_are_rejected() {
        for cid in [0u64, 1, 2, 0xffff_ffff, u64::MAX, 1 << 32] {
            assert!(!valid_guest_cid(cid));
        }
        assert!(valid_guest_cid(3));
    }
}
