//! Kernel Virtio-Balloon memory-management driver.
//!
//! The balloon lets the guest hand 4 KiB frames back to the host.  Frames
//! offered through the inflate queue are described to the device as 32-bit
//! PFNs (`paddr >> 12`, `VIRTIO_BALLOON_PFN_SHIFT`); the device acknowledges
//! the request through the used ring.
//!
//! Ownership: a frame offered to the device stays allocated in the PMM
//! bitmap and is never returned to the allocator while the device may own it.
//! That holds after a successful inflate, and also after a timeout or a failed
//! notification, because the descriptor has already been published in the
//! avail ring.  Only a future deflate path may free frames, and only after the
//! device has acknowledged them.  The DMA request buffer holds the PFN list;
//! it is not one of the ballooned pages.
//!
//! The stats queue (index 2) and the free-page-hint/reporting queues are not
//! initialized: the shared transport supports queues 0 and 1 only, and this
//! driver has no deflate or stats consumer yet.

use ::aegis3d::virtio_gpu::{
    parse_pci_capabilities, QueueRequest, VirtioMmio, VirtioPciLayout, VirtioPciModern,
};

use crate::drivers::purple_detect::{DeviceCategory, DeviceState};
use crate::drivers::{dma, pci, purple_detect, serial};
use crate::mm::pmm;
use crate::mm::vmm;
use crate::sync::Spinlock;
use core::sync::atomic::{fence, Ordering};

const VIRTIO_VENDOR: u16 = 0x1af4;
/// Modern-only Virtio-PCI balloon device.
const VIRTIO_BALLOON_MODERN: u16 = 0x1045;
/// Transitional Virtio-PCI balloon device (still exposes modern capabilities).
const VIRTIO_BALLOON_LEGACY: u16 = 0x1002;

/// Inflate queue: guest pages handed to the host.
const INFLATE_QUEUE: u16 = 0;

const QUEUE_SIZE: u16 = 16;
const QUEUE_PAGES_BYTES: usize = 4096;
/// One request page holds 1024 PFNs; cap a batch well below that so a single
/// request stays small and the bounded wait stays short.
const MAX_PAGES_PER_REQUEST: usize = 256;
/// `VIRTIO_BALLOON_PFN_SHIFT`: the device reads 4 KiB PFNs, even on 64-bit.
const PFN_SHIFT: u32 = 12;

/// Device configuration offsets from `struct virtio_balloon_config`.
/// `num_pages` is written by the host (target) and `actual` by the driver.
const CONFIG_NUM_PAGES: u64 = 0;
const CONFIG_ACTUAL: u64 = 4;

/// Requests are submitted with interrupts disabled, so the timeout cannot use
/// the PIT tick counter.  At ~2-3 GHz this TSC bound is roughly one second.
const SUBMIT_TIMEOUT_CYCLES: u64 = 2_000_000_000;

#[inline]
fn timestamp() -> u64 {
    // SAFETY: RDTSC is available on every x86_64 CPU this kernel targets.
    unsafe { core::arch::x86_64::_rdtsc() }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
struct DmaPage {
    cpu: u64,
    dma: u64,
}

struct KernelMmio {
    bars: [u64; 6],
}

fn mmio_read8(address: u64) -> u8 {
    // SAFETY: address is inside a BAR mapped PAGE_MMIO by `map_virtio_bars`.
    unsafe { core::ptr::read_volatile(address as *const u8) }
}

fn mmio_read16(address: u64) -> u16 {
    // SAFETY: see `mmio_read8`; the Virtio layout keeps the access aligned.
    unsafe { core::ptr::read_volatile(address as *const u16) }
}

fn mmio_read32(address: u64) -> u32 {
    // SAFETY: see `mmio_read8`; the Virtio layout keeps the access aligned.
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

impl KernelMmio {
    fn address(&self, bar: u8, offset: u64) -> Option<u64> {
        let base = *self.bars.get(bar as usize)?;
        if base == 0 {
            None
        } else {
            base.checked_add(offset)
        }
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

fn read_u16(address: u64) -> u16 {
    // SAFETY: queue memory is DMA-visible RAM allocated by this module.
    unsafe { core::ptr::read_volatile(address as *const u16) }
}

fn write_u16(address: u64, value: u16) {
    // SAFETY: see `read_u16`.
    unsafe { core::ptr::write_volatile(address as *mut u16, value) }
}

fn read_u32(address: u64) -> u32 {
    // SAFETY: see `read_u16`.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn write_u32(address: u64, value: u32) {
    // SAFETY: see `read_u16`.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

fn write_u64(address: u64, value: u64) {
    // SAFETY: see `read_u16`.
    unsafe { core::ptr::write_volatile(address as *mut u64, value) }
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

/// Clear PCI bus-master enable after a failed bring-up.  Only the command
/// word is written (status is written as zero) so error status bits survive.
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
) -> Result<KernelMmio, &'static str> {
    let mut bars = [0u64; 6];
    for capability in [layout.common, layout.notify, layout.isr, layout.device]
        .into_iter()
        .flatten()
    {
        let index = capability.bar as usize;
        if index >= 6 || raw_bar(device, index) & 1 != 0 {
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
    Ok(KernelMmio { bars })
}

fn allocate_dma(bytes: usize) -> Result<DmaPage, &'static str> {
    // SAFETY: the DMA helper returns a zeroed, page-aligned, kernel-owned
    // coherent allocation.
    let (pointer, dma) = unsafe { dma::alloc_coherent(bytes) }.ok_or("DMA allocation failed")?;
    Ok(DmaPage {
        cpu: pointer as u64,
        dma,
    })
}

fn free_dma(page: DmaPage, bytes: usize) {
    if page.cpu != 0 {
        // SAFETY: page came from `allocate_dma` and is freed once, after the
        // device can no longer DMA into it.
        unsafe { dma::free_coherent(page.cpu as *mut u8, bytes) };
    }
}

fn read_config_u32(
    transport: &mut VirtioPciModern<KernelMmio>,
    offset: u64,
) -> Result<u32, &'static str> {
    let mut value = 0u32;
    for index in 0..4u32 {
        let byte = transport
            .read_device_config8(offset + u64::from(index))
            .map_err(|_| "Virtio device config read failed")?;
        value |= u32::from(byte) << (index * 8);
    }
    Ok(value)
}

fn write_config_u32(
    transport: &mut VirtioPciModern<KernelMmio>,
    offset: u64,
    value: u32,
) -> Result<(), &'static str> {
    for index in 0..4u32 {
        transport
            .write_device_config8(offset + u64::from(index), (value >> (index * 8)) as u8)
            .map_err(|_| "Virtio device config write failed")?;
    }
    Ok(())
}

/// Split-virtqueue rings plus the single request buffer this driver submits.
struct QueueRings {
    desc: DmaPage,
    avail: DmaPage,
    used: DmaPage,
    request: DmaPage,
    size: u16,
    avail_index: u16,
    used_seen: u16,
    /// Set when the queue state is no longer trustworthy (timeout or a used
    /// element that does not belong to this driver).
    broken: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum SubmitError {
    /// The request was rejected before anything was published.
    Invalid,
    /// The doorbell write failed after the descriptor was published.
    NotifyFailed,
    /// The device did not acknowledge within the TSC bound.
    TimedOut,
}

/// Publish one device-readable descriptor and wait for its used entry.
///
/// The caller must not reuse the pages described by the request until this
/// returns `Ok`; on any error after publication they are kept reserved.
fn submit_pages(
    transport: &mut VirtioPciModern<KernelMmio>,
    queue: &mut QueueRings,
    queue_index: u16,
    bytes: usize,
) -> Result<(), SubmitError> {
    if queue.broken || queue.size == 0 || bytes == 0 || bytes > u32::MAX as usize {
        return Err(SubmitError::Invalid);
    }
    write_u64(queue.desc.cpu, queue.request.dma);
    write_u32(queue.desc.cpu + 8, bytes as u32);
    write_u16(queue.desc.cpu + 12, 0);
    write_u16(queue.desc.cpu + 14, 0);

    let slot = (queue.avail_index % queue.size) as u64;
    write_u16(queue.avail.cpu + 4 + slot * 2, 0);
    queue.avail_index = queue.avail_index.wrapping_add(1);
    write_u16(queue.avail.cpu + 2, queue.avail_index);
    fence(Ordering::SeqCst);

    if transport.notify_queue(queue_index).is_err() {
        queue.broken = true;
        return Err(SubmitError::NotifyFailed);
    }

    let start = timestamp();
    loop {
        let used_index = read_u16(queue.used.cpu + 2);
        if used_index != queue.used_seen {
            // The used entry is written before the index is published.
            fence(Ordering::SeqCst);
            let used_slot = (queue.used_seen % queue.size) as u64;
            let id = read_u32(queue.used.cpu + 4 + used_slot * 8);
            queue.used_seen = used_index;
            if id != 0 {
                queue.broken = true;
                return Err(SubmitError::Invalid);
            }
            return Ok(());
        }
        if timestamp().wrapping_sub(start) > SUBMIT_TIMEOUT_CYCLES {
            queue.broken = true;
            return Err(SubmitError::TimedOut);
        }
        core::hint::spin_loop();
    }
}

struct Balloon {
    transport: VirtioPciModern<KernelMmio>,
    inflate: QueueRings,
    /// Pages the driver has handed to the host and must never reuse.
    actual: u32,
    /// Host target read at bring-up, for the log line only.
    target: u32,
    features: u64,
}

impl Balloon {
    /// Offer up to `count` 4 KiB frames to the host.  Returns how many were
    /// published to the inflate queue.
    fn inflate_pages(&mut self, count: u32) -> u32 {
        if self.inflate.broken {
            return 0;
        }
        let mut offered = 0u32;
        while offered < count {
            let batch = (count - offered).min(MAX_PAGES_PER_REQUEST as u32) as usize;
            let Some(base) = pmm::alloc_frames(batch) else {
                break;
            };
            for index in 0..batch {
                let paddr = base.saturating_add(index * pmm::PAGE_SIZE);
                write_u32(
                    self.inflate.request.cpu + (index as u64) * 4,
                    (paddr >> PFN_SHIFT) as u32,
                );
            }
            fence(Ordering::SeqCst);
            match submit_pages(
                &mut self.transport,
                &mut self.inflate,
                INFLATE_QUEUE,
                batch * 4,
            ) {
                Ok(()) => {
                    offered = offered.saturating_add(batch as u32);
                    self.actual = self.actual.saturating_add(batch as u32);
                    let _ = write_config_u32(&mut self.transport, CONFIG_ACTUAL, self.actual);
                }
                Err(_) => {
                    // The descriptor is visible to the device even when the
                    // notification failed or the wait timed out, so the
                    // frames stay reserved rather than returning to the PMM.
                    offered = offered.saturating_add(batch as u32);
                    self.actual = self.actual.saturating_add(batch as u32);
                    let _ = write_config_u32(&mut self.transport, CONFIG_ACTUAL, self.actual);
                    break;
                }
            }
        }
        offered
    }
}

static BALLOON: Spinlock<Option<Balloon>> = Spinlock::new(None);

pub fn is_available() -> bool {
    BALLOON.lock().is_some()
}

/// Host-requested balloon size in pages (`num_pages`), read live.
pub fn host_target_pages() -> u32 {
    let mut guard = BALLOON.lock();
    match guard.as_mut() {
        Some(balloon) => read_config_u32(&mut balloon.transport, CONFIG_NUM_PAGES).unwrap_or(0),
        None => 0,
    }
}

/// Pages this driver has handed to the host and can no longer reuse.
pub fn ballooned_pages() -> u32 {
    BALLOON.lock().as_ref().map_or(0, |balloon| balloon.actual)
}

/// Give `count` 4 KiB frames to the host.  Returns the number offered, which
/// is zero when the device is absent or the inflate queue is unusable.
pub fn give_pages(count: u32) -> u32 {
    if count == 0 {
        return 0;
    }
    let mut guard = BALLOON.lock();
    match guard.as_mut() {
        Some(balloon) => balloon.inflate_pages(count),
        None => 0,
    }
}

fn bring_up(device: &pci::PciDevice) -> Result<Balloon, &'static str> {
    match bring_up_inner(device) {
        Ok(balloon) => Ok(balloon),
        Err(reason) => {
            disable_bus_mastering(device);
            Err(reason)
        }
    }
}

fn bring_up_inner(device: &pci::PciDevice) -> Result<Balloon, &'static str> {
    pci::enable_bus_mastering(device.bus, device.slot, device.func);
    let config = read_pci_config(device);
    let layout = parse_pci_capabilities(&config);
    if !layout.complete() {
        return Err("Virtio modern PCI capabilities incomplete");
    }
    let mmio = map_virtio_bars(device, layout)?;
    let mut transport =
        VirtioPciModern::new(mmio, layout).map_err(|_| "Virtio transport rejected")?;

    let desc = allocate_dma(QUEUE_PAGES_BYTES)?;
    let avail = match allocate_dma(QUEUE_PAGES_BYTES) {
        Ok(page) => page,
        Err(error) => {
            free_dma(desc, QUEUE_PAGES_BYTES);
            return Err(error);
        }
    };
    let used = match allocate_dma(QUEUE_PAGES_BYTES) {
        Ok(page) => page,
        Err(error) => {
            free_dma(desc, QUEUE_PAGES_BYTES);
            free_dma(avail, QUEUE_PAGES_BYTES);
            return Err(error);
        }
    };
    let request = match allocate_dma(QUEUE_PAGES_BYTES) {
        Ok(page) => page,
        Err(error) => {
            free_dma(desc, QUEUE_PAGES_BYTES);
            free_dma(avail, QUEUE_PAGES_BYTES);
            free_dma(used, QUEUE_PAGES_BYTES);
            return Err(error);
        }
    };

    let queue = QueueRequest {
        index: INFLATE_QUEUE,
        size: QUEUE_SIZE,
        desc_addr: desc.dma,
        avail_addr: avail.dma,
        used_addr: used.dma,
    };
    // No balloon-specific feature is required: the driver always tells the
    // host before reusing pages, and it implements neither stats nor hints.
    let negotiated = match transport.initialize(0, &[queue], 100_000) {
        Ok(features) => features,
        Err(_) => {
            if transport.reset(100_000).is_ok() {
                free_dma(desc, QUEUE_PAGES_BYTES);
                free_dma(avail, QUEUE_PAGES_BYTES);
                free_dma(used, QUEUE_PAGES_BYTES);
                free_dma(request, QUEUE_PAGES_BYTES);
            } else {
                // The device may still DMA into the rings: keep them.
                serial::println("Virtio-Balloon: reset failed, queue DMA kept reserved");
            }
            return Err("Virtio balloon queue setup failed");
        }
    };

    let target = read_config_u32(&mut transport, CONFIG_NUM_PAGES).unwrap_or(0);
    let actual = read_config_u32(&mut transport, CONFIG_ACTUAL).unwrap_or(0);
    // Interrupts stay masked: completions are polled from the used ring.
    write_u16(avail.cpu, 1);

    Ok(Balloon {
        transport,
        inflate: QueueRings {
            desc,
            avail,
            used,
            request,
            size: QUEUE_SIZE,
            avail_index: 0,
            used_seen: 0,
            broken: false,
        },
        actual,
        target,
        features: negotiated.0,
    })
}

/// Probe the Virtio-Balloon device, start its inflate queue, register it with
/// PurpleDetect and log the result.  Returns whether the driver is online.
pub fn init() -> bool {
    if is_available() {
        return true;
    }
    let Some(device) = pci::find_device(VIRTIO_VENDOR, VIRTIO_BALLOON_MODERN)
        .or_else(|| pci::find_device(VIRTIO_VENDOR, VIRTIO_BALLOON_LEGACY))
    else {
        return false;
    };
    match bring_up(&device) {
        Ok(balloon) => {
            let bdf = ((device.bus as u64) << 16)
                | ((device.slot as u64) << 11)
                | ((device.func as u64) << 8);
            let _ = purple_detect::register(
                DeviceCategory::Unknown,
                "BALLOON",
                "QEMU",
                "Virtio Balloon",
                "PCI",
                bdf,
                device.irq_line,
                DeviceState::Active,
            );
            serial::print("Virtio-Balloon: inflate queue online, host target ");
            serial::print_u64(balloon.target as u64);
            serial::print(" pages, features 0x");
            serial::print_hex(balloon.features);
            serial::println("");
            *BALLOON.lock() = Some(balloon);
            true
        }
        Err(reason) => {
            serial::print("Virtio-Balloon: unavailable: ");
            serial::println(reason);
            false
        }
    }
}
