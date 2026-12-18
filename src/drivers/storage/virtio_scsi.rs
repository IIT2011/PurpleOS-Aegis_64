//! Native Virtio-SCSI host driver with polled SCSI disk I/O.
//!
//! Drives the Virtio SCSI host device (PCI `1AF4:1004` transitional /
//! `1AF4:1048` modern) over the modern virtio-pci transport with control
//! queue 0, event queue 1 and request queue 2, as defined by Virtio 1.4
//! section 5.6.4.  Logical units are discovered with REPORT LUNS (falling
//! back to TEST UNIT READY/INQUIRY probing), sized with READ CAPACITY and
//! exposed through `block_dev` and PurpleDetect.  Data I/O uses
//! READ(10)/WRITE(10) CDBs against a coherent DMA bounce buffer.  Every
//! device wait is bounded and every buffer length is checked before use.
//!
//! The event queue is configured but left empty: the driver does not
//! negotiate `VIRTIO_SCSI_F_HOTPLUG`/`VIRTIO_SCSI_F_CHANGE`, so the device
//! has no events to report and the LUN set is rescanned only by `init()`.

use super::{transfer_len, wait_for, DMA_PAGE};
use crate::drivers::{
    block_dev::{
        self, BlockDevice, StorageCategory, BLOCK_DEV_ERR_BOUNDS, BLOCK_DEV_ERR_IO, BLOCK_DEV_OK,
    },
    dma, pci, purple_detect, serial,
};
use crate::mm::vmm;
use crate::sync::Spinlock;
use alloc::{boxed::Box, format, string::String};
use core::sync::atomic::{fence, Ordering};

use ::aegis3d::virtio_gpu::{
    parse_pci_capabilities, VirtioPciCap, VirtioPciLayout, COMMON_DEVICE_FEATURE,
    COMMON_DEVICE_FEATURE_SELECT, COMMON_DEVICE_STATUS, COMMON_DRIVER_FEATURE,
    COMMON_DRIVER_FEATURE_SELECT, COMMON_NUM_QUEUES, COMMON_QUEUE_DESC, COMMON_QUEUE_DEVICE,
    COMMON_QUEUE_DRIVER, COMMON_QUEUE_ENABLE, COMMON_QUEUE_NOTIFY_OFF, COMMON_QUEUE_SELECT,
    COMMON_QUEUE_SIZE, DESC_F_NEXT, DESC_F_WRITE, VIRTIO_F_VERSION_1,
    VIRTIO_PCI_STATUS_ACKNOWLEDGE, VIRTIO_PCI_STATUS_DRIVER, VIRTIO_PCI_STATUS_DRIVER_OK,
    VIRTIO_PCI_STATUS_FAILED, VIRTIO_PCI_STATUS_FEATURES_OK, VIRTIO_PCI_STATUS_NEEDS_RESET,
};

// ---- PCI identity ----

const VIRTIO_VENDOR: u16 = 0x1AF4;
/// Modern virtio-scsi (`0x1040 + VIRTIO_ID_SCSI`).
const VIRTIO_SCSI_MODERN: u16 = 0x1048;
/// Transitional/legacy virtio-scsi.  When the PCI device exposes the modern
/// capability set (transitional device) it is driven through the modern
/// transport like the 0x1048 identity; a legacy-only device is rejected.
const VIRTIO_SCSI_LEGACY: u16 = 0x1004;

// ---- Virtio-SCSI protocol (Virtio 1.4, 5.6.4) ----

const CONTROL_QUEUE: u16 = 0;
const EVENT_QUEUE: u16 = 1;
const REQUEST_QUEUE: u16 = 2;

/// Device configuration space offsets (`struct virtio_scsi_config`).
const CFG_MAX_SECTORS: u64 = 8;
const CFG_SENSE_SIZE: u64 = 20;
const CFG_CDB_SIZE: u64 = 24;
const CFG_MAX_TARGET: u64 = 30;
const CFG_MAX_LUN: u64 = 32;

const VIRTIO_SCSI_S_OK: u8 = 0;

const RESET_POLLS: u32 = 100_000;

// ---- Driver resources ----

/// One chain of at most three descriptors is in flight at a time, so a
/// small queue is sufficient.
const QUEUE_SIZE: u16 = 16;
const QUEUE_PAGE_BYTES: usize = DMA_PAGE;

const REQUEST_BUFFER_BYTES: usize = DMA_PAGE;
const RESPONSE_BUFFER_BYTES: usize = DMA_PAGE;
/// Bounce buffer for SCSI data-in/data-out.
const DATA_BUFFER_BYTES: usize = 64 * 1024;

/// Maximum CDB the driver itself builds (READ CAPACITY(16) is 16 bytes).
const MAX_CDB_BYTES: usize = 16;
/// Request header without the CDB: lun[8] + tag[8] + task_attr + prio + crn.
const CMD_HEADER_PREFIX: usize = 19;
/// Largest `cdb_size` accepted from the device configuration.
const MAX_CDB_SIZE: u32 = 255;
/// Largest sense area accepted from the device configuration.
const MAX_SENSE_BYTES: u32 = 1024;
/// Response header without the sense area.
const CMD_RESPONSE_PREFIX: usize = 12;

const MAX_DISKS: usize = 8;
const MAX_TARGET_SCAN: u16 = 8;
const FALLBACK_LUN_SCAN: u32 = 8;
const REPORT_LUNS_BYTES: u32 = 1024;
const INQUIRY_BYTES: u32 = 36;
const CAPACITY10_BYTES: u32 = 8;
const CAPACITY16_BYTES: u32 = 32;

// ---- SCSI CDBs (SPC/SBC) ----

const TEST_UNIT_READY: u8 = 0x00;
const INQUIRY: u8 = 0x12;
const READ_CAPACITY10: u8 = 0x25;
const READ10: u8 = 0x28;
const WRITE10: u8 = 0x2A;
const SYNCHRONIZE_CACHE10: u8 = 0x35;
const SERVICE_ACTION_IN_16: u8 = 0x9E;
const REPORT_LUNS: u8 = 0xA0;

const SCSI_STATUS_GOOD: u8 = 0;
const SENSE_KEY_UNIT_ATTENTION: u8 = 0x06;

#[derive(Copy, Clone, PartialEq, Eq)]
enum DataDirection {
    None,
    In,
    Out,
}

// ---- Raw memory helpers ----
// Every address passed here comes from this driver's own DMA allocations or
// from mapped PCI BARs, and callers bound the lengths.

fn read_u8(address: u64) -> u8 {
    // SAFETY: address points at one readable byte of DMA memory.
    unsafe { core::ptr::read_volatile(address as *const u8) }
}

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

fn read_be32(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let slice = bytes.get(offset..end)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_be64(bytes: &[u8], offset: usize) -> Option<u64> {
    let end = offset.checked_add(8)?;
    let slice = bytes.get(offset..end)?;
    Some(u64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

// ---- MMIO access ----
// Each access is resolved against the PCI capability describing it, so a
// write can never land outside the range mapped with `map_mmio_range`.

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

/// Mapped BARs plus the capabilities placing each virtio region.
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
        // The common configuration reaches COMMON_QUEUE_DEVICE + 8.
        if common.length < 0x38 {
            return Err("common configuration capability too small");
        }
        if notify.length < 2 {
            return Err("notification capability too small");
        }
        // virtio_scsi_config is 36 bytes.
        if device.length < 36 {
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
    fn notify(&self, queue_index: u16, notify_offset: u16) -> Result<(), &'static str> {
        let offset = u64::from(notify_offset)
            .checked_mul(u64::from(self.notify_multiplier))
            .ok_or("notify offset overflow")?;
        if mmio_write16(&self.bars, &self.notify, offset, queue_index) {
            Ok(())
        } else {
            Err("notify write failed")
        }
    }

    /// Reading the ISR acknowledges the device interrupt; without an IRQ
    /// handler this keeps a polled device from leaving INTx asserted.
    fn acknowledge_interrupt(&self) {
        if let Some(isr) = self.isr {
            let _ = mmio_read8(&self.bars, &isr, 0);
        }
    }

    fn read_device_config16(&self, offset: u64) -> Option<u16> {
        mmio_read16(&self.bars, &self.device?, offset)
    }

    fn read_device_config32(&self, offset: u64) -> Option<u32> {
        mmio_read32(&self.bars, &self.device?, offset)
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
    index: u16,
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
            index: 0,
            size: 0,
            avail_index: 0,
            used_seen: 0,
            notify_offset: 0,
            enabled: false,
        }
    }

    /// Publish one descriptor chain and wait, bounded, for its completion.
    /// Returns the used-ring length reported by the device.
    fn submit(
        &mut self,
        transport: &Transport,
        buffers: &[(u64, u32, bool)],
    ) -> Result<u32, &'static str> {
        if !self.enabled || self.size == 0 {
            return Err("virtqueue unavailable");
        }
        if buffers.is_empty() || buffers.len() > usize::from(self.size) {
            return Err("invalid descriptor chain");
        }
        for (index, buffer) in buffers.iter().enumerate() {
            let (address, length, writable) = *buffer;
            if address == 0 || length == 0 {
                return Err("invalid descriptor");
            }
            let last = index + 1 == buffers.len();
            write_desc(
                self.desc.cpu,
                index as u16,
                address,
                length,
                if last {
                    if writable {
                        DESC_F_WRITE
                    } else {
                        0
                    }
                } else {
                    DESC_F_NEXT
                },
                (index + 1) as u16,
            );
        }

        let slot = u64::from(self.avail_index % self.size);
        write_u16(self.avail.cpu + 4 + slot * 2, 0);
        // Publish the descriptor writes before the device can observe the
        // availability index.
        fence(Ordering::SeqCst);
        self.avail_index = self.avail_index.wrapping_add(1);
        write_u16(self.avail.cpu + 2, self.avail_index);
        fence(Ordering::SeqCst);
        transport.notify(self.index, self.notify_offset)?;

        if !wait_for(|| read_u16(self.used.cpu + 2) != self.used_seen) {
            return Err("virtio request timed out");
        }
        // The device wrote the used entry before publishing the index;
        // order our reads after observing it.
        fence(Ordering::SeqCst);
        let used_index = read_u16(self.used.cpu + 2);
        if used_index != self.used_seen.wrapping_add(1) {
            return Err("virtqueue used index desynchronized");
        }
        let used_slot = u64::from(self.used_seen % self.size);
        let id = read_u32(self.used.cpu + 4 + used_slot * 8);
        let length = read_u32(self.used.cpu + 8 + used_slot * 8);
        self.used_seen = used_index;
        if id != 0 {
            return Err("device completed an unknown descriptor");
        }
        Ok(length)
    }
}

fn write_desc(base: u64, index: u16, address: u64, length: u32, flags: u16, next: u16) {
    let entry = base + u64::from(index) * 16;
    write_u64(entry, address);
    write_u32(entry + 8, length);
    write_u16(entry + 12, flags);
    write_u16(entry + 14, next);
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
    queue.index = index;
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
        // SAFETY: page was returned by alloc_dma and is freed once, after the
        // device was reset and no longer references it.
        unsafe { dma::free_coherent(page.cpu as *mut u8, bytes) };
    }
}

fn release_queue(queue: &mut Queue) {
    free_dma(queue.desc, QUEUE_PAGE_BYTES);
    free_dma(queue.avail, QUEUE_PAGE_BYTES);
    free_dma(queue.used, QUEUE_PAGE_BYTES);
    *queue = Queue::new();
}

// ---- SCSI request encoding ----

/// Encode the virtio-scsi command header into `out` and return its length
/// (`19 + cdb_size`).  The LUN uses the Virtio format: byte 0 is 1, byte 1 is
/// the target, bytes 2-3 hold the single-level LUN (0x4000 bit set above 255).
fn build_cmd_header(
    out: &mut [u8],
    target: u16,
    lun: u32,
    tag: u64,
    cdb: &[u8],
    cdb_size: usize,
) -> Option<usize> {
    let header_len = CMD_HEADER_PREFIX.checked_add(cdb_size)?;
    if out.len() < header_len || cdb.is_empty() || cdb.len() > cdb_size {
        return None;
    }
    let lun = lun & 0x3FFF;
    out[..header_len].fill(0);
    out[0] = 1;
    out[1] = (target & 0xFF) as u8;
    if lun >= 256 {
        out[2] = (((lun >> 8) as u8) & 0x3F) | 0x40;
    }
    out[3] = (lun & 0xFF) as u8;
    out[8..16].copy_from_slice(&tag.to_le_bytes());
    // task_attr, prio and crn stay zero for SIMPLE requests.
    out[CMD_HEADER_PREFIX..CMD_HEADER_PREFIX + cdb.len()].copy_from_slice(cdb);
    Some(header_len)
}

fn read10_cdb(lba: u32, blocks: u16) -> [u8; 10] {
    [
        READ10,
        0,
        (lba >> 24) as u8,
        (lba >> 16) as u8,
        (lba >> 8) as u8,
        lba as u8,
        0,
        (blocks >> 8) as u8,
        blocks as u8,
        0,
    ]
}

fn write10_cdb(lba: u32, blocks: u16) -> [u8; 10] {
    [
        WRITE10,
        0,
        (lba >> 24) as u8,
        (lba >> 16) as u8,
        (lba >> 8) as u8,
        lba as u8,
        0,
        (blocks >> 8) as u8,
        blocks as u8,
        0,
    ]
}

/// Extract (sense key, ASC, ASCQ) from fixed or descriptor format sense data.
fn parse_sense(sense: &[u8]) -> (u8, u8, u8) {
    let code = sense.first().copied().unwrap_or(0) & 0x7F;
    let (key, asc, ascq) = match code {
        0x70 | 0x71 => (2usize, 12usize, 13usize),
        0x72 | 0x73 => (1usize, 2usize, 3usize),
        _ => return (0, 0, 0),
    };
    (
        sense.get(key).copied().unwrap_or(0) & 0x0F,
        sense.get(asc).copied().unwrap_or(0),
        sense.get(ascq).copied().unwrap_or(0),
    )
}

/// Parse a REPORT LUNS response into (target, lun) pairs.
fn parse_lun_list(data: &[u8], out: &mut [(u16, u32)]) -> usize {
    let list_len = match read_be32(data, 0) {
        Some(length) => length as usize,
        None => return 0,
    };
    let available = data.len().saturating_sub(4).min(list_len);
    let mut count = 0usize;
    let mut offset = 4usize;
    while offset + 8 <= 4 + available && count < out.len() {
        let entry = &data[offset..offset + 8];
        // Virtio encodes LUNs as: 1, target, high (0x40 flag), low.
        if entry[0] == 1 {
            let target = u16::from(entry[1]);
            let lun = ((u32::from(entry[2]) << 8) | u32::from(entry[3])) & 0x3FFF;
            out[count] = (target, lun);
            count += 1;
        }
        offset += 8;
    }
    count
}

// ---- Driver state ----

#[derive(Copy, Clone, Default)]
struct Inquiry {
    peripheral: u8,
    vendor: [u8; 8],
    product: [u8; 16],
}

#[derive(Copy, Clone)]
struct DiskInfo {
    target: u16,
    lun: u32,
    block_size: u32,
    blocks: u64,
    vendor: [u8; 8],
    product: [u8; 16],
    present: bool,
}

impl DiskInfo {
    const EMPTY: Self = Self {
        target: 0,
        lun: 0,
        block_size: 0,
        blocks: 0,
        vendor: [0; 8],
        product: [0; 16],
        present: false,
    };

    fn vendor_str(&self) -> &str {
        let trimmed = core::str::from_utf8(&self.vendor)
            .unwrap_or("")
            .trim_matches(|c: char| c == ' ' || c == '\0');
        if trimmed.is_empty() {
            "Virtio"
        } else {
            trimmed
        }
    }

    fn product_str(&self) -> &str {
        let trimmed = core::str::from_utf8(&self.product)
            .unwrap_or("")
            .trim_matches(|c: char| c == ' ' || c == '\0');
        if trimmed.is_empty() {
            "SCSI Disk"
        } else {
            trimmed
        }
    }
}

#[derive(Copy, Clone, Default)]
struct ScsiResult {
    status: u8,
    response: u8,
    residual: u32,
    sense_key: u8,
    /// Kept for diagnostics; only the sense key drives retry policy.
    #[allow(dead_code)]
    asc: u8,
    #[allow(dead_code)]
    ascq: u8,
}

impl ScsiResult {
    fn success(&self) -> bool {
        self.response == VIRTIO_SCSI_S_OK && self.status == SCSI_STATUS_GOOD
    }
}

struct VirtioScsiDevice {
    transport: Transport,
    control: Queue,
    event: Queue,
    request: Queue,
    request_buffer: DmaPage,
    response_buffer: DmaPage,
    data_buffer: DmaPage,
    cdb_size: u32,
    sense_size: u32,
    max_sectors: u32,
    max_target: u16,
    max_lun: u32,
    disks: [DiskInfo; MAX_DISKS],
    disk_count: usize,
    next_tag: u64,
    healthy: bool,
}

static VIRTIO_SCSI: Spinlock<Option<VirtioScsiDevice>> = Spinlock::new(None);

impl VirtioScsiDevice {
    fn new(transport: Transport) -> Self {
        Self {
            transport,
            control: Queue::new(),
            event: Queue::new(),
            request: Queue::new(),
            request_buffer: DmaPage::empty(),
            response_buffer: DmaPage::empty(),
            data_buffer: DmaPage::empty(),
            cdb_size: 32,
            sense_size: 96,
            max_sectors: 0,
            max_target: 0,
            max_lun: 0,
            disks: [DiskInfo::EMPTY; MAX_DISKS],
            disk_count: 0,
            next_tag: 1,
            healthy: true,
        }
    }

    fn allocate(&mut self) -> Result<(), &'static str> {
        self.control.desc = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.control.avail = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.control.used = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.event.desc = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.event.avail = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.event.used = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.request.desc = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.request.avail = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.request.used = alloc_dma(QUEUE_PAGE_BYTES)?;
        self.request_buffer = alloc_dma(REQUEST_BUFFER_BYTES)?;
        self.response_buffer = alloc_dma(RESPONSE_BUFFER_BYTES)?;
        self.data_buffer = alloc_dma(DATA_BUFFER_BYTES)?;
        Ok(())
    }

    /// Perform the status handshake, set up the three virtqueues and read the
    /// device configuration.  Any failure leaves the device unusable and is
    /// reported to the caller.
    fn initialize(&mut self) -> Result<(), &'static str> {
        if !self.transport.reset(RESET_POLLS) {
            return Err("device reset timed out");
        }
        if !self.transport.write_status(VIRTIO_PCI_STATUS_ACKNOWLEDGE)
            || !self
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
        // Only the transport version is required: requests are single
        // direction, and hotplug/change events are not handled.
        if !self
            .transport
            .set_driver_features(1u64 << VIRTIO_F_VERSION_1)
        {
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
        if queues < 3 {
            return Err("device exposes fewer than three virtqueues");
        }
        configure_queue(&self.transport, &mut self.control, CONTROL_QUEUE)?;
        configure_queue(&self.transport, &mut self.event, EVENT_QUEUE)?;
        configure_queue(&self.transport, &mut self.request, REQUEST_QUEUE)?;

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

        self.read_config()
    }

    fn read_config(&mut self) -> Result<(), &'static str> {
        let cdb_size = self
            .transport
            .read_device_config32(CFG_CDB_SIZE)
            .ok_or("CDB size unavailable")?;
        let sense_size = self
            .transport
            .read_device_config32(CFG_SENSE_SIZE)
            .ok_or("sense size unavailable")?;
        if !(MAX_CDB_BYTES as u32..=MAX_CDB_SIZE).contains(&cdb_size) {
            return Err("unsupported CDB size");
        }
        if sense_size > MAX_SENSE_BYTES {
            return Err("unsupported sense size");
        }
        self.cdb_size = cdb_size;
        self.sense_size = sense_size;
        self.max_sectors = self
            .transport
            .read_device_config32(CFG_MAX_SECTORS)
            .unwrap_or(0);
        self.max_target = self
            .transport
            .read_device_config16(CFG_MAX_TARGET)
            .unwrap_or(0);
        self.max_lun = self
            .transport
            .read_device_config32(CFG_MAX_LUN)
            .unwrap_or(0);
        Ok(())
    }

    fn data_slice(&self, length: usize) -> Option<&[u8]> {
        if length > DATA_BUFFER_BYTES {
            return None;
        }
        // SAFETY: the bounce buffer is a kernel-owned DMA allocation of
        // DATA_BUFFER_BYTES and length was bounded above.
        Some(unsafe { core::slice::from_raw_parts(self.data_buffer.cpu as *const u8, length) })
    }

    // ---- Request execution ----

    /// Submit one SCSI command and wait for its completion.  Data moves
    /// through the DMA bounce buffer in the direction requested.
    fn execute(
        &mut self,
        target: u16,
        lun: u32,
        cdb: &[u8],
        direction: DataDirection,
        bytes: u32,
    ) -> Result<ScsiResult, &'static str> {
        if !self.healthy {
            return Err("controller failed");
        }
        if cdb.is_empty() || cdb.len() > self.cdb_size as usize {
            return Err("CDB does not fit the device limit");
        }
        if bytes as usize > DATA_BUFFER_BYTES {
            return Err("transfer exceeds the DMA buffer");
        }
        if (direction == DataDirection::None) != (bytes == 0) {
            return Err("data direction mismatch");
        }

        let mut header = [0u8; CMD_HEADER_PREFIX + MAX_CDB_SIZE as usize];
        let header_len = build_cmd_header(
            &mut header,
            target,
            lun,
            self.next_tag,
            cdb,
            self.cdb_size as usize,
        )
        .ok_or("invalid request header")?;
        self.next_tag = self.next_tag.wrapping_add(1);
        let response_len = CMD_RESPONSE_PREFIX + self.sense_size as usize;

        // SAFETY: the request header was bounded by build_cmd_header against
        // the request page, and the response length is bounded by the sense
        // size check in read_config against the response page.
        unsafe {
            core::ptr::copy_nonoverlapping(
                header.as_ptr(),
                self.request_buffer.cpu as *mut u8,
                header_len,
            );
            core::ptr::write_bytes(self.response_buffer.cpu as *mut u8, 0, response_len);
        }

        let mut chain = [(0u64, 0u32, false); 3];
        chain[0] = (self.request_buffer.dma, header_len as u32, false);
        let mut entries = 1;
        match direction {
            DataDirection::Out => {
                chain[entries] = (self.data_buffer.dma, bytes, false);
                entries += 1;
                chain[entries] = (self.response_buffer.dma, response_len as u32, true);
                entries += 1;
            }
            DataDirection::In => {
                chain[entries] = (self.response_buffer.dma, response_len as u32, true);
                entries += 1;
                chain[entries] = (self.data_buffer.dma, bytes, true);
                entries += 1;
            }
            DataDirection::None => {
                chain[entries] = (self.response_buffer.dma, response_len as u32, true);
                entries += 1;
            }
        }
        let total: u64 = chain[..entries]
            .iter()
            .map(|entry| u64::from(entry.1))
            .sum();

        let used = match self.request.submit(&self.transport, &chain[..entries]) {
            Ok(used) => used,
            Err(error) => {
                // The device may still own the descriptors; never reuse them.
                self.healthy = false;
                return Err(error);
            }
        };
        self.transport.acknowledge_interrupt();
        if u64::from(used) > total {
            return Err("device overran the descriptor chain");
        }

        let response = self.response_buffer.cpu;
        let status = read_u8(response + 10);
        let response_code = read_u8(response + 11);
        let residual = read_u32(response + 4);
        let sense_len = (read_u32(response) as usize).min(self.sense_size as usize);
        let (sense_key, asc, ascq) = if sense_len == 0 {
            (0, 0, 0)
        } else {
            // SAFETY: the sense area starts at offset 12 of the response page
            // and sense_len is bounded by sense_size, which read_config
            // validated against the page size.
            let sense =
                unsafe { core::slice::from_raw_parts((response + 12) as *const u8, sense_len) };
            parse_sense(sense)
        };
        Ok(ScsiResult {
            status,
            response: response_code,
            residual,
            sense_key,
            asc,
            ascq,
        })
    }

    /// Execute a command, retrying a bounded number of times past UNIT
    /// ATTENTION (a disk reports it after every reset or media change).
    fn command(
        &mut self,
        target: u16,
        lun: u32,
        cdb: &[u8],
        direction: DataDirection,
        bytes: u32,
    ) -> Result<ScsiResult, &'static str> {
        let mut attempt = 0;
        loop {
            let result = self.execute(target, lun, cdb, direction, bytes)?;
            if result.sense_key == SENSE_KEY_UNIT_ATTENTION && attempt < 2 {
                attempt += 1;
                continue;
            }
            return Ok(result);
        }
    }

    // ---- Discovery ----

    fn discover(&mut self) {
        let last_target = self.max_target.min(MAX_TARGET_SCAN - 1);
        for target in 0..=last_target {
            if self.disk_count >= MAX_DISKS {
                break;
            }
            let mut luns = [(0u16, 0u32); MAX_DISKS];
            match self.report_luns(target, &mut luns) {
                Some(count) if count > 0 => {
                    for entry in luns.iter().take(count) {
                        if self.disk_count >= MAX_DISKS {
                            break;
                        }
                        self.probe_lun(entry.0, entry.1);
                    }
                }
                _ => {
                    let last_lun = self.max_lun.min(FALLBACK_LUN_SCAN - 1);
                    for lun in 0..=last_lun {
                        if self.disk_count >= MAX_DISKS {
                            break;
                        }
                        self.probe_lun(target, lun);
                    }
                }
            }
        }
    }

    /// REPORT LUNS addressed to LUN 0 of `target` (the Well Known LUN form is
    /// not implemented by QEMU's virtio-scsi, so LUN 0 is used).
    fn report_luns(&mut self, target: u16, out: &mut [(u16, u32)]) -> Option<usize> {
        let cdb = [
            REPORT_LUNS,
            0,
            (REPORT_LUNS_BYTES >> 24) as u8,
            (REPORT_LUNS_BYTES >> 16) as u8,
            (REPORT_LUNS_BYTES >> 8) as u8,
            REPORT_LUNS_BYTES as u8,
            0,
            0,
            0,
            0,
            0,
            0,
        ];
        let result = self
            .command(target, 0, &cdb, DataDirection::In, REPORT_LUNS_BYTES)
            .ok()?;
        if !result.success() {
            return None;
        }
        let data = self.data_slice(REPORT_LUNS_BYTES as usize)?;
        Some(parse_lun_list(data, out))
    }

    fn probe_lun(&mut self, target: u16, lun: u32) {
        if self.find_disk(target, lun).is_some() {
            return;
        }
        if !self.test_unit_ready(target, lun) {
            return;
        }
        let Some(inquiry) = self.inquiry(target, lun) else {
            return;
        };
        // Only direct-access block devices are handled by this driver.
        if inquiry.peripheral != 0 {
            return;
        }
        let Some((blocks, block_size)) = self.capacity(target, lun) else {
            return;
        };
        if blocks == 0 {
            return;
        }
        let index = self.disk_count;
        self.disks[index] = DiskInfo {
            target,
            lun,
            block_size,
            blocks,
            vendor: inquiry.vendor,
            product: inquiry.product,
            present: true,
        };
        self.disk_count = index + 1;
        serial::print("Virtio-SCSI: disk ");
        serial::print_u64(index as u64);
        serial::print(" target ");
        serial::print_u64(u64::from(target));
        serial::print(" lun ");
        serial::print_u64(u64::from(lun));
        serial::print(" blocks ");
        serial::print_u64(blocks);
        serial::print(" x ");
        serial::print_u64(u64::from(block_size));
        serial::println(" bytes");
    }

    fn test_unit_ready(&mut self, target: u16, lun: u32) -> bool {
        let cdb = [TEST_UNIT_READY, 0, 0, 0, 0, 0];
        match self.command(target, lun, &cdb, DataDirection::None, 0) {
            Ok(result) => result.success(),
            Err(_) => false,
        }
    }

    fn inquiry(&mut self, target: u16, lun: u32) -> Option<Inquiry> {
        let cdb = [INQUIRY, 0, 0, 0, INQUIRY_BYTES as u8, 0];
        let result = self
            .command(target, lun, &cdb, DataDirection::In, INQUIRY_BYTES)
            .ok()?;
        if !result.success() {
            return None;
        }
        let data = self.data_slice(INQUIRY_BYTES as usize)?;
        let mut inquiry = Inquiry {
            peripheral: data.first().copied().unwrap_or(0xFF) & 0x1F,
            ..Inquiry::default()
        };
        inquiry.vendor.copy_from_slice(data.get(8..16)?);
        inquiry.product.copy_from_slice(data.get(16..32)?);
        Some(inquiry)
    }

    fn capacity(&mut self, target: u16, lun: u32) -> Option<(u64, u32)> {
        let cdb = [READ_CAPACITY10, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let result = self
            .command(target, lun, &cdb, DataDirection::In, CAPACITY10_BYTES)
            .ok()?;
        if !result.success() {
            return None;
        }
        let data = self.data_slice(CAPACITY10_BYTES as usize)?;
        let last_lba = read_be32(data, 0)?;
        let block_size = read_be32(data, 4)?;
        let blocks = if last_lba == u32::MAX {
            // READ CAPACITY(10) saturates at 2 TiB; ask the 16-byte variant.
            let cdb16 = [
                SERVICE_ACTION_IN_16,
                0x10,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
            ];
            let result = self
                .command(target, lun, &cdb16, DataDirection::In, CAPACITY16_BYTES)
                .ok()?;
            if !result.success() {
                return None;
            }
            let data = self.data_slice(CAPACITY16_BYTES as usize)?;
            read_be64(data, 0)?.checked_add(1)?
        } else {
            u64::from(last_lba) + 1
        };
        if !(512..=4096).contains(&block_size) || !block_size.is_power_of_two() {
            return None;
        }
        Some((blocks, block_size))
    }

    // ---- Block I/O ----

    fn find_disk(&self, target: u16, lun: u32) -> Option<DiskInfo> {
        self.disks
            .iter()
            .take(self.disk_count)
            .find(|disk| disk.present && disk.target == target && disk.lun == lun)
            .copied()
    }

    fn find_disk_by_lun(&self, lun: u32) -> Option<DiskInfo> {
        let mut fallback = None;
        for disk in self.disks.iter().take(self.disk_count) {
            if !disk.present || disk.lun != lun {
                continue;
            }
            if disk.target == 0 {
                return Some(*disk);
            }
            if fallback.is_none() {
                fallback = Some(*disk);
            }
        }
        fallback
    }

    /// Largest number of blocks one READ(10)/WRITE(10) may carry: bounded by
    /// the 16-bit CDB length field, the device's max_sectors hint and the
    /// bounce buffer.
    fn chunk_blocks(&self, block_size: usize) -> u16 {
        let by_buffer = (DATA_BUFFER_BYTES / block_size.max(1)) as u32;
        let by_config = if self.max_sectors == 0 {
            u32::from(u16::MAX)
        } else {
            self.max_sectors
        };
        by_buffer.min(by_config).clamp(1, u32::from(u16::MAX)) as u16
    }

    fn read_disk(&mut self, target: u16, lun: u32, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        let Some(disk) = self.find_disk(target, lun) else {
            return BLOCK_DEV_ERR_IO;
        };
        let length =
            match transfer_len(lba, count, disk.blocks, disk.block_size as usize, buf.len()) {
                Ok(length) => length,
                Err(error) => return error,
            };
        let block_size = disk.block_size as usize;
        let chunk = usize::from(self.chunk_blocks(block_size));
        let mut done = 0usize;
        let mut current = lba;
        while done < length {
            let blocks = ((length - done) / block_size).min(chunk);
            if blocks == 0 {
                return BLOCK_DEV_ERR_BOUNDS;
            }
            let Ok(start) = u32::try_from(current) else {
                return BLOCK_DEV_ERR_BOUNDS;
            };
            // READ(10) carries a 32-bit LBA and a 16-bit block count.
            if current + blocks as u64 > 0x1_0000_0000 {
                return BLOCK_DEV_ERR_BOUNDS;
            }
            let bytes = (blocks * block_size) as u32;
            let cdb = read10_cdb(start, blocks as u16);
            let result = match self.command(target, lun, &cdb, DataDirection::In, bytes) {
                Ok(result) => result,
                Err(_) => return BLOCK_DEV_ERR_IO,
            };
            if !result.success() || result.residual != 0 {
                return BLOCK_DEV_ERR_IO;
            }
            // SAFETY: the read filled bytes <= DATA_BUFFER_BYTES of the bounce
            // buffer and `buf` holds at least done + blocks*block_size bytes.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    self.data_buffer.cpu as *const u8,
                    buf.as_mut_ptr().add(done),
                    blocks * block_size,
                );
            }
            done += blocks * block_size;
            current += blocks as u64;
        }
        BLOCK_DEV_OK
    }

    fn write_disk(&mut self, target: u16, lun: u32, lba: u64, count: u32, buf: &[u8]) -> i32 {
        let Some(disk) = self.find_disk(target, lun) else {
            return BLOCK_DEV_ERR_IO;
        };
        let length =
            match transfer_len(lba, count, disk.blocks, disk.block_size as usize, buf.len()) {
                Ok(length) => length,
                Err(error) => return error,
            };
        let block_size = disk.block_size as usize;
        let chunk = usize::from(self.chunk_blocks(block_size));
        let mut done = 0usize;
        let mut current = lba;
        while done < length {
            let blocks = ((length - done) / block_size).min(chunk);
            if blocks == 0 {
                return BLOCK_DEV_ERR_BOUNDS;
            }
            let Ok(start) = u32::try_from(current) else {
                return BLOCK_DEV_ERR_BOUNDS;
            };
            if current + blocks as u64 > 0x1_0000_0000 {
                return BLOCK_DEV_ERR_BOUNDS;
            }
            let bytes = (blocks * block_size) as u32;
            // SAFETY: the bounce buffer is DATA_BUFFER_BYTES and bytes is at
            // most chunk_blocks * block_size; `buf` holds at least
            // done + blocks*block_size bytes.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    buf.as_ptr().add(done),
                    self.data_buffer.cpu as *mut u8,
                    blocks * block_size,
                );
            }
            let cdb = write10_cdb(start, blocks as u16);
            let result = match self.command(target, lun, &cdb, DataDirection::Out, bytes) {
                Ok(result) => result,
                Err(_) => return BLOCK_DEV_ERR_IO,
            };
            if !result.success() || result.residual != 0 {
                return BLOCK_DEV_ERR_IO;
            }
            done += blocks * block_size;
            current += blocks as u64;
        }
        BLOCK_DEV_OK
    }

    fn flush_disk(&mut self, target: u16, lun: u32) -> i32 {
        if self.find_disk(target, lun).is_none() {
            return BLOCK_DEV_ERR_IO;
        }
        // LBA and block count zero flush the whole device write cache.
        let cdb = [SYNCHRONIZE_CACHE10, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        match self.command(target, lun, &cdb, DataDirection::None, 0) {
            Ok(result) if result.success() => BLOCK_DEV_OK,
            _ => BLOCK_DEV_ERR_IO,
        }
    }

    fn release_dma(&mut self) {
        release_queue(&mut self.control);
        release_queue(&mut self.event);
        release_queue(&mut self.request);
        free_dma(self.request_buffer, REQUEST_BUFFER_BYTES);
        free_dma(self.response_buffer, RESPONSE_BUFFER_BYTES);
        free_dma(self.data_buffer, DATA_BUFFER_BYTES);
        self.request_buffer = DmaPage::empty();
        self.response_buffer = DmaPage::empty();
        self.data_buffer = DmaPage::empty();
    }
}

impl Drop for VirtioScsiDevice {
    fn drop(&mut self) {
        // Quiesce the device before returning queue memory to the allocator:
        // a device that still owns a queue could DMA into freed pages.
        let _ = self.transport.reset(RESET_POLLS);
        self.release_dma();
    }
}

// ---- Block device front end ----

struct ScsiDisk {
    name: String,
    target: u16,
    lun: u32,
    block_size: u32,
    blocks: u64,
}

impl BlockDevice for ScsiDisk {
    fn name(&self) -> &str {
        &self.name
    }

    fn block_size(&self) -> u32 {
        self.block_size
    }

    fn total_blocks(&self) -> u64 {
        self.blocks
    }

    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        disk_read(self.target, self.lun, lba, count, buf)
    }

    fn write_blocks(&mut self, lba: u64, count: u32, buf: &[u8]) -> i32 {
        disk_write(self.target, self.lun, lba, count, buf)
    }

    fn flush(&mut self) -> i32 {
        disk_flush(self.target, self.lun)
    }

    fn flush_is_durable(&self) -> bool {
        // SYNCHRONIZE CACHE(10) is a real device cache barrier.
        true
    }

    fn category(&self) -> StorageCategory {
        StorageCategory::Hdd
    }
}

fn disk_read(target: u16, lun: u32, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
    let mut state = VIRTIO_SCSI.lock();
    match state.as_mut() {
        Some(device) => device.read_disk(target, lun, lba, count, buf),
        None => BLOCK_DEV_ERR_IO,
    }
}

fn disk_write(target: u16, lun: u32, lba: u64, count: u32, buf: &[u8]) -> i32 {
    let mut state = VIRTIO_SCSI.lock();
    match state.as_mut() {
        Some(device) => device.write_disk(target, lun, lba, count, buf),
        None => BLOCK_DEV_ERR_IO,
    }
}

fn disk_flush(target: u16, lun: u32) -> i32 {
    let mut state = VIRTIO_SCSI.lock();
    match state.as_mut() {
        Some(device) => device.flush_disk(target, lun),
        None => BLOCK_DEV_ERR_IO,
    }
}

/// Read `count` blocks of `lun` into `buf`.
///
/// When several targets expose the same LUN number, target 0 is preferred.
pub fn read_blocks(lun: u32, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
    let mut state = VIRTIO_SCSI.lock();
    let Some(device) = state.as_mut() else {
        return BLOCK_DEV_ERR_IO;
    };
    let Some(disk) = device.find_disk_by_lun(lun) else {
        return BLOCK_DEV_ERR_IO;
    };
    device.read_disk(disk.target, disk.lun, lba, count, buf)
}

/// Write `count` blocks of `lun` from `buf`.
///
/// When several targets expose the same LUN number, target 0 is preferred.
pub fn write_blocks(lun: u32, lba: u64, count: u32, buf: &[u8]) -> i32 {
    let mut state = VIRTIO_SCSI.lock();
    let Some(device) = state.as_mut() else {
        return BLOCK_DEV_ERR_IO;
    };
    let Some(disk) = device.find_disk_by_lun(lun) else {
        return BLOCK_DEV_ERR_IO;
    };
    device.write_disk(disk.target, disk.lun, lba, count, buf)
}

pub fn is_ready() -> bool {
    VIRTIO_SCSI.lock().is_some()
}

pub fn disk_count() -> usize {
    match VIRTIO_SCSI.lock().as_ref() {
        Some(device) => device.disk_count,
        None => 0,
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

fn find_controller() -> Option<pci::PciDevice> {
    pci::find_device(VIRTIO_VENDOR, VIRTIO_SCSI_MODERN)
        .or_else(|| pci::find_device(VIRTIO_VENDOR, VIRTIO_SCSI_LEGACY))
}

fn bring_up(device: &pci::PciDevice) -> Result<VirtioScsiDevice, &'static str> {
    pci::enable_bus_mastering(device.bus, device.slot, device.func);
    let config = read_pci_config(device);
    let layout = parse_pci_capabilities(&config);
    if !layout.complete() {
        return Err("modern virtio PCI capabilities incomplete");
    }
    let bars = map_bars(device, &layout)?;
    let transport = Transport::new(bars, layout)?;
    let mut scsi = VirtioScsiDevice::new(transport);
    scsi.allocate()?;
    scsi.initialize()?;
    scsi.discover();
    Ok(scsi)
}

fn register_disk(disk: &DiskInfo, index: usize, address: u64, irq: u8) {
    let name = format!("vscsi{}", index);
    let _ = purple_detect::register(
        purple_detect::DeviceCategory::Storage,
        &name,
        disk.vendor_str(),
        disk.product_str(),
        "VIRTIO",
        address,
        irq,
        purple_detect::DeviceState::Active,
    );
    if block_dev::has_capacity() {
        let device = ScsiDisk {
            name: name.clone(),
            target: disk.target,
            lun: disk.lun,
            block_size: disk.block_size,
            blocks: disk.blocks,
        };
        block_dev::register(Box::leak(Box::new(device)));
    } else {
        serial::println("Virtio-SCSI: block device registry full, disk not exposed");
    }
}

/// Probe and initialize the first Virtio-SCSI controller, discover its disks
/// and register them.  Returns true when the controller is online.
pub fn init() -> bool {
    if VIRTIO_SCSI.lock().is_some() {
        return true;
    }
    let Some(pci_device) = find_controller() else {
        return false;
    };
    match bring_up(&pci_device) {
        Ok(device) => {
            let disks = device.disks;
            let count = device.disk_count;
            let address = ((pci_device.bus as u64) << 16)
                | ((pci_device.slot as u64) << 11)
                | ((pci_device.func as u64) << 8);
            *VIRTIO_SCSI.lock() = Some(device);
            for index in 0..count {
                register_disk(&disks[index], index, address, pci_device.irq_line);
            }
            serial::print("Virtio-SCSI: controller online, ");
            serial::print_u64(count as u64);
            serial::println(" disk(s)");
            true
        }
        Err(reason) => {
            disable_bus_mastering(&pci_device);
            serial::print("Virtio-SCSI: unavailable: ");
            serial::println(reason);
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_header_encodes_lun_tag_and_cdb() {
        let mut header = [0u8; CMD_HEADER_PREFIX + 32];
        let cdb = [READ10, 0, 0, 0, 0, 0, 0, 0, 1, 0];
        let tag = 0x0102_0304_0506_0708u64;
        let length = build_cmd_header(&mut header, 3, 0x1234, tag, &cdb, 32).unwrap();
        assert_eq!(length, 51);
        assert_eq!(&header[..4], &[1, 3, 0x52, 0x34]);
        assert_eq!(u64::from_le_bytes(header[8..16].try_into().unwrap()), tag);
        assert_eq!(&header[19..29], &cdb);
        assert_eq!(&header[29..51], &[0u8; 22]);
    }

    #[test]
    fn command_header_uses_low_lun_without_flag() {
        let mut header = [0u8; CMD_HEADER_PREFIX + 32];
        let length = build_cmd_header(&mut header, 0, 5, 1, &[0x00; 6], 32).unwrap();
        assert_eq!(length, 51);
        assert_eq!(&header[..4], &[1, 0, 0, 5]);
    }

    #[test]
    fn command_header_rejects_oversized_cdb() {
        let mut header = [0u8; CMD_HEADER_PREFIX + 32];
        assert_eq!(build_cmd_header(&mut header, 0, 0, 1, &[0u8; 17], 16), None);
        assert_eq!(build_cmd_header(&mut header, 0, 0, 1, &[], 32), None);
    }

    #[test]
    fn read10_cdb_is_big_endian() {
        assert_eq!(
            read10_cdb(0x1234_5678, 0x0102),
            [0x28, 0, 0x12, 0x34, 0x56, 0x78, 0, 0x01, 0x02, 0]
        );
        assert_eq!(
            write10_cdb(0x1234_5678, 0x0102),
            [0x2A, 0, 0x12, 0x34, 0x56, 0x78, 0, 0x01, 0x02, 0]
        );
    }

    #[test]
    fn fixed_and_descriptor_sense_are_parsed() {
        let mut fixed = [0u8; 18];
        fixed[0] = 0x70;
        fixed[2] = 0x06;
        fixed[12] = 0x29;
        fixed[13] = 0x00;
        assert_eq!(parse_sense(&fixed), (6, 0x29, 0));
        let descriptor = [0x72, 0x06, 0x3A, 0x09, 0, 0, 0, 0];
        assert_eq!(parse_sense(&descriptor), (6, 0x3A, 9));
        assert_eq!(parse_sense(&[]), (0, 0, 0));
    }

    #[test]
    fn report_luns_list_is_bounds_checked() {
        let data = [
            0, 0, 0, 16, // list length
            1, 0, 0, 0, 0, 0, 0, 0, // target 0, lun 0
            1, 2, 0x41, 0x02, 0, 0, 0, 0, // target 2, lun 0x102
        ];
        let mut out = [(0u16, 0u32); 4];
        assert_eq!(parse_lun_list(&data, &mut out), 2);
        assert_eq!(out[0], (0, 0));
        assert_eq!(out[1], (2, 0x102));
        // A length beyond the buffer is clamped, not trusted.
        let mut short = [0u8; 12];
        short[3] = 200;
        assert_eq!(parse_lun_list(&short, &mut out), 0);
        // Truncated list stops at the last complete entry.
        let truncated = [0, 0, 0, 16, 1, 0, 0, 0, 1, 2, 3, 4];
        assert_eq!(parse_lun_list(&truncated, &mut out), 1);
        let partial = [0, 0, 0, 16, 1, 0, 0, 0, 1, 2];
        assert_eq!(parse_lun_list(&partial, &mut out), 0);
    }

    #[test]
    fn transfer_chunking_is_bounded() {
        let transport = Transport {
            bars: [0; 6],
            common: VirtioPciCap::default(),
            notify: VirtioPciCap::default(),
            isr: None,
            device: None,
            notify_multiplier: 0,
        };
        let mut device = VirtioScsiDevice::new(transport);
        device.max_sectors = 0;
        assert_eq!(device.chunk_blocks(512), 128);
        assert_eq!(device.chunk_blocks(4096), 16);
        device.max_sectors = 4;
        assert_eq!(device.chunk_blocks(512), 4);
        assert_eq!(device.chunk_blocks(4096), 4);
    }
}
