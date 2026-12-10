use crate::drivers::block_dev::BlockDevice;

pub const PFS2_MAGIC: [u8; 8] = *b"PURPLEFS";
pub const PFS2_BLOCK_SIZE: usize = 4096;
pub const PFS2_ROOT_INODE: u32 = 1;
pub const PFS2_SECTOR_SIZE: usize = 512;
pub const PFS2_SECTORS_PER_BLOCK: u64 = (PFS2_BLOCK_SIZE / PFS2_SECTOR_SIZE) as u64;
pub const PFS2_MAX_INODES: u32 = 256;
pub const PFS2_ROOT_DIR_BLOCK: u32 = 10;
pub const PFS2_FIRST_DATA_BLOCK: u32 = 11;
pub const PFS2_DIRECT_BLOCKS: usize = 12;
pub const PFS2_INDIRECT_POINTERS: usize = PFS2_BLOCK_SIZE / core::mem::size_of::<u32>();
const PFS2_SINGLE_END: usize = PFS2_DIRECT_BLOCKS + PFS2_INDIRECT_POINTERS;
const PFS2_MAX_FILE_BLOCKS: usize = PFS2_SINGLE_END + PFS2_INDIRECT_POINTERS * PFS2_INDIRECT_POINTERS;
pub const PFS2_SUPERBLOCK_CRC_OFFSET: usize = 0x80;
const PFS2_JOURNAL_MAGIC: [u8; 8] = *b"PFS2JRNL";
const PFS2_JRNL_IDLE: u32 = 0;
const PFS2_JRNL_ACTIVE: u32 = 1;
const PFS2_JRNL_COMMITTED: u32 = 2;
const PFS2_JRNL_MAX_ENTRIES: usize = 7;

pub struct PurpleFsV2<'a> {
    pub dev: &'a mut dyn BlockDevice,
    pub start_lba: u64,
    pub partition_sector_count: u64,
    pub volume_label: [u8; 32],
    pub total_blocks: u32,
    journal_start: u32,
    journal_blocks: u32,
    journal_seq: u64,
    pub free_blocks: u32,
    pub read_only: bool,
}

#[derive(Clone, Copy)]
pub struct PurpleFsMetadata {
    pub mode: u16,
    pub uid: u16,
    pub gid: u16,
    pub size: usize,
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

impl<'a> PurpleFsV2<'a> {
    pub fn mount(
        dev: &'a mut dyn BlockDevice,
        start_lba: u64,
        partition_sector_count: u64,
    ) -> Result<Self, &'static str> {
        if dev.block_size() as usize != PFS2_SECTOR_SIZE {
            return Err("PurpleFS v2 requires 512-byte logical sectors");
        }
        let mut sb_buf = [0u8; PFS2_SECTOR_SIZE];
        if dev.read_blocks(start_lba, 1, &mut sb_buf) != 0 {
            return Err("Failed to read superblock");
        }

        if &sb_buf[0..8] != &PFS2_MAGIC {
            return Err("Invalid PurpleFS v2 signature");
        }

        let expected_crc = u32::from_le_bytes(
            sb_buf[PFS2_SUPERBLOCK_CRC_OFFSET..PFS2_SUPERBLOCK_CRC_OFFSET + 4]
                .try_into()
                .unwrap(),
        );
        if crc32(&sb_buf[..PFS2_SUPERBLOCK_CRC_OFFSET]) != expected_crc {
            return Err("PurpleFS v2 superblock CRC mismatch");
        }
        let version = u32::from_le_bytes(sb_buf[16..20].try_into().unwrap());
        let block_size = u32::from_le_bytes(sb_buf[20..24].try_into().unwrap());
        if version != 2 || block_size as usize != PFS2_BLOCK_SIZE {
            return Err("Unsupported PurpleFS version or block size");
        }
        let field = |offset| u32::from_le_bytes(sb_buf[offset..offset + 4].try_into().unwrap());
        let (mut total_blocks, mut free_blocks) = (field(24), field(28));
        let journal_start = field(60);
        let journal_blocks = field(64);
        let journal_end = journal_start
            .checked_add(journal_blocks)
            .ok_or("PurpleFS v2 journal range overflow")?;

        // Older image builders stored free blocks at 24 and free inodes at 28.
        // Their contiguous journal still records the formatted volume boundary.
        if total_blocks < journal_end
            && journal_blocks != 0
            && total_blocks < journal_start
            && free_blocks < PFS2_MAX_INODES
            && field(32) == PFS2_MAX_INODES
            && field(36) == PFS2_MAX_INODES
        {
            (total_blocks, free_blocks) = (journal_end, total_blocks);
        }

        if total_blocks <= PFS2_ROOT_DIR_BLOCK
            || free_blocks > total_blocks
            || total_blocks as usize > PFS2_BLOCK_SIZE * 8
            || (journal_blocks != 0
                && (journal_start < PFS2_FIRST_DATA_BLOCK || journal_end > total_blocks))
        {
            return Err("Invalid PurpleFS v2 block counts");
        }
        let journal_start = if journal_blocks == 0 {
            total_blocks
        } else {
            journal_start
        };
        let volume_sectors = (total_blocks as u64)
            .checked_mul(PFS2_SECTORS_PER_BLOCK)
            .ok_or("PurpleFS v2 volume size overflow")?;
        let volume_end = start_lba
            .checked_add(volume_sectors)
            .ok_or("PurpleFS v2 volume range overflow")?;
        let partition_end = start_lba
            .checked_add(partition_sector_count)
            .ok_or("PurpleFS v2 partition range overflow")?;
        if partition_end > dev.total_blocks()
            || volume_end > partition_end
            || volume_sectors > partition_sector_count
        {
            return Err("PurpleFS v2 volume extends past its partition");
        }

        let mut label = [0u8; 32];
        label.copy_from_slice(&sb_buf[0x70..0x70 + 32]);

        let mut fs = Self {
            dev,
            start_lba,
            partition_sector_count,
            volume_label: label,
            total_blocks,
            journal_start,
            journal_blocks,
            journal_seq: 1,
            free_blocks,
            read_only: true,
        };
        fs.recover_journal()?;
        Ok(fs)
    }

    /// Read an entire 4096-byte filesystem block (8 sectors of 512 bytes)
    pub fn read_fs_block(
        &mut self,
        block_idx: u32,
        buf: &mut [u8; PFS2_BLOCK_SIZE],
    ) -> Result<(), &'static str> {
        if block_idx >= self.total_blocks {
            return Err("Filesystem block index out of range");
        }
        let sector_offset = (block_idx as u64)
            .checked_mul(PFS2_SECTORS_PER_BLOCK)
            .ok_or("Filesystem block LBA overflow")?;
        let lba = self
            .start_lba
            .checked_add(sector_offset)
            .ok_or("Filesystem block LBA overflow")?;
        if self
            .dev
            .read_blocks(lba, PFS2_SECTORS_PER_BLOCK as u32, buf)
            == 0
        {
            Ok(())
        } else {
            Err("Block device read failure")
        }
    }

    fn write_raw_block(
        &mut self,
        block_idx: u32,
        buf: &[u8; PFS2_BLOCK_SIZE],
    ) -> Result<(), &'static str> {
        if block_idx >= self.total_blocks {
            return Err("Filesystem block index out of range");
        }
        let sector_offset = (block_idx as u64)
            .checked_mul(PFS2_SECTORS_PER_BLOCK)
            .ok_or("Filesystem block LBA overflow")?;
        let lba = self
            .start_lba
            .checked_add(sector_offset)
            .ok_or("Filesystem block LBA overflow")?;
        if self
            .dev
            .write_blocks(lba, PFS2_SECTORS_PER_BLOCK as u32, buf)
            == 0
        {
            Ok(())
        } else {
            Err("Block device write failure")
        }
    }

    /// Write an entire 4096-byte filesystem block (8 sectors of 512 bytes)
    pub fn write_fs_block(
        &mut self,
        block_idx: u32,
        buf: &[u8; PFS2_BLOCK_SIZE],
    ) -> Result<(), &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        if self.journal_blocks >= 2 && block_idx >= self.journal_start {
            return Err("Cannot overwrite reserved journal block");
        }
        self.write_raw_block(block_idx, buf)
    }

    fn count_free_data_blocks(&self, bitmap: &[u8; PFS2_BLOCK_SIZE]) -> u32 {
        let mut free = 0u32;
        for block in PFS2_FIRST_DATA_BLOCK..self.journal_start {
            let byte = (block / 8) as usize;
            let bit = block % 8;
            if byte < bitmap.len() && (bitmap[byte] & (1 << bit)) == 0 {
                free += 1;
            }
        }
        free
    }

    fn build_updated_superblock(&mut self, bitmap: &[u8; PFS2_BLOCK_SIZE]) -> Result<[u8; PFS2_BLOCK_SIZE], &'static str> {
        let mut sb = [0u8; PFS2_BLOCK_SIZE];
        self.read_fs_block(0, &mut sb)?;
        let free = self.count_free_data_blocks(bitmap);
        self.free_blocks = free;
        sb[28..32].copy_from_slice(&free.to_le_bytes());
        let crc = crc32(&sb[..PFS2_SUPERBLOCK_CRC_OFFSET]);
        sb[PFS2_SUPERBLOCK_CRC_OFFSET..PFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        Ok(sb)
    }

    fn encode_journal_header(
        seq: u64,
        state: u32,
        targets: &[u32],
        payload_crc: u32,
    ) -> [u8; PFS2_BLOCK_SIZE] {
        let mut hdr = [0u8; PFS2_BLOCK_SIZE];
        hdr[0..8].copy_from_slice(&PFS2_JOURNAL_MAGIC);
        hdr[8..16].copy_from_slice(&seq.to_le_bytes());
        hdr[16..20].copy_from_slice(&state.to_le_bytes());
        hdr[20..24].copy_from_slice(&(targets.len() as u32).to_le_bytes());
        for (idx, &blk) in targets.iter().take(PFS2_JRNL_MAX_ENTRIES).enumerate() {
            let off = 24 + idx * 4;
            hdr[off..off + 4].copy_from_slice(&blk.to_le_bytes());
        }
        hdr[52..56].copy_from_slice(&payload_crc.to_le_bytes());
        let hcrc = crc32(&hdr[..56]);
        hdr[56..60].copy_from_slice(&hcrc.to_le_bytes());
        hdr
    }

    fn flush_device(&mut self) -> Result<(), &'static str> {
        if self.dev.flush() == 0 {
            Ok(())
        } else {
            Err("Block device flush failure")
        }
    }

    pub fn recover_journal(&mut self) -> Result<(), &'static str> {
        if self.journal_blocks < 2 {
            return Ok(());
        }
        let mut hdr = [0u8; PFS2_BLOCK_SIZE];
        self.read_fs_block(self.journal_start, &mut hdr)?;
        if &hdr[0..8] != &PFS2_JOURNAL_MAGIC {
            return Ok(());
        }
        let expected_hcrc = u32::from_le_bytes(hdr[56..60].try_into().unwrap());
        if crc32(&hdr[..56]) != expected_hcrc {
            return Err("Corrupt PurpleFS journal header CRC");
        }
        let seq = u64::from_le_bytes(hdr[8..16].try_into().unwrap());
        let state = u32::from_le_bytes(hdr[16..20].try_into().unwrap());
        let count = u32::from_le_bytes(hdr[20..24].try_into().unwrap()) as usize;
        if seq >= self.journal_seq {
            self.journal_seq = seq.saturating_add(1);
        }
        match state {
            PFS2_JRNL_IDLE => Ok(()),
            PFS2_JRNL_ACTIVE => {
                // Uncommitted transaction interrupted before commit barrier: discard safely.
                let idle = Self::encode_journal_header(self.journal_seq, PFS2_JRNL_IDLE, &[], 0);
                self.write_raw_block(self.journal_start, &idle)?;
                self.flush_device()?;
                Ok(())
            }
            PFS2_JRNL_COMMITTED => {
                let max_slots = (self.journal_blocks as usize - 1).min(PFS2_JRNL_MAX_ENTRIES);
                if count == 0 || count > max_slots {
                    return Err("Invalid PurpleFS committed journal entry count");
                }
                let mut targets = [0u32; PFS2_JRNL_MAX_ENTRIES];
                for i in 0..count {
                    let off = 24 + i * 4;
                    let t = u32::from_le_bytes(hdr[off..off + 4].try_into().unwrap());
                    if t >= self.journal_start {
                        return Err("Invalid PurpleFS committed journal target block");
                    }
                    targets[i] = t;
                }

                let mut payload_crc = u32::MAX;
                let mut stage = [[0u8; PFS2_BLOCK_SIZE]; PFS2_JRNL_MAX_ENTRIES];
                for i in 0..count {
                    self.read_fs_block(self.journal_start + 1 + i as u32, &mut stage[i])?;
                    for &byte in &stage[i] {
                        payload_crc ^= byte as u32;
                        for _ in 0..8 {
                            let mask = 0u32.wrapping_sub(payload_crc & 1);
                            payload_crc = (payload_crc >> 1) ^ (0xEDB8_8320 & mask);
                        }
                    }
                }
                payload_crc = !payload_crc;
                let expected_pcrc = u32::from_le_bytes(hdr[52..56].try_into().unwrap());
                if payload_crc != expected_pcrc {
                    return Err("Corrupt PurpleFS committed journal payload");
                }

                // Replay all committed target blocks and flush before clearing journal.
                for i in 0..count {
                    self.write_raw_block(targets[i], &stage[i])?;
                }
                self.flush_device()?;

                let idle = Self::encode_journal_header(self.journal_seq, PFS2_JRNL_IDLE, &[], 0);
                self.write_raw_block(self.journal_start, &idle)?;
                self.flush_device()?;
                Ok(())
            }
            _ => Err("Unknown PurpleFS journal state"),
        }
    }

    fn commit_metadata_tx(&mut self, entries: &[(u32, &[u8; PFS2_BLOCK_SIZE])]) -> Result<(), &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        if entries.is_empty() {
            return Ok(());
        }
        let max_slots = if self.journal_blocks >= 2 {
            (self.journal_blocks as usize - 1).min(PFS2_JRNL_MAX_ENTRIES)
        } else {
            return Err("PurpleFS redo journal unavailable");
        };
        if entries.len() > max_slots {
            return Err("PurpleFS transaction exceeds journal capacity");
        }

        let seq = self.journal_seq;
        self.journal_seq = self.journal_seq.saturating_add(1);
        let mut targets = [0u32; PFS2_JRNL_MAX_ENTRIES];
        let mut pcrc = u32::MAX;
        for (i, (blk, data)) in entries.iter().enumerate() {
            if *blk >= self.journal_start {
                return Err("Transaction target outside data/metadata region");
            }
            targets[i] = *blk;
            for &byte in *data {
                pcrc ^= byte as u32;
                for _ in 0..8 {
                    let mask = 0u32.wrapping_sub(pcrc & 1);
                    pcrc = (pcrc >> 1) ^ (0xEDB8_8320 & mask);
                }
            }
        }
        pcrc = !pcrc;

        let active = Self::encode_journal_header(seq, PFS2_JRNL_ACTIVE, &targets[..entries.len()], pcrc);
        self.write_raw_block(self.journal_start, &active)?;
        for (i, (_, data)) in entries.iter().enumerate() {
            self.write_raw_block(self.journal_start + 1 + i as u32, data)?;
        }
        self.flush_device()?;

        let committed = Self::encode_journal_header(seq, PFS2_JRNL_COMMITTED, &targets[..entries.len()], pcrc);
        self.write_raw_block(self.journal_start, &committed)?;
        self.flush_device()?;

        for (blk, data) in entries {
            self.write_raw_block(*blk, data)?;
        }
        self.flush_device()?;

        let idle = Self::encode_journal_header(seq, PFS2_JRNL_IDLE, &[], 0);
        self.write_raw_block(self.journal_start, &idle)?;
        self.flush_device()?;
        Ok(())
    }

    pub fn lookup(&mut self, filename: &str) -> Option<u32> {
        let filename = filename.trim_start_matches('/');
        let mut dir_block = [0u8; PFS2_BLOCK_SIZE];
        if self.read_fs_block(10, &mut dir_block).is_err() {
            return None;
        }

        let mut off = 0;
        while off + 32 <= PFS2_BLOCK_SIZE {
            let ino = u32::from_le_bytes(dir_block[off..off + 4].try_into().unwrap());
            let rec_len =
                u16::from_le_bytes(dir_block[off + 4..off + 6].try_into().unwrap()) as usize;
            let name_len = dir_block[off + 6] as usize;

            if rec_len == 0
                || rec_len < 8 + name_len
                || rec_len % 4 != 0
                || rec_len > PFS2_BLOCK_SIZE - off
            {
                return None;
            }
            if ino != 0 && ino < PFS2_MAX_INODES && name_len > 0 && name_len <= rec_len - 8 {
                let name = &dir_block[off + 8..off + 8 + name_len];
                if name == filename.as_bytes() {
                    return Some(ino);
                }
            }

            off += rec_len;
        }

        None
    }

    pub fn get_file_size(&mut self, inode: u32) -> Option<usize> {
        if inode == 0 || inode >= PFS2_MAX_INODES {
            return None;
        }
        let blk_idx = 2 + (inode / 32);
        let ino_off = ((inode % 32) * 128) as usize;
        let mut inode_block = [0u8; PFS2_BLOCK_SIZE];
        if self.read_fs_block(blk_idx, &mut inode_block).is_err() {
            return None;
        }
        let size_bytes =
            u64::from_le_bytes(inode_block[ino_off + 8..ino_off + 16].try_into().unwrap()) as usize;
        Some(size_bytes)
    }

    pub fn metadata(&mut self, filename: &str) -> Option<PurpleFsMetadata> {
        let inode = self.lookup(filename)?;
        if inode == 0 || inode >= PFS2_MAX_INODES { return None; }
        let block = 2 + inode / 32;
        let offset = ((inode % 32) * 128) as usize;
        let mut bytes = [0; PFS2_BLOCK_SIZE];
        self.read_fs_block(block, &mut bytes).ok()?;
        Some(PurpleFsMetadata {
            mode: u16::from_le_bytes(bytes[offset..offset + 2].try_into().ok()?),
            uid: u16::from_le_bytes(bytes[offset + 2..offset + 4].try_into().ok()?),
            gid: u16::from_le_bytes(bytes[offset + 4..offset + 6].try_into().ok()?),
            size: u64::from_le_bytes(bytes[offset + 8..offset + 16].try_into().ok()?) as usize,
        })
    }

    pub fn set_owner(&mut self, filename: &str, uid: u16, gid: u16) -> Result<(), &'static str> {
        if self.read_only { return Err("Filesystem is mounted read-only"); }
        let inode = self.lookup(filename).ok_or("File not found")?;
        let block = 2 + inode / 32;
        let offset = ((inode % 32) * 128) as usize;
        let mut bytes = [0; PFS2_BLOCK_SIZE];
        self.read_fs_block(block, &mut bytes)?;
        bytes[offset + 2..offset + 4].copy_from_slice(&uid.to_le_bytes());
        bytes[offset + 4..offset + 6].copy_from_slice(&gid.to_le_bytes());
        self.commit_metadata_tx(&[(block, &bytes)])
    }

    pub fn set_mode(&mut self, filename: &str, mode: u16) -> Result<(), &'static str> {
        if self.read_only { return Err("Filesystem is mounted read-only"); }
        let inode = self.lookup(filename).ok_or("File not found")?;
        let block = 2 + inode / 32;
        let offset = ((inode % 32) * 128) as usize;
        let mut bytes = [0; PFS2_BLOCK_SIZE];
        self.read_fs_block(block, &mut bytes)?;
        let kind = u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap()) & 0xF000;
        bytes[offset..offset + 2].copy_from_slice(&(kind | (mode & 0o7777)).to_le_bytes());
        self.commit_metadata_tx(&[(block, &bytes)])
    }

    pub fn chown_prefix(&mut self, prefix: &str, uid: u16, gid: u16) -> Result<usize, &'static str> {
        if self.read_only { return Err("Filesystem is mounted read-only"); }
        let mut directory = [0; PFS2_BLOCK_SIZE];
        self.read_fs_block(PFS2_ROOT_DIR_BLOCK, &mut directory)?;
        let mut offset = 0usize;
        let mut changed = 0;
        while offset + 8 <= directory.len() {
            let inode = u32::from_le_bytes(directory[offset..offset + 4].try_into().unwrap());
            let record_len = u16::from_le_bytes(directory[offset + 4..offset + 6].try_into().unwrap()) as usize;
            let name_len = directory[offset + 6] as usize;
            if record_len == 0 { break; }
            if record_len < 8 || record_len % 4 != 0 || record_len > directory.len() - offset {
                return Err("Invalid root directory entry");
            }
            if inode != 0 && name_len <= record_len - 8 {
                let name = core::str::from_utf8(&directory[offset + 8..offset + 8 + name_len])
                    .map_err(|_| "Invalid root directory name")?;
                let child = name.strip_prefix(prefix).and_then(|tail| tail.strip_prefix('/')).is_some();
                if (name == prefix || child) && inode < PFS2_MAX_INODES {
                    let block = 2 + inode / 32;
                    let inode_offset = ((inode % 32) * 128) as usize;
                    let mut inode_data = [0; PFS2_BLOCK_SIZE];
                    self.read_fs_block(block, &mut inode_data)?;
                    inode_data[inode_offset + 2..inode_offset + 4].copy_from_slice(&uid.to_le_bytes());
                    inode_data[inode_offset + 4..inode_offset + 6].copy_from_slice(&gid.to_le_bytes());
                    let kind = u16::from_le_bytes(inode_data[inode_offset..inode_offset + 2].try_into().unwrap()) & 0xF000;
                    let private_mode = if kind == 0x4000 { 0o700 } else { 0o600 };
                    inode_data[inode_offset..inode_offset + 2].copy_from_slice(&(kind | private_mode).to_le_bytes());
                    self.commit_metadata_tx(&[(block, &inode_data)])?;
                    changed += 1;
                }
            }
            offset += record_len;
        }
        Ok(changed)
    }

    pub fn read_file_at(&mut self, inode: u32, offset: usize, buf: &mut [u8]) -> usize {
        if inode == 0 || inode >= PFS2_MAX_INODES || buf.is_empty() {
            return 0;
        }

        let blk_idx = 2 + (inode / 32);
        let ino_off = ((inode % 32) * 128) as usize;

        let mut inode_block = [0u8; PFS2_BLOCK_SIZE];
        if self.read_fs_block(blk_idx, &mut inode_block).is_err() {
            return 0;
        }

        let size_bytes =
            u64::from_le_bytes(inode_block[ino_off + 8..ino_off + 16].try_into().unwrap()) as usize;

        if offset >= size_bytes {
            return 0;
        }

        let total_file_blocks = size_bytes.saturating_add(PFS2_BLOCK_SIZE - 1) / PFS2_BLOCK_SIZE;
        let mut bytes_copied = 0;
        let mut block_buf = [0u8; PFS2_BLOCK_SIZE];
        let mut indirect_buf = [0u8; PFS2_BLOCK_SIZE];
        let mut loaded_group = None;
        let indirect_blk = u32::from_le_bytes(
            inode_block[ino_off + 0x5C..ino_off + 0x60]
                .try_into()
                .unwrap(),
        );
        let double_indirect = u32::from_le_bytes(
            inode_block[ino_off + 0x60..ino_off + 0x64].try_into().unwrap(),
        );

        for i in offset / PFS2_BLOCK_SIZE..total_file_blocks.min(PFS2_MAX_FILE_BLOCKS) {
            if bytes_copied >= buf.len() {
                break;
            }
            let blk_start = i * PFS2_BLOCK_SIZE;
            let blk_end = blk_start + PFS2_BLOCK_SIZE;
            let current_pos = match offset.checked_add(bytes_copied) {
                Some(pos) => pos,
                None => break,
            };

            if current_pos >= size_bytes {
                break;
            }

            if current_pos >= blk_end {
                continue;
            }

            let data_blk = if i < PFS2_DIRECT_BLOCKS {
                let ptr_off = ino_off + 0x2C + i * 4;
                u32::from_le_bytes(inode_block[ptr_off..ptr_off + 4].try_into().unwrap())
            } else {
                let (group, index) = if i < PFS2_SINGLE_END {
                    (0, i - PFS2_DIRECT_BLOCKS)
                } else {
                    let index = i - PFS2_SINGLE_END;
                    (1 + index / PFS2_INDIRECT_POINTERS, index % PFS2_INDIRECT_POINTERS)
                };
                if loaded_group != Some(group) {
                    let leaf = if group == 0 {
                        indirect_blk
                    } else {
                        if double_indirect == 0 || self.read_fs_block(double_indirect, &mut indirect_buf).is_err() {
                            break;
                        }
                        let pointer = (group - 1) * size_of::<u32>();
                        u32::from_le_bytes(indirect_buf[pointer..pointer + 4].try_into().unwrap())
                    };
                    if leaf == 0 || self.read_fs_block(leaf, &mut indirect_buf).is_err() {
                        break;
                    }
                    loaded_group = Some(group);
                }
                let pointer = index * size_of::<u32>();
                u32::from_le_bytes(indirect_buf[pointer..pointer + 4].try_into().unwrap())
            };
            if data_blk == 0 {
                break;
            }

            if self.read_fs_block(data_blk, &mut block_buf).is_ok() {
                let off_in_blk = current_pos - blk_start;
                let avail_in_blk = PFS2_BLOCK_SIZE - off_in_blk;
                let avail_in_file = size_bytes - current_pos;
                let chunk_len = avail_in_blk
                    .min(avail_in_file)
                    .min(buf.len() - bytes_copied);

                buf[bytes_copied..bytes_copied + chunk_len]
                    .copy_from_slice(&block_buf[off_in_blk..off_in_blk + chunk_len]);
                bytes_copied += chunk_len;
            } else {
                break;
            }
        }

        bytes_copied
    }

    pub fn read_file(&mut self, inode: u32, buf: &mut [u8]) -> usize {
        self.read_file_at(inode, 0, buf)
    }

    pub fn list_files<F: FnMut(u32, u8, u64, &str)>(&mut self, mut callback: F) {
        let mut dir_block = [0u8; PFS2_BLOCK_SIZE];
        if self.read_fs_block(10, &mut dir_block).is_err() {
            return;
        }

        let mut off = 0;
        while off + 32 <= PFS2_BLOCK_SIZE {
            let ino = u32::from_le_bytes(dir_block[off..off + 4].try_into().unwrap());
            let rec_len =
                u16::from_le_bytes(dir_block[off + 4..off + 6].try_into().unwrap()) as usize;
            let name_len = dir_block[off + 6] as usize;
            let ftype = dir_block[off + 7];

            if rec_len == 0
                || rec_len < 8 + name_len
                || rec_len % 4 != 0
                || rec_len > PFS2_BLOCK_SIZE - off
            {
                break;
            }
            if ino != 0 && ino < PFS2_MAX_INODES && name_len > 0 && name_len <= rec_len - 8 {
                if let Ok(name_str) = core::str::from_utf8(&dir_block[off + 8..off + 8 + name_len])
                {
                    if name_str != "." && name_str != ".." {
                        // Lookup size from inode
                        let blk_idx = 2 + (ino / 32);
                        let ino_off = ((ino % 32) * 128) as usize;
                        let mut inode_block = [0u8; PFS2_BLOCK_SIZE];
                        let mut fsize = 0u64;
                        if self.read_fs_block(blk_idx, &mut inode_block).is_ok() {
                            fsize = u64::from_le_bytes(
                                inode_block[ino_off + 8..ino_off + 16].try_into().unwrap(),
                            );
                        }
                        callback(ino, ftype, fsize, name_str);
                    }
                }
            }

            off += rec_len;
        }
    }

    pub fn touch(&mut self, filename: &str) -> Result<u32, &'static str> {
        self.touch_owned(filename, 0, 0, 0o644)
    }

    pub fn touch_owned(&mut self, filename: &str, uid: u16, gid: u16, mode: u16) -> Result<u32, &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        let clean = filename.trim_start_matches('/');
        if clean.is_empty() {
            return Err("Filename cannot be empty");
        }
        if clean.len() > 55 {
            return Err("Filename exceeds the PurpleFS 55-byte limit");
        }
        if let Some(existing) = self.lookup(clean) {
            return Ok(existing);
        }

        // Find free inode (scan inodes 2..255) before writing anything.
        let mut free_ino = None;
        let mut target_blk = 0;
        let mut target_ino_off = 0;
        let mut inode_block = [0u8; PFS2_BLOCK_SIZE];

        for ino in 2..256 {
            let blk = 2 + (ino / 32);
            let off = ((ino % 32) * 128) as usize;
            if self.read_fs_block(blk, &mut inode_block).is_ok() {
                let ino_mode = u16::from_le_bytes(inode_block[off..off + 2].try_into().unwrap());
                if ino_mode == 0 {
                    free_ino = Some(ino);
                    target_blk = blk;
                    target_ino_off = off;
                    break;
                }
            }
        }

        let new_ino = free_ino.ok_or("No free inodes available")?;

        // Prepare dirent in root dir block (block 10) before committing either block.
        let mut dir_block = [0u8; PFS2_BLOCK_SIZE];
        self.read_fs_block(PFS2_ROOT_DIR_BLOCK, &mut dir_block)?;

        let mut off = 0;
        let mut slot_found = false;
        let b = clean.as_bytes();
        let name_len = b.len();
        let rec_len = if name_len > 23 { 64u16 } else { 32u16 };

        while off + (rec_len as usize) <= PFS2_BLOCK_SIZE {
            let ino = u32::from_le_bytes(dir_block[off..off + 4].try_into().unwrap());
            let cur_rec_len =
                u16::from_le_bytes(dir_block[off + 4..off + 6].try_into().unwrap()) as usize;
            if cur_rec_len == 0 || (ino == 0 && cur_rec_len >= rec_len as usize) {
                let write_rec_len = if cur_rec_len >= rec_len as usize {
                    cur_rec_len as u16
                } else {
                    rec_len
                };
                dir_block[off..off + 4].copy_from_slice(&new_ino.to_le_bytes());
                dir_block[off + 4..off + 6].copy_from_slice(&write_rec_len.to_le_bytes());
                dir_block[off + 6] = name_len as u8;
                dir_block[off + 7] = 1; // regular file
                dir_block[off + 8..off + (write_rec_len as usize)].fill(0);
                dir_block[off + 8..off + 8 + name_len].copy_from_slice(b);
                slot_found = true;
                break;
            }
            off += cur_rec_len.max(32);
        }

        if !slot_found {
            return Err("Root directory full");
        }

        // Initialize regular inode and commit both metadata blocks atomically via journal.
        inode_block[target_ino_off..target_ino_off + 128].fill(0);
        inode_block[target_ino_off..target_ino_off + 2]
            .copy_from_slice(&(0x8000u16 | (mode & 0o7777)).to_le_bytes());
        inode_block[target_ino_off + 2..target_ino_off + 4].copy_from_slice(&uid.to_le_bytes());
        inode_block[target_ino_off + 4..target_ino_off + 6].copy_from_slice(&gid.to_le_bytes());
        inode_block[target_ino_off + 6..target_ino_off + 8].copy_from_slice(&1u16.to_le_bytes());
        inode_block[target_ino_off + 8..target_ino_off + 16].copy_from_slice(&0u64.to_le_bytes());

        self.commit_metadata_tx(&[
            (target_blk, &inode_block),
            (PFS2_ROOT_DIR_BLOCK, &dir_block),
        ])?;
        Ok(new_ino)
    }

    pub fn mkdir(&mut self, dirname: &str) -> Result<u32, &'static str> {
        self.mkdir_owned(dirname, 0, 0)
    }

    pub fn mkdir_owned(&mut self, dirname: &str, uid: u16, gid: u16) -> Result<u32, &'static str> {
        self.mkdir_owned_mode(dirname, uid, gid, 0o755)
    }

    pub fn mkdir_owned_mode(&mut self, dirname: &str, uid: u16, gid: u16, mode: u16) -> Result<u32, &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        let clean = dirname.trim_start_matches('/').trim_end_matches('/');
        if clean.is_empty() {
            return Err("Cannot create directory with empty name");
        }
        if clean.len() > 55 {
            return Err("Directory path exceeds the PurpleFS limit");
        }
        if self.lookup(clean).is_some() {
            return Err("Directory already exists");
        }

        // Find free inode (scan inodes 2..256)
        let mut free_ino = None;
        let mut target_blk = 0;
        let mut target_ino_off = 0;
        let mut inode_block = [0u8; PFS2_BLOCK_SIZE];

        for ino in 2..256 {
            let blk = 2 + (ino / 32);
            let off = ((ino % 32) * 128) as usize;
            if self.read_fs_block(blk, &mut inode_block).is_ok() {
                let mode = u16::from_le_bytes(inode_block[off..off + 2].try_into().unwrap());
                if mode == 0 {
                    free_ino = Some(ino);
                    target_blk = blk;
                    target_ino_off = off;
                    break;
                }
            }
        }

        let new_ino = free_ino.ok_or("No free inodes available")?;

        // Prepare dirent in root dir block (block 10) before committing either block.
        let mut dir_block = [0u8; PFS2_BLOCK_SIZE];
        self.read_fs_block(PFS2_ROOT_DIR_BLOCK, &mut dir_block)?;

        let mut off = 0;
        let mut slot_found = false;
        let b = clean.as_bytes();
        let name_len = b.len();
        let rec_len = if name_len > 23 { 64u16 } else { 32u16 };

        while off + (rec_len as usize) <= PFS2_BLOCK_SIZE {
            let ino = u32::from_le_bytes(dir_block[off..off + 4].try_into().unwrap());
            let cur_rec_len =
                u16::from_le_bytes(dir_block[off + 4..off + 6].try_into().unwrap()) as usize;
            if cur_rec_len == 0 || (ino == 0 && cur_rec_len >= rec_len as usize) {
                let write_rec_len = if cur_rec_len >= rec_len as usize {
                    cur_rec_len as u16
                } else {
                    rec_len
                };
                dir_block[off..off + 4].copy_from_slice(&new_ino.to_le_bytes());
                dir_block[off + 4..off + 6].copy_from_slice(&write_rec_len.to_le_bytes());
                dir_block[off + 6] = name_len as u8;
                dir_block[off + 7] = 2; // Directory file type
                dir_block[off + 8..off + (write_rec_len as usize)].fill(0);
                dir_block[off + 8..off + 8 + name_len].copy_from_slice(b);
                slot_found = true;
                break;
            }
            off += cur_rec_len.max(32);
        }

        if !slot_found {
            return Err("Root directory full");
        }

        // Initialize directory inode and commit both metadata blocks atomically.
        inode_block[target_ino_off..target_ino_off + 128].fill(0);
        inode_block[target_ino_off..target_ino_off + 2]
            .copy_from_slice(&(0x4000u16 | (mode & 0o7777)).to_le_bytes());
        inode_block[target_ino_off + 2..target_ino_off + 4].copy_from_slice(&uid.to_le_bytes());
        inode_block[target_ino_off + 4..target_ino_off + 6].copy_from_slice(&gid.to_le_bytes());
        inode_block[target_ino_off + 6..target_ino_off + 8].copy_from_slice(&2u16.to_le_bytes());
        inode_block[target_ino_off + 8..target_ino_off + 16]
            .copy_from_slice(&(PFS2_BLOCK_SIZE as u64).to_le_bytes());

        self.commit_metadata_tx(&[
            (target_blk, &inode_block),
            (PFS2_ROOT_DIR_BLOCK, &dir_block),
        ])?;
        Ok(new_ino)
    }

    pub fn rmdir(&mut self, dirname: &str) -> Result<(), &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        let clean = dirname.trim_start_matches('/').trim_end_matches('/');
        let ino = self.lookup(clean).ok_or("Directory not found")?;
        if ino == PFS2_ROOT_INODE {
            return Err("Cannot remove the root directory");
        }

        // Read inode to verify it is a directory
        let blk_idx = 2 + (ino / 32);
        let ino_off = ((ino % 32) * 128) as usize;
        let mut inode_block = [0u8; PFS2_BLOCK_SIZE];
        self.read_fs_block(blk_idx, &mut inode_block)?;

        let mode = u16::from_le_bytes(inode_block[ino_off..ino_off + 2].try_into().unwrap());
        if (mode & 0xF000) != 0x4000 {
            return Err("Not a directory");
        }

        // Check if directory has any children in the filesystem
        let mut has_children = false;
        self.list_files(|_child_ino, _ftype, _fsize, name| {
            if name.starts_with(clean) && name.as_bytes().get(clean.len()) == Some(&b'/') {
                has_children = true;
            }
        });
        if has_children {
            return Err("Directory not empty");
        }

        let mut dir_block = [0u8; PFS2_BLOCK_SIZE];
        self.read_fs_block(PFS2_ROOT_DIR_BLOCK, &mut dir_block)?;
        let (offset, len) = Self::find_dirent(&dir_block, ino)?;
        Self::clear_dirent(&mut dir_block, offset, len);
        inode_block[ino_off..ino_off + 128].fill(0);
        self.commit_metadata_tx(&[
            (PFS2_ROOT_DIR_BLOCK, &dir_block),
            (blk_idx, &inode_block),
        ])?;
        Ok(())
    }

    pub fn write_file(&mut self, filename: &str, content: &[u8]) -> Result<usize, &'static str> {
        self.write_file_at(filename, 0, content)
    }

    fn allocate_file_block(
        &mut self,
        bitmap: &mut [u8; PFS2_BLOCK_SIZE],
    ) -> Result<u32, &'static str> {
        for block in PFS2_FIRST_DATA_BLOCK..self.journal_start {
            let byte = (block / 8) as usize;
            let bit = block % 8;
            if byte < bitmap.len() && bitmap[byte] & (1 << bit) == 0 {
                bitmap[byte] |= 1 << bit;
                return Ok(block);
            }
        }
        Err("No free data blocks available")
    }

    fn allocate_pointer_block(
        &mut self,
        bitmap: &mut [u8; PFS2_BLOCK_SIZE],
    ) -> Result<u32, &'static str> {
        let block = self.allocate_file_block(bitmap)?;
        self.write_fs_block(block, &[0; PFS2_BLOCK_SIZE])?;
        Ok(block)
    }

    pub fn write_file_at(
        &mut self,
        filename: &str,
        offset: usize,
        content: &[u8],
    ) -> Result<usize, &'static str> {
        self.write_file_at_owned(filename, offset, content, 0, 0)
    }

    pub fn write_file_at_owned(
        &mut self,
        filename: &str,
        offset: usize,
        content: &[u8],
        uid: u16,
        gid: u16,
    ) -> Result<usize, &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        let clean = filename.trim_start_matches('/');
        if clean.is_empty() {
            return Err("Filename cannot be empty");
        }
        if clean.len() > 55 {
            return Err("Filename exceeds the PurpleFS 55-byte limit");
        }
        let end = offset.checked_add(content.len()).ok_or("File size overflow")?;
        if end > PFS2_MAX_FILE_BLOCKS.saturating_mul(PFS2_BLOCK_SIZE) {
            return Err("File exceeds PurpleFS indirect-addressing capacity");
        }

        let ino = match self.lookup(clean) {
            Some(i) => i,
            None => self.touch_owned(
                clean,
                uid,
                gid,
                if clean.starts_with("Users/") { 0o600 } else { 0o644 },
            )?,
        };
        if content.is_empty() {
            return Ok(0);
        }

        let blk_idx = 2 + (ino / 32);
        let ino_off = ((ino % 32) * 128) as usize;
        let mut inode_block = [0u8; PFS2_BLOCK_SIZE];
        self.read_fs_block(blk_idx, &mut inode_block)?;
        let mode = u16::from_le_bytes(inode_block[ino_off..ino_off + 2].try_into().unwrap());
        if (mode & 0xF000) != 0x8000 {
            return Err("Target inode is not a regular file");
        }

        let mut current_size =
            u64::from_le_bytes(inode_block[ino_off + 8..ino_off + 16].try_into().unwrap()) as usize;

        if offset > current_size {
            let zeros = [0u8; PFS2_BLOCK_SIZE];
            while current_size < offset {
                let chunk = (offset - current_size).min(PFS2_BLOCK_SIZE);
                let written = self.write_file_at_owned(filename, current_size, &zeros[..chunk], uid, gid)?;
                if written != chunk {
                    return Err("Unable to allocate blocks for sparse file region");
                }
                current_size += written;
            }
            self.read_fs_block(blk_idx, &mut inode_block)?;
        }
        let mut bitmap = [0u8; PFS2_BLOCK_SIZE];
        self.read_fs_block(1, &mut bitmap)?;
        let mut bytes_written = 0usize;

        while bytes_written < content.len() {
            let cur_pos = offset + bytes_written;
            let logical = cur_pos / PFS2_BLOCK_SIZE;
            let block_offset = cur_pos % PFS2_BLOCK_SIZE;
            let chunk_len = (content.len() - bytes_written).min(PFS2_BLOCK_SIZE - block_offset);
            let direct_base = ino_off + 0x2C;

            let data_block = if logical < PFS2_DIRECT_BLOCKS {
                let pointer = direct_base + logical * size_of::<u32>();
                let mut block = u32::from_le_bytes(inode_block[pointer..pointer + 4].try_into().unwrap());
                if block == 0 {
                    block = self.allocate_file_block(&mut bitmap)?;
                    inode_block[pointer..pointer + 4].copy_from_slice(&block.to_le_bytes());
                } else if block < PFS2_FIRST_DATA_BLOCK || block >= self.journal_start {
                    return Err("Corrupt direct block pointer");
                }
                block
            } else if logical < PFS2_SINGLE_END {
                let pointer_offset = ino_off + 0x5C;
                let mut table = u32::from_le_bytes(inode_block[pointer_offset..pointer_offset + 4].try_into().unwrap());
                if table == 0 {
                    table = self.allocate_pointer_block(&mut bitmap)?;
                    inode_block[pointer_offset..pointer_offset + 4].copy_from_slice(&table.to_le_bytes());
                } else if table < PFS2_FIRST_DATA_BLOCK || table >= self.journal_start {
                    return Err("Corrupt indirect block pointer");
                }
                let mut pointers = [0u8; PFS2_BLOCK_SIZE];
                self.read_fs_block(table, &mut pointers)?;
                let index = logical - PFS2_DIRECT_BLOCKS;
                let pointer = index * size_of::<u32>();
                let mut block = u32::from_le_bytes(pointers[pointer..pointer + 4].try_into().unwrap());
                if block == 0 {
                    block = self.allocate_file_block(&mut bitmap)?;
                    pointers[pointer..pointer + 4].copy_from_slice(&block.to_le_bytes());
                    self.write_fs_block(table, &pointers)?;
                } else if block < PFS2_FIRST_DATA_BLOCK || block >= self.journal_start {
                    return Err("Corrupt indirect data block pointer");
                }
                block
            } else {
                let root_offset = ino_off + 0x60;
                let mut root = u32::from_le_bytes(inode_block[root_offset..root_offset + 4].try_into().unwrap());
                if root == 0 {
                    root = self.allocate_pointer_block(&mut bitmap)?;
                    inode_block[root_offset..root_offset + 4].copy_from_slice(&root.to_le_bytes());
                } else if root < PFS2_FIRST_DATA_BLOCK || root >= self.journal_start {
                    return Err("Corrupt double-indirect root pointer");
                }
                let index = logical - PFS2_SINGLE_END;
                let group = index / PFS2_INDIRECT_POINTERS;
                if group >= PFS2_INDIRECT_POINTERS {
                    return Err("File exceeds double-indirect pointer range");
                }
                let root_pointer = group * size_of::<u32>();
                let mut roots = [0u8; PFS2_BLOCK_SIZE];
                self.read_fs_block(root, &mut roots)?;
                let mut leaf = u32::from_le_bytes(roots[root_pointer..root_pointer + 4].try_into().unwrap());
                if leaf == 0 {
                    leaf = self.allocate_pointer_block(&mut bitmap)?;
                    roots[root_pointer..root_pointer + 4].copy_from_slice(&leaf.to_le_bytes());
                    self.write_fs_block(root, &roots)?;
                } else if leaf < PFS2_FIRST_DATA_BLOCK || leaf >= self.journal_start {
                    return Err("Corrupt double-indirect leaf pointer");
                }
                let mut pointers = [0u8; PFS2_BLOCK_SIZE];
                self.read_fs_block(leaf, &mut pointers)?;
                let leaf_pointer = (index % PFS2_INDIRECT_POINTERS) * size_of::<u32>();
                let mut block = u32::from_le_bytes(pointers[leaf_pointer..leaf_pointer + 4].try_into().unwrap());
                if block == 0 {
                    block = self.allocate_file_block(&mut bitmap)?;
                    pointers[leaf_pointer..leaf_pointer + 4].copy_from_slice(&block.to_le_bytes());
                    self.write_fs_block(leaf, &pointers)?;
                } else if block < PFS2_FIRST_DATA_BLOCK || block >= self.journal_start {
                    return Err("Corrupt double-indirect data pointer");
                }
                block
            };

            let mut data = [0u8; PFS2_BLOCK_SIZE];
            if block_offset != 0 || chunk_len != PFS2_BLOCK_SIZE {
                let _ = self.read_fs_block(data_block, &mut data);
            }
            data[block_offset..block_offset + chunk_len]
                .copy_from_slice(&content[bytes_written..bytes_written + chunk_len]);
            self.write_fs_block(data_block, &data)?;
            bytes_written += chunk_len;
        }

        let new_size = current_size.max(offset + bytes_written);
        inode_block[ino_off + 8..ino_off + 16].copy_from_slice(&(new_size as u64).to_le_bytes());
        let sb = self.build_updated_superblock(&bitmap)?;
        self.commit_metadata_tx(&[
            (1, &bitmap),
            (blk_idx, &inode_block),
            (0, &sb),
        ])?;

        Ok(bytes_written)
    }

    pub fn truncate_file(&mut self, filename: &str, new_size: usize) -> Result<(), &'static str> {
        let filename = filename.trim_start_matches('/');
        let ino = self.lookup(filename).ok_or("File not found")?;
        if ino < 2 || ino >= PFS2_MAX_INODES {
            return Err("Invalid inode");
        }
        let blk_idx = 2 + (ino / 32);
        let ino_off = ((ino % 32) * 128) as usize;
        let mut inode_block = [0u8; PFS2_BLOCK_SIZE];
        self.read_fs_block(blk_idx, &mut inode_block)?;
        let current_size =
            u64::from_le_bytes(inode_block[ino_off + 8..ino_off + 16].try_into().unwrap()) as usize;
        if new_size >= current_size {
            return Ok(());
        }
        let keep_blocks = new_size.div_ceil(PFS2_BLOCK_SIZE);
        let mut bitmap = [0u8; PFS2_BLOCK_SIZE];
        self.read_fs_block(1, &mut bitmap)?;
        for logical in keep_blocks..PFS2_DIRECT_BLOCKS {
            let pointer = ino_off + 0x2C + logical * size_of::<u32>();
            let block = u32::from_le_bytes(inode_block[pointer..pointer + 4].try_into().unwrap());
            if block >= PFS2_FIRST_DATA_BLOCK && block < self.journal_start {
                let byte_idx = (block / 8) as usize;
                let bit_idx = (block % 8) as u8;
                bitmap[byte_idx] &= !(1 << bit_idx);
            }
            inode_block[pointer..pointer + 4].copy_from_slice(&0u32.to_le_bytes());
        }
        inode_block[ino_off + 8..ino_off + 16].copy_from_slice(&(new_size as u64).to_le_bytes());
        let sb = self.build_updated_superblock(&bitmap)?;
        self.commit_metadata_tx(&[
            (1, &bitmap),
            (blk_idx, &inode_block),
            (0, &sb),
        ])?;
        Ok(())
    }

    pub fn copy_file(&mut self, src_name: &str, dst_name: &str) -> Result<usize, &'static str> {
        self.copy_file_owned(src_name, dst_name, 0, 0)
    }

    pub fn copy_file_owned(&mut self, src_name: &str, dst_name: &str, uid: u16, gid: u16) -> Result<usize, &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        let ino = self.lookup(src_name).ok_or("Source file not found")?;
        let file_size = self.get_file_size(ino).ok_or("Failed to get file size")?;

        let mut total_copied = 0;
        let mut chunk_buf = [0u8; PFS2_BLOCK_SIZE];
        while total_copied < file_size {
            let to_read = (file_size - total_copied).min(PFS2_BLOCK_SIZE);
            let n = self.read_file_at(ino, total_copied, &mut chunk_buf[..to_read]);
            if n == 0 {
                break;
            }
            self.write_file_at_owned(dst_name, total_copied, &chunk_buf[..n], uid, gid)?;
            total_copied += n;
        }
        Ok(total_copied)
    }

    pub fn move_file(&mut self, src_name: &str, dst_name: &str) -> Result<(), &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        let ino = self.lookup(src_name).ok_or("Source file not found")?;
        if ino == PFS2_ROOT_INODE {
            return Err("Cannot rename the root directory");
        }
        if self.lookup(dst_name).is_some() {
            return Err("Destination file already exists");
        }

        let mut dir_block = [0u8; PFS2_BLOCK_SIZE];
        self.read_fs_block(10, &mut dir_block)?;
        let (offset, len) = Self::find_dirent(&dir_block, ino)?;
        let name = dst_name.as_bytes();
        if name.is_empty() || name.len() > len - 8 {
            return Err("New name does not fit the existing directory entry");
        }
        dir_block[offset + 6] = name.len() as u8;
        dir_block[offset + 8..offset + len].fill(0);
        dir_block[offset + 8..offset + 8 + name.len()].copy_from_slice(name);

        self.commit_metadata_tx(&[(PFS2_ROOT_DIR_BLOCK, &dir_block)])?;
        Ok(())
    }

    pub fn delete_file(&mut self, filename: &str) -> Result<(), &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        let ino = self.lookup(filename).ok_or("File not found")?;

        let blk_idx = 2 + (ino / 32);
        let ino_off = ((ino % 32) * 128) as usize;
        let mut inode_block = [0u8; PFS2_BLOCK_SIZE];
        self.read_fs_block(blk_idx, &mut inode_block)?;
        let mode = u16::from_le_bytes(inode_block[ino_off..ino_off + 2].try_into().unwrap());
        if mode & 0xF000 != 0x8000 {
            return Err("Not a regular file");
        }

        let mut dir_block = [0u8; PFS2_BLOCK_SIZE];
        self.read_fs_block(PFS2_ROOT_DIR_BLOCK, &mut dir_block)?;
        let (entry_offset, entry_len) = Self::find_dirent(&dir_block, ino)?;

        let mut bitmap = [0u8; PFS2_BLOCK_SIZE];
        self.read_fs_block(1, &mut bitmap)?;
        let data_end = self.journal_start as usize;
        let mut release = |blk: u32| -> Result<(), &'static str> {
            let blk = blk as usize;
            if blk != 0 {
                if blk < PFS2_FIRST_DATA_BLOCK as usize
                    || blk >= data_end
                    || blk / 8 >= bitmap.len()
                {
                    return Err("Invalid allocated file block");
                }
                let mask = 1 << (blk % 8);
                if bitmap[blk / 8] & mask == 0 {
                    return Err("File block is unallocated or duplicated");
                }
                bitmap[blk / 8] &= !mask;
            }
            Ok(())
        };

        let direct_end = ino_off + 0x2C + PFS2_DIRECT_BLOCKS * size_of::<u32>();
        for ptr in inode_block[ino_off + 0x2C..direct_end].chunks_exact(size_of::<u32>()) {
            release(u32::from_le_bytes(ptr.try_into().unwrap()))?;
        }
        let indirect = u32::from_le_bytes(
            inode_block[direct_end..direct_end + size_of::<u32>()]
                .try_into()
                .unwrap(),
        );
        if indirect != 0 {
            release(indirect)?;
            self.read_fs_block(indirect, &mut dir_block)?;
            for ptr in dir_block.chunks_exact(size_of::<u32>()) {
                release(u32::from_le_bytes(ptr.try_into().unwrap()))?;
            }
        }
        let double_indirect = u32::from_le_bytes(
            inode_block[direct_end + 4..direct_end + 8].try_into().unwrap(),
        );
        if double_indirect != 0 {
            release(double_indirect)?;
            let mut pointers = crate::mm::pmm::PageBuffer::new(PFS2_BLOCK_SIZE)
                .ok_or("Not enough memory to remove indirect blocks")?;
            let pointers: &mut [u8; PFS2_BLOCK_SIZE] = (&mut *pointers).try_into().unwrap();
            self.read_fs_block(double_indirect, pointers)?;
            for pointer in pointers.chunks_exact(4) {
                let leaf = u32::from_le_bytes(pointer.try_into().unwrap());
                if leaf == 0 {
                    continue;
                }
                release(leaf)?;
                self.read_fs_block(leaf, &mut dir_block)?;
                for pointer in dir_block.chunks_exact(4) {
                    release(u32::from_le_bytes(pointer.try_into().unwrap()))?;
                }
            }
        }

        // Remove the reference before allowing the inode or any data blocks to be reused.
        if indirect != 0 || double_indirect != 0 {
            self.read_fs_block(PFS2_ROOT_DIR_BLOCK, &mut dir_block)?;
        }
        Self::clear_dirent(&mut dir_block, entry_offset, entry_len);
        inode_block[ino_off..ino_off + 128].fill(0);
        let sb = self.build_updated_superblock(&bitmap)?;
        self.commit_metadata_tx(&[
            (PFS2_ROOT_DIR_BLOCK, &dir_block),
            (blk_idx, &inode_block),
            (1, &bitmap),
            (0, &sb),
        ])?;

        Ok(())
    }

    fn find_dirent(
        block: &[u8; PFS2_BLOCK_SIZE],
        inode: u32,
    ) -> Result<(usize, usize), &'static str> {
        let mut offset = 0;
        while offset + 8 <= block.len() {
            let entry_inode = u32::from_le_bytes(block[offset..offset + 4].try_into().unwrap());
            let len =
                u16::from_le_bytes(block[offset + 4..offset + 6].try_into().unwrap()) as usize;
            if len == 0 {
                break;
            }
            if len < 8 || len % 4 != 0 || len > block.len() - offset {
                return Err("Invalid directory entry length");
            }
            if entry_inode == inode {
                return Ok((offset, len));
            }
            offset += len;
        }
        Err("Dirent not found in directory block")
    }

    fn clear_dirent(block: &mut [u8; PFS2_BLOCK_SIZE], offset: usize, len: usize) {
        block[offset..offset + len].fill(0);
        block[offset + 4..offset + 6].copy_from_slice(&(len as u16).to_le_bytes());
    }

    pub fn sync(&mut self) -> Result<(), &'static str> {
        self.flush_device()
    }
}

struct FaultRamDisk<'a> {
    data: &'a mut [u8],
    write_ops: usize,
    flush_ops: usize,
    fail_on_write: Option<usize>,
    fail_on_flush: Option<usize>,
}

impl<'a> FaultRamDisk<'a> {
    fn new(data: &'a mut [u8]) -> Self {
        Self {
            data,
            write_ops: 0,
            flush_ops: 0,
            fail_on_write: None,
            fail_on_flush: None,
        }
    }
}

impl<'a> BlockDevice for FaultRamDisk<'a> {
    fn name(&self) -> &str {
        "fault_ram0"
    }
    fn block_size(&self) -> u32 {
        PFS2_SECTOR_SIZE as u32
    }
    fn total_blocks(&self) -> u64 {
        (self.data.len() / PFS2_SECTOR_SIZE) as u64
    }
    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        let start = (lba as usize) * PFS2_SECTOR_SIZE;
        let len = (count as usize) * PFS2_SECTOR_SIZE;
        if start + len > self.data.len() || buf.len() < len {
            return -1;
        }
        buf[..len].copy_from_slice(&self.data[start..start + len]);
        0
    }
    fn write_blocks(&mut self, lba: u64, count: u32, buf: &[u8]) -> i32 {
        self.write_ops += 1;
        if self.fail_on_write == Some(self.write_ops) {
            return -1;
        }
        let start = (lba as usize) * PFS2_SECTOR_SIZE;
        let len = (count as usize) * PFS2_SECTOR_SIZE;
        if start + len > self.data.len() || buf.len() < len {
            return -1;
        }
        self.data[start..start + len].copy_from_slice(&buf[..len]);
        0
    }
    fn flush(&mut self) -> i32 {
        self.flush_ops += 1;
        if self.fail_on_flush == Some(self.flush_ops) {
            return -1;
        }
        0
    }
}

fn format_test_volume(buf: &mut [u8]) {
    buf.fill(0);
    let total_blocks = 32u32;
    let journal_start = 24u32;
    let journal_blocks = 8u32;
    let free_blocks = journal_start - PFS2_FIRST_DATA_BLOCK;
    buf[0..8].copy_from_slice(&PFS2_MAGIC);
    buf[16..20].copy_from_slice(&2u32.to_le_bytes());
    buf[20..24].copy_from_slice(&(PFS2_BLOCK_SIZE as u32).to_le_bytes());
    buf[24..28].copy_from_slice(&total_blocks.to_le_bytes());
    buf[28..32].copy_from_slice(&free_blocks.to_le_bytes());
    buf[32..36].copy_from_slice(&PFS2_MAX_INODES.to_le_bytes());
    buf[60..64].copy_from_slice(&journal_start.to_le_bytes());
    buf[64..68].copy_from_slice(&journal_blocks.to_le_bytes());
    let crc = crc32(&buf[..PFS2_SUPERBLOCK_CRC_OFFSET]);
    buf[PFS2_SUPERBLOCK_CRC_OFFSET..PFS2_SUPERBLOCK_CRC_OFFSET + 4]
        .copy_from_slice(&crc.to_le_bytes());

    // Mark blocks 0..11 allocated in bitmap (block 1) and journal blocks 24..32.
    let bm_off = PFS2_BLOCK_SIZE;
    for b in 0..PFS2_FIRST_DATA_BLOCK {
        buf[bm_off + (b / 8) as usize] |= 1 << (b % 8);
    }
    for b in journal_start..total_blocks {
        buf[bm_off + (b / 8) as usize] |= 1 << (b % 8);
    }
    // Root inode 1 (dir)
    let root_ino_off = 2 * PFS2_BLOCK_SIZE + 128;
    buf[root_ino_off..root_ino_off + 2].copy_from_slice(&0x41EDu16.to_le_bytes());
}

/// Deterministic block-device fault-injection tests for PurpleFS v2 journal durability.
pub fn run_journal_fault_tests() -> bool {
    let total_bytes = 32 * PFS2_BLOCK_SIZE;
    let mut backing = match crate::mm::pmm::PageBuffer::new(total_bytes) {
        Some(b) => b,
        None => return false,
    };

    // 1. Uncommitted failure injection (before COMMITTED barrier): write_op 2 (staging)
    format_test_volume(&mut backing);
    {
        let mut dev = FaultRamDisk::new(&mut backing);
        let mut fs = match PurpleFsV2::mount(&mut dev, 0, (total_bytes / PFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        fs.dev.write_blocks(0, 0, &[]); // no-op to keep borrow simple
        drop(fs);
        dev.fail_on_write = Some(2);
        let mut fs = match PurpleFsV2::mount(&mut dev, 0, (total_bytes / PFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        if fs.touch("uncommitted.txt").is_ok() {
            return false;
        }
    }
    // Remount cleanly: uncommitted.txt must NOT exist and journal must recover to IDLE.
    {
        let mut dev = FaultRamDisk::new(&mut backing);
        let mut fs = match PurpleFsV2::mount(&mut dev, 0, (total_bytes / PFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        if fs.lookup("uncommitted.txt").is_some() {
            return false;
        }
    }

    // 2. Committed failure injection (during target-block replay after COMMITTED):
    // In touch(): write 1=ACTIVE, 2=stage0, 3=stage1, 4=COMMITTED, 5=target0 -> fail on write 5!
    format_test_volume(&mut backing);
    {
        let mut dev = FaultRamDisk::new(&mut backing);
        dev.fail_on_write = Some(5);
        let mut fs = match PurpleFsV2::mount(&mut dev, 0, (total_bytes / PFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        if fs.touch("committed.txt").is_ok() {
            return false;
        }
    }
    // Remount must replay the committed transaction so committed.txt exists!
    {
        let mut dev = FaultRamDisk::new(&mut backing);
        let mut fs = match PurpleFsV2::mount(&mut dev, 0, (total_bytes / PFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        if fs.lookup("committed.txt").is_none() {
            return false;
        }
        // Corrupt journal header CRC and ensure mount rejects it safely!
        fs.read_only = false;
        let mut bad_hdr = [0u8; PFS2_BLOCK_SIZE];
        bad_hdr[0..8].copy_from_slice(&PFS2_JOURNAL_MAGIC);
        bad_hdr[16..20].copy_from_slice(&PFS2_JRNL_COMMITTED.to_le_bytes());
        bad_hdr[56..60].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        let _ = fs.write_raw_block(fs.journal_start, &bad_hdr);
    }
    {
        let mut dev = FaultRamDisk::new(&mut backing);
        if PurpleFsV2::mount(&mut dev, 0, (total_bytes / PFS2_SECTOR_SIZE) as u64).is_ok() {
            return false;
        }
    }

    // 3. Flush failure during replay (flush_op 3) must replay on remount without losing data.
    format_test_volume(&mut backing);
    {
        let mut dev = FaultRamDisk::new(&mut backing);
        dev.fail_on_flush = Some(3);
        let mut fs = match PurpleFsV2::mount(&mut dev, 0, (total_bytes / PFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        if fs.touch("flush_fail.txt").is_ok() {
            return false;
        }
    }
    {
        let mut dev = FaultRamDisk::new(&mut backing);
        let mut fs = match PurpleFsV2::mount(&mut dev, 0, (total_bytes / PFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        if fs.lookup("flush_fail.txt").is_none() {
            return false;
        }
        fs.read_only = false;
        if fs.write_file("flush_fail.txt", b"durable_payload") != Ok(15) {
            return false;
        }
        let ino = match fs.lookup("flush_fail.txt") {
            Some(i) => i,
            None => return false,
        };
        let mut out = [0u8; 16];
        if fs.read_file(ino, &mut out) != 15 || &out[..15] != b"durable_payload" {
            return false;
        }
        // Overlong filename must be rejected, not truncated.
        if fs.touch("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").is_ok() {
            return false;
        }
        if fs.delete_file("flush_fail.txt").is_err() || fs.lookup("flush_fail.txt").is_some() {
            return false;
        }
    }
    true
}
