//! VirtIO-MMIO block driver (modern version 2 and legacy version 1).
//!
//! QEMU `virt` exposes 32 virtio-mmio slots in the low MMIO aperture.  This
//! driver walks them, finds block devices (`DeviceID 2`), negotiates the
//! feature set, sets up one split virtqueue and registers the disk with the
//! block-device registry so AegisFS can mount it.
//!
//! Polled I/O only: the queue is serviced synchronously under a spinlock, so
//! no interrupt routing (GIC SPI -> handler) is required.  All buffers are
//! identity-mapped kernel memory, so a virtual address is also the physical
//! address handed to the device.

use core::sync::atomic::{fence, Ordering};

use crate::drivers::block_dev::{
    self, BlockDevice, StorageCategory, BLOCK_DEV_ERR_BOUNDS, BLOCK_DEV_ERR_IO, BLOCK_DEV_OK,
};
use crate::sync::Spinlock;

const MAGIC: u32 = 0x7472_6976; // "virt"
const MMIO_BASE: usize = 0x0a00_0000;
const MMIO_STRIDE: usize = 0x200;
const MMIO_SLOTS: usize = 32;

const REG_MAGIC: usize = 0x000;
const REG_VERSION: usize = 0x004;
const REG_DEVICE_ID: usize = 0x008;
const REG_DEV_FEATURES: usize = 0x010;
const REG_DEV_FEATURES_SEL: usize = 0x014;
const REG_DRV_FEATURES: usize = 0x020;
const REG_DRV_FEATURES_SEL: usize = 0x024;
const REG_GUEST_PAGE_SIZE: usize = 0x028;
const REG_QUEUE_SEL: usize = 0x030;
const REG_QUEUE_NUM_MAX: usize = 0x034;
const REG_QUEUE_NUM: usize = 0x038;
const REG_QUEUE_ALIGN: usize = 0x03c;
const REG_QUEUE_PFN: usize = 0x040;
const REG_QUEUE_READY: usize = 0x044;
const REG_QUEUE_NOTIFY: usize = 0x050;
const REG_STATUS: usize = 0x070;
const REG_QUEUE_DESC_LO: usize = 0x080;
const REG_QUEUE_DRV_LO: usize = 0x090;
const REG_QUEUE_DEV_LO: usize = 0x0a0;
const REG_CONFIG: usize = 0x100;

const STATUS_ACK: u32 = 1;
const STATUS_DRIVER: u32 = 2;
const STATUS_DRIVER_OK: u32 = 4;
const STATUS_FEATURES_OK: u32 = 8;

const VIRTIO_F_VERSION_1: u64 = 1 << 32;
const VIRTIO_BLK_F_RO: u64 = 1 << 5;

const DEVICE_ID_BLOCK: u32 = 2;
const QUEUE_SIZE: usize = 8;

const DESC_F_NEXT: u16 = 1;
const DESC_F_WRITE: u16 = 2;

const BLK_REQ_IN: u32 = 0; // read: device writes into the data buffer
const BLK_REQ_OUT: u32 = 1; // write: device reads from the data buffer

const SECTOR_SIZE: u32 = 512;
const MAX_DRIVES: usize = 4;

fn read32(base: usize, offset: usize) -> u32 {
    unsafe { core::ptr::read_volatile((base + offset) as *const u32) }
}

fn write32(base: usize, offset: usize, value: u32) {
    unsafe { core::ptr::write_volatile((base + offset) as *mut u32, value) }
}

fn read64(base: usize, offset: usize) -> u64 {
    let low = read32(base, offset) as u64;
    let high = read32(base, offset + 4) as u64;
    (high << 32) | low
}

/// Device-visible memory barrier around descriptor publication.
fn dma_barrier() {
    fence(Ordering::SeqCst);
    unsafe { core::arch::asm!("dsb sy", options(nostack)) };
}

struct Queue {
    desc: usize,
    avail: usize,
    used: usize,
    size: u16,
    avail_idx: u16,
    used_idx: u16,
}

/// One in-flight request's header and status byte.
#[repr(C)]
struct RequestArea {
    header: [u32; 4],
    status: u8,
    _pad: [u8; 7],
}

struct VirtioBlk {
    base: usize,
    capacity_sectors: u64,
    read_only: bool,
    queue: Spinlock<Queue>,
    requests: usize,
    name: [u8; 16],
    name_len: usize,
}

unsafe impl Send for VirtioBlk {}
unsafe impl Sync for VirtioBlk {}

static mut DRIVES: [Option<VirtioBlk>; MAX_DRIVES] = [const { None }; MAX_DRIVES];
static REGISTERED: Spinlock<usize> = Spinlock::new(0);

fn write_desc(base: usize, index: u16, address: u64, length: u32, flags: u16, next: u16) {
    unsafe {
        let entry = (base + index as usize * 16) as *mut u8;
        (entry as *mut u64).write_unaligned(address);
        (entry.add(8) as *mut u32).write_unaligned(length);
        (entry.add(12) as *mut u16).write_unaligned(flags);
        (entry.add(14) as *mut u16).write_unaligned(next);
    }
}

impl VirtioBlk {
    fn request(&mut self, kind: u32, sector: u64, buffer: usize, length: u32) -> i32 {
        let header = self.requests as *mut RequestArea;
        unsafe {
            (*header).header[0] = kind;
            (*header).header[1] = 0;
            (*header).header[2] = sector as u32;
            (*header).header[3] = (sector >> 32) as u32;
            (*header).status = 0xFF;
        }
        let header_phys = header as u64;
        let status_phys = unsafe { core::ptr::addr_of_mut!((*header).status) } as u64;

        let mut queue = self.queue.lock();
        let index = (queue.avail_idx % queue.size) as usize;
        // Descriptor 0: request header (device-readable).
        write_desc(queue.desc, 0, header_phys, 16, DESC_F_NEXT, 1);
        // Descriptor 1: payload. Reads are device-writable, writes readable.
        let data_flags = DESC_F_NEXT
            | if kind == BLK_REQ_IN {
                DESC_F_WRITE
            } else {
                0
            };
        write_desc(queue.desc, 1, buffer as u64, length, data_flags, 2);
        // Descriptor 2: status byte (device-writable).
        write_desc(queue.desc, 2, status_phys, 1, DESC_F_WRITE, 0);

        unsafe {
            core::ptr::write_volatile((queue.avail + 4 + index * 2) as *mut u16, 0);
            // Publish the entry before advancing the index.
            core::ptr::write_volatile((queue.avail + 2) as *mut u16, queue.avail_idx.wrapping_add(1));
        }
        queue.avail_idx = queue.avail_idx.wrapping_add(1);
        dma_barrier();
        write32(self.base, REG_QUEUE_NOTIFY, 0);

        // Poll the used ring with a wall-clock deadline.
        let deadline = crate::drivers::pit::monotonic_nanos().saturating_add(5_000_000_000);
        loop {
            let used_index = unsafe { core::ptr::read_volatile((queue.used + 2) as *const u16) };
            if used_index != queue.used_idx {
                queue.used_idx = used_index;
                break;
            }
            if crate::drivers::pit::monotonic_nanos() > deadline {
                return BLOCK_DEV_ERR_IO;
            }
            core::hint::spin_loop();
        }
        dma_barrier();
        let status = unsafe { core::ptr::read_volatile(status_phys as *const u8) };
        if status == 0 {
            BLOCK_DEV_OK
        } else {
            BLOCK_DEV_ERR_IO
        }
    }
}

impl BlockDevice for VirtioBlk {
    fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("virtio-blk")
    }

    fn block_size(&self) -> u32 {
        SECTOR_SIZE
    }

    fn total_blocks(&self) -> u64 {
        self.capacity_sectors
    }

    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        let bytes = count as usize * SECTOR_SIZE as usize;
        if bytes == 0 {
            return BLOCK_DEV_OK;
        }
        if bytes > buf.len()
            || lba
                .checked_add(count as u64)
                .is_none_or(|end| end > self.capacity_sectors)
        {
            return BLOCK_DEV_ERR_BOUNDS;
        }
        self.request(BLK_REQ_IN, lba, buf.as_mut_ptr() as usize, bytes as u32)
    }

    fn write_blocks(&mut self, lba: u64, count: u32, buf: &[u8]) -> i32 {
        let bytes = count as usize * SECTOR_SIZE as usize;
        if bytes == 0 {
            return BLOCK_DEV_OK;
        }
        if self.read_only {
            return BLOCK_DEV_ERR_IO;
        }
        if bytes > buf.len()
            || lba
                .checked_add(count as u64)
                .is_none_or(|end| end > self.capacity_sectors)
        {
            return BLOCK_DEV_ERR_BOUNDS;
        }
        self.request(BLK_REQ_OUT, lba, buf.as_ptr() as usize, bytes as u32)
    }

    fn flush(&mut self) -> i32 {
        // Every request is synchronous; the backend write (if any) has
        // already completed when the used ring is observed.
        BLOCK_DEV_OK
    }

    fn flush_is_durable(&self) -> bool {
        false
    }

    fn category(&self) -> StorageCategory {
        StorageCategory::Ssd
    }
}

/// Probe the virtio-mmio aperture and register every block device found.
pub fn init() {
    let mut found = 0usize;
    for slot in 0..MMIO_SLOTS {
        if found >= MAX_DRIVES {
            break;
        }
        let base = MMIO_BASE + slot * MMIO_STRIDE;
        let magic = read32(base, REG_MAGIC);
        if magic != MAGIC {
            continue;
        }
        if read32(base, REG_DEVICE_ID) != DEVICE_ID_BLOCK {
            continue;
        }
        match bring_up(base, found) {
            Ok(()) => found += 1,
            Err(reason) => {
                crate::drivers::serial::print("virtio-mmio: slot ");
                crate::drivers::serial::print_u64(slot as u64);
                crate::drivers::serial::print(" rejected: ");
                crate::drivers::serial::println(reason);
            }
        }
    }
    if found == 0 {
        crate::drivers::serial::println("virtio-mmio: no block device in the MMIO aperture");
    }
}

fn bring_up(base: usize, drive_index: usize) -> Result<(), &'static str> {
    // Reset and handshake.
    write32(base, REG_STATUS, 0);
    let mut spins = 0u32;
    while read32(base, REG_STATUS) != 0 {
        spins += 1;
        if spins > 1_000_000 {
            return Err("device did not reset");
        }
        core::hint::spin_loop();
    }
    let version = read32(base, REG_VERSION);
    let legacy = match version {
        1 => true,
        2 => false,
        _ => return Err("unsupported virtio-mmio transport version"),
    };
    write32(base, REG_STATUS, STATUS_ACK);
    write32(base, REG_STATUS, STATUS_ACK | STATUS_DRIVER);

    let features_low = read32(base, REG_DEV_FEATURES);
    write32(base, REG_DEV_FEATURES_SEL, 1);
    let features_high = read32(base, REG_DEV_FEATURES);
    let device_features = ((features_high as u64) << 32) | features_low as u64;
    if !legacy && device_features & VIRTIO_F_VERSION_1 == 0 {
        return Err("device does not offer VIRTIO_F_VERSION_1");
    }
    let read_only = device_features & VIRTIO_BLK_F_RO != 0;
    // Accept only VERSION_1 (modern) / the read-only hint; no indirect
    // descriptors, no event index.
    let driver_features = if legacy { 0 } else { VIRTIO_F_VERSION_1 };
    write32(base, REG_DRV_FEATURES_SEL, 0);
    write32(base, REG_DRV_FEATURES, driver_features as u32);
    write32(base, REG_DRV_FEATURES_SEL, 1);
    write32(base, REG_DRV_FEATURES, (driver_features >> 32) as u32);
    if !legacy {
        // The driver must confirm the feature set before touching queues.
        let status = read32(base, REG_STATUS) | STATUS_FEATURES_OK;
        write32(base, REG_STATUS, status);
        if read32(base, REG_STATUS) & STATUS_FEATURES_OK == 0 {
            return Err("device rejected the negotiated features");
        }
    }

    write32(base, REG_QUEUE_SEL, 0);
    let queue_max = read32(base, REG_QUEUE_NUM_MAX) as usize;
    if queue_max < 3 {
        return Err("request queue too small");
    }
    let queue_size = QUEUE_SIZE.min(queue_max) as u16;
    write32(base, REG_QUEUE_NUM, queue_size as u32);

    let requests = crate::mm::pmm::alloc_frames(1).ok_or("no frame for request headers")?;
    let (desc, avail, used);
    if legacy {
        // Legacy ring layout: descriptor table, driver area, then the
        // device area at the queue alignment boundary, all in one PFN run.
        write32(base, REG_GUEST_PAGE_SIZE, 4096);
        write32(base, REG_QUEUE_ALIGN, 4096);
        let ring = crate::mm::pmm::alloc_frames(2).ok_or("no frames for the legacy ring")?;
        unsafe { core::ptr::write_bytes(ring as *mut u8, 0, 8192) };
        desc = ring;
        avail = ring + 16 * queue_size as usize;
        used = ring + 4096;
        write32(base, REG_QUEUE_PFN, (ring >> 12) as u32);
    } else {
        desc = crate::mm::pmm::alloc_frames(1).ok_or("no frame for the descriptor area")?;
        avail = crate::mm::pmm::alloc_frames(1).ok_or("no frame for the driver area")?;
        used = crate::mm::pmm::alloc_frames(1).ok_or("no frame for the device area")?;
        unsafe {
            core::ptr::write_bytes(desc as *mut u8, 0, 4096);
            core::ptr::write_bytes(avail as *mut u8, 0, 4096);
            core::ptr::write_bytes(used as *mut u8, 0, 4096);
        }
        write32(base, REG_QUEUE_DESC_LO, desc as u32);
        write32(base, REG_QUEUE_DESC_LO + 4, (desc >> 32) as u32);
        write32(base, REG_QUEUE_DRV_LO, avail as u32);
        write32(base, REG_QUEUE_DRV_LO + 4, (avail >> 32) as u32);
        write32(base, REG_QUEUE_DEV_LO, used as u32);
        write32(base, REG_QUEUE_DEV_LO + 4, (used >> 32) as u32);
        write32(base, REG_QUEUE_READY, 1);
    }
    unsafe { core::ptr::write_bytes(requests as *mut u8, 0, 4096) };

    let status = read32(base, REG_STATUS);
    write32(base, REG_STATUS, status | STATUS_DRIVER_OK);

    let capacity_sectors = read64(base, REG_CONFIG);
    if capacity_sectors == 0 {
        return Err("device reports zero capacity");
    }

    let drive = VirtioBlk {
        base,
        capacity_sectors,
        read_only,
        queue: Spinlock::new(Queue {
            desc,
            avail,
            used,
            size: queue_size,
            avail_idx: 0,
            used_idx: 0,
        }),
        requests,
        name: *b"virtio-blk\0\0\0\0\0\0",
        name_len: 10,
    };
    unsafe {
        let slot = core::ptr::addr_of_mut!(DRIVES[drive_index]);
        (*slot) = Some(drive);
        if let Some(device) = (*slot).as_mut() {
            block_dev::register(device);
            *REGISTERED.lock() += 1;
        }
    }
    crate::drivers::serial::print("virtio-mmio: block device at 0x");
    crate::drivers::serial::print_hex(base as u64);
    crate::drivers::serial::print(if legacy { " (legacy transport, " } else { " (modern transport, " });
    crate::drivers::serial::print_u64(capacity_sectors / 2048);
    crate::drivers::serial::println(" MiB) registered");
    Ok(())
}
