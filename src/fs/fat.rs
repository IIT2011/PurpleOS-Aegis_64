//! Pure Rust Bare-Metal FAT12 / FAT16 / FAT32 Filesystem Driver
//!
//! Provides structural parsing, BPB validation, cluster chain traversal,
//! and directory record inspection for removable storage devices (USB, SD, ESP).

use crate::drivers::block_dev::BlockDevice;

pub const FAT_ATTR_READ_ONLY: u8 = 0x01;
pub const FAT_ATTR_HIDDEN: u8 = 0x02;
pub const FAT_ATTR_SYSTEM: u8 = 0x04;
pub const FAT_ATTR_VOLUME_ID: u8 = 0x08;
pub const FAT_ATTR_DIRECTORY: u8 = 0x10;
pub const FAT_ATTR_ARCHIVE: u8 = 0x20;
pub const FAT_ATTR_LFN: u8 = 0x0F;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FatType {
    Fat12,
    Fat16,
    Fat32,
}

impl FatType {
    pub fn as_str(&self) -> &'static str {
        match self {
            FatType::Fat12 => "FAT12",
            FatType::Fat16 => "FAT16",
            FatType::Fat32 => "FAT32",
        }
    }
}

#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct BiosParameterBlock {
    pub jmp_boot: [u8; 3],
    pub oem_name: [u8; 8],
    pub bytes_per_sector: u16,
    pub sectors_per_cluster: u8,
    pub reserved_sectors: u16,
    pub num_fats: u8,
    pub root_entry_count: u16,
    pub total_sectors_16: u16,
    pub media_type: u8,
    pub fat_size_16: u16,
    pub sectors_per_track: u16,
    pub num_heads: u16,
    pub hidden_sectors: u32,
    pub total_sectors_32: u32,
}

#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct Fat32Header {
    pub fat_size_32: u32,
    pub ext_flags: u16,
    pub fs_version: u16,
    pub root_cluster: u32,
    pub fs_info: u16,
    pub backup_boot_sector: u16,
    pub reserved: [u8; 12],
    pub drive_num: u8,
    pub nt_flags: u8,
    pub signature: u8,
    pub volume_id: u32,
    pub volume_label: [u8; 11],
    pub fs_type_str: [u8; 8],
}

#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct FatDirEntry {
    pub name: [u8; 11],
    pub attributes: u8,
    pub nt_reserved: u8,
    pub creation_time_tenth: u8,
    pub creation_time: u16,
    pub creation_date: u16,
    pub last_access_date: u16,
    pub first_cluster_hi: u16,
    pub write_time: u16,
    pub write_date: u16,
    pub first_cluster_lo: u16,
    pub file_size: u32,
}

#[derive(Copy, Clone)]
pub struct FatFsInfo {
    pub fat_type: FatType,
    pub bytes_per_sector: u16,
    pub sectors_per_cluster: u8,
    pub cluster_size_bytes: u32,
    pub reserved_sectors: u16,
    pub num_fats: u8,
    pub fat_size: u32,
    pub root_cluster: u32,
    pub root_dir_sectors: u32,
    pub first_data_sector: u32,
    pub total_clusters: u32,
}

pub struct FatDriver {
    pub info: Option<FatFsInfo>,
    pub start_lba: u64,
}

impl FatDriver {
    pub const fn new() -> Self {
        Self {
            info: None,
            start_lba: 0,
        }
    }

    /// Check if a 512-byte block contains a valid FAT BPB boot sector
    pub fn probe_sector(buf: &[u8]) -> Option<FatType> {
        if buf.len() < 512 {
            return None;
        }
        // Boot signature 0x55, 0xAA at 510..512
        if buf[510] != 0x55 || buf[511] != 0xAA {
            return None;
        }

        let bytes_per_sec = u16::from_le_bytes([buf[11], buf[12]]);
        // The block-device API uses 512-byte logical sectors; reject BPBs
        // whose sector geometry cannot be addressed by this probe/driver.
        if bytes_per_sec != 512 {
            return None;
        }

        let sec_per_clus = buf[13];
        if sec_per_clus == 0 || (sec_per_clus & (sec_per_clus - 1)) != 0 {
            return None;
        }

        let res_sec = u16::from_le_bytes([buf[14], buf[15]]);
        let num_fats = buf[16];
        if num_fats == 0 || res_sec == 0 {
            return None;
        }

        let root_ent_cnt = u16::from_le_bytes([buf[17], buf[18]]);
        let tot_sec_16 = u16::from_le_bytes([buf[19], buf[20]]);
        let fat_sz_16 = u16::from_le_bytes([buf[22], buf[23]]);
        let tot_sec_32 = u32::from_le_bytes([buf[32], buf[33], buf[34], buf[35]]);

        let total_sectors = if tot_sec_16 != 0 {
            tot_sec_16 as u32
        } else {
            tot_sec_32
        };
        if total_sectors == 0 {
            return None;
        }

        let root_dir_sectors =
            ((root_ent_cnt as u32 * 32) + (bytes_per_sec as u32 - 1)) / (bytes_per_sec as u32);
        let fat_sz = if fat_sz_16 != 0 {
            fat_sz_16 as u32
        } else {
            u32::from_le_bytes([buf[36], buf[37], buf[38], buf[39]])
        };

        if fat_sz == 0 {
            return None;
        }
        let overhead = (res_sec as u32)
            .checked_add((num_fats as u32).checked_mul(fat_sz)?)?
            .checked_add(root_dir_sectors)?;
        if total_sectors <= overhead {
            return None;
        }
        let data_sec = total_sectors - overhead;
        let cluster_count = data_sec / (sec_per_clus as u32);

        if cluster_count < 4085 {
            Some(FatType::Fat12)
        } else if cluster_count < 65525 {
            Some(FatType::Fat16)
        } else {
            Some(FatType::Fat32)
        }
    }

    /// Probe a block device for a FAT filesystem at start_lba
    pub fn probe(&mut self, dev: &mut dyn BlockDevice, start_lba: u64) -> Option<FatType> {
        let mut buf = [0u8; 512];
        if dev.block_size() != 512
            || start_lba >= dev.total_blocks()
            || dev.read_blocks(start_lba, 1, &mut buf) != 0
        {
            return None;
        }
        let fat_t = Self::probe_sector(&buf)?;
        self.start_lba = start_lba;
        Some(fat_t)
    }
}


/// Parsed FAT32 directory entry returned by `FatDriver::list_root`.
#[derive(Clone, Debug)]
pub struct FatEntry {
    pub name: alloc::string::String,
    pub first_cluster: u32,
    pub size: u32,
    pub is_dir: bool,
}

fn format_83_name(raw: &[u8; 11]) -> alloc::string::String {
    let base = core::str::from_utf8(&raw[0..8]).unwrap_or("").trim_end();
    let ext = core::str::from_utf8(&raw[8..11]).unwrap_or("").trim_end();
    let mut s = alloc::string::String::new();
    s.push_str(base);
    if !ext.is_empty() {
        s.push('.');
        s.push_str(ext);
    }
    s
}

fn encode_83_name(name: &str) -> [u8; 11] {
    let mut out = [b' '; 11];
    let mut parts = name.splitn(2, '.');
    let base = parts.next().unwrap_or("");
    let ext = parts.next().unwrap_or("");
    for (i, b) in base.bytes().take(8).enumerate() {
        out[i] = b.to_ascii_uppercase();
    }
    for (i, b) in ext.bytes().take(3).enumerate() {
        out[8 + i] = b.to_ascii_uppercase();
    }
    out
}

impl FatDriver {
    fn fat32_geometry(&self, dev: &mut dyn BlockDevice) -> Option<(u32, u32, u64, u64, u32)> {
        let mut bpb = [0u8; 512];
        if dev.read_blocks(self.start_lba, 1, &mut bpb) != crate::drivers::block_dev::BLOCK_DEV_OK {
            return None;
        }
        let bps = u16::from_le_bytes([bpb[11], bpb[12]]) as u32;
        let spc = bpb[13] as u32;
        let rsvd = u16::from_le_bytes([bpb[14], bpb[15]]) as u64;
        let num_fats = bpb[16] as u64;
        let fat_sz32 = u32::from_le_bytes([bpb[36], bpb[37], bpb[38], bpb[39]]) as u64;
        let root_clus = u32::from_le_bytes([bpb[44], bpb[45], bpb[46], bpb[47]]);
        if bps != 512 || spc == 0 || fat_sz32 == 0 || root_clus < 2 {
            return None;
        }
        let fat_lba = self.start_lba + rsvd;
        let data_lba = fat_lba + num_fats * fat_sz32;
        Some((spc, fat_sz32 as u32, fat_lba, data_lba, root_clus))
    }

    fn read_fat32_next(&self, dev: &mut dyn BlockDevice, fat_lba: u64, clus: u32) -> Option<u32> {
        let off = (clus as u64) * 4;
        let sec = fat_lba + off / 512;
        let idx = (off % 512) as usize;
        let mut buf = [0u8; 512];
        if dev.read_blocks(sec, 1, &mut buf) != crate::drivers::block_dev::BLOCK_DEV_OK {
            return None;
        }
        let val = u32::from_le_bytes([buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]]) & 0x0FFF_FFFF;
        Some(val)
    }

    fn write_fat32_entry(&self, dev: &mut dyn BlockDevice, fat_lba: u64, clus: u32, val: u32) -> bool {
        let off = (clus as u64) * 4;
        let sec = fat_lba + off / 512;
        let idx = (off % 512) as usize;
        let mut buf = [0u8; 512];
        if dev.read_blocks(sec, 1, &mut buf) != crate::drivers::block_dev::BLOCK_DEV_OK {
            return false;
        }
        let bytes = (val & 0x0FFF_FFFF).to_le_bytes();
        buf[idx..idx + 4].copy_from_slice(&bytes);
        dev.write_blocks(sec, 1, &buf) == crate::drivers::block_dev::BLOCK_DEV_OK
    }

    /// List files and directories in the FAT32 root directory.
    pub fn list_root(&self, dev: &mut dyn BlockDevice) -> alloc::vec::Vec<FatEntry> {
        let mut out = alloc::vec::Vec::new();
        let Some((spc, _fat_sz, fat_lba, data_lba, mut clus)) = self.fat32_geometry(dev) else {
            return out;
        };
        let mut sec_buf = [0u8; 512];
        for _ in 0..64 {
            if clus < 2 || clus >= 0x0FFF_FFF8 {
                break;
            }
            let base_lba = data_lba + ((clus - 2) as u64) * (spc as u64);
            for s in 0..spc {
                if dev.read_blocks(base_lba + s as u64, 1, &mut sec_buf) != crate::drivers::block_dev::BLOCK_DEV_OK {
                    return out;
                }
                for ent in sec_buf.chunks_exact(32) {
                    if ent[0] == 0x00 {
                        return out;
                    }
                    if ent[0] == 0xE5 || (ent[11] & 0x0F) == 0x0F || (ent[11] & 0x08) != 0 {
                        continue;
                    }
                    let mut raw = [0u8; 11];
                    raw.copy_from_slice(&ent[0..11]);
                    let hi = u16::from_le_bytes([ent[20], ent[21]]) as u32;
                    let lo = u16::from_le_bytes([ent[26], ent[27]]) as u32;
                    let size = u32::from_le_bytes([ent[28], ent[29], ent[30], ent[31]]);
                    out.push(FatEntry {
                        name: format_83_name(&raw),
                        first_cluster: (hi << 16) | lo,
                        size,
                        is_dir: (ent[11] & 0x10) != 0,
                    });
                }
            }
            match self.read_fat32_next(dev, fat_lba, clus) {
                Some(next) => clus = next,
                None => break,
            }
        }
        out
    }

    /// Read a file from the FAT32 root directory by name (case-insensitive 8.3).
    pub fn read_file(&self, dev: &mut dyn BlockDevice, name: &str) -> Result<alloc::vec::Vec<u8>, &'static str> {
        let (spc, _fat_sz, fat_lba, data_lba, _root) = self.fat32_geometry(dev).ok_or("not a FAT32 volume")?;
        let target = encode_83_name(name);
        let entry = self
            .list_root(dev)
            .into_iter()
            .find(|e| !e.is_dir && encode_83_name(&e.name) == target)
            .ok_or("file not found")?;

        let mut out = alloc::vec::Vec::with_capacity(entry.size as usize);
        let mut remaining = entry.size as usize;
        let mut clus = entry.first_cluster;
        let mut sec_buf = [0u8; 512];
        while remaining > 0 && clus >= 2 && clus < 0x0FFF_FFF8 {
            let base_lba = data_lba + ((clus - 2) as u64) * (spc as u64);
            for s in 0..spc {
                if remaining == 0 {
                    break;
                }
                if dev.read_blocks(base_lba + s as u64, 1, &mut sec_buf) != crate::drivers::block_dev::BLOCK_DEV_OK {
                    return Err("block read failed");
                }
                let take = remaining.min(512);
                out.extend_from_slice(&sec_buf[..take]);
                remaining -= take;
            }
            clus = self.read_fat32_next(dev, fat_lba, clus).unwrap_or(0x0FFF_FFFF);
        }
        Ok(out)
    }

    /// Create or overwrite a file in the FAT32 root directory.
    pub fn write_file(&self, dev: &mut dyn BlockDevice, name: &str, data: &[u8]) -> Result<usize, &'static str> {
        let (spc, fat_sz, fat_lba, data_lba, root_clus) = self.fat32_geometry(dev).ok_or("not a FAT32 volume")?;
        let clus_bytes = (spc as usize) * 512;
        let needed_clusters = if data.is_empty() { 1 } else { (data.len() + clus_bytes - 1) / clus_bytes };

        // Allocate free clusters from FAT32 table
        let mut chain = alloc::vec::Vec::with_capacity(needed_clusters);
        let max_clus = (fat_sz * 128).min(65536);
        for c in 3..max_clus {
            if let Some(0) = self.read_fat32_next(dev, fat_lba, c) {
                chain.push(c);
                if chain.len() == needed_clusters {
                    break;
                }
            }
        }
        if chain.len() < needed_clusters {
            return Err("FAT32 volume full");
        }
        for i in 0..chain.len() {
            let next = if i + 1 < chain.len() { chain[i + 1] } else { 0x0FFF_FFFF };
            if !self.write_fat32_entry(dev, fat_lba, chain[i], next) {
                return Err("FAT32 table write failed");
            }
        }

        // Write file data across allocated clusters
        let mut offset = 0usize;
        let mut sec_buf = [0u8; 512];
        for &clus in &chain {
            let base_lba = data_lba + ((clus - 2) as u64) * (spc as u64);
            for s in 0..spc {
                sec_buf.fill(0);
                if offset < data.len() {
                    let take = (data.len() - offset).min(512);
                    sec_buf[..take].copy_from_slice(&data[offset..offset + take]);
                    offset += take;
                }
                if dev.write_blocks(base_lba + s as u64, 1, &sec_buf) != crate::drivers::block_dev::BLOCK_DEV_OK {
                    return Err("FAT32 data write failed");
                }
            }
        }

        // Update existing or insert new 8.3 directory entry in root cluster
        let raw_name = encode_83_name(name);
        let root_lba = data_lba + ((root_clus - 2) as u64) * (spc as u64);
        for s in 0..spc {
            if dev.read_blocks(root_lba + s as u64, 1, &mut sec_buf) != crate::drivers::block_dev::BLOCK_DEV_OK {
                return Err("FAT32 root read failed");
            }
            for slot in 0..16 {
                let off = slot * 32;
                let existing = &sec_buf[off..off + 11];
                let free = sec_buf[off] == 0x00 || sec_buf[off] == 0xE5;
                if free || existing == raw_name {
                    sec_buf[off..off + 32].fill(0);
                    sec_buf[off..off + 11].copy_from_slice(&raw_name);
                    sec_buf[off + 11] = 0x20; // ARCHIVE
                    let first = chain[0];
                    sec_buf[off + 20..off + 22].copy_from_slice(&((first >> 16) as u16).to_le_bytes());
                    sec_buf[off + 26..off + 28].copy_from_slice(&((first & 0xFFFF) as u16).to_le_bytes());
                    sec_buf[off + 28..off + 32].copy_from_slice(&(data.len() as u32).to_le_bytes());
                    if dev.write_blocks(root_lba + s as u64, 1, &sec_buf) != crate::drivers::block_dev::BLOCK_DEV_OK {
                        return Err("FAT32 root write failed");
                    }
                    let _ = dev.flush();
                    return Ok(data.len());
                }
            }
        }
        Err("FAT32 root directory full")
    }
}
