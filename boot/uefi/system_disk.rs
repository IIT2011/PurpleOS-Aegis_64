//! Read the boot disk without requiring a firmware PurpleFS driver.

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
const PURPLEFS_GUID: [u8; 16] = *b"PURPLE-OS-FS-V20";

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

pub(super) struct SystemDisk {
    io: *const DiskIo,
    media_id: u32,
    disk_size: u64,
    start: u64,
    data_end: u32,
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
        let handle = whole_disk(services, image)?;
        let block_io = &*protocol::<BlockIo>(services, handle, &BLOCK_IO)?;
        let media = block_io.media.as_ref()?;
        if media.present == 0 || media.logical_partition != 0 || u64::from(media.block_size) != SECTOR {
            return None;
        }
        let mut disk = Self {
            io: protocol(services, handle, &DISK_IO)?,
            media_id: media.id,
            disk_size: media.last_block.checked_add(1)?.checked_mul(SECTOR)?,
            start: 0,
            data_end: 0,
        };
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
        let mut partitions = entries.chunks_exact(128).filter(|part| part[..16] == PURPLEFS_GUID);
        let part = partitions.next()?;
        if partitions.next().is_some() {
            return None;
        }
        let first = u64_at(part, 32);
        let last = u64_at(part, 40);
        if first < u64_at(&header, 40) || last > u64_at(&header, 48) || first > last
            || last > media.last_block
        {
            return None;
        }
        disk.start = first.checked_mul(SECTOR)?;
        let mut sb = [0; SECTOR as usize];
        disk.read(disk.start, &mut sb)?;
        let total = u32_at(&sb, 24);
        let journal = u32_at(&sb, 60);
        if &sb[..16] != b"PURPLEFS\0PFS2\0\0\0" || u32_at(&sb, 16) != 2
            || u32_at(&sb, 20) != BLOCK as u32 || crc32(&sb[..0x80]) != u32_at(&sb, 0x80)
            || u32_at(&sb, 32) != 256 || u32_at(&sb, 48) != 2 || u32_at(&sb, 52) != 8
            || u32_at(&sb, 56) != 10 || !(11..=total).contains(&journal)
            || journal.checked_add(u32_at(&sb, 64))? != total
            || u64::from(total) * 8 > last - first + 1
        {
            return None;
        }
        disk.data_end = journal;
        Some(disk)
    }

    fn read(&self, offset: u64, bytes: &mut [u8]) -> Option<()> {
        if offset.checked_add(bytes.len() as u64)? > self.disk_size {
            return None;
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
        self.read(self.start + (2 * BLOCK) as u64 + u64::from(number) * 128, &mut inode)?;
        if u16_at(&inode, 0) & 0xf000 != 0x8000 || crc32(&inode[..0x7c]) != u32_at(&inode, 0x7c) {
            return None;
        }
        Some(File { size: usize::try_from(u64_at(&inode, 8)).ok()?, inode })
    }

    pub(super) fn kernel_files(&self) -> Option<(File, File)> {
        let mut root = [0; BLOCK];
        self.read(self.block_offset(10)?, &mut root)?;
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
