//! Pure Rust Bare-Metal Ext2 / Ext3 / Ext4 Filesystem Driver
//!
//! Provides structural parsing, superblock verification (0xEF53), block group
//! descriptors, inode table resolution, and directory record traversal.

use crate::drivers::block_dev::BlockDevice;

pub const EXT_MAGIC: u16 = 0xEF53;

pub const EXT_FT_UNKNOWN: u8 = 0;
pub const EXT_FT_REG_FILE: u8 = 1;
pub const EXT_FT_DIR: u8 = 2;
pub const EXT_FT_CHRDEV: u8 = 3;
pub const EXT_FT_BLKDEV: u8 = 4;
pub const EXT_FT_FIFO: u8 = 5;
pub const EXT_FT_SOCK: u8 = 6;
pub const EXT_FT_SYMLINK: u8 = 7;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ExtType {
    Ext2,
    Ext3,
    Ext4,
}

impl ExtType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ExtType::Ext2 => "EXT2",
            ExtType::Ext3 => "EXT3",
            ExtType::Ext4 => "EXT4",
        }
    }
}

#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct ExtSuperblock {
    pub s_inodes_count: u32,
    pub s_blocks_count: u32,
    pub s_r_blocks_count: u32,
    pub s_free_blocks_count: u32,
    pub s_free_inodes_count: u32,
    pub s_first_data_block: u32,
    pub s_log_block_size: u32,
    pub s_log_frag_size: u32,
    pub s_blocks_per_group: u32,
    pub s_frags_per_group: u32,
    pub s_inodes_per_group: u32,
    pub s_mtime: u32,
    pub s_wtime: u32,
    pub s_mnt_count: u16,
    pub s_max_mnt_count: u16,
    pub s_magic: u16,
    pub s_state: u16,
    pub s_errors: u16,
    pub s_minor_rev_level: u16,
    pub s_lastcheck: u32,
    pub s_checkinterval: u32,
    pub s_creator_os: u32,
    pub s_rev_level: u32,
    pub s_def_resuid: u16,
    pub s_def_resgid: u16,
    // Extended fields (rev >= 1)
    pub s_first_ino: u32,
    pub s_inode_size: u16,
    pub s_block_group_nr: u16,
    pub s_feature_compat: u32,
    pub s_feature_incompat: u32,
    pub s_feature_ro_compat: u32,
    pub s_uuid: [u8; 16],
    pub s_volume_name: [u8; 16],
}

#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct ExtBlockGroupDesc {
    pub bg_block_bitmap: u32,
    pub bg_inode_bitmap: u32,
    pub bg_inode_table: u32,
    pub bg_free_blocks_count: u16,
    pub bg_free_inodes_count: u16,
    pub bg_used_dirs_count: u16,
    pub bg_pad: u16,
    pub bg_reserved: [u32; 3],
}

#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct ExtInode {
    pub i_mode: u16,
    pub i_uid: u16,
    pub i_size: u32,
    pub i_atime: u32,
    pub i_ctime: u32,
    pub i_mtime: u32,
    pub i_dtime: u32,
    pub i_gid: u16,
    pub i_links_count: u16,
    pub i_blocks: u32,
    pub i_flags: u32,
    pub i_osd1: u32,
    pub i_block: [u32; 15], // 12 direct, 1 indirect, 1 double, 1 triple
    pub i_generation: u32,
    pub i_file_acl: u32,
    pub i_dir_acl: u32,
    pub i_faddr: u32,
    pub i_osd2: [u32; 3],
}

#[derive(Copy, Clone)]
pub struct ExtFsInfo {
    pub ext_type: ExtType,
    pub block_size: u32,
    pub total_blocks: u32,
    pub free_blocks: u32,
    pub total_inodes: u32,
    pub free_inodes: u32,
    pub blocks_per_group: u32,
    pub inodes_per_group: u32,
    pub inode_size: u16,
    pub volume_name: [u8; 16],
}

pub struct ExtDriver {
    pub info: Option<ExtFsInfo>,
    pub start_lba: u64,
}

impl ExtDriver {
    pub const fn new() -> Self {
        Self {
            info: None,
            start_lba: 0,
        }
    }

    /// Check if a 1024-byte superblock contains the Ext magic (0xEF53)
    pub fn probe_superblock(buf: &[u8]) -> Option<ExtFsInfo> {
        if buf.len() < 1024 {
            return None;
        }

        // Magic at byte 56..58 (offset inside superblock)
        let magic = u16::from_le_bytes([buf[56], buf[57]]);
        if magic != EXT_MAGIC {
            return None;
        }

        let total_inodes = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
        let total_blocks = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
        let free_blocks = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]);
        let free_inodes = u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]);
        let log_blk_sz = u32::from_le_bytes([buf[24], buf[25], buf[26], buf[27]]);
        let block_size = 1024u32.checked_shl(log_blk_sz)?;
        if !(1024..=65536).contains(&block_size)
            || total_blocks == 0
            || total_inodes == 0
            || free_blocks > total_blocks
            || free_inodes > total_inodes
        {
            return None;
        }

        let blocks_per_grp = u32::from_le_bytes([buf[32], buf[33], buf[34], buf[35]]);
        let inodes_per_grp = u32::from_le_bytes([buf[40], buf[41], buf[42], buf[43]]);
        if blocks_per_grp == 0 || inodes_per_grp == 0 {
            return None;
        }
        let rev_level = u32::from_le_bytes([buf[76], buf[77], buf[78], buf[79]]);

        let inode_size = if rev_level >= 1 && buf.len() >= 90 {
            u16::from_le_bytes([buf[88], buf[89]])
        } else {
            128
        };

        if inode_size < 128 || !inode_size.is_power_of_two() || inode_size as u32 > block_size {
            return None;
        }

        // Ext2 vs Ext3 vs Ext4 features
        let compat = if rev_level >= 1 && buf.len() >= 96 {
            u32::from_le_bytes([buf[92], buf[93], buf[94], buf[95]])
        } else {
            0
        };
        let incompat = if rev_level >= 1 && buf.len() >= 100 {
            u32::from_le_bytes([buf[96], buf[97], buf[98], buf[99]])
        } else {
            0
        };
        let ro_compat = if rev_level >= 1 && buf.len() >= 104 {
            u32::from_le_bytes([buf[100], buf[101], buf[102], buf[103]])
        } else {
            0
        };

        // EXT4: has extents (incompat & 0x0040) or 64bit (incompat & 0x0080)
        // EXT3: has has_journal (compat & 0x0004)
        // EXT2: baseline
        let ext_type =
            if (incompat & 0x0040) != 0 || (incompat & 0x0080) != 0 || (ro_compat & 0x0008) != 0 {
                ExtType::Ext4
            } else if (compat & 0x0004) != 0 {
                ExtType::Ext3
            } else {
                ExtType::Ext2
            };

        let mut vol_name = [0u8; 16];
        if buf.len() >= 136 {
            vol_name.copy_from_slice(&buf[120..136]);
        }

        Some(ExtFsInfo {
            ext_type,
            block_size,
            total_blocks,
            free_blocks,
            total_inodes,
            free_inodes,
            blocks_per_group: blocks_per_grp,
            inodes_per_group: inodes_per_grp,
            inode_size,
            volume_name: vol_name,
        })
    }

    /// Probe a block device for an Ext filesystem (reads LBA offset + 2 sectors for superblock at 1024)
    pub fn probe(&mut self, dev: &mut dyn BlockDevice, start_lba: u64) -> Option<ExtType> {
        let mut buf = [0u8; 1024];
        // Superblock begins at byte 1024 (LBA start + 2)
        let superblock_lba = start_lba.checked_add(2)?;
        if dev.block_size() != 512
            || superblock_lba.checked_add(2)? > dev.total_blocks()
            || dev.read_blocks(superblock_lba, 2, &mut buf) != 0
        {
            return None;
        }
        let info = Self::probe_superblock(&buf)?;
        let t = info.ext_type;
        self.info = Some(info);
        self.start_lba = start_lba;
        Some(t)
    }
}


/// Parsed ext2 directory entry returned by `ExtDriver::list_root`.
#[derive(Clone, Debug)]
pub struct ExtEntry {
    pub name: alloc::string::String,
    pub inode: u32,
    pub file_type: u8,
}

impl ExtDriver {
    fn read_ext_block(&self, dev: &mut dyn BlockDevice, block_size: u32, block_no: u32, out: &mut [u8]) -> bool {
        let spb = (block_size / 512) as u32;
        let lba = self.start_lba + (block_no as u64) * (spb as u64);
        dev.read_blocks(lba, spb, out) == crate::drivers::block_dev::BLOCK_DEV_OK
    }

    fn write_ext_block(&self, dev: &mut dyn BlockDevice, block_size: u32, block_no: u32, data: &[u8]) -> bool {
        let spb = (block_size / 512) as u32;
        let lba = self.start_lba + (block_no as u64) * (spb as u64);
        dev.write_blocks(lba, spb, data) == crate::drivers::block_dev::BLOCK_DEV_OK
    }

    pub fn read_inode(&self, dev: &mut dyn BlockDevice, ino: u32) -> Option<ExtInode> {
        let info = self.info.as_ref()?;
        if ino == 0 || info.inodes_per_group == 0 {
            return None;
        }
        let bs = info.block_size;
        let bgdt_block = if bs == 1024 { 2 } else { 1 };
        let group = (ino - 1) / info.inodes_per_group;
        let index = (ino - 1) % info.inodes_per_group;

        let mut blk = alloc::vec![0u8; bs as usize];
        if !self.read_ext_block(dev, bs, bgdt_block, &mut blk) {
            return None;
        }
        let gd_off = (group as usize) * core::mem::size_of::<ExtBlockGroupDesc>();
        if gd_off + core::mem::size_of::<ExtBlockGroupDesc>() > blk.len() {
            return None;
        }
        let gd: ExtBlockGroupDesc = unsafe {
            core::ptr::read_unaligned(blk.as_ptr().add(gd_off) as *const ExtBlockGroupDesc)
        };
        let inode_sz = info.inode_size.max(128) as usize;
        let byte_off = (index as usize) * inode_sz;
        let tbl_blk = gd.bg_inode_table + (byte_off / (bs as usize)) as u32;
        let in_blk_off = byte_off % (bs as usize);
        if !self.read_ext_block(dev, bs, tbl_blk, &mut blk) {
            return None;
        }
        if in_blk_off + core::mem::size_of::<ExtInode>() > blk.len() {
            return None;
        }
        let inode: ExtInode = unsafe {
            core::ptr::read_unaligned(blk.as_ptr().add(in_blk_off) as *const ExtInode)
        };
        Some(inode)
    }

    /// List entries in the ext2 root directory (inode 2).
    pub fn list_root(&self, dev: &mut dyn BlockDevice) -> alloc::vec::Vec<ExtEntry> {
        let mut out = alloc::vec::Vec::new();
        let Some(info) = self.info.as_ref() else {
            return out;
        };
        let Some(root) = self.read_inode(dev, 2) else {
            return out;
        };
        let bs = info.block_size as usize;
        let mut blk = alloc::vec![0u8; bs];
        for i in 0..12 {
            let bno = root.i_block[i];
            if bno == 0 {
                break;
            }
            if !self.read_ext_block(dev, info.block_size, bno, &mut blk) {
                break;
            }
            let mut off = 0usize;
            while off + 8 <= bs {
                let inode = u32::from_le_bytes([blk[off], blk[off + 1], blk[off + 2], blk[off + 3]]);
                let rec_len = u16::from_le_bytes([blk[off + 4], blk[off + 5]]) as usize;
                let name_len = blk[off + 6] as usize;
                let file_type = blk[off + 7];
                if rec_len < 8 || off + rec_len > bs {
                    break;
                }
                if inode != 0 && name_len > 0 && off + 8 + name_len <= bs {
                    if let Ok(s) = core::str::from_utf8(&blk[off + 8..off + 8 + name_len]) {
                        out.push(ExtEntry {
                            name: alloc::string::String::from(s),
                            inode,
                            file_type,
                        });
                    }
                }
                off += rec_len;
            }
        }
        out
    }

    /// Read a regular file from the ext2 root directory by name (up to 12 direct blocks).
    pub fn read_file(&self, dev: &mut dyn BlockDevice, name: &str) -> Result<alloc::vec::Vec<u8>, &'static str> {
        let info = self.info.as_ref().ok_or("ext2 not probed")?;
        let entry = self
            .list_root(dev)
            .into_iter()
            .find(|e| e.name == name)
            .ok_or("file not found")?;
        let inode = self.read_inode(dev, entry.inode).ok_or("inode read failed")?;
        let size = inode.i_size as usize;
        let bs = info.block_size as usize;
        let mut out = alloc::vec::Vec::with_capacity(size);
        let mut blk = alloc::vec![0u8; bs];
        let mut rem = size;
        for i in 0..12 {
            if rem == 0 {
                break;
            }
            let bno = inode.i_block[i];
            if bno == 0 {
                break;
            }
            if !self.read_ext_block(dev, info.block_size, bno, &mut blk) {
                return Err("ext2 block read failed");
            }
            let take = rem.min(bs);
            out.extend_from_slice(&blk[..take]);
            rem -= take;
        }
        Ok(out)
    }

    /// Overwrite an existing file's direct blocks in place on ext2.
    pub fn write_file(&self, dev: &mut dyn BlockDevice, name: &str, data: &[u8]) -> Result<usize, &'static str> {
        let info = self.info.as_ref().ok_or("ext2 not probed")?;
        let entry = self
            .list_root(dev)
            .into_iter()
            .find(|e| e.name == name)
            .ok_or("file not found")?;
        let inode = self.read_inode(dev, entry.inode).ok_or("inode read failed")?;
        let bs = info.block_size as usize;
        let mut blk = alloc::vec![0u8; bs];
        let mut written = 0usize;
        for i in 0..12 {
            if written >= data.len() {
                break;
            }
            let bno = inode.i_block[i];
            if bno == 0 {
                break;
            }
            blk.fill(0);
            let take = (data.len() - written).min(bs);
            blk[..take].copy_from_slice(&data[written..written + take]);
            if !self.write_ext_block(dev, info.block_size, bno, &blk) {
                return Err("ext2 block write failed");
            }
            written += take;
        }
        let _ = dev.flush();
        Ok(written)
    }
}
