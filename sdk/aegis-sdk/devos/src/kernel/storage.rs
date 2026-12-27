use crate::drivers::block_dev::{
    BlockDevice, StorageCategory, BLOCK_DEV_ERR_IO, BLOCK_DEV_OK,
};
#[cfg(target_arch = "x86_64")]
use crate::drivers::storage::ata_pio::{
    AtaDevice, ATA_PRIMARY_CTRL, ATA_PRIMARY_IO, ATA_SECONDARY_CTRL, ATA_SECONDARY_IO,
};
use crate::fs::aegisfs_v4::AegisFsV4;
use crate::sync::Spinlock;

#[cfg(target_arch = "x86_64")]
static mut ATA_DEVICES: [AtaDevice; 4] = [
    AtaDevice::new(b"ata0\0", ATA_PRIMARY_IO, ATA_PRIMARY_CTRL, false),
    AtaDevice::new(b"ata1\0", ATA_PRIMARY_IO, ATA_PRIMARY_CTRL, true),
    AtaDevice::new(b"ata2\0", ATA_SECONDARY_IO, ATA_SECONDARY_CTRL, false),
    AtaDevice::new(b"ata3\0", ATA_SECONDARY_IO, ATA_SECONDARY_CTRL, true),
];

pub struct StorageState {
    pub fs_mounted: bool,
    pub read_write: bool,
    pub volume_name: [u8; 32],
    pub total_blocks: u64,
    pub free_blocks: u64,
    pub partition_start_lba: u64,
    pub partition_sector_count: u64,
    pub dev_index: usize,
}

pub static STORAGE: Spinlock<StorageState> = Spinlock::new(StorageState {
    fs_mounted: false,
    read_write: false,
    volume_name: [0; 32],
    total_blocks: 0,
    free_blocks: 0,
    partition_start_lba: 0,
    partition_sector_count: 0,
    dev_index: 0,
});

/// Block-device view that forwards reads but rejects writes. Used when
/// the storage policy is read-only so mount-time journal recovery cannot
/// write to the volume.
struct ReadOnlyBlockDevice<'a> {
    inner: &'a mut dyn BlockDevice,
}

impl BlockDevice for ReadOnlyBlockDevice<'_> {
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn block_size(&self) -> u32 {
        self.inner.block_size()
    }
    fn total_blocks(&self) -> u64 {
        self.inner.total_blocks()
    }
    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        self.inner.read_blocks(lba, count, buf)
    }
    fn write_blocks(&mut self, _lba: u64, _count: u32, _buf: &[u8]) -> i32 {
        BLOCK_DEV_ERR_IO
    }
    fn flush(&mut self) -> i32 {
        // No writes can be issued through this view.
        BLOCK_DEV_OK
    }
    fn flush_is_durable(&self) -> bool {
        false
    }
    fn category(&self) -> StorageCategory {
        self.inner.category()
    }
}


struct RamdiskDevice {
    base: u64,
    sectors: u64,
}

impl BlockDevice for RamdiskDevice {
    fn name(&self) -> &str {
        "ramdisk0"
    }
    fn block_size(&self) -> u32 {
        512
    }
    fn total_blocks(&self) -> u64 {
        self.sectors
    }
    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        let n = count as u64;
        let bytes = (n as usize).saturating_mul(512);
        if self.base == 0 || lba.saturating_add(n) > self.sectors || buf.len() < bytes {
            return BLOCK_DEV_ERR_IO;
        }
        unsafe {
            core::ptr::copy_nonoverlapping(
                (self.base + lba * 512) as *const u8,
                buf.as_mut_ptr(),
                bytes,
            );
        }
        BLOCK_DEV_OK
    }
    fn write_blocks(&mut self, lba: u64, count: u32, buf: &[u8]) -> i32 {
        let n = count as u64;
        let bytes = (n as usize).saturating_mul(512);
        if self.base == 0 || lba.saturating_add(n) > self.sectors || buf.len() < bytes {
            return BLOCK_DEV_ERR_IO;
        }
        unsafe {
            core::ptr::copy_nonoverlapping(
                buf.as_ptr(),
                (self.base + lba * 512) as *mut u8,
                bytes,
            );
        }
        BLOCK_DEV_OK
    }
    fn flush(&mut self) -> i32 {
        BLOCK_DEV_OK
    }
    fn flush_is_durable(&self) -> bool {
        true
    }
    fn category(&self) -> StorageCategory {
        StorageCategory::Usb
    }
}

static mut UEFI_RAMDISK: RamdiskDevice = RamdiskDevice { base: 0, sectors: 0 };

pub fn set_uefi_ramdisk(base: u64, size_bytes: u64) {
    let sectors = size_bytes / 512;
    if base != 0 && sectors > 0 {
        unsafe {
            let ptr = core::ptr::addr_of_mut!(UEFI_RAMDISK);
            (*ptr).base = base;
            (*ptr).sectors = sectors;
        }
    }
}

pub fn init() {
    #[cfg(target_arch = "x86_64")]
    {
        crate::drivers::serial::println(
            "Storage: Scanning legacy ATA channels (Primary & Secondary)...",
        );

        unsafe {
            let ata_base = core::ptr::addr_of_mut!(ATA_DEVICES) as *mut AtaDevice;
            for i in 0..4 {
                let dev = &mut *ata_base.add(i);
                if dev.identify().is_ok() {
                    crate::drivers::serial::print("Drive detected: Model=");
                    let model_str = core::str::from_utf8(&dev.model)
                        .unwrap_or("ATA Disk")
                        .trim();
                    crate::drivers::serial::print(model_str);
                    crate::drivers::serial::println("");
                    crate::drivers::block_dev::register(dev);
                }
            }
        }

        crate::drivers::pci::for_each_device(|device| {
            use crate::drivers::storage::{ahci, nvme};
            let result = match (device.class_id, device.subclass_id, device.prog_if) {
                (1, 6, 1) => ahci::probe(device),
                (1, 8, 2) => nvme::probe(device),
                _ => return,
            };
            if let Err(error) = result {
                crate::drivers::serial::println(error);
            }
        });
        unsafe {
            let rd = &mut *core::ptr::addr_of_mut!(UEFI_RAMDISK);
            if rd.base != 0 && rd.sectors > 0 {
                crate::drivers::serial::print("Storage: Registering UEFI live USB ramdisk (");
                crate::drivers::serial::print_u64((rd.sectors * 512) / (1024 * 1024));
                crate::drivers::serial::println(" MiB)");
                crate::drivers::block_dev::register(rd);
            } else {
                crate::drivers::serial::println("Storage: USB mass storage and SD block I/O unavailable");
            }
        }
    }

    // Dynamic GPT Scan & AegisFS Auto-Mount across registered block devices
    let dev_count = crate::drivers::block_dev::count();
    let mut mounted = false;

    for d in 0..dev_count {
        let mount_res = crate::drivers::block_dev::with_dev(d, |dev| {
            if let Ok(info) = crate::fs::gpt::parse(dev) {
                crate::drivers::serial::print("Storage: Valid GPT detected with ");
                crate::drivers::serial::print_u64(info.partition_count as u64);
                crate::drivers::serial::println(" partition(s)");

                if let Some(p_idx) = info.aegisfs_part_index {
                    crate::drivers::serial::print("Storage: Found AegisFS v4 partition at index ");
                    crate::drivers::serial::print_u64(p_idx as u64);
                    crate::drivers::serial::print(" (");
                    crate::drivers::serial::print(crate::fs::aegisfs_v4::AEGISFS_CODENAME);
                    crate::drivers::serial::println(")");

                    let part = &info.partitions[p_idx];
                    let partition_sectors = match part
                        .end_lba
                        .checked_sub(part.start_lba)
                        .and_then(|length| length.checked_add(1))
                    {
                        Some(length) => length,
                        None => return None,
                    };
                    match AegisFsV4::mount(dev, part.start_lba, partition_sectors) {
                        Ok(fs) => {
                            return Some((
                                fs.volume_label,
                                fs.total_blocks,
                                fs.free_blocks,
                                part.start_lba,
                                partition_sectors,
                            ))
                        }
                        Err(reason) => {
                            crate::drivers::serial::print("AegisFS: mount failed: ");
                            crate::drivers::serial::println(reason);
                        }
                    }
                }
            } else {
                let mut sb = [0u8; 512];
                if dev.read_blocks(0, 1, &mut sb) == BLOCK_DEV_OK && &sb[0..8] == b"AEGISFS\0" {
                    let secs = dev.total_blocks();
                    crate::drivers::serial::println("Storage: Found raw AegisFS v4 volume at LBA 0");
                    match AegisFsV4::mount(dev, 0, secs) {
                        Ok(fs) => {
                            return Some((
                                fs.volume_label,
                                fs.total_blocks,
                                fs.free_blocks,
                                0,
                                secs,
                            ))
                        }
                        Err(reason) => {
                            crate::drivers::serial::print("AegisFS: raw mount failed: ");
                            crate::drivers::serial::println(reason);
                        }
                    }
                }
            }
            None
        });

        if let Some(Some((vol_label, tot_blocks, free_blks, start_lba, partition_sectors))) =
            mount_res
        {
            let mut st = STORAGE.lock();
            st.fs_mounted = true;
            st.read_write = false;
            st.volume_name = vol_label;
            st.total_blocks = tot_blocks;
            st.free_blocks = free_blks;
            st.partition_start_lba = start_lba;
            st.partition_sector_count = partition_sectors;
            st.dev_index = d;
            mounted = true;

            let name_len = vol_label
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(vol_label.len());
            let name_str = core::str::from_utf8(&vol_label[..name_len]).unwrap_or("PurpleSystem");
            crate::drivers::serial::print("AegisFS: Mounted volume '");
            crate::drivers::serial::print(name_str);
            crate::drivers::serial::println("' (Pure Rust Filesystem Engine)");
            break;
        }
    }

    if !mounted {
        let mut st = STORAGE.lock();
        st.fs_mounted = false;
        st.read_write = false;
        crate::drivers::serial::println(
            "Storage: No AegisFS volume found on attached block devices.",
        );
    }
}

pub fn is_mounted() -> bool {
    STORAGE.lock().fs_mounted
}

pub fn is_read_write() -> bool {
    let st = STORAGE.lock();
    st.fs_mounted && st.read_write
}

pub fn set_read_write(rw: bool) {
    let mut st = STORAGE.lock();
    if st.fs_mounted {
        st.read_write = rw;
    }
}

pub fn with_fs<F, R>(f: F) -> Option<R>
where
    F: FnOnce(&mut AegisFsV4) -> R,
{
    // Snapshot the mount geometry under the lock, then release it before
    // block I/O, remount, or the caller's closure (which may re-enter the
    // storage subsystem, e.g. apdrv::insmod initializing a driver).
    let (dev_idx, start_lba, partition_sector_count, rw) = {
        let st = STORAGE.lock();
        if !st.fs_mounted {
            return None;
        }
        (
            st.dev_index,
            st.partition_start_lba,
            st.partition_sector_count,
            st.read_write,
        )
    };

    crate::drivers::block_dev::with_dev(dev_idx, |dev| {
        if rw {
            if let Ok(mut fs) = AegisFsV4::mount(dev, start_lba, partition_sector_count) {
                fs.read_only = false;
                return Some(f(&mut fs));
            }
        } else {
            // Apply the read-only policy before mount: recovery must not
            // write to a volume the kernel presents as read-only.
            let mut ro = ReadOnlyBlockDevice { inner: dev };
            if let Ok(mut fs) = AegisFsV4::mount(&mut ro, start_lba, partition_sector_count) {
                fs.read_only = true;
                return Some(f(&mut fs));
            }
        }
        None
    })
    .flatten()
}

/// Run a kernel-authorized metadata update without changing the filesystem's
/// normal read-only mount policy for other callers.
pub fn with_fs_writable<F, R>(f: F) -> Option<R>
where
    F: FnOnce(&mut AegisFsV4) -> R,
{
    let (dev_idx, start_lba, partition_sector_count) = {
        let st = STORAGE.lock();
        if !st.fs_mounted {
            return None;
        }
        (
            st.dev_index,
            st.partition_start_lba,
            st.partition_sector_count,
        )
    };

    crate::drivers::block_dev::with_dev(dev_idx, |dev| {
        if let Ok(mut fs) = AegisFsV4::mount(dev, start_lba, partition_sector_count) {
            fs.read_only = false;
            Some(f(&mut fs))
        } else {
            None
        }
    })
    .flatten()
}

pub fn sync() -> Result<(), &'static str> {
    with_fs(|fs| fs.sync()).unwrap_or(Err("No filesystem mounted"))
}
