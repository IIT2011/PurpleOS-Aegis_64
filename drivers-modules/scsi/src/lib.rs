//! Virtio-SCSI host driver (APDRV ABI v3 module).
//!
//! Port of the compiled-in `src/drivers/storage/virtio_scsi.rs` host driver:
//! modern virtio-pci transport, three split virtqueues (control, event,
//! request), SCSI command execution (TEST UNIT READY, INQUIRY, REPORT LUNS,
//! READ CAPACITY(10/16), READ(10), WRITE(10), SYNCHRONIZE CACHE(10)), LUN
//! discovery and `BlockOpsV1` registration for every discovered disk.
//!
//! Differences from the compiled-in driver are forced by the APDRV surface
//! (see REPORT.md): the kernel `Spinlock` becomes a local atomic lock, the
//! APIC-timer `wait_for` becomes bounded spin loops (no timer import), heap
//! `String`/`Box` device names become static per-disk tables, and
//! PurpleDetect registration has no module import (logged instead).

#![no_std]
#![no_main]

use aegis_driver_sdk::*;
use core::ffi::c_void;
use core::sync::atomic::{fence, AtomicBool, Ordering};

// ---- PCI identity ----

const VIRTIO_VENDOR: u16 = 0x1AF4;
/// Modern virtio-scsi (`0x1040 + VIRTIO_ID_SCSI`).
const VIRTIO_SCSI_MODERN: u16 = 0x1048;
/// Transitional/legacy virtio-scsi. Driven through the modern transport
/// when the modern capability set is present; a legacy-only device is
/// rejected (same policy as the compiled-in driver).
const VIRTIO_SCSI_LEGACY: u16 = 0x1004;

// ---- Modern virtio-pci common configuration (Virtio 1.4, 4.1.4.3) ----

const COMMON_DEVICE_FEATURE_SELECT: u64 = 0x00;
const COMMON_DEVICE_FEATURE: u64 = 0x04;
const COMMON_DRIVER_FEATURE_SELECT: u64 = 0x08;
const COMMON_DRIVER_FEATURE: u64 = 0x0C;
const COMMON_NUM_QUEUES: u64 = 0x12;
const COMMON_DEVICE_STATUS: u64 = 0x14;
const COMMON_QUEUE_SELECT: u64 = 0x16;
const COMMON_QUEUE_SIZE: u64 = 0x18;
const COMMON_QUEUE_ENABLE: u64 = 0x1C;
const COMMON_QUEUE_NOTIFY_OFF: u64 = 0x1E;
const COMMON_QUEUE_DESC: u64 = 0x20;
const COMMON_QUEUE_DRIVER: u64 = 0x28;
const COMMON_QUEUE_DEVICE: u64 = 0x30;

/// `VIRTIO_F_VERSION_1` is feature bit 32 (high word bit 0).
const VIRTIO_F_VERSION_1: u32 = 32;

const VIRTIO_PCI_STATUS_ACKNOWLEDGE: u8 = 1;
const VIRTIO_PCI_STATUS_DRIVER: u8 = 2;
const VIRTIO_PCI_STATUS_DRIVER_OK: u8 = 4;
const VIRTIO_PCI_STATUS_FEATURES_OK: u8 = 8;
const VIRTIO_PCI_STATUS_NEEDS_RESET: u8 = 64;
const VIRTIO_PCI_STATUS_FAILED: u8 = 128;

const DESC_F_NEXT: u16 = 1;
const DESC_F_WRITE: u16 = 2;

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
const QUEUE_PAGE_BYTES: usize = 4096;

const REQUEST_BUFFER_BYTES: usize = 4096;
const RESPONSE_BUFFER_BYTES: usize = 4096;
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

/// Poll bound for one virtqueue request. The compiled-in driver uses the
/// APIC timer (30 s); modules have no timer import, so the wait is a spin
/// count like the virtio-blk module's.
const IO_SPIN_LIMIT: u64 = 200_000_000;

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

// ---- Block-layer result codes (mirror the kernel's block_dev.rs) ----

const BLOCK_DEV_OK: i32 = 0;
const BLOCK_DEV_ERR_IO: i32 = -1;
const BLOCK_DEV_ERR_BOUNDS: i32 = -2;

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

// ---- PCI capability parsing ----
// Same walk as the compiled-in driver (which shares it with aegis3d's
// virtio_gpu module), but fed from an SDK-read 256-byte config image.

#[derive(Copy, Clone, Default)]
struct VirtioPciCap {
    bar: u8,
    offset: u32,
    length: u32,
}

#[derive(Copy, Clone, Default)]
struct VirtioPciLayout {
    common: Option<VirtioPciCap>,
    notify: Option<VirtioPciCap>,
    isr: Option<VirtioPciCap>,
    device: Option<VirtioPciCap>,
    notify_off_multiplier: u32,
}

impl VirtioPciLayout {
    fn complete(&self) -> bool {
        self.common.is_some() && self.notify.is_some() && self.device.is_some()
    }
}

fn read_pci_config(loc: u32) -> [u8; 256] {
    let mut config = [0u8; 256];
    let mut offset = 0usize;
    while offset < config.len() {
        let value = cfg_read_u32(loc, offset as u32).to_le_bytes();
        // SAFETY: offset is a multiple of 4 below 256, so 4 bytes fit. raw
        // pointer arithmetic avoids a slice bounds check (and its panic
        // symbol, which the APDRV loader cannot resolve).
        unsafe {
            core::ptr::copy_nonoverlapping(value.as_ptr(), config.as_mut_ptr().add(offset), 4);
        }
        offset += 4;
    }
    config
}

fn config_byte(config: &[u8; 256], offset: usize) -> u8 {
    config.get(offset).copied().unwrap_or(0)
}

fn parse_pci_capabilities(config: &[u8; 256]) -> VirtioPciLayout {
    let mut layout = VirtioPciLayout::default();
    // Capability list requires the status bit; a zero pointer means none.
    if (u16::from_le_bytes([config[0x06], config[0x07]]) & 0x10) == 0 {
        return layout;
    }
    let mut pointer = (config[0x34] & 0xFC) as usize;
    if pointer < 0x40 || pointer > 0xFC {
        return layout;
    }
    let mut visited = [false; 256];
    let mut guard = 0;
    while pointer != 0 && pointer + 16 <= config.len() && guard < 48 {
        let Some(seen) = visited.get_mut(pointer) else {
            break;
        };
        if *seen {
            break;
        }
        *seen = true;
        guard += 1;
        let cap_id = config_byte(config, pointer);
        let next = (config_byte(config, pointer + 1) & 0xFC) as usize;
        if cap_id == 0x09 {
            let cfg_type = config_byte(config, pointer + 3);
            let cap = VirtioPciCap {
                bar: config_byte(config, pointer + 4),
                offset: u32::from_le_bytes([
                    config_byte(config, pointer + 8),
                    config_byte(config, pointer + 9),
                    config_byte(config, pointer + 10),
                    config_byte(config, pointer + 11),
                ]),
                length: u32::from_le_bytes([
                    config_byte(config, pointer + 12),
                    config_byte(config, pointer + 13),
                    config_byte(config, pointer + 14),
                    config_byte(config, pointer + 15),
                ]),
            };
            match cfg_type {
                1 => layout.common = Some(cap),
                2 => {
                    layout.notify = Some(cap);
                    layout.notify_off_multiplier = u32::from_le_bytes([
                        config_byte(config, pointer + 16),
                        config_byte(config, pointer + 17),
                        config_byte(config, pointer + 18),
                        config_byte(config, pointer + 19),
                    ]);
                }
                3 => layout.isr = Some(cap),
                4 => layout.device = Some(cap),
                _ => {}
            }
        }
        if next == 0 || next == pointer {
            break;
        }
        pointer = next;
    }
    layout
}

// ---- Modern virtio-pci transport ----
// Each access is bounds-checked against the capability length, so a write
// can never land outside the range mapped with `mmio_map` (the same
// invariant the compiled-in driver gets from `mmio_address`).

fn mmio_read_u8(mmio: &Mmio, offset: u64) -> Option<u8> {
    if offset.checked_add(1)? > mmio.size as u64 {
        return None;
    }
    // SAFETY: the offset is inside the mapped capability range.
    Some(unsafe { mmio.read_u8(offset as usize) })
}

fn mmio_read_u16(mmio: &Mmio, offset: u64) -> Option<u16> {
    if offset.checked_add(2)? > mmio.size as u64 {
        return None;
    }
    // SAFETY: see mmio_read_u8; the width is part of the bounds check.
    Some(unsafe { mmio.read_u16(offset as usize) })
}

fn mmio_read_u32(mmio: &Mmio, offset: u64) -> Option<u32> {
    if offset.checked_add(4)? > mmio.size as u64 {
        return None;
    }
    // SAFETY: see mmio_read_u8; the width is part of the bounds check.
    Some(unsafe { mmio.read_u32(offset as usize) })
}

fn mmio_write_u8(mmio: &Mmio, offset: u64, value: u8) -> bool {
    if offset.checked_add(1).is_none_or(|end| end > mmio.size as u64) {
        return false;
    }
    // SAFETY: the offset is inside the mapped capability range.
    unsafe { mmio.write_u8(offset as usize, value) };
    true
}

fn mmio_write_u16(mmio: &Mmio, offset: u64, value: u16) -> bool {
    if offset.checked_add(2).is_none_or(|end| end > mmio.size as u64) {
        return false;
    }
    // SAFETY: see mmio_write_u8; the width is part of the bounds check.
    unsafe { mmio.write_u16(offset as usize, value) };
    true
}

fn mmio_write_u32(mmio: &Mmio, offset: u64, value: u32) -> bool {
    if offset.checked_add(4).is_none_or(|end| end > mmio.size as u64) {
        return false;
    }
    // SAFETY: see mmio_write_u8; the width is part of the bounds check.
    unsafe { mmio.write_u32(offset as usize, value) };
    true
}

struct Transport {
    common: Mmio,
    notify: Mmio,
    isr: Option<Mmio>,
    device: Option<Mmio>,
    notify_multiplier: u32,
}

impl Transport {
    fn new(handle: u32, layout: VirtioPciLayout) -> Result<Self, &'static str> {
        let common_cap = layout.common.ok_or("missing common capability")?;
        let notify_cap = layout.notify.ok_or("missing notify capability")?;
        let device_cap = layout.device.ok_or("missing device capability")?;
        // The common configuration reaches COMMON_QUEUE_DEVICE + 8.
        if common_cap.length < 0x38 {
            return Err("common configuration capability too small");
        }
        if notify_cap.length < 2 {
            return Err("notification capability too small");
        }
        // virtio_scsi_config is 36 bytes.
        if device_cap.length < 36 {
            return Err("device configuration capability too small");
        }
        let common = map_cap(handle, &common_cap).ok_or("common config map failed")?;
        let notify = map_cap(handle, &notify_cap).ok_or("notify config map failed")?;
        let isr = match layout.isr {
            Some(cap) => Some(map_cap(handle, &cap).ok_or("ISR config map failed")?),
            None => None,
        };
        let device = map_cap(handle, &device_cap).ok_or("device config map failed")?;
        Ok(Self {
            common,
            notify,
            isr,
            device: Some(device),
            notify_multiplier: layout.notify_off_multiplier,
        })
    }

    fn read8_common(&self, offset: u64) -> Option<u8> {
        mmio_read_u8(&self.common, offset)
    }

    fn read16_common(&self, offset: u64) -> Option<u16> {
        mmio_read_u16(&self.common, offset)
    }

    fn read32_common(&self, offset: u64) -> Option<u32> {
        mmio_read_u32(&self.common, offset)
    }

    fn write8_common(&self, offset: u64, value: u8) -> bool {
        mmio_write_u8(&self.common, offset, value)
    }

    fn write16_common(&self, offset: u64, value: u16) -> bool {
        mmio_write_u16(&self.common, offset, value)
    }

    fn write32_common(&self, offset: u64, value: u32) -> bool {
        mmio_write_u32(&self.common, offset, value)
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
        if mmio_write_u16(&self.notify, offset, queue_index) {
            Ok(())
        } else {
            Err("notify write failed")
        }
    }

    /// Reading the ISR acknowledges the device interrupt; without an IRQ
    /// handler this keeps a polled device from leaving INTx asserted.
    fn acknowledge_interrupt(&self) {
        if let Some(isr) = self.isr {
            let _ = mmio_read_u8(&isr, 0);
        }
    }

    fn read_device_config16(&self, offset: u64) -> Option<u16> {
        mmio_read_u16(&self.device?, offset)
    }

    fn read_device_config32(&self, offset: u64) -> Option<u32> {
        mmio_read_u32(&self.device?, offset)
    }
}

/// Map one virtio PCI capability region as cache-disabled MMIO.
fn map_cap(handle: u32, cap: &VirtioPciCap) -> Option<Mmio> {
    if cap.length == 0 {
        return None;
    }
    let (kind, bar_addr) = dev_bar(handle, cap.bar as u32);
    if kind != 0 || bar_addr == 0 {
        return None;
    }
    let start = bar_addr.checked_add(u64::from(cap.offset))?;
    let page_off = start & 0xFFF;
    let map_start = start & !0xFFF;
    let map_len = (page_off + u64::from(cap.length) + 0xFFF) & !0xFFF;
    if mmio_map(map_start, map_len) == 0 {
        return None;
    }
    Some(Mmio::new(start, cap.length as usize))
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

        // Queue size is a nonzero power of two, so masking is `% size`
        // without the division's panic path.
        let slot = u64::from(self.avail_index & (self.size - 1));
        write_u16(self.avail.cpu + 4 + slot * 2, 0);
        // Publish the descriptor writes before the device can observe the
        // availability index.
        fence(Ordering::SeqCst);
        self.avail_index = self.avail_index.wrapping_add(1);
        write_u16(self.avail.cpu + 2, self.avail_index);
        fence(Ordering::SeqCst);
        transport.notify(self.index, self.notify_offset)?;

        // Bounded poll of the used-ring index (no timer import in modules).
        let mut spins = 0u64;
        while read_u16(self.used.cpu + 2) == self.used_seen {
            spins += 1;
            if spins > IO_SPIN_LIMIT {
                return Err("virtio request timed out");
            }
            core::hint::spin_loop();
        }
        // The device wrote the used entry before publishing the index;
        // order our reads after observing it.
        fence(Ordering::SeqCst);
        let used_index = read_u16(self.used.cpu + 2);
        if used_index != self.used_seen.wrapping_add(1) {
            return Err("virtqueue used index desynchronized");
        }
        let used_slot = u64::from(self.used_seen & (self.size - 1));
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
    let mut phys = 0u64;
    let pointer = dma_alloc(bytes as u64, &mut phys);
    if pointer.is_null() {
        return Err("DMA allocation failed");
    }
    Ok(DmaPage {
        cpu: pointer as u64,
        dma: phys,
    })
}

fn free_dma(page: DmaPage, bytes: usize) {
    if page.cpu != 0 {
        dma_free(page.cpu as *mut u8, bytes as u64);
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
    let Some(prefix) = out.get_mut(..header_len) else {
        return None;
    };
    prefix.fill(0);
    out[0] = 1;
    out[1] = (target & 0xFF) as u8;
    if lun >= 256 {
        out[2] = (((lun >> 8) as u8) & 0x3F) | 0x40;
    }
    out[3] = (lun & 0xFF) as u8;
    let tag_bytes = tag.to_le_bytes();
    // SAFETY: out is at least header_len (>= 19 + cdb.len()) bytes; every
    // copy is bounded by the checks above and uses fixed lengths.
    unsafe {
        core::ptr::copy_nonoverlapping(tag_bytes.as_ptr(), out.as_mut_ptr().add(8), 8);
    }
    // task_attr, prio and crn stay zero for SIMPLE requests.
    let Some(cdb_dst) = out.get_mut(CMD_HEADER_PREFIX..CMD_HEADER_PREFIX + cdb.len()) else {
        return None;
    };
    // SAFETY: destination range has exactly cdb.len() bytes.
    unsafe {
        core::ptr::copy_nonoverlapping(cdb.as_ptr(), cdb_dst.as_mut_ptr(), cdb.len());
    }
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
        let Some(source) = data.get(offset..offset + 8) else {
            break;
        };
        let mut entry = [0u8; 8];
        // SAFETY: the range above is exactly 8 bytes.
        unsafe { core::ptr::copy_nonoverlapping(source.as_ptr(), entry.as_mut_ptr(), 8) };
        // Virtio encodes LUNs as: 1, target, high (0x40 flag), low.
        if entry[0] == 1 {
            let target = u16::from(entry[1]);
            let lun = ((u32::from(entry[2]) << 8) | u32::from(entry[3])) & 0x3FFF;
            let Some(slot) = out.get_mut(count) else {
                break;
            };
            *slot = (target, lun);
            count += 1;
        }
        offset += 8;
    }
    count
}

/// Bounds-check a block request (from `src/drivers/storage/mod.rs`).
fn transfer_len(
    lba: u64,
    count: u32,
    blocks: u64,
    block_size: usize,
    buffer_len: usize,
) -> Result<usize, i32> {
    if count == 0 {
        return Ok(0);
    }
    let len = (count as usize)
        .checked_mul(block_size)
        .ok_or(BLOCK_DEV_ERR_BOUNDS)?;
    if lba
        .checked_add(u64::from(count))
        .is_none_or(|end| end > blocks)
        || len > buffer_len
    {
        return Err(BLOCK_DEV_ERR_BOUNDS);
    }
    Ok(len)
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
        ascii_str(&self.vendor, "Virtio")
    }

    fn product_str(&self) -> &str {
        ascii_str(&self.product, "SCSI Disk")
    }
}

/// Strip trailing/leading spaces and NULs without slice-index panics.
fn trim_ascii(bytes: &[u8]) -> &[u8] {
    let mut start = 0usize;
    let mut end = bytes.len();
    while let Some(&byte) = bytes.get(start) {
        if byte == b' ' || byte == 0 {
            start += 1;
        } else {
            break;
        }
    }
    while end > start {
        match bytes.get(end - 1) {
            Some(&byte) if byte == b' ' || byte == 0 => end -= 1,
            _ => break,
        }
    }
    bytes.get(start..end).unwrap_or(&[])
}

/// Decode an ASCII INQUIRY field; `fallback` when empty or non-ASCII.
fn ascii_str<'a>(bytes: &'a [u8], fallback: &'static str) -> &'a str {
    let trimmed = trim_ascii(bytes);
    if trimmed.is_empty() || !trimmed.iter().all(|byte| byte.is_ascii()) {
        return fallback;
    }
    // SAFETY: every byte is ASCII, which is valid UTF-8.
    unsafe { core::str::from_utf8_unchecked(trimmed) }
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
    handle: u32,
    loc: u32,
}

impl VirtioScsiDevice {
    fn new(transport: Transport, handle: u32, loc: u32) -> Self {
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
            handle,
            loc,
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
        // SAFETY: the bounce buffer is a DMA allocation of DATA_BUFFER_BYTES
        // and length was bounded above.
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

        // Fixed descriptor chains per direction (no dynamic slice index).
        let request_dma = self.request_buffer.dma;
        let data_dma = self.data_buffer.dma;
        let response_dma = self.response_buffer.dma;
        let header_len_u32 = header_len as u32;
        let response_len_u32 = response_len as u32;
        let (submitted, total) = match direction {
            DataDirection::Out => {
                let chain = [
                    (request_dma, header_len_u32, false),
                    (data_dma, bytes, false),
                    (response_dma, response_len_u32, true),
                ];
                (
                    self.request.submit(&self.transport, &chain),
                    u64::from(header_len_u32) + u64::from(bytes) + u64::from(response_len_u32),
                )
            }
            DataDirection::In => {
                let chain = [
                    (request_dma, header_len_u32, false),
                    (response_dma, response_len_u32, true),
                    (data_dma, bytes, true),
                ];
                (
                    self.request.submit(&self.transport, &chain),
                    u64::from(header_len_u32) + u64::from(response_len_u32) + u64::from(bytes),
                )
            }
            DataDirection::None => {
                let chain = [
                    (request_dma, header_len_u32, false),
                    (response_dma, response_len_u32, true),
                ];
                (
                    self.request.submit(&self.transport, &chain),
                    u64::from(header_len_u32) + u64::from(response_len_u32),
                )
            }
        };

        let used = match submitted {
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
        let disk = DiskInfo {
            target,
            lun,
            block_size,
            blocks,
            vendor: inquiry.vendor,
            product: inquiry.product,
            present: true,
        };
        let Some(slot) = self.disks.get_mut(index) else {
            return;
        };
        *slot = disk;
        self.disk_count = index + 1;
        log("VSCSI: disk found\n");
        log_u64("  index=", index as u64);
        log_u64("  target=", u64::from(target));
        log_u64("  lun=", u64::from(lun));
        log_u64("  blocks=", blocks);
        log_u64("  block_size=", u64::from(block_size));
        log("  vendor=");
        log(disk.vendor_str());
        log(" product=");
        log(disk.product_str());
        log("\n");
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
        let vendor = data.get(8..16)?;
        let product = data.get(16..32)?;
        // SAFETY: the ranges above are exactly 8 and 16 bytes.
        unsafe {
            core::ptr::copy_nonoverlapping(vendor.as_ptr(), inquiry.vendor.as_mut_ptr(), 8);
            core::ptr::copy_nonoverlapping(product.as_ptr(), inquiry.product.as_mut_ptr(), 16);
        }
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

    /// Kept from the compiled-in driver's LUN-addressed front end. Modules
    /// register one block device per disk instead, so nothing calls it yet.
    #[allow(dead_code)]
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
    /// bounce buffer. Counted by subtraction so no division (and no
    /// division-by-zero panic symbol) is emitted.
    fn chunk_blocks(&self, block_size: usize) -> u16 {
        let mut by_buffer = 0u32;
        let mut remaining = DATA_BUFFER_BYTES;
        while block_size != 0 && remaining >= block_size && by_buffer < u32::from(u16::MAX) {
            remaining -= block_size;
            by_buffer += 1;
        }
        if by_buffer == 0 {
            by_buffer = 1;
        }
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
            let Some(blocks) = (length - done).checked_div(block_size) else {
                return BLOCK_DEV_ERR_BOUNDS;
            };
            let blocks = blocks.min(chunk);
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
            let Some(blocks) = (length - done).checked_div(block_size) else {
                return BLOCK_DEV_ERR_BOUNDS;
            };
            let blocks = blocks.min(chunk);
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

// ---- Module state ----

static LOCK: AtomicBool = AtomicBool::new(false);

struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        LOCK.store(false, Ordering::Release);
    }
}

fn lock_device() -> Guard {
    while LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    Guard
}

static mut DEVICE: Option<VirtioScsiDevice> = None;

fn device_ptr() -> *mut Option<VirtioScsiDevice> {
    &raw mut DEVICE
}

fn disable_bus_mastering(loc: u32) {
    let cmd = cfg_read_u32(loc, 0x04) & 0xFFFF;
    cfg_write_u32(loc, 0x04, cmd & !0x4);
}

// ---- Block device front end ----
// One `BlockOpsV1` table per possible disk so each device keeps its own
// static name; `ctx` points at the matching `DiskContext`.

#[derive(Copy, Clone)]
struct DiskContext {
    target: u16,
    lun: u32,
    block_size: u32,
    blocks: u64,
    active: bool,
}

const EMPTY_DISK_CONTEXT: DiskContext = DiskContext {
    target: 0,
    lun: 0,
    block_size: 0,
    blocks: 0,
    active: false,
};

static mut DISK_CONTEXT: [DiskContext; MAX_DISKS] = [EMPTY_DISK_CONTEXT; MAX_DISKS];
static mut REGISTERED_SLOTS: [u32; MAX_DISKS] = [u32::MAX; MAX_DISKS];

extern "C" fn disk_read(
    ctx: *mut c_void,
    lba: u64,
    count: u32,
    buf: *mut u8,
    len: usize,
) -> i32 {
    if ctx.is_null() || buf.is_null() {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let _guard = lock_device();
    let context = unsafe { &mut *(ctx as *mut DiskContext) };
    if !context.active {
        return BLOCK_DEV_ERR_IO;
    }
    let (target, lun) = (context.target, context.lun);
    // SAFETY: the block layer passes a buffer of `len` bytes for this call.
    let slice = unsafe { core::slice::from_raw_parts_mut(buf, len) };
    match unsafe { (*device_ptr()).as_mut() } {
        Some(device) => device.read_disk(target, lun, lba, count, slice),
        None => BLOCK_DEV_ERR_IO,
    }
}

extern "C" fn disk_write(
    ctx: *mut c_void,
    lba: u64,
    count: u32,
    buf: *const u8,
    len: usize,
) -> i32 {
    if ctx.is_null() || buf.is_null() {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let _guard = lock_device();
    let context = unsafe { &mut *(ctx as *mut DiskContext) };
    if !context.active {
        return BLOCK_DEV_ERR_IO;
    }
    let (target, lun) = (context.target, context.lun);
    // SAFETY: the block layer passes a buffer of `len` bytes for this call.
    let slice = unsafe { core::slice::from_raw_parts(buf, len) };
    match unsafe { (*device_ptr()).as_mut() } {
        Some(device) => device.write_disk(target, lun, lba, count, slice),
        None => BLOCK_DEV_ERR_IO,
    }
}

extern "C" fn disk_flush(ctx: *mut c_void) -> i32 {
    if ctx.is_null() {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let _guard = lock_device();
    let context = unsafe { &mut *(ctx as *mut DiskContext) };
    if !context.active {
        return BLOCK_DEV_ERR_IO;
    }
    let (target, lun) = (context.target, context.lun);
    match unsafe { (*device_ptr()).as_mut() } {
        Some(device) => device.flush_disk(target, lun),
        None => BLOCK_DEV_ERR_IO,
    }
}

extern "C" fn disk_block_size(ctx: *mut c_void) -> u32 {
    if ctx.is_null() {
        return 0;
    }
    unsafe { (*(ctx as *const DiskContext)).block_size }
}

extern "C" fn disk_total_blocks(ctx: *mut c_void) -> u64 {
    if ctx.is_null() {
        return 0;
    }
    unsafe { (*(ctx as *const DiskContext)).blocks }
}

extern "C" fn disk_quiesce(ctx: *mut c_void) -> i32 {
    if ctx.is_null() {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let _guard = lock_device();
    unsafe { (*(ctx as *mut DiskContext)).active = false };
    BLOCK_DEV_OK
}

extern "C" fn disk_release(_ctx: *mut c_void) -> i32 {
    // All DMA is owned by the controller, not by the per-disk context.
    BLOCK_DEV_OK
}

const fn disk_ops(name: &'static [u8], name_len: u32) -> BlockOpsV1 {
    BlockOpsV1 {
        size: BLOCK_OPS_SIZE,
        version: 1,
        read: Some(disk_read),
        write: Some(disk_write),
        flush: Some(disk_flush),
        block_size: Some(disk_block_size),
        total_blocks: Some(disk_total_blocks),
        quiesce: Some(disk_quiesce),
        release: Some(disk_release),
        name: name.as_ptr(),
        name_len,
        category: 1, // Hdd
        reserved: 0,
    }
}

static DISK_OPS: [BlockOpsV1; MAX_DISKS] = [
    disk_ops(b"vscsi0", 6),
    disk_ops(b"vscsi1", 6),
    disk_ops(b"vscsi2", 6),
    disk_ops(b"vscsi3", 6),
    disk_ops(b"vscsi4", 6),
    disk_ops(b"vscsi5", 6),
    disk_ops(b"vscsi6", 6),
    disk_ops(b"vscsi7", 6),
];

fn register_disk(disk: &DiskInfo, index: usize) {
    if index >= MAX_DISKS {
        return;
    }
    let Some(ops) = DISK_OPS.get(index) else {
        return;
    };
    // Raw pointer arithmetic: array indexing would emit a bounds-check panic
    // symbol the APDRV loader cannot resolve. `index < MAX_DISKS` above.
    let context = unsafe {
        (core::ptr::addr_of_mut!(DISK_CONTEXT) as *mut DiskContext).add(index)
    };
    // SAFETY: index is in range and registration is serialized by LOCK held
    // by the caller; the context lives for the module's lifetime.
    unsafe {
        *context = DiskContext {
            target: disk.target,
            lun: disk.lun,
            block_size: disk.block_size,
            blocks: disk.blocks,
            active: true,
        };
    }
    match block_register(ops, context as *mut c_void) {
        Some(slot) => {
            // SAFETY: index is in range (see above).
            unsafe {
                (core::ptr::addr_of_mut!(REGISTERED_SLOTS) as *mut u32).add(index).write(slot);
            }
            log_u64("VSCSI: registered block device index=", index as u64);
        }
        None => {
            // SAFETY: see above; no callback can observe the context.
            unsafe { (*context).active = false };
            log_u64("VSCSI: block registry full for index=", index as u64);
        }
    }
}

// ---- PCI discovery and bring-up ----

enum BringUpError {
    /// Another driver (the compiled-in boot core) is live on this device;
    /// bus mastering must be left enabled for it.
    AlreadyDriven,
    Failed(&'static str),
}

impl From<&'static str> for BringUpError {
    fn from(reason: &'static str) -> Self {
        BringUpError::Failed(reason)
    }
}

/// Probe and initialize the controller, discover its disks and register
/// them as block devices.  The caller holds the module lock.
fn bring_up(handle: u32) -> Result<(), BringUpError> {
    let loc = dev_loc(handle);
    if loc == 0 {
        return Err(BringUpError::Failed("invalid PCI location"));
    }
    let config = read_pci_config(loc);
    let layout = parse_pci_capabilities(&config);
    if !layout.complete() {
        return Err(BringUpError::Failed(
            "modern virtio PCI capabilities incomplete",
        ));
    }
    let transport = Transport::new(handle, layout)?;

    // Refuse to drive a controller another driver is already using (the
    // compiled-in boot-core virtio-scsi path runs before modules load and
    // has no handoff import yet). Only DRIVER_OK means it is live; a
    // half-initialized device without DRIVER_OK is reset below.
    if let Some(status) = transport.status() {
        if status & VIRTIO_PCI_STATUS_DRIVER_OK != 0 {
            return Err(BringUpError::AlreadyDriven);
        }
    }

    let mut scsi = VirtioScsiDevice::new(transport, handle, loc);
    scsi.allocate()?;
    scsi.initialize()?;
    scsi.discover();

    let disks = scsi.disks;
    let count = scsi.disk_count;
    // SAFETY: LOCK is held by the caller and serializes this slot.
    unsafe { *device_ptr() = Some(scsi) };
    for index in 0..count {
        if let Some(disk) = disks.get(index) {
            register_disk(disk, index);
        }
    }
    Ok(())
}

/// Tear the controller down.  Must be called without the module lock held:
/// `block_unregister` invokes the ops table's quiesce callback, which takes
/// the same lock.
fn teardown() {
    let loc = {
        let _guard = lock_device();
        // SAFETY: LOCK serializes the slot.
        unsafe {
            let loc = (*device_ptr()).as_ref().map(|device| device.loc).unwrap_or(0);
            // Dropping the device resets it and frees its DMA.
            *device_ptr() = None;
            loc
        }
    };
    for index in 0..MAX_DISKS {
        // Raw pointer arithmetic avoids a bounds-check panic symbol.
        // SAFETY: index < MAX_DISKS.
        let slots = core::ptr::addr_of_mut!(REGISTERED_SLOTS) as *mut u32;
        let slot = unsafe { slots.add(index).read() };
        if slot != u32::MAX {
            unsafe { slots.add(index).write(u32::MAX) };
            let _ = block_unregister(slot);
        }
    }
    if loc != 0 {
        disable_bus_mastering(loc);
    }
}

// ---- APDRV entry points ----

#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let ids = dev_id(handle);
    let vendor = (ids[0] & 0xFFFF) as u16;
    let device = (ids[0] >> 16) as u16;
    if vendor != VIRTIO_VENDOR || (device != VIRTIO_SCSI_MODERN && device != VIRTIO_SCSI_LEGACY) {
        return PROBE_NOMATCH;
    }
    let loc = dev_loc(handle);
    if loc == 0 {
        return -19;
    }

    let _guard = lock_device();
    // SAFETY: LOCK serializes the slot.
    if unsafe { (*device_ptr()).is_some() } {
        log("VSCSI: controller already registered; declining second instance\n");
        return PROBE_NOMATCH;
    }

    // Remember whether the module is the one enabling bus mastering, so a
    // failed probe never disables it under an active boot-core driver.
    let bus_master_was_enabled = cfg_read_u32(loc, 0x04) & 0x4 != 0;
    enable_bus_mastering(loc);
    match bring_up(handle) {
        Ok(()) => {
            log("VSCSI: controller online\n");
            PROBE_OK
        }
        Err(BringUpError::AlreadyDriven) => {
            log("VSCSI: controller already driven by the boot core; declining\n");
            // Leave bus mastering enabled: the boot core still owns it.
            PROBE_NOMATCH
        }
        Err(BringUpError::Failed(reason)) => {
            log("VSCSI: unavailable: ");
            log(reason);
            log("\n");
            if !bus_master_was_enabled {
                disable_bus_mastering(loc);
            }
            -19
        }
    }
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    teardown();
    0
}

#[no_mangle]
pub extern "C" fn apdrv_remove(handle: u32) -> i32 {
    let ours = {
        let _guard = lock_device();
        // SAFETY: LOCK serializes the slot.
        unsafe {
            (*device_ptr())
                .as_ref()
                .map(|device| device.handle == handle)
                .unwrap_or(false)
        }
    };
    if ours {
        teardown();
    }
    0
}

#[no_mangle]
pub extern "C" fn apdrv_suspend(handle: u32, state: u32) -> i32 {
    let _ = (handle, state);
    // No power-management import exists; the device stays quiescent only
    // through the block layer's quiesce path.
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
    // Leave reset/teardown to driver_fini/remove so a shutdown call cannot
    // pull the device out from under a mounted filesystem.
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
        (match_vendor_device(0x1AF4, 0x1048)),
        (match_vendor_device(0x1AF4, 0x1004)),
    ],
}
