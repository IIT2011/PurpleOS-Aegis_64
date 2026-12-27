//! Read the boot disk without requiring a firmware AegisFS driver.

use super::{u16_at, u32_at, u64_at, BootServices, Guid, Handle, Status};
use core::{ffi::c_void, ptr, slice};

const BLOCK: usize = 4096;
const SECTOR: u64 = 512;
const POINTERS: usize = BLOCK / 4;
const KERNEL_PATH: &[u8] = b"System/Kernel/kernel.elf";
const SIGNATURE_PATH: &[u8] = b"System/Kernel/kernel.sig";
const LOADED_IMAGE: Guid = Guid(0x5b1b31a1, 0x9562, 0x11d2, [0x8e, 0x3f, 0, 0xa0, 0xc9, 0x69, 0x72, 0x3b]);
const DEVICE_PATH: Guid = Guid(0x09576e91, 0x6d3f, 0x11d2, [0x8e, 0x39, 0, 0xa0, 0xc9, 0x69, 0x72, 0x3b]);
const DISK_IO: Guid = Guid(0xce345171, 0xba0b, 0x11d2, [0x8e, 0x4f, 0, 0xa0, 0xc9, 0x69, 0x72, 0x3b]);
const BLOCK_IO: Guid = Guid(0x964e5b21, 0x6459, 0x11d2, [0x8e, 0x39, 0, 0xa0, 0xc9, 0x69, 0x72, 0x3b]);
const SIMPLE_FS: Guid = Guid(0x964e5b22, 0x6459, 0x11d2, [0x8e, 0x39, 0, 0xa0, 0xc9, 0x69, 0x72, 0x3b]);
const FILE_INFO_ID: Guid = Guid(0x09576e92, 0x6d3f, 0x11d2, [0x8e, 0x39, 0, 0xa0, 0xc9, 0x69, 0x72, 0x3b]);
const RAMDISK_MAX_BYTES: u64 = 192 * 1024 * 1024;
const RAMDISK_LIMIT: u64 = 1 << 32;
const AEGISFS_GUID: [u8; 16] = *b"PURPLE-OS-FS-V20";

#[repr(C)]
struct LoadedImage {
    revision: u32,
    parent: Handle,
    system_table: *const c_void,
    device: Handle,
}

#[repr(C)]
struct DiskIo {
    revision: u64,
    read: unsafe extern "efiapi" fn(*const DiskIo, u32, u64, usize, *mut u8) -> Status,
}

#[repr(C)]
struct BlockIo {
    revision: u64,
    media: *const Media,
}

#[repr(C)]
struct Media {
    id: u32,
    removable: u8,
    present: u8,
    logical_partition: u8,
    read_only: u8,
    write_caching: u8,
    block_size: u32,
    io_align: u32,
    last_block: u64,
}


#[repr(C)]
struct SimpleFileSystem {
    revision: u64,
    open_volume: unsafe extern "efiapi" fn(*const SimpleFileSystem, *mut *const EfiFile) -> Status,
}

#[repr(C)]
struct EfiFile {
    revision: u64,
    open: unsafe extern "efiapi" fn(*const EfiFile, *mut *const EfiFile, *const u16, u64, u64) -> Status,
    close: unsafe extern "efiapi" fn(*const EfiFile) -> Status,
    delete: usize,
    read: unsafe extern "efiapi" fn(*const EfiFile, *mut usize, *mut u8) -> Status,
    write: usize,
    get_position: usize,
    set_position: usize,
    get_info: unsafe extern "efiapi" fn(*const EfiFile, *const Guid, *mut usize, *mut u8) -> Status,
}

pub(super) struct SystemDisk {
    io: *const DiskIo,
    media_id: u32,
    disk_size: u64,
    start: u64,
    part_bytes: u64,
    ramdisk_addr: u64,
    data_end: u32,
    inode_start: u32,
    root_block: u32,
}

pub(super) struct File {
    inode: [u8; 128],
    pub(super) size: usize,
}

unsafe fn protocol<T>(services: &BootServices, handle: Handle, guid: &Guid) -> Option<*const T> {
    let mut interface = ptr::null_mut();
    if (services.handle_protocol)(handle, guid, &mut interface) != 0 || interface.is_null() {
        return None;
    }
    Some(interface.cast())
}

unsafe fn whole_disk(services: &BootServices, image: Handle) -> Option<Handle> {
    let loaded = &*protocol::<LoadedImage>(services, image, &LOADED_IMAGE)?;
    let path = protocol::<u8>(services, loaded.device, &DEVICE_PATH)?;
    let mut parent = [0u8; 1024];
    let mut pos = 0;
    loop {
        let node = slice::from_raw_parts(path.add(pos), 4);
        let len = usize::from(u16_at(node, 2));
        if len < 4 || pos + len > parent.len() - 4 || node[0] == 0x7f {
            return None;
        }
        if node[..2] == [4, 1] {
            break;
        }
        parent[pos..pos + len].copy_from_slice(slice::from_raw_parts(path.add(pos), len));
        pos += len;
    }
    parent[pos..pos + 4].copy_from_slice(&[0x7f, 0xff, 4, 0]);
    let mut remaining = parent.as_ptr();
    let mut handle = ptr::null_mut();
    if (services.locate_device_path)(&BLOCK_IO, &mut remaining, &mut handle) != 0
        || remaining != parent.as_ptr().add(pos)
    {
        return None;
    }
    Some(handle)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

impl SystemDisk {
    pub(super) unsafe fn open(image: Handle, services: &BootServices) -> Option<Self> {
        if let Some(disk) = Self::open_gpt_disk(image, services) {
            return Some(disk);
        }
        Self::open_fat_image(image, services)
    }

    unsafe fn open_fat_image(image: Handle, services: &BootServices) -> Option<Self> {
        let loaded = &*protocol::<LoadedImage>(services, image, &LOADED_IMAGE)?;
        let sfs = protocol::<SimpleFileSystem>(services, loaded.device, &SIMPLE_FS)?;
        let mut root: *const EfiFile = ptr::null();
        if ((*sfs).open_volume)(sfs, &mut root) != 0 || root.is_null() {
            return None;
        }
        let names: [&[u8]; 2] = [b"aegisfs-v4-system.img", b"AEGISFS-V4-SYSTEM.IMG"];
        let mut file: *const EfiFile = ptr::null();
        for name in names {
            let mut u16buf = [0u16; 64];
            for (i, &b) in name.iter().enumerate() {
                u16buf[i] = u16::from(b);
            }
            if ((*root).open)(root, &mut file, u16buf.as_ptr(), 1, 0) == 0 && !file.is_null() {
                break;
            }
            file = ptr::null();
        }
        if file.is_null() {
            let _ = ((*root).close)(root);
            return None;
        }
        let mut info_buf = [0u8; 256];
        let mut info_len = info_buf.len();
        let ok = ((*file).get_info)(file, &FILE_INFO_ID, &mut info_len, info_buf.as_mut_ptr()) == 0;
        if !ok || info_len < 16 {
            let _ = ((*file).close)(file);
            let _ = ((*root).close)(root);
            return None;
        }
        let file_size = u64_at(&info_buf, 8);
        if file_size < 4096 || file_size > RAMDISK_MAX_BYTES {
            let _ = ((*file).close)(file);
            let _ = ((*root).close)(root);
            return None;
        }
        let pages = (file_size as usize).div_ceil(4096);
        let mut addr = RAMDISK_LIMIT - 1;
        if (services.allocate_pages)(1, 2, pages, &mut addr) != 0 {
            let _ = ((*file).close)(file);
            let _ = ((*root).close)(root);
            return None;
        }
        let mut done = 0usize;
        let total = file_size as usize;
        while done < total {
            let mut chunk = (total - done).min(1024 * 1024);
            if ((*file).read)(file, &mut chunk, (addr as *mut u8).add(done)) != 0 || chunk == 0 {
                let _ = (services.free_pages)(addr, pages);
                let _ = ((*file).close)(file);
                let _ = ((*root).close)(root);
                return None;
            }
            done += chunk;
        }
        let _ = ((*file).close)(file);
        let _ = ((*root).close)(root);

        let disk = Self {
            io: ptr::null(),
            media_id: 0,
            disk_size: file_size,
            start: 0,
            part_bytes: 0,
            ramdisk_addr: addr,
            data_end: 0,
            inode_start: 2,
            root_block: 10,
        };
        let last_block = (file_size / SECTOR).saturating_sub(1);
        match disk.parse_gpt_and_superblock(last_block) {
            Some(parsed) => Some(parsed),
            None => {
                let _ = (services.free_pages)(addr, pages);
                None
            }
        }
    }

    unsafe fn open_gpt_disk(image: Handle, services: &BootServices) -> Option<Self> {
        let handle = whole_disk(services, image)?;
        let block_io = &*protocol::<BlockIo>(services, handle, &BLOCK_IO)?;
        let media = block_io.media.as_ref()?;
        if media.present == 0 || media.logical_partition != 0 || u64::from(media.block_size) != SECTOR {
            return None;
        }
        let disk = Self {
            io: protocol(services, handle, &DISK_IO)?,
            media_id: media.id,
            disk_size: media.last_block.checked_add(1)?.checked_mul(SECTOR)?,
            start: 0,
            part_bytes: 0,
            ramdisk_addr: 0,
            data_end: 0,
            inode_start: 2,
            root_block: 10,
        };
        disk.parse_gpt_and_superblock(media.last_block)
    }

    unsafe fn parse_gpt_and_superblock(self, last_block: u64) -> Option<Self> {
        let mut disk = self;
        let mut header = [0; SECTOR as usize];
        disk.read(SECTOR, &mut header)?;
        let header_size = u32_at(&header, 12) as usize;
        let header_crc = u32_at(&header, 16);
        header[16..20].fill(0);
        if &header[..8] != b"EFI PART" || !(92..=header.len()).contains(&header_size)
            || crc32(&header[..header_size]) != header_crc || u64_at(&header, 24) != 1
        {
            return None;
        }
        let count = u32_at(&header, 80) as usize;
        if !(1..=128).contains(&count) || u32_at(&header, 84) != 128 {
            return None;
        }
        let mut entries = [0; 128 * 128];
        let entries = &mut entries[..count * 128];
        disk.read(u64_at(&header, 72).checked_mul(SECTOR)?, entries)?;
        if crc32(entries) != u32_at(&header, 88) {
            return None;
        }
        let mut partitions = entries.chunks_exact(128).filter(|part| part[..16] == AEGISFS_GUID);
        let part = partitions.next()?;
        if partitions.next().is_some() {
            return None;
        }
        let first = u64_at(part, 32);
        let last = u64_at(part, 40);
        if first < u64_at(&header, 40) || last > u64_at(&header, 48) || first > last
            || last > last_block
        {
            return None;
        }
        disk.start = first.checked_mul(SECTOR)?;
        disk.part_bytes = (last - first + 1).checked_mul(SECTOR)?;
        let mut sb = [0; SECTOR as usize];
        disk.read(disk.start, &mut sb)?;
        let total = u32_at(&sb, 24);
        let journal = u32_at(&sb, 60);
        let version = u32_at(&sb, 16);
        let sig_ok = (&sb[..16] == b"AEGISFS\0PFS2\0\0\0\0" && version == 2)
            || (&sb[..16] == b"AEGISFS\0PFS3\0\0\0\0" && version == 3)
            || (&sb[..16] == b"AEGISFS\0PFS4\0\0\0\0" && version == 4);
        if !sig_ok
            || u32_at(&sb, 20) != BLOCK as u32 || crc32(&sb[..0x80]) != u32_at(&sb, 0x80)
            || u32_at(&sb, 32) != 256
        {
            return None;
        }
        disk.inode_start = 2;
        disk.root_block = 10;
        if version == 4 {
            // v4 extension at 0xC8 (u64 geometry): validate magic/CRC and
            // ranges, follow ext4 inode/root. The loader uses u32 block
            // addressing, so boot metadata must fit u32 (true for builder
            // images); larger boot volumes are rejected here while the
            // kernel mount accepts the full 64 TiB range.
            let ext = &sb[0xC8..0xC8 + 128];
            if u32_at(ext, 0) != 0x3453_4650 || crc32(&ext[..120]) != u32_at(ext, 120) {
                return None;
            }
            let total64 = u64_at(ext, 8);
            let journal64 = u64_at(ext, 24);
            let journal_blocks = u64_at(ext, 32);
            let inode64 = u64_at(ext, 48);
            let root64 = u64_at(ext, 64);
            if total64 > (1u64 << 34)
                || journal_blocks < 2
                || journal_blocks > 64
                || journal64 < 11
                || journal64
                    .checked_add(journal_blocks)
                    .map_or(true, |end| end > total64)
                || total64.checked_mul(8).map_or(true, |secs| secs > last - first + 1)
                || inode64 > u32::MAX as u64
                || root64 > u32::MAX as u64
                || journal64 > u32::MAX as u64
            {
                return None;
            }
            disk.data_end = journal64 as u32;
            disk.inode_start = inode64 as u32;
            disk.root_block = root64 as u32;
            return Some(disk);
        }
        if u32_at(&sb, 48) != 2 || u32_at(&sb, 52) != 8
            || u32_at(&sb, 56) != 10 || !(11..=total).contains(&journal)
            || journal.checked_add(u32_at(&sb, 64))?.gt(&total)
            || u64::from(total) * 8 > last - first + 1
        {
            return None;
        }
        disk.data_end = journal;
        if version == 3 {
            // v3 extension at 0x90: validate magic/CRC, follow the active
            // metadata set (alternate locations after a snapshot restore).
            let ext = &sb[0x90..0x90 + 56];
            if u32_at(ext, 0) != 0x5853_4650 || crc32(&ext[..52]) != u32_at(ext, 52) {
                return None;
            }
            if u32_at(ext, 16) == 1 {
                let alt_inode = u32_at(ext, 28);
                let alt_root = u32_at(ext, 32);
                if alt_inode < 11 || alt_root < 11 || alt_inode + 8 > journal || alt_root >= journal {
                    return None;
                }
                disk.inode_start = alt_inode;
                disk.root_block = alt_root;
            } else if u32_at(ext, 16) != 0 {
                return None;
            }
        }
        Some(disk)
    }

    pub(super) unsafe fn load_ramdisk(&self, services: &BootServices) -> Option<(u64, u64)> {
        if self.ramdisk_addr != 0 {
            return Some((self.ramdisk_addr, self.disk_size));
        }
        if self.part_bytes == 0 || self.part_bytes > RAMDISK_MAX_BYTES {
            return None;
        }
        let pages = (self.part_bytes as usize).div_ceil(4096);
        let mut addr = RAMDISK_LIMIT - 1;
        if (services.allocate_pages)(1, 2, pages, &mut addr) != 0 {
            return None;
        }
        let total = self.part_bytes as usize;
        let mut done = 0usize;
        while done < total {
            let chunk = (total - done).min(1024 * 1024);
            let dst = slice::from_raw_parts_mut((addr as *mut u8).add(done), chunk);
            if self.read(self.start + done as u64, dst).is_none() {
                let _ = (services.free_pages)(addr, pages);
                return None;
            }
            done += chunk;
        }
        Some((addr, self.part_bytes))
    }

    fn read(&self, offset: u64, bytes: &mut [u8]) -> Option<()> {
        if offset.checked_add(bytes.len() as u64)? > self.disk_size {
            return None;
        }
        if self.ramdisk_addr != 0 {
            unsafe {
                ptr::copy_nonoverlapping(
                    (self.ramdisk_addr + offset) as *const u8,
                    bytes.as_mut_ptr(),
                    bytes.len(),
                );
            }
            return Some(());
        }
        (unsafe { ((*self.io).read)(self.io, self.media_id, offset, bytes.len(), bytes.as_mut_ptr()) } == 0)
            .then_some(())
    }

    fn block_offset(&self, block: u32) -> Option<u64> {
        (block < self.data_end).then_some(self.start + u64::from(block) * BLOCK as u64)
    }

    fn file(&self, number: u32) -> Option<File> {
        if !(2..256).contains(&number) {
            return None;
        }
        let mut inode = [0; 128];
        self.read(
            self.start + u64::from(self.inode_start) * BLOCK as u64 + u64::from(number) * 128,
            &mut inode,
        )?;
        if u16_at(&inode, 0) & 0xf000 != 0x8000 || crc32(&inode[..0x7c]) != u32_at(&inode, 0x7c) {
            return None;
        }
        // Boot files must be plain: legacy direct/indirect (flag 0) or
        // v4 tree-mapped (flag 2). Compressed (1/3) or unknown flags
        // are rejected rather than misread.
        if !matches!(inode[0x64], 0 | 2) {
            return None;
        }
        Some(File { size: usize::try_from(u64_at(&inode, 8)).ok()?, inode })
    }

    pub(super) fn kernel_files(&self) -> Option<(File, File)> {
        let mut root = [0; BLOCK];
        self.read(self.block_offset(self.root_block)?, &mut root)?;
        let (mut kernel, mut signature) = (None, None);
        let mut pos = 0;
        while pos + 8 <= root.len() {
            let len = usize::from(u16_at(&root, pos + 4));
            if len == 0 { break; }
            let name_len = usize::from(root[pos + 6]);
            if len < 8 + name_len || len % 4 != 0 || len > root.len() - pos {
                return None;
            }
            let number = u32_at(&root, pos);
            if number != 0 {
                let target = match &root[pos + 8..pos + 8 + name_len] {
                    KERNEL_PATH => Some(&mut kernel),
                    SIGNATURE_PATH => Some(&mut signature),
                    _ => None,
                };
                if let Some(target) = target {
                    if target.is_some() || root[pos + 7] != 1 { return None; }
                    *target = Some(self.file(number)?);
                }
            }
            pos += len;
        }
        let (kernel, signature) = (kernel?, signature?);
        (kernel.size >= 64 && kernel.size <= 64 * 1024 * 1024 && signature.size == 264)
            .then_some((kernel, signature))
    }

    fn data_offset(&self, block: u32) -> Option<u64> {
        if block < 11 {
            return None;
        }
        self.block_offset(block)
    }

    pub(super) fn read_file(&self, file: &File, bytes: &mut [u8]) -> bool {
        bytes.len() == file.size && self.read_file_blocks(file, bytes).is_some()
    }

    fn read_file_blocks(&self, file: &File, bytes: &mut [u8]) -> Option<()> {
        if file.inode[0x64] == 2 {
            // v4 tree-mapped file: 4-level u64 pointer tree (root at
            // inode +0x70), 512 entries/block/level. Any pointer
            // outside [11, data_end) fails the boot read.
            let root = u64_at(&file.inode, 0x70);
            let mut page = [0; BLOCK];
            let mut child = [0; BLOCK];
            for index in 0..bytes.len().div_ceil(BLOCK) {
                let logical = index as u64;
                let mut blk = root;
                let mut level = 4u32;
                let phys = loop {
                    if blk < 11 || blk >= u64::from(self.data_end) {
                        return None;
                    }
                    self.read(self.start + blk * BLOCK as u64, &mut page)?;
                    let idx = ((logical >> (9 * (level - 1))) & 511) as usize;
                    let entry = u64_at(&page, idx * 4 * 2);
                    if level == 1 {
                        break entry;
                    }
                    if entry == 0 {
                        return None; // hole in a boot file: corrupt
                    }
                    blk = entry;
                    level -= 1;
                };
                if phys < 11 || phys >= u64::from(self.data_end) {
                    return None;
                }
                let off = index * BLOCK;
                let take = BLOCK.min(bytes.len() - off);
                self.read(
                    self.start + phys * BLOCK as u64,
                    &mut child[..take],
                )?;
                bytes[off..off + take].copy_from_slice(&child[..take]);
            }
            return Some(());
        }
        let mut indirect = [0; BLOCK];
        let mut double_indirect = [0; BLOCK];
        let mut run_start = 0;
        let mut run_disk = 0;
        let mut run_len = 0;
        for index in 0..bytes.len().div_ceil(BLOCK) {
            let block = if index < 12 {
                u32_at(&file.inode, 0x2c + index * 4)
            } else if index < 12 + POINTERS {
                if index == 12 {
                    self.read(self.data_offset(u32_at(&file.inode, 0x5c))?, &mut indirect)?;
                }
                u32_at(&indirect, (index - 12) * 4)
            } else {
                let index = index - 12 - POINTERS;
                if index == 0 {
                    self.read(
                        self.data_offset(u32_at(&file.inode, 0x60))?,
                        &mut double_indirect,
                    )?;
                }
                let pointer = index % POINTERS;
                if pointer == 0 {
                    let leaf = u32_at(&double_indirect, (index / POINTERS) * 4);
                    self.read(self.data_offset(leaf)?, &mut indirect)?;
                }
                u32_at(&indirect, pointer * 4)
            };
            let disk_offset = self.data_offset(block)?;
            if run_len != 0 && disk_offset != run_disk + run_len as u64 {
                self.read(run_disk, &mut bytes[run_start..run_start + run_len])?;
                run_len = 0;
            }
            let offset = index * BLOCK;
            if run_len == 0 {
                run_start = offset;
                run_disk = disk_offset;
            }
            run_len += BLOCK.min(bytes.len() - offset);
        }
        if run_len != 0 {
            self.read(run_disk, &mut bytes[run_start..run_start + run_len])?;
        }
        Some(())
    }
}
