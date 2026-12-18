//! Native Virtio-IOMMU driver (virtio device ID 23, PCI `1AF4:1057`).
//!
//! Drives a modern (PCI capability based) virtio-iommu device through its
//! request queue (0) and event queue (1).  It implements the request and
//! response protocol from the virtio specification, section 5.13:
//! ATTACH, MAP, UNMAP and PROBE requests with their status codes, plus fault
//! reporting from the event queue.
//!
//! The device performs the actual translation.  This driver validates every
//! request against the device configuration it read at init (`page_size_mask`,
//! `input_range`, `domain_range`, `probe_size`) and keeps the endpoint to
//! domain bookkeeping needed by [`attach`], [`map`] and [`unmap`].
//!
//! Endpoint IDs on PCI are requestor IDs (`bus << 8 | slot << 3 | function`);
//! [`endpoint_id`] builds them.

use crate::drivers::{dma, pci, purple_detect, serial};
use crate::mm::vmm;
use crate::sync::Spinlock;
use ::aegis3d::virtio_gpu::{
    parse_pci_capabilities, QueueRequest, VirtioMmio, VirtioPciCap, VirtioPciModern, DESC_F_NEXT,
    DESC_F_WRITE,
};
use core::sync::atomic::{fence, Ordering};

/// PCI vendor ID of every virtio device.
pub const VIRTIO_IOMMU_VENDOR: u16 = 0x1af4;
/// PCI device ID of virtio-iommu: `0x1040 + VIRTIO_ID_IOMMU (23)`.
pub const VIRTIO_IOMMU_DEVICE: u16 = 0x1057;

/// MAP flag: read access is allowed.
pub const MAP_F_READ: u32 = 1 << 0;
/// MAP flag: write access is allowed.
pub const MAP_F_WRITE: u32 = 1 << 1;
/// MAP flag: the range is memory-mapped I/O (needs `VIRTIO_IOMMU_F_MMIO`).
pub const MAP_F_MMIO: u32 = 1 << 2;
const MAP_FLAG_MASK: u32 = MAP_F_READ | MAP_F_WRITE | MAP_F_MMIO;

// Feature bits (virtio_iommu.h).
const F_INPUT_RANGE: u32 = 0;
const F_DOMAIN_RANGE: u32 = 1;
const F_MAP_UNMAP: u32 = 2;
const F_PROBE: u32 = 4;
const F_MMIO: u32 = 5;
const VIRTIO_F_VERSION_1: u32 = 32;
const SUPPORTED_FEATURES: u64 = (1u64 << F_INPUT_RANGE)
    | (1u64 << F_DOMAIN_RANGE)
    | (1u64 << F_MAP_UNMAP)
    | (1u64 << F_PROBE)
    | (1u64 << F_MMIO);

// Request types.
const T_ATTACH: u8 = 0x01;
const T_MAP: u8 = 0x03;
const T_UNMAP: u8 = 0x04;
const T_PROBE: u8 = 0x05;

// Request status codes.
const S_OK: u8 = 0x00;
const S_IOERR: u8 = 0x01;
const S_UNSUPP: u8 = 0x02;
const S_DEVERR: u8 = 0x03;
const S_INVAL: u8 = 0x04;
const S_RANGE: u8 = 0x05;
const S_NOENT: u8 = 0x06;
const S_FAULT: u8 = 0x07;
const S_NOMEM: u8 = 0x08;

// Probe property types.
const PROBE_T_NONE: u16 = 0;
const PROBE_T_RESV_MEM: u16 = 1;
const PROBE_T_MASK: u16 = 0x0fff;
const RESV_MEM_T_RESERVED: u8 = 0;
const RESV_MEM_T_MSI: u8 = 1;

// Fault report fields.
const FAULT_R_DOMAIN: u8 = 1;
const FAULT_R_MAPPING: u8 = 2;

// Device configuration offsets (struct virtio_iommu_config).
const CONFIG_PAGE_SIZE_MASK: u64 = 0x00;
const CONFIG_INPUT_RANGE_START: u64 = 0x08;
const CONFIG_INPUT_RANGE_END: u64 = 0x10;
const CONFIG_DOMAIN_RANGE_START: u64 = 0x18;
const CONFIG_DOMAIN_RANGE_END: u64 = 0x1c;
const CONFIG_PROBE_SIZE: u64 = 0x20;
/// `page_size_mask`, both ranges, `probe_size`, `bypass` and its padding.
const CONFIG_BYTES: u32 = 0x28;

const REQUEST_QUEUE: u16 = 0;
const EVENT_QUEUE: u16 = 1;
const REQUEST_QUEUE_SIZE: u16 = 16;
const EVENT_QUEUE_SIZE: u16 = 8;

/// One DMA page per descriptor/available/used ring.
const QUEUE_RING_BYTES: usize = 4096;
/// Request and response share one page, split at the response offset.
const REQUEST_BUFFER_BYTES: usize = 4096;
const RESPONSE_OFFSET: usize = 2048;
const REQUEST_CAPACITY: usize = RESPONSE_OFFSET;
const RESPONSE_CAPACITY: usize = REQUEST_BUFFER_BYTES - RESPONSE_OFFSET;
const EVENT_BUFFER_BYTES: usize = 4096;
const EVENT_SLOT_BYTES: usize = 32;
const FAULT_REPORT_BYTES: usize = 24;

const REQ_TAIL_LEN: usize = 4;
const MAX_REQUEST_BYTES: usize = 128;
const MAX_PROBE_PROPERTIES: usize = 64;
const MAX_ENDPOINTS: usize = 16;
/// Sanity bound for a virtio PCI capability window before mapping it.
const MAX_MMIO_CAP_BYTES: u32 = 0x10000;

const SUBMIT_TIMEOUT_CYCLES: u64 = 2_000_000_000;
const DEVICE_RESET_POLL_LIMIT: u32 = 100_000;

#[inline]
fn timestamp() -> u64 {
    // SAFETY: RDTSC is available on every x86_64 CPU this kernel targets.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/* =========================================================================
 * MMIO access and validation
 * ========================================================================= */

fn mmio_read8(address: u64) -> u8 {
    // SAFETY: address lies inside a BAR mapped PAGE_MMIO by `map_virtio_bars`.
    unsafe { core::ptr::read_volatile(address as *const u8) }
}

fn mmio_read16(address: u64) -> u16 {
    // SAFETY: see `mmio_read8`; the Virtio layout aligns 16-bit accesses.
    unsafe { core::ptr::read_volatile(address as *const u16) }
}

fn mmio_read32(address: u64) -> u32 {
    // SAFETY: see `mmio_read8`; the Virtio layout aligns 32-bit accesses.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn mmio_write8(address: u64, value: u8) {
    // SAFETY: see `mmio_read8`.
    unsafe { core::ptr::write_volatile(address as *mut u8, value) }
}

fn mmio_write16(address: u64, value: u16) {
    // SAFETY: see `mmio_read8`.
    unsafe { core::ptr::write_volatile(address as *mut u16, value) }
}

fn mmio_write32(address: u64, value: u32) {
    // SAFETY: see `mmio_read8`.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

struct KernelMmio {
    bars: [u64; 6],
}

impl KernelMmio {
    fn address(&self, bar: u8, offset: u64) -> Option<u64> {
        let base = *self.bars.get(bar as usize)?;
        if base == 0 {
            return None;
        }
        base.checked_add(offset)
    }
}

impl VirtioMmio for KernelMmio {
    fn read8(&mut self, bar: u8, offset: u64) -> u8 {
        self.address(bar, offset).map(mmio_read8).unwrap_or(0)
    }

    fn read16(&mut self, bar: u8, offset: u64) -> u16 {
        self.address(bar, offset).map(mmio_read16).unwrap_or(0)
    }

    fn read32(&mut self, bar: u8, offset: u64) -> u32 {
        self.address(bar, offset).map(mmio_read32).unwrap_or(0)
    }

    fn write8(&mut self, bar: u8, offset: u64, value: u8) {
        if let Some(address) = self.address(bar, offset) {
            mmio_write8(address, value);
        }
    }

    fn write16(&mut self, bar: u8, offset: u64, value: u16) {
        if let Some(address) = self.address(bar, offset) {
            mmio_write16(address, value);
        }
    }

    fn write32(&mut self, bar: u8, offset: u64, value: u32) {
        if let Some(address) = self.address(bar, offset) {
            mmio_write32(address, value);
        }
    }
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

/// Clear PCI bus-master enable after a failed bring-up.  Only the command word
/// is written, so the error status bits are left untouched.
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

/// Validate one virtio PCI capability before trusting any offset in it.
fn validate_capability(
    device: &pci::PciDevice,
    capability: VirtioPciCap,
    minimum_length: u32,
) -> Result<(), &'static str> {
    if !capability.is_valid() {
        return Err("Malformed virtio PCI capability");
    }
    if capability.bar as usize >= 6 {
        return Err("Virtio capability BAR out of range");
    }
    if raw_bar(device, capability.bar as usize) & 1 != 0 {
        return Err("Virtio capability is not in an MMIO BAR");
    }
    if capability.length < minimum_length {
        return Err("Virtio capability is too small");
    }
    if capability.length > MAX_MMIO_CAP_BYTES {
        return Err("Virtio capability length is implausible");
    }
    if capability.offset.checked_add(capability.length).is_none() {
        return Err("Virtio capability range overflows");
    }
    let base = device.bar_addr_64(capability.bar as usize);
    if base == 0 {
        return Err("Virtio MMIO BAR is unavailable");
    }
    base.checked_add(capability.offset as u64)
        .ok_or("Virtio MMIO offset overflow")?;
    Ok(())
}

fn map_virtio_bars(
    device: &pci::PciDevice,
    layout: ::aegis3d::virtio_gpu::VirtioPciLayout,
) -> Result<KernelMmio, &'static str> {
    let mut bars = [0u64; 6];
    // (capability, minimum bytes this driver accesses)
    let capabilities = [
        (layout.common, 0x3c),
        (layout.notify, 2),
        (layout.isr, 1),
        (layout.device, CONFIG_BYTES),
    ];
    for (capability, minimum_length) in capabilities {
        let Some(capability) = capability else {
            continue;
        };
        validate_capability(device, capability, minimum_length)?;
        let index = capability.bar as usize;
        let base = device.bar_addr_64(index);
        let start = base
            .checked_add(capability.offset as u64)
            .ok_or("Virtio MMIO offset overflow")?;
        vmm::map_mmio_range(start, capability.length as usize)?;
        bars[index] = base;
    }
    Ok(KernelMmio { bars })
}

/* =========================================================================
 * DMA helpers
 * ========================================================================= */

#[derive(Copy, Clone, Default)]
struct DmaPage {
    cpu: u64,
    dma: u64,
}

fn allocate_dma(bytes: usize) -> Option<DmaPage> {
    // SAFETY: the kernel DMA helper returns a zeroed, page-aligned,
    // kernel-owned coherent allocation.
    let (pointer, dma) = unsafe { dma::alloc_coherent(bytes) }?;
    Some(DmaPage {
        cpu: pointer as u64,
        dma,
    })
}

fn free_dma(page: DmaPage, bytes: usize) {
    if page.cpu != 0 {
        // SAFETY: page came from `allocate_dma` with the same size and is
        // freed exactly once by its owner.
        unsafe { dma::free_coherent(page.cpu as *mut u8, bytes) };
    }
}

/// Frees a DMA allocation on every error path unless disarmed.
struct DmaBuffer {
    page: DmaPage,
    bytes: usize,
    armed: bool,
}

impl DmaBuffer {
    fn allocate(bytes: usize) -> Option<Self> {
        let page = allocate_dma(bytes)?;
        Some(Self {
            page,
            bytes,
            armed: true,
        })
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for DmaBuffer {
    fn drop(&mut self) {
        if self.armed {
            free_dma(self.page, self.bytes);
        }
    }
}

fn read_u8(address: u64) -> u8 {
    // SAFETY: address is inside kernel-owned DMA memory.
    unsafe { core::ptr::read_volatile(address as *const u8) }
}

fn read_u16(address: u64) -> u16 {
    // SAFETY: see `read_u8`; callers pass aligned ring fields.
    unsafe { core::ptr::read_volatile(address as *const u16) }
}

fn read_u32(address: u64) -> u32 {
    // SAFETY: see `read_u8`; callers pass aligned ring fields.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn read_u64(address: u64) -> u64 {
    // SAFETY: see `read_u8`; callers pass aligned request fields.
    unsafe { core::ptr::read_volatile(address as *const u64) }
}

fn write_u16(address: u64, value: u16) {
    // SAFETY: see `read_u8`; callers pass aligned ring fields.
    unsafe { core::ptr::write_volatile(address as *mut u16, value) }
}

fn write_u32(address: u64, value: u32) {
    // SAFETY: see `read_u8`; callers pass aligned ring fields.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

fn write_u64(address: u64, value: u64) {
    // SAFETY: see `read_u8`; callers pass aligned descriptor fields.
    unsafe { core::ptr::write_volatile(address as *mut u64, value) }
}

/* =========================================================================
 * Split virtqueue
 * ========================================================================= */

/// A split virtqueue backed by DMA memory.
///
/// Requests are serialized by the driver lock, so the request queue always
/// uses descriptor chain 0 -> 1 and only waits for completion before reuse.
/// The event queue keeps every descriptor posted and recycles them.
struct SplitQueue {
    desc: DmaPage,
    avail: DmaPage,
    used: DmaPage,
    size: u16,
    avail_index: u16,
    used_seen: u16,
}

impl SplitQueue {
    fn allocate(size: u16) -> Result<Self, &'static str> {
        if size == 0 || !size.is_power_of_two() || size > 64 {
            return Err("Invalid virtqueue size");
        }
        let desc = allocate_dma(QUEUE_RING_BYTES).ok_or("DMA allocation failed")?;
        let avail = match allocate_dma(QUEUE_RING_BYTES) {
            Some(page) => page,
            None => {
                free_dma(desc, QUEUE_RING_BYTES);
                return Err("DMA allocation failed");
            }
        };
        let used = match allocate_dma(QUEUE_RING_BYTES) {
            Some(page) => page,
            None => {
                free_dma(desc, QUEUE_RING_BYTES);
                free_dma(avail, QUEUE_RING_BYTES);
                return Err("DMA allocation failed");
            }
        };
        // Polling driver: ask the device not to raise used-buffer interrupts.
        write_u16(avail.cpu, 1);
        Ok(Self {
            desc,
            avail,
            used,
            size,
            avail_index: 0,
            used_seen: 0,
        })
    }

    /// Publish `head` on the available ring and notify the device.
    fn publish(
        &mut self,
        transport: &mut VirtioPciModern<KernelMmio>,
        queue_index: u16,
        head: u16,
    ) -> Option<()> {
        let slot = u64::from(self.avail_index % self.size);
        write_u16(self.avail.cpu + 4 + slot * 2, head);
        self.avail_index = self.avail_index.wrapping_add(1);
        fence(Ordering::SeqCst);
        write_u16(self.avail.cpu + 2, self.avail_index);
        fence(Ordering::SeqCst);
        transport.notify_queue(queue_index).ok()
    }

    /// Wait for one used element, bounded by the TSC timeout.
    fn wait_completion(&mut self, timeout_cycles: u64) -> Option<(u32, u32)> {
        let start = timestamp();
        loop {
            let used_index = read_u16(self.used.cpu + 2);
            if used_index != self.used_seen {
                // The device published the index after filling the entry.
                fence(Ordering::SeqCst);
                let slot = u64::from(self.used_seen % self.size);
                let id = read_u32(self.used.cpu + 4 + slot * 8);
                let len = read_u32(self.used.cpu + 8 + slot * 8);
                self.used_seen = self.used_seen.wrapping_add(1);
                return Some((id, len));
            }
            if timestamp().wrapping_sub(start) > timeout_cycles {
                return None;
            }
            core::hint::spin_loop();
        }
    }
}

impl Drop for SplitQueue {
    fn drop(&mut self) {
        free_dma(self.desc, QUEUE_RING_BYTES);
        free_dma(self.avail, QUEUE_RING_BYTES);
        free_dma(self.used, QUEUE_RING_BYTES);
    }
}

/* =========================================================================
 * Request encoding
 * ========================================================================= */

/// Bounds-checked little-endian writer over a request buffer.
struct Writer<'a> {
    bytes: &'a mut [u8],
    cursor: usize,
}

impl<'a> Writer<'a> {
    fn new(bytes: &'a mut [u8]) -> Self {
        Self { bytes, cursor: 0 }
    }

    fn take(&mut self, count: usize) -> Option<&mut [u8]> {
        let end = self.cursor.checked_add(count)?;
        let slice = self.bytes.get_mut(self.cursor..end)?;
        self.cursor = end;
        Some(slice)
    }

    fn push_u8(&mut self, value: u8) -> Option<()> {
        self.take(1)?[0] = value;
        Some(())
    }

    fn push_u32(&mut self, value: u32) -> Option<()> {
        self.take(4)?.copy_from_slice(&value.to_le_bytes());
        Some(())
    }

    fn push_u64(&mut self, value: u64) -> Option<()> {
        self.take(8)?.copy_from_slice(&value.to_le_bytes());
        Some(())
    }

    fn push_zeros(&mut self, count: usize) -> Option<()> {
        self.take(count)?.fill(0);
        Some(())
    }

    fn finish(&self) -> usize {
        self.cursor
    }
}

fn encode_head(writer: &mut Writer<'_>, request_type: u8) -> Option<()> {
    writer.push_u8(request_type)?;
    writer.push_zeros(3)
}

/// ATTACH: head, domain, endpoint, flags, 4 reserved bytes.  Returns the
/// device-readable length; the status tail is the writable descriptor.
fn encode_attach(buffer: &mut [u8], domain: u32, endpoint: u32, flags: u32) -> Option<usize> {
    let mut writer = Writer::new(buffer);
    encode_head(&mut writer, T_ATTACH)?;
    writer.push_u32(domain)?;
    writer.push_u32(endpoint)?;
    writer.push_u32(flags)?;
    writer.push_zeros(4)?;
    Some(writer.finish())
}

/// MAP: head, domain, virt_start, virt_end (inclusive), phys_start, flags.
fn encode_map(
    buffer: &mut [u8],
    domain: u32,
    virt_start: u64,
    virt_end: u64,
    phys_start: u64,
    flags: u32,
) -> Option<usize> {
    let mut writer = Writer::new(buffer);
    encode_head(&mut writer, T_MAP)?;
    writer.push_u32(domain)?;
    writer.push_u64(virt_start)?;
    writer.push_u64(virt_end)?;
    writer.push_u64(phys_start)?;
    writer.push_u32(flags)?;
    Some(writer.finish())
}

/// UNMAP: head, domain, virt_start, virt_end (inclusive), 4 reserved bytes.
fn encode_unmap(buffer: &mut [u8], domain: u32, virt_start: u64, virt_end: u64) -> Option<usize> {
    let mut writer = Writer::new(buffer);
    encode_head(&mut writer, T_UNMAP)?;
    writer.push_u32(domain)?;
    writer.push_u64(virt_start)?;
    writer.push_u64(virt_end)?;
    writer.push_zeros(4)?;
    Some(writer.finish())
}

/// PROBE: head, endpoint, 64 reserved bytes.  The properties and the status
/// tail are device-writable.
fn encode_probe(buffer: &mut [u8], endpoint: u32) -> Option<usize> {
    let mut writer = Writer::new(buffer);
    encode_head(&mut writer, T_PROBE)?;
    writer.push_u32(endpoint)?;
    writer.push_zeros(64)?;
    Some(writer.finish())
}

fn status_name(status: u8) -> &'static str {
    match status {
        S_OK => "ok",
        S_IOERR => "io-error",
        S_UNSUPP => "unsupported",
        S_DEVERR => "device-error",
        S_INVAL => "invalid",
        S_RANGE => "range",
        S_NOENT => "not-found",
        S_FAULT => "fault",
        S_NOMEM => "no-memory",
        _ => "unknown",
    }
}

fn resv_mem_name(subtype: u8) -> &'static str {
    match subtype {
        RESV_MEM_T_RESERVED => "reserved",
        RESV_MEM_T_MSI => "msi-doorbell",
        _ => "unknown",
    }
}

/* =========================================================================
 * Device state
 * ========================================================================= */

#[derive(Copy, Clone)]
struct EndpointBinding {
    active: bool,
    endpoint: u32,
    domain: u32,
}

impl EndpointBinding {
    const EMPTY: Self = Self {
        active: false,
        endpoint: 0,
        domain: 0,
    };
}

/// Owns the transport during bring-up so every early return leaves the
/// device reset before the queue memory is freed.
struct TransportOwner {
    transport: Option<VirtioPciModern<KernelMmio>>,
}

impl TransportOwner {
    fn new(transport: VirtioPciModern<KernelMmio>) -> Self {
        Self {
            transport: Some(transport),
        }
    }

    fn transport_mut(&mut self) -> Result<&mut VirtioPciModern<KernelMmio>, &'static str> {
        self.transport
            .as_mut()
            .ok_or("Virtio transport unavailable")
    }

    fn take(&mut self) -> Result<VirtioPciModern<KernelMmio>, &'static str> {
        self.transport.take().ok_or("Virtio transport unavailable")
    }
}

impl Drop for TransportOwner {
    fn drop(&mut self) {
        if let Some(transport) = self.transport.as_mut() {
            let _ = transport.reset(DEVICE_RESET_POLL_LIMIT);
        }
    }
}

struct IommuDevice {
    transport: VirtioPciModern<KernelMmio>,
    request_queue: SplitQueue,
    event_queue: SplitQueue,
    buffer: DmaPage,
    event_buffer: DmaPage,
    features: u64,
    page_size_mask: u64,
    input_range: (u64, u64),
    domain_range: (u32, u32),
    probe_size: u32,
    next_domain: u32,
    endpoints: [EndpointBinding; MAX_ENDPOINTS],
    endpoint_count: usize,
    broken: bool,
}

impl Drop for IommuDevice {
    fn drop(&mut self) {
        // Stop the device before its queue memory is returned to the PMM.
        let _ = self.transport.reset(DEVICE_RESET_POLL_LIMIT);
        free_dma(self.buffer, REQUEST_BUFFER_BYTES);
        free_dma(self.event_buffer, EVENT_BUFFER_BYTES);
    }
}

impl IommuDevice {
    fn has_feature(&self, bit: u32) -> bool {
        self.features & 1u64.checked_shl(bit).unwrap_or(0) != 0
    }

    fn probe_usable(&self) -> bool {
        self.has_feature(F_PROBE)
            && self.probe_size > 0
            && (self.probe_size as usize) + REQ_TAIL_LEN <= RESPONSE_CAPACITY
    }

    /// Granularity from the least significant bit of `page_size_mask`.
    fn granule(&self) -> u64 {
        let shift = self.page_size_mask.trailing_zeros();
        1u64.checked_shl(shift).unwrap_or(1)
    }

    fn aligned(&self, value: u64) -> bool {
        let granule = self.granule();
        granule != 0 && value % granule == 0
    }

    fn range_is_addressable(&self, start: u64, end: u64) -> bool {
        start >= self.input_range.0 && end <= self.input_range.1
    }

    /// Send one request and wait for its status tail.
    ///
    /// `status_offset` is the position of the tail inside the writable
    /// buffer: 0 for fixed requests, `probe_size` for PROBE.
    fn request(&mut self, request: &[u8], response_len: usize, status_offset: usize) -> Option<u8> {
        let status_end = status_offset.checked_add(REQ_TAIL_LEN)?;
        if self.broken
            || request.is_empty()
            || request.len() > REQUEST_CAPACITY
            || response_len < REQ_TAIL_LEN
            || response_len > RESPONSE_CAPACITY
            || status_end > response_len
        {
            return None;
        }
        // Copy the request into device-visible DMA memory and clear the
        // response so a stale status can never be mistaken for a new one.
        unsafe {
            core::ptr::copy_nonoverlapping(
                request.as_ptr(),
                self.buffer.cpu as *mut u8,
                request.len(),
            );
            core::ptr::write_bytes(
                (self.buffer.cpu + RESPONSE_OFFSET as u64) as *mut u8,
                0,
                response_len,
            );
        }
        let descriptor = self.request_queue.desc.cpu;
        write_u64(descriptor, self.buffer.dma);
        write_u32(descriptor + 8, request.len() as u32);
        write_u16(descriptor + 12, DESC_F_NEXT);
        write_u16(descriptor + 14, 1);
        write_u64(descriptor + 16, self.buffer.dma + RESPONSE_OFFSET as u64);
        write_u32(descriptor + 24, response_len as u32);
        write_u16(descriptor + 28, DESC_F_WRITE);
        write_u16(descriptor + 30, 0);
        fence(Ordering::SeqCst);
        if self
            .request_queue
            .publish(&mut self.transport, REQUEST_QUEUE, 0)
            .is_none()
        {
            self.broken = true;
            return None;
        }
        match self.request_queue.wait_completion(SUBMIT_TIMEOUT_CYCLES) {
            Some((id, used_len)) => {
                if id != 0 || (used_len as usize) < status_end {
                    return None;
                }
            }
            None => {
                // The device may still own the descriptors: stop it and
                // never submit again.
                self.broken = true;
                let _ = self.transport.reset(DEVICE_RESET_POLL_LIMIT);
                return None;
            }
        }
        Some(read_u8(
            self.buffer.cpu + RESPONSE_OFFSET as u64 + status_offset as u64,
        ))
    }

    /// PROBE one endpoint and log the properties the device reports.
    fn probe(&mut self, endpoint: u32) -> Option<()> {
        if !self.probe_usable() {
            return None;
        }
        let mut request = [0u8; MAX_REQUEST_BYTES];
        let length = encode_probe(&mut request, endpoint)?;
        let probe_size = self.probe_size as usize;
        let status = self.request(&request[..length], probe_size + REQ_TAIL_LEN, probe_size)?;
        if status != S_OK {
            serial::print("VIRTIO-IOMMU: probe endpoint 0x");
            serial::print_hex(u64::from(endpoint));
            serial::print(" failed: ");
            serial::println(status_name(status));
            return None;
        }
        self.log_probe_properties(endpoint, probe_size);
        Some(())
    }

    fn log_probe_properties(&self, endpoint: u32, size: usize) {
        let base = self.buffer.cpu + RESPONSE_OFFSET as u64;
        let mut offset = 0usize;
        let mut guard = 0usize;
        while offset + 4 <= size && guard < MAX_PROBE_PROPERTIES {
            guard += 1;
            let header = read_u16(base + offset as u64);
            let property = header & PROBE_T_MASK;
            let reserved = header >> 12;
            let length = read_u16(base + offset as u64 + 2) as usize;
            if property == PROBE_T_NONE {
                break;
            }
            let next = match offset
                .checked_add(4)
                .and_then(|value| value.checked_add(length))
            {
                Some(value) if value <= size => value,
                _ => break,
            };
            // The driver MUST ignore a property whose reserved bits are set.
            if reserved == 0 && property == PROBE_T_RESV_MEM && length >= 20 {
                let subtype = read_u8(base + (offset + 4) as u64);
                let start = read_u64(base + (offset + 8) as u64);
                let end = read_u64(base + (offset + 16) as u64);
                serial::print("VIRTIO-IOMMU: endpoint 0x");
                serial::print_hex(u64::from(endpoint));
                serial::print(" ");
                serial::print(resv_mem_name(subtype));
                serial::print(" [0x");
                serial::print_hex(start);
                serial::print(", 0x");
                serial::print_hex(end);
                serial::println("]");
            }
            offset = next;
        }
    }

    fn allocate_domain(&mut self) -> Option<u32> {
        let domain = self.next_domain;
        if domain < self.domain_range.0 || domain > self.domain_range.1 {
            return None;
        }
        self.next_domain = domain.checked_add(1)?;
        Some(domain)
    }

    fn endpoint_domain(&self, endpoint: u32) -> Option<u32> {
        self.endpoints[..self.endpoint_count]
            .iter()
            .find(|binding| binding.active && binding.endpoint == endpoint)
            .map(|binding| binding.domain)
    }

    fn record_endpoint(&mut self, endpoint: u32, domain: u32) -> bool {
        if let Some(binding) = self.endpoints[..self.endpoint_count]
            .iter_mut()
            .find(|binding| binding.active && binding.endpoint == endpoint)
        {
            binding.domain = domain;
            return true;
        }
        if self.endpoint_count >= MAX_ENDPOINTS {
            return false;
        }
        self.endpoints[self.endpoint_count] = EndpointBinding {
            active: true,
            endpoint,
            domain,
        };
        self.endpoint_count += 1;
        true
    }

    fn attach_endpoint(&mut self, endpoint: u32) -> Option<u32> {
        if let Some(domain) = self.endpoint_domain(endpoint) {
            return Some(domain);
        }
        if self.endpoint_count >= MAX_ENDPOINTS {
            return None;
        }
        let domain = self.allocate_domain()?;
        // Probe is advisory: a failure is logged and ATTACH still runs.
        let _ = self.probe(endpoint);
        let mut request = [0u8; MAX_REQUEST_BYTES];
        let length = encode_attach(&mut request, domain, endpoint, 0)?;
        let status = self.request(&request[..length], REQ_TAIL_LEN, 0)?;
        if status != S_OK {
            serial::print("VIRTIO-IOMMU: attach endpoint 0x");
            serial::print_hex(u64::from(endpoint));
            serial::print(" failed: ");
            serial::println(status_name(status));
            return None;
        }
        if !self.record_endpoint(endpoint, domain) {
            return None;
        }
        Some(domain)
    }

    fn map_range(&mut self, domain: u32, iova: u64, phys: u64, size: u64, flags: u32) -> bool {
        let Some(virt_end) = size
            .checked_sub(1)
            .and_then(|delta| iova.checked_add(delta))
        else {
            return false;
        };
        if size == 0
            || phys.checked_add(size - 1).is_none()
            || flags & !MAP_FLAG_MASK != 0
            || (flags & MAP_F_MMIO != 0 && !self.has_feature(F_MMIO))
            || !self.range_is_addressable(iova, virt_end)
            || !self.aligned(iova)
            || !self.aligned(phys)
            || !self.aligned(size)
        {
            return false;
        }
        let mut request = [0u8; MAX_REQUEST_BYTES];
        let Some(length) = encode_map(&mut request, domain, iova, virt_end, phys, flags) else {
            return false;
        };
        matches!(
            self.request(&request[..length], REQ_TAIL_LEN, 0),
            Some(status) if status == S_OK
        )
    }

    fn unmap_range(&mut self, domain: u32, iova: u64, size: u64) -> bool {
        let Some(virt_end) = size
            .checked_sub(1)
            .and_then(|delta| iova.checked_add(delta))
        else {
            return false;
        };
        let mut request = [0u8; MAX_REQUEST_BYTES];
        let Some(length) = encode_unmap(&mut request, domain, iova, virt_end) else {
            return false;
        };
        matches!(
            self.request(&request[..length], REQ_TAIL_LEN, 0),
            Some(status) if status == S_OK
        )
    }

    /// Drain completed fault reports and repost their buffers.
    fn poll_events(&mut self) -> usize {
        if self.broken {
            return 0;
        }
        let mut handled = 0usize;
        while handled < self.event_queue.size as usize {
            let used_index = read_u16(self.event_queue.used.cpu + 2);
            if used_index == self.event_queue.used_seen {
                break;
            }
            fence(Ordering::SeqCst);
            let slot = u64::from(self.event_queue.used_seen % self.event_queue.size);
            let id = read_u32(self.event_queue.used.cpu + 4 + slot * 8);
            let len = read_u32(self.event_queue.used.cpu + 8 + slot * 8);
            self.event_queue.used_seen = self.event_queue.used_seen.wrapping_add(1);
            if id < u32::from(self.event_queue.size) && len >= FAULT_REPORT_BYTES as u32 {
                let base = self.event_buffer.cpu + u64::from(id) * EVENT_SLOT_BYTES as u64;
                let reason = read_u8(base);
                let flags = read_u32(base + 4);
                let endpoint = read_u32(base + 8);
                let address = read_u64(base + 16);
                serial::print("VIRTIO-IOMMU: fault ");
                serial::print(match reason {
                    FAULT_R_DOMAIN => "domain",
                    FAULT_R_MAPPING => "mapping",
                    _ => "unknown",
                });
                serial::print(" endpoint=0x");
                serial::print_hex(u64::from(endpoint));
                serial::print(" flags=0x");
                serial::print_hex(u64::from(flags));
                serial::print(" address=0x");
                serial::print_hex(address);
                serial::println("");
            }
            // Repost the buffer for the next report.
            if id < u32::from(self.event_queue.size) {
                let avail_slot = u64::from(self.event_queue.avail_index % self.event_queue.size);
                write_u16(self.event_queue.avail.cpu + 4 + avail_slot * 2, id as u16);
                self.event_queue.avail_index = self.event_queue.avail_index.wrapping_add(1);
                fence(Ordering::SeqCst);
                write_u16(self.event_queue.avail.cpu + 2, self.event_queue.avail_index);
                fence(Ordering::SeqCst);
                let _ = self.transport.notify_queue(EVENT_QUEUE);
            }
            handled += 1;
        }
        handled
    }
}

static IOMMU: Spinlock<Option<IommuDevice>> = Spinlock::new(None);

/* =========================================================================
 * Bring-up
 * ========================================================================= */

fn read_config_le(
    transport: &mut VirtioPciModern<KernelMmio>,
    offset: u64,
    bytes: usize,
) -> Option<u64> {
    if bytes == 0 || bytes > 8 {
        return None;
    }
    let mut value = 0u64;
    for index in 0..bytes {
        let byte = transport.read_device_config8(offset + index as u64).ok()?;
        value |= u64::from(byte) << (index * 8);
    }
    Some(value)
}

fn read_config_u32(transport: &mut VirtioPciModern<KernelMmio>, offset: u64) -> Option<u32> {
    // A four-byte read always fits in u32.
    read_config_le(transport, offset, 4).map(|value| value as u32)
}

fn read_config_u64(transport: &mut VirtioPciModern<KernelMmio>, offset: u64) -> Option<u64> {
    read_config_le(transport, offset, 8)
}

fn populate_event_queue(
    queue: &mut SplitQueue,
    transport: &mut VirtioPciModern<KernelMmio>,
    buffer: DmaPage,
) -> Result<(), &'static str> {
    if queue.size == 0 || usize::from(queue.size) * EVENT_SLOT_BYTES > EVENT_BUFFER_BYTES {
        return Err("Virtio-IOMMU event queue does not fit its buffer");
    }
    for index in 0..queue.size {
        let descriptor = queue.desc.cpu + u64::from(index) * 16;
        write_u64(
            descriptor,
            buffer.dma + u64::from(index) * EVENT_SLOT_BYTES as u64,
        );
        write_u32(descriptor + 8, EVENT_SLOT_BYTES as u32);
        write_u16(descriptor + 12, DESC_F_WRITE);
        write_u16(descriptor + 14, 0);
        write_u16(queue.avail.cpu + 4 + u64::from(index) * 2, index);
    }
    queue.avail_index = queue.size;
    fence(Ordering::SeqCst);
    write_u16(queue.avail.cpu + 2, queue.avail_index);
    fence(Ordering::SeqCst);
    transport
        .notify_queue(EVENT_QUEUE)
        .map_err(|_| "Virtio-IOMMU event queue notify failed")
}

fn bring_up(device: &pci::PciDevice) -> Result<IommuDevice, &'static str> {
    match bring_up_inner(device) {
        Ok(iommu) => Ok(iommu),
        Err(reason) => {
            disable_bus_mastering(device);
            Err(reason)
        }
    }
}

fn bring_up_inner(device: &pci::PciDevice) -> Result<IommuDevice, &'static str> {
    pci::enable_bus_mastering(device.bus, device.slot, device.func);
    let config = read_pci_config(device);
    let layout = parse_pci_capabilities(&config);
    if !layout.complete() {
        return Err("Virtio modern PCI capabilities incomplete");
    }
    let mmio = map_virtio_bars(device, layout)?;
    let transport = VirtioPciModern::new(mmio, layout).map_err(|_| "Virtio transport rejected")?;

    // Queue pages and buffers are declared before the transport owner so they
    // are freed after it has reset the device on an error path.
    let request_queue = SplitQueue::allocate(REQUEST_QUEUE_SIZE)?;
    let mut event_queue = SplitQueue::allocate(EVENT_QUEUE_SIZE)?;
    let mut buffer = DmaBuffer::allocate(REQUEST_BUFFER_BYTES).ok_or("DMA allocation failed")?;
    let mut event_buffer =
        DmaBuffer::allocate(EVENT_BUFFER_BYTES).ok_or("DMA allocation failed")?;
    let mut owner = TransportOwner::new(transport);

    let device_features = owner
        .transport_mut()?
        .device_features()
        .map_err(|_| "Virtio feature read failed")?;
    if device_features & (1u64 << VIRTIO_F_VERSION_1) == 0 {
        return Err("Virtio-IOMMU is not a modern device");
    }
    if device_features & (1u64 << F_MAP_UNMAP) == 0 {
        return Err("Virtio-IOMMU does not offer MAP/UNMAP");
    }
    let wanted = (1u64 << VIRTIO_F_VERSION_1) | (device_features & SUPPORTED_FEATURES);
    let queues = [
        QueueRequest {
            index: REQUEST_QUEUE,
            size: REQUEST_QUEUE_SIZE,
            desc_addr: request_queue.desc.dma,
            avail_addr: request_queue.avail.dma,
            used_addr: request_queue.used.dma,
        },
        QueueRequest {
            index: EVENT_QUEUE,
            size: EVENT_QUEUE_SIZE,
            desc_addr: event_queue.desc.dma,
            avail_addr: event_queue.avail.dma,
            used_addr: event_queue.used.dma,
        },
    ];
    let negotiated = owner
        .transport_mut()?
        .initialize(wanted, &queues, DEVICE_RESET_POLL_LIMIT)
        .map_err(|_| "Virtio-IOMMU queue setup failed")?;
    let features = negotiated.0;

    let transport = owner.transport_mut()?;
    let page_size_mask = read_config_u64(transport, CONFIG_PAGE_SIZE_MASK)
        .ok_or("Virtio-IOMMU page_size_mask unavailable")?;
    if page_size_mask == 0 {
        return Err("Virtio-IOMMU reports an empty page size mask");
    }
    let input_range = if features & (1u64 << F_INPUT_RANGE) != 0 {
        let start = read_config_u64(transport, CONFIG_INPUT_RANGE_START)
            .ok_or("Virtio-IOMMU input range unavailable")?;
        let end = read_config_u64(transport, CONFIG_INPUT_RANGE_END)
            .ok_or("Virtio-IOMMU input range unavailable")?;
        if start > end {
            return Err("Virtio-IOMMU input range is inverted");
        }
        (start, end)
    } else {
        (0, u64::MAX)
    };
    let domain_range = if features & (1u64 << F_DOMAIN_RANGE) != 0 {
        let start = read_config_u32(transport, CONFIG_DOMAIN_RANGE_START)
            .ok_or("Virtio-IOMMU domain range unavailable")?;
        let end = read_config_u32(transport, CONFIG_DOMAIN_RANGE_END)
            .ok_or("Virtio-IOMMU domain range unavailable")?;
        if start > end {
            return Err("Virtio-IOMMU domain range is inverted");
        }
        (start, end)
    } else {
        (0, u32::MAX)
    };
    let probe_size = if features & (1u64 << F_PROBE) != 0 {
        read_config_u32(transport, CONFIG_PROBE_SIZE)
            .ok_or("Virtio-IOMMU probe size unavailable")?
    } else {
        0
    };

    populate_event_queue(&mut event_queue, owner.transport_mut()?, event_buffer.page)?;

    let transport = owner.take()?;
    buffer.disarm();
    event_buffer.disarm();
    let first_domain = domain_range.0.max(1);
    Ok(IommuDevice {
        transport,
        request_queue,
        event_queue,
        buffer: buffer.page,
        event_buffer: event_buffer.page,
        features,
        page_size_mask,
        input_range,
        domain_range,
        probe_size,
        next_domain: first_domain,
        endpoints: [EndpointBinding::EMPTY; MAX_ENDPOINTS],
        endpoint_count: 0,
        broken: false,
    })
}

/* =========================================================================
 * Public API
 * ========================================================================= */

/// PCI requestor ID used as a virtio-iommu endpoint.
pub const fn endpoint_id(bus: u8, slot: u8, func: u8) -> u32 {
    ((bus as u32) << 8) | ((slot as u32) << 3) | (func as u32 & 0x7)
}

/// Probe and initialize the virtio-iommu device.
///
/// Called during boot from a single context; the device is published to
/// [`attach`], [`map`] and [`unmap`] only after full bring-up succeeds.
pub fn init() -> bool {
    if IOMMU.lock().is_some() {
        return true;
    }
    let Some(device) = pci::find_device(VIRTIO_IOMMU_VENDOR, VIRTIO_IOMMU_DEVICE) else {
        serial::println("VIRTIO-IOMMU: no PCI device 1AF4:1057");
        return false;
    };
    match bring_up(&device) {
        Ok(iommu) => {
            serial::print("VIRTIO-IOMMU: online at PCI ");
            serial::print_u64(u64::from(device.bus));
            serial::print(":");
            serial::print_u64(u64::from(device.slot));
            serial::print(".");
            serial::print_u64(u64::from(device.func));
            serial::print(" page_size_mask=0x");
            serial::print_hex(iommu.page_size_mask);
            serial::print(" iova=[0x");
            serial::print_hex(iommu.input_range.0);
            serial::print(", 0x");
            serial::print_hex(iommu.input_range.1);
            serial::print("] domains=[");
            serial::print_u64(u64::from(iommu.domain_range.0));
            serial::print(", ");
            serial::print_u64(u64::from(iommu.domain_range.1));
            serial::print("] probe_size=");
            serial::print_u64(u64::from(iommu.probe_size));
            serial::print(" features=0x");
            serial::print_hex(iommu.features);
            serial::println("");
            let address = ((device.bus as u64) << 16)
                | ((device.slot as u64) << 11)
                | ((device.func as u64) << 8);
            let _ = purple_detect::register(
                purple_detect::DeviceCategory::Bus,
                "VIOMMU",
                "Virtio",
                "IOMMU (virtio-iommu)",
                "PCI",
                address,
                device.irq_line,
                purple_detect::DeviceState::Active,
            );
            *IOMMU.lock() = Some(iommu);
            true
        }
        Err(reason) => {
            serial::print("VIRTIO-IOMMU: unavailable: ");
            serial::println(reason);
            false
        }
    }
}

/// Attach a PCI endpoint (requestor ID) to a new domain.
///
/// Returns the domain ID on success.  An endpoint that is already attached
/// returns its existing domain.
pub fn attach(device_id: u32) -> Option<u32> {
    IOMMU.lock().as_mut()?.attach_endpoint(device_id)
}

/// Map `[iova, iova + size)` to `[phys, phys + size)` in `domain`.
///
/// `flags` is a combination of [`MAP_F_READ`], [`MAP_F_WRITE`] and
/// [`MAP_F_MMIO`].  Returns whether the device accepted the MAP request.
pub fn map(domain: u32, iova: u64, phys: u64, size: u64, flags: u32) -> bool {
    IOMMU
        .lock()
        .as_mut()
        .is_some_and(|iommu| iommu.map_range(domain, iova, phys, size, flags))
}

/// Remove every mapping covered by `[iova, iova + size)` in `domain`.
pub fn unmap(domain: u32, iova: u64, size: u64) -> bool {
    IOMMU
        .lock()
        .as_mut()
        .is_some_and(|iommu| iommu.unmap_range(domain, iova, size))
}

/// Report whether the driver brought a device up.
pub fn is_ready() -> bool {
    IOMMU.lock().is_some()
}

/// Supported page sizes as a bitmask (bit N means 2^N bytes).
pub fn page_size_mask() -> u64 {
    IOMMU
        .lock()
        .as_ref()
        .map(|iommu| iommu.page_size_mask)
        .unwrap_or(0)
}

/// Drain pending event-queue fault reports; returns how many were handled.
pub fn poll_events() -> usize {
    IOMMU
        .lock()
        .as_mut()
        .map(|iommu| iommu.poll_events())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_layouts_match_the_specification() {
        let mut buffer = [0u8; MAX_REQUEST_BYTES];

        let length = encode_attach(&mut buffer, 3, 0x18, 0).unwrap();
        assert_eq!(length, 20);
        assert_eq!(buffer[0], T_ATTACH);
        assert_eq!(u32::from_le_bytes(buffer[4..8].try_into().unwrap()), 3);
        assert_eq!(u32::from_le_bytes(buffer[8..12].try_into().unwrap()), 0x18);

        let length = encode_map(&mut buffer, 7, 0x1000, 0x1fff, 0xa000, MAP_F_READ).unwrap();
        assert_eq!(length, 36);
        assert_eq!(buffer[0], T_MAP);
        assert_eq!(u32::from_le_bytes(buffer[4..8].try_into().unwrap()), 7);
        assert_eq!(
            u64::from_le_bytes(buffer[8..16].try_into().unwrap()),
            0x1000
        );
        assert_eq!(
            u64::from_le_bytes(buffer[16..24].try_into().unwrap()),
            0x1fff
        );
        assert_eq!(
            u64::from_le_bytes(buffer[24..32].try_into().unwrap()),
            0xa000
        );
        assert_eq!(
            u32::from_le_bytes(buffer[32..36].try_into().unwrap()),
            MAP_F_READ
        );

        let length = encode_unmap(&mut buffer, 7, 0x1000, 0x1fff).unwrap();
        assert_eq!(length, 28);
        assert_eq!(buffer[0], T_UNMAP);

        let length = encode_probe(&mut buffer, 0x18).unwrap();
        assert_eq!(length, 72);
        assert_eq!(buffer[0], T_PROBE);
        assert_eq!(u32::from_le_bytes(buffer[4..8].try_into().unwrap()), 0x18);
    }

    #[test]
    fn writer_rejects_out_of_bounds_fields() {
        let mut small = [0u8; 4];
        let mut writer = Writer::new(&mut small);
        assert!(writer.push_u32(0xdead_beef).is_some());
        assert!(writer.push_u8(1).is_none());
        assert!(writer.push_u64(1).is_none());
        assert_eq!(writer.finish(), 4);
    }

    #[test]
    fn endpoint_id_is_the_pci_requestor_id() {
        assert_eq!(endpoint_id(0, 3, 1), 0x19);
        assert_eq!(endpoint_id(0x80, 0x1f, 0x7), 0x80ff);
    }
}
