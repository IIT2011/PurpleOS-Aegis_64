use crate::drivers::block_dev::BlockDevice;

/// Canonical filesystem name.
pub const AEGISFS_NAME: &str = "AegisFS";
/// Codename of the current on-disk format generation.
pub const AEGISFS_CODENAME: &str = "AegisFS64V4";

// On-disk format magic: first 8 bytes of the 16-byte signature
// (`AEGISFS\0` + `PFS<version>` + NUL padding).
pub const AFS2_MAGIC: [u8; 8] = *b"AEGISFS\0";
pub const AFS2_BLOCK_SIZE: usize = 4096;
pub const AFS2_ROOT_INODE: u32 = 1;
pub const AFS2_SECTOR_SIZE: usize = 512;
pub const AFS2_SECTORS_PER_BLOCK: u64 = (AFS2_BLOCK_SIZE / AFS2_SECTOR_SIZE) as u64;
pub const AFS2_MAX_INODES: u32 = 256;
pub const AFS2_ROOT_DIR_BLOCK: u32 = 10;
pub const AFS2_FIRST_DATA_BLOCK: u32 = 11;
pub const AFS2_DIRECT_BLOCKS: usize = 12;
pub const AFS2_INDIRECT_POINTERS: usize = AFS2_BLOCK_SIZE / core::mem::size_of::<u32>();
const AFS2_SINGLE_END: usize = AFS2_DIRECT_BLOCKS + AFS2_INDIRECT_POINTERS;
const AFS2_MAX_FILE_BLOCKS: usize = AFS2_SINGLE_END + AFS2_INDIRECT_POINTERS * AFS2_INDIRECT_POINTERS;
pub const AFS2_SUPERBLOCK_CRC_OFFSET: usize = 0x80;
const AFS2_JOURNAL_MAGIC: [u8; 8] = *b"PFS2JRNL";
const AFS2_JRNL_IDLE: u32 = 0;
const AFS2_JRNL_ACTIVE: u32 = 1;
const AFS2_JRNL_COMMITTED: u32 = 2;
const AFS2_JRNL_MAX_ENTRIES: usize = 7;

/// AegisFS v3 superblock extension at SB offset 0x90 (64 bytes, own CRC
/// over the first 52 bytes). Layout: magic "PFSX" u32, features u32
/// (bit0 snapshots, bit1 compression), generation u64, active_meta u32
/// (0=standard locations, 1=alternate), snap_table_block u32
/// (0xFFFF_FFFF = none), alt_bitmap u32, alt_inode_start u32, alt_root u32,
/// snap_count u32, reserved[3] u32, ext_crc u32 at +52.
pub const AFS3_EXT_OFFSET: usize = 0x90;
pub const AFS3_EXT_MAGIC: u32 = 0x5853_4650; // "PFSX"
pub const AFS3_FEATURE_SNAPSHOTS: u32 = 1;
pub const AFS3_FEATURE_COMPRESSION: u32 = 2;
pub const AFS3_NO_SNAPSHOT_TABLE: u64 = 0xFFFF_FFFF;
pub const AFS3_MAX_SNAPSHOTS: usize = 16;
pub const PFS4_MAX_SNAPSHOTS: usize = 32;
pub const PFS4_INODE_REFLINK_OFFSET: usize = 0x65;
/// Dynamic v4 inode table ceiling: 2048 blocks = 65,536 inodes (grows on demand from 8 blocks).
pub const PFS4_MAX_INODE_BLOCKS: u64 = 2048;
/// Optional directory-block chaining footer at bytes 4080..4096 of a 4 KiB dir block.
pub const PFS4_DIR_CHAIN_MAGIC: [u8; 8] = *b"PFS4DIRC";
pub const PFS4_DIR_USABLE_BYTES: usize = 4080;
pub const PFS4_MAX_FILENAME_LEN: usize = 240;

/// AegisFS v4 superblock extension at SB offset 0xC8 (128 bytes, own CRC
/// over the first 120 bytes). Layout (all little-endian): magic "PFS4"
/// u32, features u32 (bit0 snapshots, bit1 compression, bit2 tree
/// mapping, bit3 segmented bitmap), total_blocks u64, free_blocks u64,
/// journal_start u64, journal_blocks u64, bitmap_dir_root u64,
/// inode_start u64, inode_block_count u64, root_block u64,
/// snap_table_block u64 (u64::MAX = none), snap_count u64,
/// generation u64, max_file_blocks u64, reserved[2] u64, ext_crc u32
/// at +120, reserved u32 at +124.
pub const PFS4_EXT_OFFSET: usize = 0xC8;
pub const PFS4_EXT_MAGIC: u32 = 0x3453_4650; // "PFS4"
pub const PFS4_FEATURE_SNAPSHOTS: u32 = 1;
pub const PFS4_FEATURE_COMPRESSION: u32 = 2;
pub const PFS4_FEATURE_TREE: u32 = 4;
pub const PFS4_FEATURE_SEGMAP: u32 = 8;
pub const PFS4_NO_SNAPSHOT_TABLE: u64 = u64::MAX;
/// Hard format limits: 64 TiB volume / 8 TiB file at 4 KiB blocks.
pub const PFS4_MAX_VOLUME_BLOCKS: u64 = 1u64 << 34;
pub const PFS4_MAX_FILE_BLOCKS: u64 = 1u64 << 31;
pub const PFS4_JRNL_MAX_ENTRIES: usize = 63;
/// Segmented bitmap geometry: one segment block covers 32768 blocks,
/// one directory block holds 512 u64 pointers (segment or L2 blocks).
pub const PFS4_SEG_BLOCKS: u64 = AFS2_BLOCK_SIZE as u64 * 8;
pub const PFS4_PTRS_PER_BLOCK: usize = AFS2_BLOCK_SIZE / 8;

#[derive(Clone, Copy)]
pub struct SnapshotDesc {
    pub id: u64,
    pub generation: u64,
    /// Legacy (v2/v3): frozen bitmap block. V4: frozen bitmap directory
    /// root block.
    pub bitmap_blk: u64,
    pub inode_start: u64,
    pub root_blk: u64,
    pub name: [u8; 24],
    pub name_len: u8,
}

pub struct AegisFsV4<'a> {
    pub dev: &'a mut dyn BlockDevice,
    pub start_lba: u64,
    pub partition_sector_count: u64,
    pub volume_label: [u8; 32],
    pub total_blocks: u64,
    journal_start: u64,
    journal_blocks: u64,
    journal_seq: u64,
    pub free_blocks: u64,
    pub read_only: bool,
    // Metadata locations (v2 defaults: 1 / 2 / 10). On v4, bitmap_block
    // mirrors bitmap_dir_root for diagnostics; v4 code paths use
    // bitmap_dir_root (segmented directory) instead of a single block.
    pub bitmap_block: u64,
    pub bitmap_dir_root: u64,
    pub inode_block_count: u64,
    pub inode_start: u64,
    pub root_block: u64,
    pub version: u32,
    pub features: u32,
    pub generation: u64,
    pub snap_table_block: u64,
    pub(crate) snap_descs: alloc::vec::Vec<SnapshotDesc>,
    pub(crate) snap_bitmaps: alloc::vec::Vec<[u8; AFS2_BLOCK_SIZE]>,
    /// Optional 3-level 512-way Sparse CoW Inode Tree root block (0 = contiguous table).
    /// When non-zero, the volume addresses up to 4,294,967,296 (u32::MAX) sparse inodes
    /// with O(1) snapshot root cloning.
    pub inode_tree_root: u64,
    /// On-disk chained security metadata root block (ACLs, xattrs, symlinks, modes; 0 = none).
    /// Persisted in v4 superblock extension `reserved[1]` (`PFS4_EXT_OFFSET + 112`).
    pub sec_meta_block: u64,
    /// On-disk chained per-block data checksum root block (`AF4CSUM1`; 0 = none).
    /// Persisted at superblock offset `PFS4_SB_CSUM_OFFSET` (`0x148`).
    pub data_csum_block: u64,
}

/// Hard-enforced maximum disk fill percentage baked into AegisFS (92% used, 8% safety headroom reserved).
pub const AFS_MAX_FILL_PERCENT: u8 = 92;

/// Cooldown tracker (PIT ticks) so repeated writes past 92% don't flood the desktop popup queue.
static LAST_FILL_WARN_TICK: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Read-only integrity report from `AegisFsV4::check_integrity`.
/// `first_error` is a static diagnostic string (empty iff ok).
#[derive(Clone, Copy)]
pub struct FsckReport {
    pub ok: bool,
    pub errors: usize,
    pub checked_inodes: usize,
    pub allocated_blocks: usize,
    pub referenced_blocks: usize,
    pub orphan_blocks: usize,
    pub first_error: &'static str,
}

/// V4 segmented-bitmap transaction: tracks dirty segment/directory
/// blocks (COW-copied when a snapshot shares them) until the caller's
/// journal commit publishes them atomically. `free_delta` tracks the
/// net free-block change against the superblock baseline.
struct BitmapTxn {
    dir_root: u64,
    base_free: u64,
    free_delta: i64,
    dirty: alloc::vec::Vec<(u64, crate::mm::pmm::PageBuffer)>,
    reserved: alloc::vec::Vec<u64>,
    l1_buf: Option<crate::mm::pmm::PageBuffer>,
    l1_dirty: bool,
    l2_idx: u64,
    l2_blk: u64,
    l2_buf: Option<crate::mm::pmm::PageBuffer>,
    l2_dirty: bool,
    l3_idx: u64,
    l3_blk: u64,
    l3_buf: Option<crate::mm::pmm::PageBuffer>,
    l3_dirty: bool,
    seg_idx: u64,
    seg_blk: u64,
    seg_buf: Option<crate::mm::pmm::PageBuffer>,
    seg_dirty: bool,
    // (seg_idx, segment block, cow_checked_for_write)
    resolved: alloc::vec::Vec<(u64, u64, bool)>,
}

/// Strictly validated block layout of one inode (see `inode_layout`).
struct InodeLayout {
    mode: u16,
    size: usize,
    compressed: bool,
    stored_len: usize,
    phys_blocks: alloc::vec::Vec<u64>,
    table_blocks: alloc::vec::Vec<u64>,
}

/// Append one block to a physical interval list, coalescing with the
/// previous interval when physically contiguous (traversal order).
fn push_interval(v: &mut alloc::vec::Vec<(u64, u64)>, start: u64) {
    if let Some(last) = v.last_mut() {
        if last.0 + last.1 == start {
            last.1 += 1;
            return;
        }
    }
    v.push((start, 1));
}

/// Sort intervals by start and merge overlapping/adjacent ones.
fn sort_merge_intervals(mut v: alloc::vec::Vec<(u64, u64)>) -> alloc::vec::Vec<(u64, u64)> {
    v.sort_by_key(|&(s, _)| s);
    let mut out: alloc::vec::Vec<(u64, u64)> = alloc::vec::Vec::new();
    for (s, l) in v {
        if l == 0 {
            continue;
        }
        if let Some(last) = out.last_mut() {
            if s <= last.0 + last.1 {
                let end = (s + l).max(last.0 + last.1);
                last.1 = end - last.0;
                continue;
            }
        }
        out.push((s, l));
    }
    out
}

/// First overlapping start among intervals+singles, if any (exact dup check).
fn first_overlap(intervals: &[(u64, u64)], singles: &[u64]) -> Option<u64> {
    let mut all: alloc::vec::Vec<(u64, u64)> = intervals.to_vec();
    all.extend(singles.iter().map(|&b| (b, 1)));
    all.sort_by_key(|&(s, _)| s);
    let mut max_end: u64 = 0;
    for (s, l) in all {
        if l == 0 {
            continue;
        }
        if s < max_end {
            return Some(s);
        }
        max_end = max_end.max(s + l);
    }
    None
}

/// Validated layout of a v4 tree-mapped inode (flag 2 plain / 3 compressed).
struct TreeLayout {
    size: u64,
    #[allow(dead_code)]
    compressed: bool,
    #[allow(dead_code)]
    stored_len: u64,
    root: u64,
    /// Coalesced physical (start, len) intervals in traversal order.
    phys_intervals: alloc::vec::Vec<(u64, u64)>,
    ptr_blocks: alloc::vec::Vec<u64>,
}

/// Validated layout of a legacy-mapped inode on a v4 volume.
struct LegacyLayoutV4 {
    phys_intervals: alloc::vec::Vec<(u64, u64)>,
    ptr_blocks: alloc::vec::Vec<u64>,
}

#[derive(Clone, Copy)]
pub struct AegisFsMetadata {
    pub mode: u16,
    pub uid: u16,
    pub gid: u16,
    pub size: usize,
}

/// LZSS codec for per-file compression (v3): flag groups of 8 items
/// (bit=1 match), matches are (offset-1:12, len-3:4) packed in 2 bytes,
/// window 4096, max match 18. Bounds-checked throughout; decompress
/// requires exact stream consumption and never writes past `out`.
fn lz_compress(input: &[u8], out: &mut [u8]) -> Option<usize> {
    // Hash-chain search over 3-byte prefixes (bounded 32 chain steps);
    // positions are inserted as the encoder advances. Deterministic.
    // Chain tables live in PMM pages (not the kernel heap/stack) so an
    // allocation failure is a recoverable None, never an allocator abort.
    let mut head_page = crate::mm::pmm::PageBuffer::new(4096 * 4)?;
    head_page.fill(0xFF); // i32 -1 sentinel
    let head: &mut [i32] = unsafe {
        core::slice::from_raw_parts_mut(head_page.as_mut_ptr() as *mut i32, 4096)
    };
    let prev_bytes = input.len().checked_mul(4)?;
    let mut prev_page = crate::mm::pmm::PageBuffer::new(prev_bytes.max(4))?;
    prev_page.fill(0xFF);
    let prev: &mut [i32] = unsafe {
        core::slice::from_raw_parts_mut(prev_page.as_mut_ptr() as *mut i32, input.len())
    };
    let hash3 = |pos: usize| -> usize {
        if pos + 2 < input.len() {
            ((input[pos] as usize) * 257 + (input[pos + 1] as usize) * 17 + input[pos + 2] as usize) % 4096
        } else {
            0
        }
    };
    let mut ip = 0usize;
    let mut op = 0usize;
    while ip < input.len() {
        if op >= out.len() {
            return None;
        }
        let flag_pos = op;
        op += 1;
        out[flag_pos] = 0;
        for bit in 0..8 {
            if ip >= input.len() {
                break;
            }
            let max_len = (input.len() - ip).min(18);
            let mut best_len = 0usize;
            let mut best_off = 0usize;
            if ip + 2 < input.len() {
                let h = hash3(ip);
                let mut cand = head[h];
                let mut steps = 0;
                while cand >= 0 && steps < 32 {
                    steps += 1;
                    let cpos = cand as usize;
                    let off = ip - cpos;
                    if off == 0 || off > 4096 {
                        break;
                    }
                    let mut l = 0usize;
                    while l < max_len && input[cpos + l] == input[ip + l] {
                        l += 1;
                    }
                    if l > best_len {
                        best_len = l;
                        best_off = off;
                        if best_len >= 18 {
                            break;
                        }
                    }
                    cand = prev[cpos];
                }
                prev[ip] = head[h];
                head[h] = ip as i32;
            }
            if best_len >= 3 {
                if op + 1 >= out.len() {
                    return None;
                }
                out[flag_pos] |= 1 << bit;
                out[op] = (((best_off - 1) >> 4) & 0xFF) as u8;
                out[op + 1] = ((((best_off - 1) & 0xF) << 4) | (best_len - 3)) as u8;
                op += 2;
                ip += best_len;
            } else {
                if op >= out.len() {
                    return None;
                }
                out[op] = input[ip];
                op += 1;
                ip += 1;
            }
        }
    }
    Some(op)
}

fn lz_decompress(input: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut ip = 0usize;
    let mut op = 0usize;
    while op < out.len() {
        if ip >= input.len() {
            return None;
        }
        let flags = input[ip];
        ip += 1;
        for bit in 0..8 {
            if op >= out.len() {
                break;
            }
            if flags & (1 << bit) == 0 {
                if ip >= input.len() {
                    return None;
                }
                out[op] = input[ip];
                ip += 1;
                op += 1;
            } else {
                if ip + 1 >= input.len() {
                    return None;
                }
                let off = (((input[ip] as usize) << 4) | ((input[ip + 1] as usize) >> 4)) + 1;
                let len = (input[ip + 1] & 0xF) as usize + 3;
                ip += 2;
                if off > op {
                    return None;
                }
                for _ in 0..len {
                    if op >= out.len() {
                        return None;
                    }
                    out[op] = out[op - off];
                    op += 1;
                }
            }
        }
    }
    if ip != input.len() {
        return None;
    }
    Some(op)
}

pub const AFS_COMP_FLAG: u8 = 1;
pub const AFS_COMP_MAX_LOGICAL: usize = 1024 * 1024;
const AFS_COMP_MAGIC: &[u8; 4] = b"PZ01";
const AFS_COMP_HEADER: usize = 12;
/// Largest stream `store_compressed` can emit for a max-size logical file
/// (compressor output cap 2*len+128 plus header). The reader enforces the
/// same bound so writer and reader size policy cannot diverge.
pub const AFS_COMP_MAX_STREAM: usize = 2 * AFS_COMP_MAX_LOGICAL + 128 + AFS_COMP_HEADER;

fn crc32(bytes: &[u8]) -> u32 {
    crate::fs::aegisfs_csum::crc32_bytes(bytes)
}

impl<'a> AegisFsV4<'a> {
    pub fn mount(
        dev: &'a mut dyn BlockDevice,
        start_lba: u64,
        partition_sector_count: u64,
    ) -> Result<Self, &'static str> {
        // Invalidate block cache on unpartitioned/RAM/FDE volumes (start_lba == 0)
        // so back-to-back mounts of distinct devices never observe stale cached sectors.
        if start_lba == 0 {
            crate::fs::aegisfs_cache::invalidate_all();
        }
        if dev.block_size() as usize != AFS2_SECTOR_SIZE {
            return Err("AegisFS v4 requires 512-byte logical sectors");
        }
        let mut sb_buf = [0u8; AFS2_SECTOR_SIZE];
        if dev.read_blocks(start_lba, 1, &mut sb_buf) != 0 {
            return Err("Failed to read superblock");
        }

        if &sb_buf[0..8] != &AFS2_MAGIC {
            return Err("Invalid AegisFS signature");
        }

        let expected_crc = u32::from_le_bytes(
            sb_buf[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
                .try_into()
                .unwrap(),
        );
        if crc32(&sb_buf[..AFS2_SUPERBLOCK_CRC_OFFSET]) != expected_crc {
            return Err("AegisFS superblock CRC mismatch");
        }
        let version = u32::from_le_bytes(sb_buf[16..20].try_into().unwrap());
        let block_size = u32::from_le_bytes(sb_buf[20..24].try_into().unwrap());
        #[cfg(not(feature = "fs-selftest"))]
        if version != 4 || block_size as usize != AFS2_BLOCK_SIZE {
            return Err("Unsupported AegisFS version or block size (AegisFS v4 only)");
        }
        #[cfg(feature = "fs-selftest")]
        if !(version == 2 || version == 3 || version == 4) || block_size as usize != AFS2_BLOCK_SIZE {
            return Err("Unsupported AegisFS version or block size");
        }
        // Signature suffix byte must agree with the version field.
        // Signature layout is "AEGISFS\0PFS<digit>\0\0\0\0": the digit
        // sits at byte 11 (AegisFS is 7 chars + NUL, unlike the old
        // legacy 8-char name which put it at byte 12).
        let expect_suffix = match version {
            2 => b'2',
            3 => b'3',
            _ => b'4',
        };
        if sb_buf[11] != expect_suffix {
            return Err("AegisFS signature/version mismatch");
        }
        if version == 4 {
            return Self::mount_v4(dev, &sb_buf, start_lba, partition_sector_count);
        }
        let field = |offset| u32::from_le_bytes(sb_buf[offset..offset + 4].try_into().unwrap());
        let (mut total_blocks, mut free_blocks) = (field(24) as u64, field(28) as u64);
        let journal_start = field(60) as u64;
        let journal_blocks = field(64) as u64;
        let journal_end = journal_start
            .checked_add(journal_blocks)
            .ok_or("AegisFS journal range overflow")?;

        // Older image builders stored free blocks at 24 and free inodes at 28.
        // Their contiguous journal still records the formatted volume boundary.
        if total_blocks < journal_end
            && journal_blocks != 0
            && total_blocks < journal_start
            && free_blocks < AFS2_MAX_INODES as u64
            && field(32) == AFS2_MAX_INODES
            && field(36) == AFS2_MAX_INODES
        {
            (total_blocks, free_blocks) = (journal_end, total_blocks);
        }

        if total_blocks <= AFS2_ROOT_DIR_BLOCK as u64
            || free_blocks > total_blocks
            || total_blocks > (AFS2_BLOCK_SIZE * 8) as u64
            || (journal_blocks != 0
                && (journal_start < AFS2_FIRST_DATA_BLOCK as u64 || journal_end > total_blocks))
        {
            return Err("Invalid AegisFS block counts");
        }
        let journal_start = if journal_blocks == 0 {
            total_blocks
        } else {
            journal_start
        };
        let volume_sectors = total_blocks
            .checked_mul(AFS2_SECTORS_PER_BLOCK)
            .ok_or("AegisFS volume size overflow")?;
        let volume_end = start_lba
            .checked_add(volume_sectors)
            .ok_or("AegisFS volume range overflow")?;
        let partition_end = start_lba
            .checked_add(partition_sector_count)
            .ok_or("AegisFS partition range overflow")?;
        if partition_end > dev.total_blocks()
            || volume_end > partition_end
            || volume_sectors > partition_sector_count
        {
            return Err("AegisFS volume extends past its partition");
        }

        let mut label = [0u8; 32];
        label.copy_from_slice(&sb_buf[0x70..0x70 + 32]);

        // v3 extension (parsed fail-closed) + active metadata locations.
        let mut features: u32 = 0;
        let mut generation: u64 = 0;
        let mut snap_table_block: u64 = AFS3_NO_SNAPSHOT_TABLE;
        let mut snap_count_ext: u32 = 0;
        let mut bitmap_block: u64 = 1;
        let mut inode_start: u64 = 2;
        let mut root_block: u64 = AFS2_ROOT_DIR_BLOCK as u64;
        if version == 3 {
            let ext = &sb_buf[AFS3_EXT_OFFSET..AFS3_EXT_OFFSET + 56];
            let ext_crc = u32::from_le_bytes(ext[52..56].try_into().unwrap());
            if u32::from_le_bytes(ext[0..4].try_into().unwrap()) != AFS3_EXT_MAGIC
                || crc32(&ext[..52]) != ext_crc
            {
                return Err("Invalid AegisFS v3 superblock extension");
            }
            features = u32::from_le_bytes(ext[4..8].try_into().unwrap());
            if features & !(AFS3_FEATURE_SNAPSHOTS | AFS3_FEATURE_COMPRESSION) != 0 {
                return Err("Unknown AegisFS v3 features");
            }
            generation = u64::from_le_bytes(ext[8..16].try_into().unwrap());
            let active_meta = u32::from_le_bytes(ext[16..20].try_into().unwrap());
            snap_table_block = u32::from_le_bytes(ext[20..24].try_into().unwrap()) as u64;
            snap_count_ext = u32::from_le_bytes(ext[36..40].try_into().unwrap());
            let alt_bitmap = u32::from_le_bytes(ext[24..28].try_into().unwrap()) as u64;
            let alt_inode = u32::from_le_bytes(ext[28..32].try_into().unwrap()) as u64;
            let alt_root = u32::from_le_bytes(ext[32..36].try_into().unwrap()) as u64;
            if active_meta == 1 {
                bitmap_block = alt_bitmap as u64;
                inode_start = alt_inode as u64;
                root_block = alt_root as u64;
                if bitmap_block < AFS2_FIRST_DATA_BLOCK as u64
                    || inode_start < AFS2_FIRST_DATA_BLOCK as u64
                    || root_block < AFS2_FIRST_DATA_BLOCK as u64
                    || inode_start + 8 > journal_start
                    || bitmap_block >= journal_start
                    || root_block >= journal_start
                {
                    return Err("Invalid AegisFS v3 alternate metadata location");
                }
            } else if active_meta != 0 {
                return Err("Invalid AegisFS v3 active metadata selector");
            }
            if snap_table_block != AFS3_NO_SNAPSHOT_TABLE
                && (snap_table_block < AFS2_FIRST_DATA_BLOCK as u64 || snap_table_block >= journal_start)
            {
                return Err("Invalid AegisFS v3 snapshot table location");
            }
        }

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
            bitmap_block,
            bitmap_dir_root: 0,
            inode_block_count: 8,
            inode_start,
            root_block,
            version,
            features,
            generation,
            snap_table_block,
            snap_descs: alloc::vec::Vec::new(),
            snap_bitmaps: alloc::vec::Vec::new(),
            inode_tree_root: 0,
            sec_meta_block: 0,
            data_csum_block: 0,
        };
        fs.recover_journal()?;
        if version == 3 && features & AFS3_FEATURE_SNAPSHOTS != 0 && snap_table_block != AFS3_NO_SNAPSHOT_TABLE {
            fs.load_snapshot_table()?;
        }
        if version == 3 && features & AFS3_FEATURE_SNAPSHOTS != 0 && fs.snap_descs.len() as u32 != snap_count_ext {
            return Err("AegisFS v3 snapshot count mismatch");
        }
        let vol_tag = fs.root_block ^ (fs.generation.rotate_left(17)) ^ (fs.start_lba.rotate_left(31));
        crate::fs::aegisfs_scale::invalidate_all(vol_tag);
        crate::fs::aegisfs_csum::set_volume_tag(vol_tag);
        Ok(fs)
    }

    /// Parse and mount a v4 volume from its first sector (already
    /// CRC/signature/version checked by `mount`). Fail-closed on any
    /// inconsistent u64 geometry. V4 volumes keep a synced v3 extension
    /// for the bootloader on small volumes; ext4 is authoritative here.
    fn mount_v4(
        dev: &'a mut dyn BlockDevice,
        sb_buf: &[u8; AFS2_SECTOR_SIZE],
        start_lba: u64,
        partition_sector_count: u64,
    ) -> Result<Self, &'static str> {
        let ext = &sb_buf[PFS4_EXT_OFFSET..PFS4_EXT_OFFSET + 128];
        let rd64 = |o: usize| u64::from_le_bytes(ext[o..o + 8].try_into().unwrap());
        let rd32 = |o: usize| u32::from_le_bytes(ext[o..o + 4].try_into().unwrap());
        if rd32(0) != PFS4_EXT_MAGIC || crc32(&ext[..120]) != rd32(120) {
            return Err("Invalid AegisFS v4 superblock extension");
        }
        let features = rd32(4);
        if features & !(PFS4_FEATURE_SNAPSHOTS | PFS4_FEATURE_COMPRESSION | PFS4_FEATURE_TREE | PFS4_FEATURE_SEGMAP) != 0
            || features & (PFS4_FEATURE_TREE | PFS4_FEATURE_SEGMAP)
                != (PFS4_FEATURE_TREE | PFS4_FEATURE_SEGMAP)
        {
            return Err("Unsupported AegisFS v4 features");
        }
        let total_blocks = rd64(8);
        let free_blocks = rd64(16);
        let journal_start = rd64(24);
        let journal_blocks = rd64(32);
        let bitmap_dir_root = rd64(40);
        let inode_start = rd64(48);
        let inode_count = rd64(56);
        let root_block = rd64(64);
        let snap_table_block = rd64(72);
        let snap_count = rd64(80);
        let generation = rd64(88);
        let inode_tree_root = rd64(104);
        let sec_meta_block = rd64(112);
        let journal_end = journal_start
            .checked_add(journal_blocks)
            .ok_or("AegisFS v4 journal range overflow")?;
        let inode_end = inode_start
            .checked_add(inode_count)
            .ok_or("AegisFS v4 inode range overflow")?;
        if total_blocks > PFS4_MAX_VOLUME_BLOCKS
            || total_blocks <= AFS2_ROOT_DIR_BLOCK as u64
            || free_blocks > total_blocks
            || journal_blocks < 2
            || journal_blocks > 64
            || journal_start < AFS2_FIRST_DATA_BLOCK as u64
            || journal_end > total_blocks
            || bitmap_dir_root < 1
            || bitmap_dir_root >= journal_start
            || inode_start < 1
            || inode_count < 8
            || inode_count > PFS4_MAX_INODE_BLOCKS
            || inode_end > journal_start
            || root_block < 10
            || root_block >= journal_start
            // Geometry overlap (crafted-SB defense): core metadata
            // blocks/ranges must be mutually disjoint.
            || (inode_start..inode_end).contains(&bitmap_dir_root)
            || (inode_start..inode_end).contains(&root_block)
            || (snap_table_block != PFS4_NO_SNAPSHOT_TABLE
                && ((inode_start..inode_end).contains(&snap_table_block)
                    || snap_table_block == bitmap_dir_root
                    || snap_table_block == root_block))
            || bitmap_dir_root == root_block
            || (snap_table_block != PFS4_NO_SNAPSHOT_TABLE
                && (snap_table_block < AFS2_FIRST_DATA_BLOCK as u64
                    || snap_table_block >= journal_start))
        {
            return Err("Invalid AegisFS v4 geometry");
        }
        let volume_sectors = total_blocks
            .checked_mul(AFS2_SECTORS_PER_BLOCK)
            .ok_or("AegisFS v4 volume size overflow")?;
        let volume_end = start_lba
            .checked_add(volume_sectors)
            .ok_or("AegisFS v4 volume range overflow")?;
        let partition_end = start_lba
            .checked_add(partition_sector_count)
            .ok_or("AegisFS v4 partition range overflow")?;
        if partition_end > dev.total_blocks()
            || volume_end > partition_end
            || volume_sectors > partition_sector_count
        {
            return Err("AegisFS v4 volume extends past its partition");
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
            bitmap_block: bitmap_dir_root,
            bitmap_dir_root,
            inode_block_count: inode_count,
            inode_start,
            root_block,
            version: 4,
            features,
            generation,
            snap_table_block,
            snap_descs: alloc::vec::Vec::new(),
            snap_bitmaps: alloc::vec::Vec::new(),
            inode_tree_root: 0,
            sec_meta_block: 0,
            data_csum_block: 0,
        };
        fs.recover_journal()?;
        if features & PFS4_FEATURE_SNAPSHOTS != 0 && snap_table_block != PFS4_NO_SNAPSHOT_TABLE {
            fs.load_snapshot_table_v4()?;
        }
        if features & PFS4_FEATURE_SNAPSHOTS != 0 && fs.snap_descs.len() as u64 != snap_count {
            return Err("AegisFS v4 snapshot count mismatch");
        }
        fs.inode_tree_root = if inode_tree_root < journal_start { inode_tree_root } else { 0 };
        fs.sec_meta_block = if sec_meta_block >= AFS2_FIRST_DATA_BLOCK as u64 && sec_meta_block < journal_start {
            sec_meta_block
        } else {
            0
        };
        let co = crate::fs::aegisfs_csum::PFS4_SB_CSUM_OFFSET;
        if &sb_buf[co..co + 8] == &crate::fs::aegisfs_csum::CSUM_MAGIC {
            let hdr_crc = u32::from_le_bytes([sb_buf[co + 20], sb_buf[co + 21], sb_buf[co + 22], sb_buf[co + 23]]);
            if crc32(&sb_buf[co..co + 20]) == hdr_crc {
                let cblk = u64::from_le_bytes([
                    sb_buf[co + 8], sb_buf[co + 9], sb_buf[co + 10], sb_buf[co + 11],
                    sb_buf[co + 12], sb_buf[co + 13], sb_buf[co + 14], sb_buf[co + 15],
                ]);
                if cblk >= AFS2_FIRST_DATA_BLOCK as u64 && cblk < journal_start {
                    fs.data_csum_block = cblk;
                }
            }
        }
        let tag = fs.root_block ^ (fs.generation.rotate_left(17));
        crate::fs::aegisfs_scale::invalidate_all(tag);
        crate::fs::aegisfs_scale::set_inode_tree_root(fs.inode_tree_root);
        if fs.sec_meta_block != 0 && crate::fs::aegisfs_security::security_entry_count() == 0 {
            let _ = fs.load_security_metadata_v4();
        }
        let csum_tag = fs.start_lba ^ fs.total_blocks.rotate_left(13) ^ fs.journal_start.rotate_left(29);
        crate::fs::aegisfs_csum::set_volume_tag(csum_tag);
        if fs.data_csum_block != 0 && crate::fs::aegisfs_csum::checksum_stats().2 == 0 {
            let _ = fs.load_data_checksums_v4();
        }
        Ok(fs)
    }

    /// Write the v4 extension (and mirror a clamped v3 extension for
    /// small-volume loader compatibility) into a superblock buffer.
    fn patch_sb_ext4(
        sb: &mut [u8; AFS2_BLOCK_SIZE],
        features: u32,
        total_blocks: u64,
        free_blocks: u64,
        journal_start: u64,
        journal_blocks: u64,
        bitmap_dir_root: u64,
        inode_start: u64,
        inode_count: u64,
        root_block: u64,
        snap_table: u64,
        snap_count: u64,
        generation: u64,
    ) {
        let e = PFS4_EXT_OFFSET;
        sb[e..e + 4].copy_from_slice(&PFS4_EXT_MAGIC.to_le_bytes());
        sb[e + 4..e + 8].copy_from_slice(&features.to_le_bytes());
        sb[e + 8..e + 16].copy_from_slice(&total_blocks.to_le_bytes());
        sb[e + 16..e + 24].copy_from_slice(&free_blocks.to_le_bytes());
        sb[e + 24..e + 32].copy_from_slice(&journal_start.to_le_bytes());
        sb[e + 32..e + 40].copy_from_slice(&journal_blocks.to_le_bytes());
        sb[e + 40..e + 48].copy_from_slice(&bitmap_dir_root.to_le_bytes());
        sb[e + 48..e + 56].copy_from_slice(&inode_start.to_le_bytes());
        sb[e + 56..e + 64].copy_from_slice(&inode_count.to_le_bytes());
        sb[e + 64..e + 72].copy_from_slice(&root_block.to_le_bytes());
        sb[e + 72..e + 80].copy_from_slice(&snap_table.to_le_bytes());
        sb[e + 80..e + 88].copy_from_slice(&snap_count.to_le_bytes());
        sb[e + 88..e + 96].copy_from_slice(&generation.to_le_bytes());
        sb[e + 96..e + 104].copy_from_slice(&PFS4_MAX_FILE_BLOCKS.to_le_bytes());
        let crc = crc32(&sb[e..e + 120]);
        sb[e + 120..e + 124].copy_from_slice(&crc.to_le_bytes());
        sb[e + 124..e + 128].fill(0);
        let active3 = if inode_start == 2 && root_block == AFS2_ROOT_DIR_BLOCK as u64 {
            0
        } else {
            1
        };
        Self::patch_sb_ext(
            sb,
            features & (AFS3_FEATURE_SNAPSHOTS | AFS3_FEATURE_COMPRESSION),
            generation,
            active3,
            snap_table.min(AFS3_NO_SNAPSHOT_TABLE),
            bitmap_dir_root,
            inode_start,
            root_block,
            snap_count as u32,
        );
    }

    /// Superblock refresh for v4 commits: legacy free field (clamped) +
    /// SB CRC, and ext4 free-block count with ext4 CRC. Other ext fields
    /// are preserved from the on-disk block unless the caller re-patches
    /// the whole extension afterwards.
    fn build_updated_superblock_v4(
        &mut self,
        free_blocks: u64,
    ) -> Result<[u8; AFS2_BLOCK_SIZE], &'static str> {
        let mut sb = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(0, &mut sb)?;
        self.free_blocks = free_blocks;
        sb[28..32].copy_from_slice(&(free_blocks.min(u32::MAX as u64) as u32).to_le_bytes());
        let e = PFS4_EXT_OFFSET;
        sb[e + 16..e + 24].copy_from_slice(&free_blocks.to_le_bytes());
        let crc = crc32(&sb[e..e + 120]);
        sb[e + 120..e + 124].copy_from_slice(&crc.to_le_bytes());
        let crc = crc32(&sb[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        sb[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        Ok(sb)
    }

    /// Load v4 snapshot descriptors (128-byte slots, 32 per table block).
    /// On v4, `snap_bitmaps` stays empty: exclusion/COW checks traverse
    /// each descriptor's frozen bitmap directory on demand.
    fn load_snapshot_table_v4(&mut self) -> Result<(), &'static str> {
        self.snap_descs.clear();
        self.snap_bitmaps.clear();
        if self.snap_table_block == PFS4_NO_SNAPSHOT_TABLE {
            return Ok(());
        }
        let mut table_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let table: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *table_page).try_into().unwrap();
        self.read_fs_block(self.snap_table_block, table)?;
        let mut descs: alloc::vec::Vec<SnapshotDesc> = alloc::vec::Vec::new();
        for slot in 0..32usize {
            let base = slot * 128;
            let state = table[base + 16];
            if state == 0 {
                continue;
            }
            if state != 1 {
                return Err("Invalid snapshot descriptor state");
            }
            if descs.len() >= PFS4_MAX_SNAPSHOTS {
                return Err("Too many snapshot descriptors");
            }
            let rd64 = |o: usize| u64::from_le_bytes(table[base + o..base + o + 8].try_into().unwrap());
            let desc = SnapshotDesc {
                id: rd64(0),
                generation: rd64(8),
                bitmap_blk: rd64(24),
                inode_start: rd64(32),
                root_blk: rd64(40),
                name: table[base + 48..base + 72].try_into().unwrap(),
                name_len: table[base + 17],
            };
            let inode_end_ok = desc
                .inode_start
                .checked_add(8)
                .map_or(false, |e| e <= self.journal_start);
            let name_ok = desc.name_len >= 1
                && (desc.name_len as usize) <= 24
                && desc.name[..desc.name_len as usize]
                    .iter()
                    .all(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            if desc.id == 0
                || !name_ok
                || desc.bitmap_blk < AFS2_FIRST_DATA_BLOCK as u64
                || desc.bitmap_blk >= self.journal_start
                || desc.inode_start < AFS2_FIRST_DATA_BLOCK as u64
                || !inode_end_ok
                || desc.root_blk < AFS2_FIRST_DATA_BLOCK as u64
                || desc.root_blk >= self.journal_start
            {
                return Err("Invalid snapshot descriptor location");
            }
            // PF-03: IDs and names are lookup keys and must be unique.
            if descs.iter().any(|d| d.id == desc.id) {
                return Err("Duplicate snapshot ID in snapshot table");
            }
            if descs.iter().any(|d| {
                d.name_len == desc.name_len
                    && d.name[..d.name_len as usize] == desc.name[..desc.name_len as usize]
            }) {
                return Err("Duplicate snapshot name in snapshot table");
            }
            descs.push(desc);
        }
        self.snap_descs = descs;
        Ok(())
    }

    /// Format a blank AegisFS v4 volume (tree-mapped, segmented-bitmap, 64-block journal)
    /// directly onto any `BlockDevice` (including `EncryptedBlockDevice` for FDE).
    /// Supports volumes from 128 blocks (512 KiB) up to 32768 blocks (128 MiB) in single-segment mode.
    pub fn format_v4_device(
        dev: &mut dyn BlockDevice,
        total_blocks: u64,
        label: &str,
    ) -> Result<(), &'static str> {
        if total_blocks < 128 || total_blocks > PFS4_SEG_BLOCKS {
            return Err("format_v4_device requires 128..=32768 blocks");
        }
        let needed_sectors = total_blocks
            .checked_mul(AFS2_SECTORS_PER_BLOCK)
            .ok_or("Sector count overflow")?;
        if dev.total_blocks() < needed_sectors {
            return Err("BlockDevice smaller than requested total_blocks");
        }
        let journal_blocks = 64u64;
        let journal_start = total_blocks - journal_blocks;
        let l1_blk = 1u64;
        let l2_blk = 11u64;
        let l3_blk = 13u64;
        let seg0_blk = 14u64;
        let free_blocks = (journal_start - 11) - 3;

        let write_blk = |d: &mut dyn BlockDevice, b: u64, buf: &[u8; AFS2_BLOCK_SIZE]| -> Result<(), &'static str> {
            if d.write_blocks(b * AFS2_SECTORS_PER_BLOCK, AFS2_SECTORS_PER_BLOCK as u32, buf) == 0 {
                Ok(())
            } else {
                Err("BlockDevice write failed during format_v4_device")
            }
        };

        let mut page_buf = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let page: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *page_buf).try_into().map_err(|_| "Page size mismatch")?;

        page.fill(0);
        page[0..8].copy_from_slice(&l2_blk.to_le_bytes());
        write_blk(dev, l1_blk, page)?;
        page.fill(0);
        page[0..8].copy_from_slice(&l3_blk.to_le_bytes());
        write_blk(dev, l2_blk, page)?;
        page.fill(0);
        page[0..8].copy_from_slice(&seg0_blk.to_le_bytes());
        write_blk(dev, l3_blk, page)?;

        page.fill(0);
        for b in 0..11u64 {
            page[(b as usize) / 8] |= 1u8 << ((b % 8) as u8);
        }
        for b in [l2_blk, l3_blk, seg0_blk] {
            page[(b as usize) / 8] |= 1u8 << ((b % 8) as u8);
        }
        for b in journal_start..total_blocks {
            page[(b as usize) / 8] |= 1u8 << ((b % 8) as u8);
        }
        write_blk(dev, seg0_blk, page)?;

        page.fill(0);
        for b in 3..10u64 {
            write_blk(dev, b, page)?;
        }

        page.fill(0);
        {
            let ino = &mut page[128..256];
            ino[0..2].copy_from_slice(&0x41EDu16.to_le_bytes());
            ino[6..8].copy_from_slice(&2u16.to_le_bytes());
            ino[8..16].copy_from_slice(&(AFS2_BLOCK_SIZE as u64).to_le_bytes());
            ino[0x2C..0x30].copy_from_slice(&10u32.to_le_bytes());
            let icrc = crc32(&ino[..0x7C]);
            ino[0x7C..0x80].copy_from_slice(&icrc.to_le_bytes());
        }
        write_blk(dev, 2, page)?;

        page.fill(0);
        for (off, name) in [(0usize, b"." as &[u8]), (32usize, b".." as &[u8])] {
            page[off..off + 4].copy_from_slice(&1u32.to_le_bytes());
            page[off + 4..off + 6].copy_from_slice(&32u16.to_le_bytes());
            page[off + 6] = name.len() as u8;
            page[off + 7] = 2;
            page[off + 8..off + 8 + name.len()].copy_from_slice(name);
        }
        write_blk(dev, AFS2_ROOT_DIR_BLOCK as u64, page)?;

        page.fill(0);
        write_blk(dev, journal_start, page)?;

        page.fill(0);
        page[0..16].copy_from_slice(b"AEGISFS\0PFS4\0\0\0\0");
        let fields32 = [
            4u32,
            AFS2_BLOCK_SIZE as u32,
            total_blocks as u32,
            free_blocks as u32,
            256,
            256,
            1,
            1,
            2,
            8,
            10,
            journal_start as u32,
        ];
        for (i, f) in fields32.iter().enumerate() {
            page[16 + i * 4..20 + i * 4].copy_from_slice(&f.to_le_bytes());
        }
        page[64..68].copy_from_slice(&(journal_blocks as u32).to_le_bytes());
        page[68..72].copy_from_slice(&1u32.to_le_bytes());
        page[92..96].copy_from_slice(&1u32.to_le_bytes());
        let lb = label.as_bytes();
        let llen = lb.len().min(32);
        page[0x70..0x70 + llen].copy_from_slice(&lb[..llen]);
        Self::patch_sb_ext4(
            page,
            PFS4_FEATURE_SNAPSHOTS | PFS4_FEATURE_COMPRESSION | PFS4_FEATURE_TREE | PFS4_FEATURE_SEGMAP,
            total_blocks,
            free_blocks,
            journal_start,
            journal_blocks,
            1,
            2,
            8,
            10,
            PFS4_NO_SNAPSHOT_TABLE,
            0,
            1,
        );
        let sbcrc = crc32(&page[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        page[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&sbcrc.to_le_bytes());
        write_blk(dev, 0, page)?;
        let _ = dev.flush();
        Ok(())
    }

    /// Read an entire 4096-byte filesystem block (8 sectors of 512 bytes)
    pub fn read_fs_block(
        &mut self,
        block_idx: u64,
        buf: &mut [u8; AFS2_BLOCK_SIZE],
    ) -> Result<(), &'static str> {
        if block_idx >= self.total_blocks {
            return Err("Filesystem block index out of range");
        }
        let sector_offset = (block_idx as u64)
            .checked_mul(AFS2_SECTORS_PER_BLOCK)
            .ok_or("Filesystem block LBA overflow")?;
        let lba = self
            .start_lba
            .checked_add(sector_offset)
            .ok_or("Filesystem block LBA overflow")?;
        if self.start_lba > 0 && crate::fs::aegisfs_cache::lookup_block(lba, buf) {
            return Ok(());
        }
        if self
            .dev
            .read_blocks(lba, AFS2_SECTORS_PER_BLOCK as u32, buf)
            == 0
        {
            if self.start_lba > 0 {
                crate::fs::aegisfs_cache::insert_block(lba, buf);
            }
            Ok(())
        } else {
            Err("Block device read failure")
        }
    }

    fn write_raw_block(
        &mut self,
        block_idx: u64,
        buf: &[u8; AFS2_BLOCK_SIZE],
    ) -> Result<(), &'static str> {
        if block_idx >= self.total_blocks {
            return Err("Filesystem block index out of range");
        }
        let sector_offset = (block_idx as u64)
            .checked_mul(AFS2_SECTORS_PER_BLOCK)
            .ok_or("Filesystem block LBA overflow")?;
        let lba = self
            .start_lba
            .checked_add(sector_offset)
            .ok_or("Filesystem block LBA overflow")?;
        crate::fs::aegisfs_cache::invalidate_block(lba);
        if block_idx == self.root_block {
            crate::fs::aegisfs_scale::invalidate_all(self.root_block);
        }
        if self
            .dev
            .write_blocks(lba, AFS2_SECTORS_PER_BLOCK as u32, buf)
            == 0
        {
            if self.start_lba > 0 {
                crate::fs::aegisfs_cache::insert_block(lba, buf);
            }
            Ok(())
        } else {
            Err("Block device write failure")
        }
    }

    /// Write an entire 4096-byte filesystem block (8 sectors of 512 bytes)
    pub fn write_fs_block(
        &mut self,
        block_idx: u64,
        buf: &[u8; AFS2_BLOCK_SIZE],
    ) -> Result<(), &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        if self.journal_blocks >= 2 && block_idx >= self.journal_start {
            return Err("Cannot overwrite reserved journal block");
        }
        self.write_raw_block(block_idx, buf)
    }

    fn count_free_data_blocks(&self, bitmap: &[u8; AFS2_BLOCK_SIZE]) -> u64 {
        let mut free = 0u64;
        for block in (AFS2_FIRST_DATA_BLOCK as u64)..self.journal_start {
            let byte = (block / 8) as usize;
            let bit = block % 8;
            if byte < bitmap.len() && (bitmap[byte] & (1 << bit)) == 0 {
                free += 1;
            }
        }
        free
    }

    fn build_updated_superblock(&mut self, bitmap: &[u8; AFS2_BLOCK_SIZE]) -> Result<[u8; AFS2_BLOCK_SIZE], &'static str> {
        let mut sb = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(0, &mut sb)?;
        let free = self.count_free_data_blocks(bitmap);
        self.free_blocks = free;
        sb[28..32].copy_from_slice(&(free.min(u32::MAX as u64) as u32).to_le_bytes());
        let crc = crc32(&sb[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        sb[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        Ok(sb)
    }

    fn encode_journal_header(
        seq: u64,
        state: u32,
        targets: &[u64],
        payload_crc: u32,
    ) -> [u8; AFS2_BLOCK_SIZE] {
        let mut hdr = [0u8; AFS2_BLOCK_SIZE];
        hdr[0..8].copy_from_slice(&AFS2_JOURNAL_MAGIC);
        hdr[8..16].copy_from_slice(&seq.to_le_bytes());
        hdr[16..20].copy_from_slice(&state.to_le_bytes());
        hdr[20..24].copy_from_slice(&(targets.len() as u32).to_le_bytes());
        for (idx, &blk) in targets.iter().take(AFS2_JRNL_MAX_ENTRIES).enumerate() {
            let off = 24 + idx * 4;
            hdr[off..off + 4].copy_from_slice(&(blk as u32).to_le_bytes());
        }
        hdr[52..56].copy_from_slice(&payload_crc.to_le_bytes());
        let hcrc = crc32(&hdr[..56]);
        hdr[56..60].copy_from_slice(&hcrc.to_le_bytes());
        hdr
    }

    fn flush_device(&mut self) -> Result<(), &'static str> {
        // Fail closed: a no-op (inherited) flush is not a durability barrier,
        // so no commit or journal replay may claim success on such a device.
        if !self.dev.flush_is_durable() {
            return Err("Block device flush is not durable");
        }
        if self.dev.flush() == 0 {
            Ok(())
        } else {
            Err("Block device flush failure")
        }
    }

    /// Recompute the inode CRC32 at +0x7C (over bytes 0..0x7C) in a full
    /// inode-table block buffer. The UEFI loader enforces this CRC for
    /// regular files; the kernel previously left it stale/zero.
    fn stamp_inode_crc(inode_block: &mut [u8; AFS2_BLOCK_SIZE], ino_off: usize) {
        let crc = crc32(&inode_block[ino_off..ino_off + 0x7C]);
        inode_block[ino_off + 0x7C..ino_off + 0x80].copy_from_slice(&crc.to_le_bytes());
    }

    /// Preflight journal capacity BEFORE any data/pointer block is written,
    /// so an undersized journal fails the operation cleanly instead of
    /// leaving torn data writes behind (Phase 1 correctness fix).
    fn ensure_journal_capacity(&self, entries: usize) -> Result<(), &'static str> {
        if self.journal_blocks < 2 {
            return Err("AegisFS redo journal unavailable");
        }
        let jb = usize::try_from(self.journal_blocks).unwrap_or(usize::MAX);
        let capacity = (jb - 1).min(if self.version == 4 {
            PFS4_JRNL_MAX_ENTRIES
        } else {
            AFS2_JRNL_MAX_ENTRIES
        });
        if capacity < entries {
            return Err("AegisFS transaction exceeds journal capacity");
        }
        Ok(())
    }

    fn valid_data_block(&self, blk: u64) -> bool {
        blk >= AFS2_FIRST_DATA_BLOCK as u64 && blk < self.journal_start
    }

    /// Mark `blk` in a 4096-byte block bitset; returns true if already set.
    /// Used by truncate's retained/freed duplicate validation (F2).
    fn mark_block(bits: &mut [u8; AFS2_BLOCK_SIZE], blk: u64) -> bool {
        let idx = (blk / 8) as usize;
        let mask = 1u8 << ((blk % 8) as u8);
        let already = bits[idx] & mask != 0;
        bits[idx] |= mask;
        already
    }

    fn block_marked(bits: &[u8; AFS2_BLOCK_SIZE], blk: u64) -> bool {
        bits[(blk / 8) as usize] & (1u8 << ((blk % 8) as u8)) != 0
    }

    /// Classify one referenced block as retained or freed for truncate's
    /// duplicate validation (F2); records duplicates within the freed set.
    fn classify_block(
        retained: &mut [u8; AFS2_BLOCK_SIZE],
        freed: &mut [u8; AFS2_BLOCK_SIZE],
        dup_freed: &mut bool,
        dup_retained: &mut bool,
        blk: u64,
        keep: bool,
        journal_start: u64,
    ) {
        if blk < AFS2_FIRST_DATA_BLOCK as u64 || blk >= journal_start {
            return;
        }
        if keep {
            if Self::mark_block(retained, blk) {
                *dup_retained = true;
            }
        } else if Self::mark_block(freed, blk) {
            *dup_freed = true;
        }
    }

    fn journal_max_entries(&self) -> usize {
        let jb = usize::try_from(self.journal_blocks).unwrap_or(usize::MAX);
        if jb < 2 {
            return 0;
        }
        if self.version == 4 {
            (jb - 1).min(PFS4_JRNL_MAX_ENTRIES)
        } else {
            (jb - 1).min(AFS2_JRNL_MAX_ENTRIES)
        }
    }

    /// V4 journal header: magic PFS4JRNL, seq@8, state@16, count@20,
    /// u64 targets @24 (≤63), payload_crc@528, header_crc@532 over [0..532).
    fn encode_journal_header_v4(
        seq: u64,
        state: u32,
        targets: &[u64],
        payload_crc: u32,
    ) -> [u8; AFS2_BLOCK_SIZE] {
        let mut hdr = [0u8; AFS2_BLOCK_SIZE];
        hdr[0..8].copy_from_slice(b"PFS4JRNL");
        hdr[8..16].copy_from_slice(&seq.to_le_bytes());
        hdr[16..20].copy_from_slice(&state.to_le_bytes());
        hdr[20..24].copy_from_slice(&(targets.len() as u32).to_le_bytes());
        for (idx, &blk) in targets.iter().take(PFS4_JRNL_MAX_ENTRIES).enumerate() {
            let off = 24 + idx * 8;
            hdr[off..off + 8].copy_from_slice(&blk.to_le_bytes());
        }
        hdr[528..532].copy_from_slice(&payload_crc.to_le_bytes());
        let hcrc = crc32(&hdr[..532]);
        hdr[532..536].copy_from_slice(&hcrc.to_le_bytes());
        hdr
    }

    fn encode_journal_header_any(
        &self,
        seq: u64,
        state: u32,
        targets: &[u64],
        payload_crc: u32,
    ) -> [u8; AFS2_BLOCK_SIZE] {
        if self.version == 4 {
            Self::encode_journal_header_v4(seq, state, targets, payload_crc)
        } else {
            Self::encode_journal_header(seq, state, targets, payload_crc)
        }
    }

    pub fn recover_journal(&mut self) -> Result<(), &'static str> {
        if self.journal_blocks < 2 {
            return Ok(());
        }
        let mut hdr = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(self.journal_start, &mut hdr)?;
        let v4 = self.version == 4;
        let magic_ok = if v4 {
            &hdr[0..8] == b"PFS4JRNL"
        } else {
            &hdr[0..8] == &AFS2_JOURNAL_MAGIC
        };
        if !magic_ok {
            // PF-02: a wholly zero header is a never-written journal
            // (legacy/uninitialized) and is clean; any other magic
            // mismatch is corruption and must fail recovery safely
            // instead of silently presenting the volume as clean.
            if hdr.iter().all(|&b| b == 0) {
                return Ok(());
            }
            // Compatibility: the disk builder's v2/v3 formatter writes
            // a legacy idle header (u32 magic 0x5046534A @0, zero @4,
            // seq @8, state @16, CRC over 68 bytes stored @68) instead
            // of the kernel magic. Accept that exact pattern only
            // when fully CRC/state consistent; kernel commits rewrite
            // the header in kernel format on first transaction.
            let legacy_builder = hdr[0..8] == [0x4A, 0x53, 0x46, 0x50, 0, 0, 0, 0]
                && u32::from_le_bytes(hdr[16..20].try_into().unwrap()) == AFS2_JRNL_IDLE
                && crc32(&hdr[..68])
                    == u32::from_le_bytes(hdr[68..72].try_into().unwrap());
            if legacy_builder {
                return Ok(());
            }
            return Err("Invalid AegisFS journal magic");
        }
        let (hcrc_off, hcrc_cov, pcrc_off) = if v4 {
            (532usize, 532usize, 528usize)
        } else {
            (56usize, 56usize, 52usize)
        };
        let expected_hcrc = u32::from_le_bytes(hdr[hcrc_off..hcrc_off + 4].try_into().unwrap());
        if crc32(&hdr[..hcrc_cov]) != expected_hcrc {
            return Err("Corrupt AegisFS journal header CRC");
        }
        let seq = u64::from_le_bytes(hdr[8..16].try_into().unwrap());
        let state = u32::from_le_bytes(hdr[16..20].try_into().unwrap());
        let count = u32::from_le_bytes(hdr[20..24].try_into().unwrap()) as usize;
        if seq >= self.journal_seq {
            self.journal_seq = seq.saturating_add(1);
        }
        match state {
            AFS2_JRNL_IDLE => {
                // PF-02: an idle header carrying entries is
                // inconsistent/ambiguous state, not a clean journal.
                if count != 0 {
                    return Err("Invalid AegisFS idle journal entry count");
                }
                Ok(())
            }
            AFS2_JRNL_ACTIVE => {
                // Uncommitted transaction interrupted before commit barrier: discard safely.
                let idle = self.encode_journal_header_any(self.journal_seq, AFS2_JRNL_IDLE, &[], 0);
                self.write_raw_block(self.journal_start, &idle)?;
                self.flush_device()?;
                Ok(())
            }
            AFS2_JRNL_COMMITTED => {
                let max_slots = self.journal_max_entries();
                if count == 0 || count > max_slots {
                    return Err("Invalid AegisFS committed journal entry count");
                }
                let mut targets: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
                for i in 0..count {
                    let t = if v4 {
                        u64::from_le_bytes(hdr[24 + i * 8..24 + i * 8 + 8].try_into().unwrap())
                    } else {
                        u32::from_le_bytes(hdr[24 + i * 4..24 + i * 4 + 4].try_into().unwrap()) as u64
                    };
                    if t >= self.journal_start {
                        return Err("Invalid AegisFS committed journal target block");
                    }
                    if targets.contains(&t) {
                        return Err("Duplicate AegisFS committed journal target");
                    }
                    targets.push(t);
                }

                let mut payload_crc = u32::MAX;
                let mut stage: alloc::vec::Vec<crate::mm::pmm::PageBuffer> =
                    alloc::vec::Vec::new();
                for i in 0..count {
                    let mut stage_page = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE)
                        .ok_or("Out of memory")?;
                    self.read_fs_block(
                        self.journal_start + 1 + i as u64,
                        (&mut *stage_page).try_into().unwrap(),
                    )?;
                    for &byte in &*stage_page {
                        payload_crc ^= byte as u32;
                        for _ in 0..8 {
                            let mask = 0u32.wrapping_sub(payload_crc & 1);
                            payload_crc = (payload_crc >> 1) ^ (0xEDB8_8320 & mask);
                        }
                    }
                    stage.push(stage_page);
                }
                payload_crc = !payload_crc;
                let expected_pcrc =
                    u32::from_le_bytes(hdr[pcrc_off..pcrc_off + 4].try_into().unwrap());
                if payload_crc != expected_pcrc {
                    return Err("Corrupt AegisFS committed journal payload");
                }

                // Replay all committed target blocks and flush before clearing journal.
                for i in 0..count {
                    self.write_raw_block(targets[i], (&*stage[i]).try_into().unwrap())?;
                }
                self.flush_device()?;

                let idle = self.encode_journal_header_any(self.journal_seq, AFS2_JRNL_IDLE, &[], 0);
                self.write_raw_block(self.journal_start, &idle)?;
                self.flush_device()?;
                Ok(())
            }
            _ => Err("Unknown AegisFS journal state"),
        }
    }

    fn commit_metadata_tx(&mut self, entries: &[(u64, &[u8; AFS2_BLOCK_SIZE])]) -> Result<(), &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        if entries.is_empty() {
            return Ok(());
        }
        if self.journal_blocks < 2 {
            return Err("AegisFS redo journal unavailable");
        }
        let max_slots = self.journal_max_entries();
        if entries.len() > max_slots {
            return Err("AegisFS transaction exceeds journal capacity");
        }
        if !self.dev.flush_is_durable() {
            return Err("Block device flush is not durable");
        }

        let seq = self.journal_seq;
        self.journal_seq = self.journal_seq.saturating_add(1);
        let mut targets: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        let mut pcrc = u32::MAX;
        for (i, (blk, data)) in entries.iter().enumerate() {
            if *blk >= self.journal_start {
                return Err("Transaction target outside data/metadata region");
            }
            if targets[..i].contains(blk) {
                return Err("Duplicate transaction target");
            }
            targets.push(*blk);
            for &byte in *data {
                pcrc ^= byte as u32;
                for _ in 0..8 {
                    let mask = 0u32.wrapping_sub(pcrc & 1);
                    pcrc = (pcrc >> 1) ^ (0xEDB8_8320 & mask);
                }
            }
        }
        pcrc = !pcrc;

        let active = self.encode_journal_header_any(seq, AFS2_JRNL_ACTIVE, &targets[..entries.len()], pcrc);
        self.write_raw_block(self.journal_start, &active)?;
        for (i, (_, data)) in entries.iter().enumerate() {
            self.write_raw_block(self.journal_start + 1 + i as u64, data)?;
        }
        self.flush_device()?;

        let committed = self.encode_journal_header_any(seq, AFS2_JRNL_COMMITTED, &targets[..entries.len()], pcrc);
        self.write_raw_block(self.journal_start, &committed)?;
        self.flush_device()?;

        for (blk, data) in entries {
            self.write_raw_block(*blk, data)?;
        }
        self.flush_device()?;

        let idle = self.encode_journal_header_any(seq, AFS2_JRNL_IDLE, &[], 0);
        self.write_raw_block(self.journal_start, &idle)?;
        self.flush_device()?;
        Ok(())
    }

    /// Dynamic inode capacity for this volume.
    /// - Contiguous table mode: `inode_block_count * 32` (auto-grows up to 65,536).
    /// - Sparse CoW Inode Tree mode (`inode_tree_root != 0`): full `u32::MAX` (4.29 billion inodes).
    pub fn max_inodes(&self) -> u32 {
        if self.version == 4 && self.inode_tree_root != 0 {
            u32::MAX
        } else {
            self.materialized_inodes()
        }
    }

    /// Number of currently materialized inode slots (used for bounded scan loops and fsck).
    #[inline]
    pub fn materialized_inodes(&self) -> u32 {
        (self.inode_block_count.saturating_mul(32)).min((PFS4_MAX_INODE_BLOCKS * 32) as u64) as u32
    }

    #[inline]
    fn dir_index_tag(&self) -> u64 {
        self.root_block ^ self.generation.rotate_left(17)
    }

    /// Resolve the on-disk 4 KiB block and byte offset for `ino` via either the
    /// 3-level Sparse CoW Inode Tree (`inode_tree_root != 0`, up to 4.29B inodes)
    /// or the contiguous inode table. Returns `Ok(None)` for unallocated sparse leaves.
    pub fn resolve_inode_slot(&mut self, ino: u32) -> Result<Option<(u64, usize)>, &'static str> {
        if self.version == 4 && self.inode_tree_root != 0 {
            let c = crate::fs::aegisfs_scale::inode_tree_coords(ino);
            let mut page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            self.read_fs_block(self.inode_tree_root, (&mut *page).try_into().unwrap())?;
            let l2_blk = u64::from_le_bytes(page[c.l1_idx * 8..c.l1_idx * 8 + 8].try_into().unwrap());
            if l2_blk == 0 {
                return Ok(None);
            }
            self.read_fs_block(l2_blk, (&mut *page).try_into().unwrap())?;
            let l3_blk = u64::from_le_bytes(page[c.l2_idx * 8..c.l2_idx * 8 + 8].try_into().unwrap());
            if l3_blk == 0 {
                return Ok(None);
            }
            self.read_fs_block(l3_blk, (&mut *page).try_into().unwrap())?;
            let leaf_blk = u64::from_le_bytes(page[c.l3_idx * 8..c.l3_idx * 8 + 8].try_into().unwrap());
            if leaf_blk == 0 {
                return Ok(None);
            }
            Ok(Some((leaf_blk, c.byte_offset)))
        } else {
            if ino >= self.max_inodes() {
                return Ok(None);
            }
            let blk = self.inode_start + (ino / 32) as u64;
            let off = ((ino % 32) * 128) as usize;
            Ok(Some((blk, off)))
        }
    }

    /// Upgrade a live AegisFS v4 volume into **Sparse CoW Inode Tree** mode
    /// (`512^3 * 32 = 4,294,967,296` addressable inodes with O(1) CoW snapshots).
    /// Links all existing contiguous inode blocks as the initial L3 leaves and
    /// persists `inode_tree_root` in the v4 superblock extension (`reserved[0]`).
    pub fn enable_sparse_inode_tree_v4(&mut self) -> Result<u64, &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        if self.version != 4 {
            return Err("Sparse CoW inode tree requires AegisFS v4");
        }
        if self.inode_tree_root != 0 {
            return Ok(self.inode_tree_root);
        }
        self.ensure_journal_capacity(16)?;
        let mut txn = self.bitmap_begin();
        let l1_blk = self.txn_alloc(&mut txn)?;
        let l2_blk = self.txn_alloc(&mut txn)?;
        let l3_blk = self.txn_alloc(&mut txn)?;
        let mut l1 = [0u8; AFS2_BLOCK_SIZE];
        let mut l2 = [0u8; AFS2_BLOCK_SIZE];
        let mut l3 = [0u8; AFS2_BLOCK_SIZE];
        l1[0..8].copy_from_slice(&l2_blk.to_le_bytes());
        l2[0..8].copy_from_slice(&l3_blk.to_le_bytes());
        let init_leaves = (self.inode_block_count as usize).min(PFS4_PTRS_PER_BLOCK);
        for i in 0..init_leaves {
            let leaf_blk = self.inode_start + i as u64;
            l3[i * 8..i * 8 + 8].copy_from_slice(&leaf_blk.to_le_bytes());
        }
        self.write_fs_block(l3_blk, &l3)?;
        self.write_fs_block(l2_blk, &l2)?;
        self.write_fs_block(l1_blk, &l1)?;
        self.flush_device()?;
        self.txn_finalize(&mut txn);
        let free = self.txn_free_count(&txn);
        let mut sb = self.build_updated_superblock_v4(free)?;
        let e4 = PFS4_EXT_OFFSET;
        sb[e4 + 104..e4 + 112].copy_from_slice(&l1_blk.to_le_bytes());
        let crc = crc32(&sb[e4..e4 + 120]);
        sb[e4 + 120..e4 + 124].copy_from_slice(&crc.to_le_bytes());
        let mut entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> = alloc::vec::Vec::new();
        Self::txn_append_entries(&txn, &mut entries);
        entries.push((0, &sb));
        self.commit_metadata_tx(&entries)?;
        self.inode_tree_root = l1_blk;
        crate::fs::aegisfs_scale::set_inode_tree_root(l1_blk);
        Ok(l1_blk)
    }

    /// Persist all in-memory `aegisfs_security` metadata (ACLs, xattrs, symlinks, POSIX modes,
    /// encryption flags) into chained 4 KiB on-disk blocks (`AF4SECM1`) with CRC32 integrity,
    /// linked from v4 superblock `reserved[1]` (`PFS4_EXT_OFFSET + 112`).
    pub fn flush_security_metadata_v4(&mut self) -> Result<u64, &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        if self.version != 4 {
            return Err("Security metadata persistence requires AegisFS v4");
        }
        let stream = crate::fs::aegisfs_security::serialize_security_table();
        let chunk_cap = crate::fs::aegisfs_security::SEC_META_BLOCK_PAYLOAD;
        let num_blocks = ((stream.len() + chunk_cap - 1) / chunk_cap).max(1);
        self.ensure_journal_capacity((num_blocks + 8).min(PFS4_JRNL_MAX_ENTRIES))?;
        let mut txn = self.bitmap_begin();
        let mut blks: alloc::vec::Vec<u64> = alloc::vec::Vec::with_capacity(num_blocks);
        for _ in 0..num_blocks {
            blks.push(self.txn_alloc(&mut txn)?);
        }
        for (i, &blk) in blks.iter().enumerate() {
            let start = i * chunk_cap;
            let end = (start + chunk_cap).min(stream.len());
            let payload = if start < stream.len() { &stream[start..end] } else { &[] };
            let next_blk = if i + 1 < blks.len() { blks[i + 1] } else { 0u64 };
            let mut page_buf = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            let page: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *page_buf).try_into().map_err(|_| "Page size mismatch")?;
            page.fill(0);
            page[0..8].copy_from_slice(&crate::fs::aegisfs_security::SEC_META_MAGIC);
            page[8..12].copy_from_slice(&crate::fs::aegisfs_security::SEC_META_VERSION.to_le_bytes());
            page[12..16].copy_from_slice(&(payload.len() as u32).to_le_bytes());
            page[16..24].copy_from_slice(&next_blk.to_le_bytes());
            let hdr_sz = crate::fs::aegisfs_security::SEC_META_BLOCK_HDR_SIZE;
            page[hdr_sz..hdr_sz + payload.len()].copy_from_slice(payload);
            let mut crc_buf = alloc::vec::Vec::with_capacity(24 + payload.len());
            crc_buf.extend_from_slice(&page[0..24]);
            crc_buf.extend_from_slice(payload);
            let c = crc32(&crc_buf);
            page[24..28].copy_from_slice(&c.to_le_bytes());
            self.write_fs_block(blk, &page)?;
        }
        self.flush_device()?;
        self.txn_finalize(&mut txn);
        let free = self.txn_free_count(&txn);
        let mut sb = self.build_updated_superblock_v4(free)?;
        let e4 = PFS4_EXT_OFFSET;
        sb[e4 + 112..e4 + 120].copy_from_slice(&blks[0].to_le_bytes());
        let crc = crc32(&sb[e4..e4 + 120]);
        sb[e4 + 120..e4 + 124].copy_from_slice(&crc.to_le_bytes());
        let mut entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> = alloc::vec::Vec::new();
        Self::txn_append_entries(&txn, &mut entries);
        entries.push((0, &sb));
        self.commit_metadata_tx(&entries)?;
        self.sec_meta_block = blks[0];
        Ok(blks[0])
    }

    /// Load and CRC32-verify persisted `aegisfs_security` metadata from disk into kernel RAM.
    pub fn load_security_metadata_v4(&mut self) -> Result<usize, &'static str> {
        if self.sec_meta_block == 0 {
            return Ok(0);
        }
        let mut stream: alloc::vec::Vec<u8> = alloc::vec::Vec::new();
        let mut cur = self.sec_meta_block;
        let mut visited = 0usize;
        let hdr_sz = crate::fs::aegisfs_security::SEC_META_BLOCK_HDR_SIZE;
        while cur != 0 && visited < 64 {
            if cur >= self.journal_start {
                return Err("Security metadata block out of bounds");
            }
            let mut page_buf = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            let page: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *page_buf).try_into().map_err(|_| "Page size mismatch")?;
            self.read_fs_block(cur, page)?;
            if &page[0..8] != &crate::fs::aegisfs_security::SEC_META_MAGIC {
                return Err("Invalid security metadata magic");
            }
            let plen = u32::from_le_bytes([page[12], page[13], page[14], page[15]]) as usize;
            if plen > crate::fs::aegisfs_security::SEC_META_BLOCK_PAYLOAD {
                return Err("Invalid security metadata payload length");
            }
            let stored_crc = u32::from_le_bytes([page[24], page[25], page[26], page[27]]);
            let mut crc_buf = alloc::vec::Vec::with_capacity(24 + plen);
            crc_buf.extend_from_slice(&page[0..24]);
            crc_buf.extend_from_slice(&page[hdr_sz..hdr_sz + plen]);
            if crc32(&crc_buf) != stored_crc {
                return Err("Security metadata CRC32 mismatch");
            }
            stream.extend_from_slice(&page[hdr_sz..hdr_sz + plen]);
            cur = u64::from_le_bytes([
                page[16], page[17], page[18], page[19],
                page[20], page[21], page[22], page[23],
            ]);
            visited += 1;
        }
        crate::fs::aegisfs_security::deserialize_security_table(&stream)
    }

    /// Persist all tracked per-block data checksums (`AF4CSUM1`) to chained 4 KiB blocks
    /// linked from superblock offset `PFS4_SB_CSUM_OFFSET` (`0x148`).
    pub fn flush_data_checksums_v4(&mut self) -> Result<u64, &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        if self.version != 4 {
            return Err("Data checksum persistence requires AegisFS v4");
        }
        let items = crate::fs::aegisfs_csum::snapshot_entries();
        let per_blk = crate::fs::aegisfs_csum::CSUM_ENTRIES_PER_BLOCK;
        let num_blocks = ((items.len() + per_blk - 1) / per_blk).max(1);
        self.ensure_journal_capacity((num_blocks + 8).min(PFS4_JRNL_MAX_ENTRIES))?;
        let mut txn = self.bitmap_begin();
        let mut blks: alloc::vec::Vec<u64> = alloc::vec::Vec::with_capacity(num_blocks);
        for _ in 0..num_blocks {
            blks.push(self.txn_alloc(&mut txn)?);
        }
        let hdr_sz = crate::fs::aegisfs_csum::CSUM_BLOCK_HDR_SIZE;
        let ent_sz = crate::fs::aegisfs_csum::CSUM_ENTRY_SIZE;
        for (i, &blk) in blks.iter().enumerate() {
            let start = i * per_blk;
            let end = (start + per_blk).min(items.len());
            let slice = if start < items.len() { &items[start..end] } else { &[] };
            let next_blk = if i + 1 < blks.len() { blks[i + 1] } else { 0u64 };
            let mut page_buf = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            let page: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *page_buf).try_into().map_err(|_| "Page size mismatch")?;
            page.fill(0);
            page[0..8].copy_from_slice(&crate::fs::aegisfs_csum::CSUM_MAGIC);
            page[8..12].copy_from_slice(&(slice.len() as u32).to_le_bytes());
            page[12..20].copy_from_slice(&next_blk.to_le_bytes());
            for (j, &(bnum, cval)) in slice.iter().enumerate() {
                let o = hdr_sz + j * ent_sz;
                page[o..o + 8].copy_from_slice(&bnum.to_le_bytes());
                page[o + 8..o + 12].copy_from_slice(&cval.to_le_bytes());
            }
            let payload_end = hdr_sz + slice.len() * ent_sz;
            let mut crc_buf = alloc::vec::Vec::with_capacity(20 + slice.len() * ent_sz);
            crc_buf.extend_from_slice(&page[0..20]);
            crc_buf.extend_from_slice(&page[hdr_sz..payload_end]);
            let c = crc32(&crc_buf);
            page[20..24].copy_from_slice(&c.to_le_bytes());
            self.write_fs_block(blk, &page)?;
        }
        self.flush_device()?;
        self.txn_finalize(&mut txn);
        let free = self.txn_free_count(&txn);
        let mut sb = self.build_updated_superblock_v4(free)?;
        let co = crate::fs::aegisfs_csum::PFS4_SB_CSUM_OFFSET;
        sb[co..co + 8].copy_from_slice(&crate::fs::aegisfs_csum::CSUM_MAGIC);
        sb[co + 8..co + 16].copy_from_slice(&blks[0].to_le_bytes());
        sb[co + 16..co + 20].copy_from_slice(&(items.len() as u32).to_le_bytes());
        let hcrc = crc32(&sb[co..co + 20]);
        sb[co + 20..co + 24].copy_from_slice(&hcrc.to_le_bytes());
        let mut entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> = alloc::vec::Vec::new();
        Self::txn_append_entries(&txn, &mut entries);
        entries.push((0, &sb));
        self.commit_metadata_tx(&entries)?;
        self.data_csum_block = blks[0];
        Ok(blks[0])
    }

    /// Load and CRC32-verify persisted per-block data checksums from disk.
    pub fn load_data_checksums_v4(&mut self) -> Result<usize, &'static str> {
        if self.data_csum_block == 0 {
            return Ok(0);
        }
        let mut loaded: alloc::vec::Vec<(u64, u32)> = alloc::vec::Vec::new();
        let mut cur = self.data_csum_block;
        let mut visited = 0usize;
        let hdr_sz = crate::fs::aegisfs_csum::CSUM_BLOCK_HDR_SIZE;
        let ent_sz = crate::fs::aegisfs_csum::CSUM_ENTRY_SIZE;
        while cur != 0 && visited < 256 {
            if cur >= self.journal_start {
                return Err("Data checksum block out of bounds");
            }
            let mut page_buf = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            let page: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *page_buf).try_into().map_err(|_| "Page size mismatch")?;
            self.read_fs_block(cur, page)?;
            if &page[0..8] != &crate::fs::aegisfs_csum::CSUM_MAGIC {
                return Err("Invalid data checksum block magic");
            }
            let cnt = u32::from_le_bytes([page[8], page[9], page[10], page[11]]) as usize;
            if cnt > crate::fs::aegisfs_csum::CSUM_ENTRIES_PER_BLOCK {
                return Err("Invalid data checksum entry count");
            }
            let stored_crc = u32::from_le_bytes([page[20], page[21], page[22], page[23]]);
            let mut crc_buf = alloc::vec::Vec::with_capacity(20 + cnt * ent_sz);
            crc_buf.extend_from_slice(&page[0..20]);
            crc_buf.extend_from_slice(&page[hdr_sz..hdr_sz + cnt * ent_sz]);
            if crc32(&crc_buf) != stored_crc {
                return Err("Data checksum block CRC32 mismatch");
            }
            for j in 0..cnt {
                let o = hdr_sz + j * ent_sz;
                let bnum = u64::from_le_bytes([
                    page[o], page[o + 1], page[o + 2], page[o + 3],
                    page[o + 4], page[o + 5], page[o + 6], page[o + 7],
                ]);
                let cval = u32::from_le_bytes([page[o + 8], page[o + 9], page[o + 10], page[o + 11]]);
                loaded.push((bnum, cval));
            }
            cur = u64::from_le_bytes([
                page[12], page[13], page[14], page[15],
                page[16], page[17], page[18], page[19],
            ]);
            visited += 1;
        }
        let n = loaded.len();
        crate::fs::aegisfs_csum::load_entries(loaded);
        Ok(n)
    }

    /// Scrub/verify a specific physical data block on disk against its recorded checksum.
    pub fn verify_data_block_v4(&mut self, block_idx: u64) -> Result<(), &'static str> {
        let mut page_buf = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let page: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *page_buf).try_into().map_err(|_| "Page size mismatch")?;
        self.read_fs_block(block_idx, page)?;
        crate::fs::aegisfs_csum::verify_block_checksum(block_idx, page)
    }

    /// Proactively scrub all checksummed physical data blocks directly from disk
    /// (bypassing the RAM block cache) to detect silent media bit-rot.
    pub fn scrub_data_blocks_v4(&mut self) -> (usize, usize, alloc::vec::Vec<u64>, usize) {
        let entries = crate::fs::aegisfs_csum::snapshot_entries();
        let mut checked = 0usize;
        let mut verified = 0usize;
        let mut corrupted = alloc::vec::Vec::new();
        let mut read_errors = 0usize;
        let Some(mut page_buf) = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) else {
            return (0, 0, corrupted, entries.len());
        };
        let Ok(page) = <&mut [u8; AFS2_BLOCK_SIZE]>::try_from(&mut *page_buf) else {
            return (0, 0, corrupted, entries.len());
        };
        for (block_idx, _) in entries {
            if block_idx >= self.total_blocks {
                read_errors += 1;
                continue;
            }
            let Some(sector_off) = block_idx.checked_mul(AFS2_SECTORS_PER_BLOCK) else {
                read_errors += 1;
                continue;
            };
            let Some(lba) = self.start_lba.checked_add(sector_off) else {
                read_errors += 1;
                continue;
            };
            if self.dev.read_blocks(lba, AFS2_SECTORS_PER_BLOCK as u32, page) != 0 {
                read_errors += 1;
                continue;
            }
            checked += 1;
            if crate::fs::aegisfs_csum::verify_block_checksum(block_idx, page).is_ok() {
                verified += 1;
            } else {
                corrupted.push(block_idx);
            }
        }
        (checked, verified, corrupted, read_errors)
    }

    /// Collect all blocks belonging to the `sec_meta_block` and `data_csum_block` metadata chains.
    fn collect_sec_and_csum_blocks_v4(&mut self, out: &mut alloc::collections::BTreeSet<u64>) {
        if self.inode_tree_root != 0 && self.inode_tree_root < self.journal_start {
            out.insert(self.inode_tree_root);
            if let Some(mut l1_buf) = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                if let Ok(l1) = <&mut [u8; AFS2_BLOCK_SIZE]>::try_from(&mut *l1_buf) {
                    if self.read_fs_block(self.inode_tree_root, l1).is_ok() {
                        for i in 0..PFS4_PTRS_PER_BLOCK {
                            let l2_blk = u64::from_le_bytes([
                                l1[i * 8], l1[i * 8 + 1], l1[i * 8 + 2], l1[i * 8 + 3],
                                l1[i * 8 + 4], l1[i * 8 + 5], l1[i * 8 + 6], l1[i * 8 + 7],
                            ]);
                            if l2_blk == 0 || l2_blk >= self.journal_start || !out.insert(l2_blk) {
                                continue;
                            }
                            if let Some(mut l2_buf) = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                                if let Ok(l2) = <&mut [u8; AFS2_BLOCK_SIZE]>::try_from(&mut *l2_buf) {
                                    if self.read_fs_block(l2_blk, l2).is_ok() {
                                        for j in 0..PFS4_PTRS_PER_BLOCK {
                                            let l3_blk = u64::from_le_bytes([
                                                l2[j * 8], l2[j * 8 + 1], l2[j * 8 + 2], l2[j * 8 + 3],
                                                l2[j * 8 + 4], l2[j * 8 + 5], l2[j * 8 + 6], l2[j * 8 + 7],
                                            ]);
                                            if l3_blk != 0 && l3_blk < self.journal_start {
                                                out.insert(l3_blk);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut cur = self.sec_meta_block;
        let mut steps = 0usize;
        while cur != 0 && cur < self.journal_start && steps < 64 {
            if !out.insert(cur) {
                break;
            }
            let Some(mut page_buf) = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) else { break; };
            let Ok(page): Result<&mut [u8; AFS2_BLOCK_SIZE], _> = (&mut *page_buf).try_into() else { break; };
            if self.read_fs_block(cur, page).is_err()
                || &page[0..8] != &crate::fs::aegisfs_security::SEC_META_MAGIC
            {
                break;
            }
            cur = u64::from_le_bytes([
                page[16], page[17], page[18], page[19],
                page[20], page[21], page[22], page[23],
            ]);
            steps += 1;
        }
        cur = self.data_csum_block;
        steps = 0;
        while cur != 0 && cur < self.journal_start && steps < 256 {
            if !out.insert(cur) {
                break;
            }
            let Some(mut page_buf) = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) else { break; };
            let Ok(page): Result<&mut [u8; AFS2_BLOCK_SIZE], _> = (&mut *page_buf).try_into() else { break; };
            if self.read_fs_block(cur, page).is_err()
                || &page[0..8] != &crate::fs::aegisfs_csum::CSUM_MAGIC
            {
                break;
            }
            cur = u64::from_le_bytes([
                page[12], page[13], page[14], page[15],
                page[16], page[17], page[18], page[19],
            ]);
            steps += 1;
        }
    }

    fn dir_next_block(buf: &[u8; AFS2_BLOCK_SIZE]) -> u64 {
        if &buf[PFS4_DIR_USABLE_BYTES..PFS4_DIR_USABLE_BYTES + 8] == &PFS4_DIR_CHAIN_MAGIC {
            u64::from_le_bytes(
                buf[PFS4_DIR_USABLE_BYTES + 8..AFS2_BLOCK_SIZE]
                    .try_into()
                    .unwrap(),
            )
        } else {
            0
        }
    }

    fn set_dir_next_block(buf: &mut [u8; AFS2_BLOCK_SIZE], next_blk: u64) {
        buf[PFS4_DIR_USABLE_BYTES..PFS4_DIR_USABLE_BYTES + 8]
            .copy_from_slice(&PFS4_DIR_CHAIN_MAGIC);
        buf[PFS4_DIR_USABLE_BYTES + 8..AFS2_BLOCK_SIZE]
            .copy_from_slice(&next_blk.to_le_bytes());
    }

    /// Walk all linked directory blocks starting at `start` (with cycle detection).
    fn dir_chain_blocks_from(&mut self, start: u64) -> Result<alloc::vec::Vec<u64>, &'static str> {
        let mut out = alloc::vec::Vec::new();
        let mut cur = start;
        let mut page = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        while cur != 0 {
            if cur >= self.journal_start || out.contains(&cur) || out.len() >= 1024 {
                return Err("Directory chain cycle or invalid block");
            }
            out.push(cur);
            if self.version != 4 {
                break;
            }
            self.read_fs_block(cur, (&mut *page).try_into().unwrap())?;
            cur = Self::dir_next_block((&page[..]).try_into().unwrap());
        }
        Ok(out)
    }

    /// Dynamically double the AegisFS v4 inode table (up to `PFS4_MAX_INODE_BLOCKS` = 65,536 inodes).
    pub fn grow_inode_table_v4(&mut self) -> Result<u32, &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        if self.version != 4 {
            return Err("Dynamic inode growth requires AegisFS v4");
        }
        let old_count = self.inode_block_count;
        if old_count >= PFS4_MAX_INODE_BLOCKS {
            return Err("Inode table reached maximum capacity");
        }
        let new_count = (old_count.saturating_mul(2)).min(PFS4_MAX_INODE_BLOCKS);
        self.ensure_journal_capacity(16)?;
        let mut txn = self.bitmap_begin();
        let new_start = self.txn_alloc_contiguous(&mut txn, new_count)?;
        let mut scratch =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        for i in 0..old_count {
            let sbuf: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *scratch).try_into().unwrap();
            self.read_fs_block(self.inode_start + i, sbuf)?;
            self.write_fs_block(new_start + i, sbuf)?;
        }
        let zero = [0u8; AFS2_BLOCK_SIZE];
        for i in old_count..new_count {
            self.write_fs_block(new_start + i, &zero)?;
        }
        self.flush_device()?;
        // Clear old inode blocks in live bitmap (snapshots keep them pinned via union mask).
        self.txn_clear_range(&mut txn, self.inode_start, old_count)?;
        self.txn_finalize(&mut txn);
        let free = self.txn_free_count(&txn);
        let mut sb = self.build_updated_superblock_v4(free)?;
        Self::patch_sb_ext4(
            &mut sb,
            self.features,
            self.total_blocks,
            free,
            self.journal_start,
            self.journal_blocks,
            self.bitmap_dir_root,
            new_start,
            new_count,
            self.root_block,
            self.snap_table_block,
            self.snap_descs.len() as u64,
            self.generation,
        );
        let mut entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> = alloc::vec::Vec::new();
        Self::txn_append_entries(&txn, &mut entries);
        entries.push((0, &sb));
        self.commit_metadata_tx(&entries)?;
        self.inode_start = new_start;
        self.inode_block_count = new_count;
        Ok(self.max_inodes())
    }

    /// Insert a new dirent across the dynamic directory chain, automatically
    /// allocating & chaining a new 4 KiB directory block when the tail is full.
    fn commit_new_dirent_v4(
        &mut self,
        new_ino: u32,
        clean: &str,
        ftype: u8,
        target_blk: u64,
        inode_block: &[u8; AFS2_BLOCK_SIZE],
    ) -> Result<(), &'static str> {
        let b = clean.as_bytes();
        let name_len = b.len();
        let rec_len = ((8 + name_len + 3) & !3) as u16;
        let chain = self.dir_chain_blocks_from(self.root_block)?;
        let limit = if self.version == 4 {
            PFS4_DIR_USABLE_BYTES
        } else {
            AFS2_BLOCK_SIZE
        };
        let mut dir_block = [0u8; AFS2_BLOCK_SIZE];
        for &dblk in &chain {
            self.read_fs_block(dblk, &mut dir_block)?;
            let mut off = 0usize;
            while off + (rec_len as usize) <= limit {
                let ino = u32::from_le_bytes(dir_block[off..off + 4].try_into().unwrap());
                let cur_rec_len =
                    u16::from_le_bytes(dir_block[off + 4..off + 6].try_into().unwrap()) as usize;
                if (cur_rec_len == 0 && off + rec_len as usize <= limit)
                    || (ino == 0 && cur_rec_len >= rec_len as usize)
                {
                    let write_rec_len = if cur_rec_len >= rec_len as usize {
                        cur_rec_len as u16
                    } else {
                        rec_len
                    };
                    dir_block[off..off + 4].copy_from_slice(&new_ino.to_le_bytes());
                    dir_block[off + 4..off + 6].copy_from_slice(&write_rec_len.to_le_bytes());
                    dir_block[off + 6] = name_len as u8;
                    dir_block[off + 7] = ftype;
                    dir_block[off + 8..off + (write_rec_len as usize)].fill(0);
                    dir_block[off + 8..off + 8 + name_len].copy_from_slice(b);
                    self.commit_metadata_tx(&[
                        (target_blk, inode_block),
                        (dblk, &dir_block),
                    ])?;
                    crate::fs::aegisfs_scale::dir_index_insert(self.dir_index_tag(), clean, new_ino);
                    return Ok(());
                }
                if cur_rec_len < 8 || cur_rec_len % 4 != 0 || cur_rec_len > limit - off {
                    break;
                }
                off += cur_rec_len;
            }
        }
        if self.version != 4 {
            return Err("Root directory full");
        }
        // Dynamically allocate and chain a new 4 KiB directory block.
        let tail_blk = *chain.last().ok_or("Empty directory chain")?;
        self.ensure_journal_capacity(16)?;
        let mut txn = self.bitmap_begin();
        let new_dir_blk = self.txn_alloc(&mut txn)?;
        let mut tail_dir = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(tail_blk, &mut tail_dir)?;
        Self::set_dir_next_block(&mut tail_dir, new_dir_blk);
        let mut new_dir = [0u8; AFS2_BLOCK_SIZE];
        new_dir[0..4].copy_from_slice(&new_ino.to_le_bytes());
        new_dir[4..6].copy_from_slice(&rec_len.to_le_bytes());
        new_dir[6] = name_len as u8;
        new_dir[7] = ftype;
        new_dir[8..8 + name_len].copy_from_slice(b);
        self.txn_finalize(&mut txn);
        let free = self.txn_free_count(&txn);
        let sb = self.build_updated_superblock_v4(free)?;
        let mut entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> = alloc::vec::Vec::new();
        Self::txn_append_entries(&txn, &mut entries);
        entries.push((target_blk, inode_block));
        entries.push((tail_blk, &tail_dir));
        entries.push((new_dir_blk, &new_dir));
        entries.push((0, &sb));
        self.commit_metadata_tx(&entries)?;
        crate::fs::aegisfs_scale::dir_index_insert(self.dir_index_tag(), clean, new_ino);
        Ok(())
    }

    pub fn lookup(&mut self, filename: &str) -> Option<u32> {
        let filename = filename.trim_start_matches('/');
        let tag = self.dir_index_tag();
        if let Some(hit) = crate::fs::aegisfs_scale::dir_index_lookup(tag, filename) {
            return Some(hit);
        }
        let max_ino = self.materialized_inodes();
        let chain = self.dir_chain_blocks_from(self.root_block).ok()?;
        let limit = if self.version == 4 {
            PFS4_DIR_USABLE_BYTES
        } else {
            AFS2_BLOCK_SIZE
        };
        let mut dir_block = [0u8; AFS2_BLOCK_SIZE];
        for dblk in chain {
            if self.read_fs_block(dblk, &mut dir_block).is_err() {
                return None;
            }
            let mut off = 0;
            while off + 8 <= limit {
                let ino = u32::from_le_bytes(dir_block[off..off + 4].try_into().unwrap());
                let rec_len =
                    u16::from_le_bytes(dir_block[off + 4..off + 6].try_into().unwrap()) as usize;
                let name_len = dir_block[off + 6] as usize;

                if rec_len == 0
                    || rec_len < 8 + name_len
                    || rec_len % 4 != 0
                    || rec_len > limit - off
                {
                    break;
                }
                if ino != 0 && ino < max_ino && name_len > 0 && name_len <= rec_len - 8 {
                    let name = &dir_block[off + 8..off + 8 + name_len];
                    if name == filename.as_bytes() {
                        crate::fs::aegisfs_scale::dir_index_insert(tag, filename, ino);
                        return Some(ino);
                    }
                }

                off += rec_len;
            }
        }
        None
    }

    pub fn get_file_size(&mut self, inode: u32) -> Option<usize> {
        if inode == 0 || inode >= self.max_inodes() {
            return None;
        }
        let blk_idx = self.inode_start + (inode / 32) as u64;
        let ino_off = ((inode % 32) * 128) as usize;
        let mut inode_block = [0u8; AFS2_BLOCK_SIZE];
        if self.read_fs_block(blk_idx, &mut inode_block).is_err() {
            return None;
        }
        let size_bytes =
            u64::from_le_bytes(inode_block[ino_off + 8..ino_off + 16].try_into().unwrap()) as usize;
        Some(size_bytes)
    }

    pub fn metadata(&mut self, filename: &str) -> Option<AegisFsMetadata> {
        let inode = self.lookup(filename)?;
        if inode == 0 || inode >= self.max_inodes() { return None; }
        let block = self.inode_start + (inode / 32) as u64 as u64;
        let offset = ((inode % 32) * 128) as usize;
        let mut bytes = [0; AFS2_BLOCK_SIZE];
        self.read_fs_block(block, &mut bytes).ok()?;
        Some(AegisFsMetadata {
            mode: u16::from_le_bytes(bytes[offset..offset + 2].try_into().ok()?),
            uid: u16::from_le_bytes(bytes[offset + 2..offset + 4].try_into().ok()?),
            gid: u16::from_le_bytes(bytes[offset + 4..offset + 6].try_into().ok()?),
            size: u64::from_le_bytes(bytes[offset + 8..offset + 16].try_into().ok()?) as usize,
        })
    }

    /// Raw dirent presence scan for L3: unlike `lookup`, matching does not
    /// filter on inode validity, and read/malformed-directory failures are
    /// errors rather than absence. Used to distinguish a genuinely missing
    /// destination from a corrupt/unreadable existing one.
    fn dirent_exists(&mut self, filename: &str) -> Result<bool, &'static str> {
        let filename = filename.trim_start_matches('/');
        let chain = self.dir_chain_blocks_from(self.root_block)?;
        let limit = if self.version == 4 { PFS4_DIR_USABLE_BYTES } else { AFS2_BLOCK_SIZE };
        let mut dir_block = [0u8; AFS2_BLOCK_SIZE];
        for &dblk in &chain {
            self.read_fs_block(dblk, &mut dir_block)?;
            let mut off = 0;
            while off + 8 <= limit {
                let rec_len =
                    u16::from_le_bytes(dir_block[off + 4..off + 6].try_into().unwrap()) as usize;
                let name_len = dir_block[off + 6] as usize;
                if rec_len == 0 {
                    break;
                }
                if rec_len < 8 + name_len || rec_len % 4 != 0 || rec_len > limit - off {
                    return Err("Invalid root directory entry");
                }
                let ino = u32::from_le_bytes(dir_block[off..off + 4].try_into().unwrap());
                if ino != 0 && name_len > 0 && name_len <= rec_len - 8
                    && &dir_block[off + 8..off + 8 + name_len] == filename.as_bytes()
                {
                    return Ok(true);
                }
                off += rec_len;
            }
        }
        Ok(false)
    }

    pub fn set_owner(&mut self, filename: &str, uid: u16, gid: u16) -> Result<(), &'static str> {
        if self.read_only { return Err("Filesystem is mounted read-only"); }
        let inode = self.lookup(filename).ok_or("File not found")?;
        let block = self.inode_start + (inode / 32) as u64 as u64;
        let offset = ((inode % 32) * 128) as usize;
        let mut bytes = [0; AFS2_BLOCK_SIZE];
        self.read_fs_block(block, &mut bytes)?;
        bytes[offset + 2..offset + 4].copy_from_slice(&uid.to_le_bytes());
        bytes[offset + 4..offset + 6].copy_from_slice(&gid.to_le_bytes());
        Self::stamp_inode_crc(&mut bytes, offset);
        self.commit_metadata_tx(&[(block, &bytes)])
    }

    pub fn set_mode(&mut self, filename: &str, mode: u16) -> Result<(), &'static str> {
        if self.read_only { return Err("Filesystem is mounted read-only"); }
        let inode = self.lookup(filename).ok_or("File not found")?;
        let block = self.inode_start + (inode / 32) as u64 as u64;
        let offset = ((inode % 32) * 128) as usize;
        let mut bytes = [0; AFS2_BLOCK_SIZE];
        self.read_fs_block(block, &mut bytes)?;
        let kind = u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap()) & 0xF000;
        bytes[offset..offset + 2].copy_from_slice(&(kind | (mode & 0o7777)).to_le_bytes());
        Self::stamp_inode_crc(&mut bytes, offset);
        self.commit_metadata_tx(&[(block, &bytes)])
    }

    pub fn chown_prefix(&mut self, prefix: &str, uid: u16, gid: u16) -> Result<usize, &'static str> {
        if self.read_only { return Err("Filesystem is mounted read-only"); }
        let chain = self.dir_chain_blocks_from(self.root_block)?;
        let limit = if self.version == 4 { PFS4_DIR_USABLE_BYTES } else { AFS2_BLOCK_SIZE };
        let max_inodes = (self.inode_block_count * 32).min(u32::MAX as u64) as u32;
        let mut directory = [0; AFS2_BLOCK_SIZE];
        let mut changed = 0;
        for &dblk in &chain {
            self.read_fs_block(dblk, &mut directory)?;
            let mut offset = 0usize;
            while offset + 8 <= limit {
                let inode = u32::from_le_bytes(directory[offset..offset + 4].try_into().unwrap());
                let record_len = u16::from_le_bytes(directory[offset + 4..offset + 6].try_into().unwrap()) as usize;
                let name_len = directory[offset + 6] as usize;
                if record_len == 0 { break; }
                if record_len < 8 || record_len % 4 != 0 || record_len > limit - offset {
                    return Err("Invalid root directory entry");
                }
                if inode != 0 && name_len <= record_len - 8 {
                    let name = core::str::from_utf8(&directory[offset + 8..offset + 8 + name_len])
                        .map_err(|_| "Invalid root directory name")?;
                    let child = name.strip_prefix(prefix).and_then(|tail| tail.strip_prefix('/')).is_some();
                    if (name == prefix || child) && inode < max_inodes {
                        let block = self.inode_start + (inode / 32) as u64;
                        let inode_offset = ((inode % 32) * 128) as usize;
                        let mut inode_data = [0; AFS2_BLOCK_SIZE];
                        self.read_fs_block(block, &mut inode_data)?;
                        inode_data[inode_offset + 2..inode_offset + 4].copy_from_slice(&uid.to_le_bytes());
                        inode_data[inode_offset + 4..inode_offset + 6].copy_from_slice(&gid.to_le_bytes());
                        let kind = u16::from_le_bytes(inode_data[inode_offset..inode_offset + 2].try_into().unwrap()) & 0xF000;
                        let private_mode = if kind == 0x4000 { 0o700 } else { 0o600 };
                        inode_data[inode_offset..inode_offset + 2].copy_from_slice(&(kind | private_mode).to_le_bytes());
                        Self::stamp_inode_crc(&mut inode_data, inode_offset);
                        self.commit_metadata_tx(&[(block, &inode_data)])?;
                        changed += 1;
                    }
                }
                offset += record_len;
            }
        }
        Ok(changed)
    }

    /// Read `out.len()` bytes of a file's physical stream (used for
    /// compressed files, whose blocks hold stream chunks, not logical
    /// blocks). Pointer resolution mirrors read_file_at's validation.
    fn read_physical_span(&mut self, ino: u32, stored_len: usize, out: &mut [u8]) -> bool {
        let blk_idx = self.inode_start + (ino / 32) as u64 as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut iblock = [0u8; AFS2_BLOCK_SIZE];
        if self.read_fs_block(blk_idx, &mut iblock).is_err() {
            return false;
        }
        let phys_blocks = stored_len.div_ceil(AFS2_BLOCK_SIZE);
        if iblock[ino_off + 0x64] >= 2 {
            // Tree-mapped compressed stream: resolve each physical index.
            let root = Self::tree_root_of(&iblock, ino_off);
            let mut written = 0usize;
            let mut block_page =
                match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                    Some(pg) => pg,
                    None => return false,
                };
            // PF-01: compressed stream blocks get the same leaf
            // validation as plain tree reads (range + metadata alias
            // + live allocation).
            let meta = match self.v4_meta_set() {
                Ok(m) => m,
                Err(_) => return false,
            };
            // Cross-inode ownership (same rule as plain tree reads).
            let others = match self.referenced_by_others_v4(ino) {
                Ok(o) => o,
                Err(_) => return false,
            };
            let mut seg_cache: Option<(u64, crate::mm::pmm::PageBuffer)> = None;
            for phys in 0..phys_blocks {
                let ptr = match self.tree_resolve(root, phys as u64, &meta) {
                    Ok(p) => p,
                    Err(_) => return false,
                };
                let idx_o = others.partition_point(|&(s, l)| s + l <= ptr);
                let owned_by_other = idx_o < others.len() && others[idx_o].0 <= ptr;
                if ptr == 0
                    || !self.valid_data_block(ptr)
                    || meta.contains(&ptr)
                    || owned_by_other
                    || !self
                        .v4_live_block_allocated(ptr, &mut seg_cache)
                        .unwrap_or(false)
                {
                    return false;
                }
                let block: &mut [u8; AFS2_BLOCK_SIZE] =
                    (&mut *block_page).try_into().unwrap();
                if self.read_fs_block(ptr, block).is_err() {
                    return false;
                }
                let n = (stored_len - written).min(AFS2_BLOCK_SIZE).min(out.len() - written);
                out[written..written + n].copy_from_slice(&block[..n]);
                written += n;
            }
            return written == out.len();
        }
        let mut written = 0usize;
        let mut block_page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
            Some(pg) => pg,
            None => return false,
        };
        let mut scratch_page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
            Some(pg) => pg,
            None => return false,
        };
        let block: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *block_page).try_into().unwrap();
        for phys in 0..phys_blocks {
            let ptr = if phys < AFS2_DIRECT_BLOCKS {
                let p = ino_off + 0x2C + phys * 4;
                u32::from_le_bytes(iblock[p..p + 4].try_into().unwrap()) as u64
            } else if phys < AFS2_SINGLE_END {
                let table = u32::from_le_bytes(iblock[ino_off + 0x5C..ino_off + 0x60].try_into().unwrap()) as u64;
                if !self.valid_data_block(table) {
                    return false;
                }
                let tbl: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *scratch_page).try_into().unwrap();
                if self.read_fs_block(table, tbl).is_err() {
                    return false;
                }
                let p = (phys - AFS2_DIRECT_BLOCKS) * 4;
                u32::from_le_bytes(tbl[p..p + 4].try_into().unwrap()) as u64
            } else {
                let root = u32::from_le_bytes(iblock[ino_off + 0x60..ino_off + 0x64].try_into().unwrap()) as u64;
                if !self.valid_data_block(root) {
                    return false;
                }
                let roots: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *scratch_page).try_into().unwrap();
                if self.read_fs_block(root, roots).is_err() {
                    return false;
                }
                let idx = phys - AFS2_SINGLE_END;
                let group = idx / AFS2_INDIRECT_POINTERS;
                let rp = group * 4;
                let leaf = u32::from_le_bytes(roots[rp..rp + 4].try_into().unwrap()) as u64;
                if !self.valid_data_block(leaf) {
                    return false;
                }
                let tbl: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *scratch_page).try_into().unwrap();
                if self.read_fs_block(leaf, tbl).is_err() {
                    return false;
                }
                let p = (idx % AFS2_INDIRECT_POINTERS) * 4;
                u32::from_le_bytes(tbl[p..p + 4].try_into().unwrap()) as u64
            };
            if !self.valid_data_block(ptr) || self.read_fs_block(ptr, block).is_err() {
                return false;
            }
            let n = (stored_len - written).min(AFS2_BLOCK_SIZE).min(out.len() - written);
            out[written..written + n].copy_from_slice(&block[..n]);
            written += n;
        }
        written == out.len()
    }

    /// Decompress a flagged file's full logical contents. Validates stream
    /// header, original length vs inode size, and content CRC.
    fn read_compressed_logical(
        &mut self,
        ino: u32,
    ) -> Option<(crate::mm::pmm::PageBuffer, usize)> {
        let blk_idx = self.inode_start + (ino / 32) as u64 as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut iblock_page = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE)?;
        let iblock: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *iblock_page).try_into().unwrap();
        if self.read_fs_block(blk_idx, iblock).is_err() {
            return None;
        }
        let comp_flag = iblock[ino_off + 0x64];
        if comp_flag != AFS_COMP_FLAG && comp_flag != 3 {
            return None;
        }
        let stored_len = u32::from_le_bytes(iblock[ino_off + 0x68..ino_off + 0x6C].try_into().unwrap()) as usize;
        let size = u64::from_le_bytes(iblock[ino_off + 8..ino_off + 16].try_into().unwrap()) as usize;
        // Reader policy == writer policy: logical content is capped at
        // AFS_COMP_MAX_LOGICAL and the stored stream at the largest stream
        // the compressor can emit for that logical size. A corrupt or
        // forged inode therefore cannot force oversized allocations.
        if stored_len < AFS_COMP_HEADER || stored_len > AFS_COMP_MAX_STREAM || size > AFS_COMP_MAX_LOGICAL {
            return None;
        }
        let mut stream = crate::mm::pmm::PageBuffer::new(stored_len)?;
        if !self.read_physical_span(ino, stored_len, &mut stream[..stored_len]) {
            return None;
        }
        if &stream[0..4] != AFS_COMP_MAGIC {
            return None;
        }
        let orig_len = u32::from_le_bytes(stream[4..8].try_into().unwrap()) as usize;
        let orig_crc = u32::from_le_bytes(stream[8..12].try_into().unwrap());
        if orig_len != size {
            return None;
        }
        let mut out = crate::mm::pmm::PageBuffer::new(size.max(1))?;
        if lz_decompress(&stream[AFS_COMP_HEADER..stored_len], &mut out[..size])? != size {
            return None;
        }
        if crc32(&out[..size]) != orig_crc {
            return None;
        }
        Some((out, size))
    }

    pub fn read_file_at(&mut self, inode: u32, offset: usize, buf: &mut [u8]) -> usize {
        if inode == 0 || inode >= self.materialized_inodes() || buf.is_empty() {
            return 0;
        }

        let blk_idx = self.inode_start + (inode / 32) as u64;
        let ino_off = ((inode % 32) * 128) as usize;

        let mut inode_block = [0u8; AFS2_BLOCK_SIZE];
        if self.read_fs_block(blk_idx, &mut inode_block).is_err() {
            return 0;
        }

        let size_bytes =
            u64::from_le_bytes(inode_block[ino_off + 8..ino_off + 16].try_into().unwrap()) as usize;

        if offset >= size_bytes {
            return 0;
        }

        if inode_block[ino_off + 0x64] == 2 {
            let root = Self::tree_root_of(&inode_block, ino_off);
            return self.tree_read_range(inode, root, size_bytes as u64, offset, buf);
        }
        if inode_block[ino_off + 0x64] == AFS_COMP_FLAG || inode_block[ino_off + 0x64] == 3 {
            let Some((page, logical_len)) = self.read_compressed_logical(inode) else {
                return 0;
            };
            if offset >= logical_len {
                return 0;
            }
            let n = buf.len().min(logical_len - offset);
            buf[..n].copy_from_slice(&page[offset..offset + n]);
            return n;
        }

        let total_file_blocks = size_bytes.saturating_add(AFS2_BLOCK_SIZE - 1) / AFS2_BLOCK_SIZE;
        let mut bytes_copied = 0;
        let mut block_buf = [0u8; AFS2_BLOCK_SIZE];
        let mut indirect_buf = [0u8; AFS2_BLOCK_SIZE];
        let mut loaded_group = None;
        let indirect_blk = u32::from_le_bytes(
            inode_block[ino_off + 0x5C..ino_off + 0x60]
                .try_into()
                .unwrap(),
        ) as u64;
        let double_indirect = u32::from_le_bytes(
            inode_block[ino_off + 0x60..ino_off + 0x64].try_into().unwrap(),
        ) as u64;

        for i in offset / AFS2_BLOCK_SIZE..total_file_blocks.min(AFS2_MAX_FILE_BLOCKS) {
            if bytes_copied >= buf.len() {
                break;
            }
            let blk_start = i * AFS2_BLOCK_SIZE;
            let blk_end = blk_start + AFS2_BLOCK_SIZE;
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

            let data_blk = if i < AFS2_DIRECT_BLOCKS {
                let ptr_off = ino_off + 0x2C + i * 4;
                u32::from_le_bytes(inode_block[ptr_off..ptr_off + 4].try_into().unwrap()) as u64
            } else {
                let (group, index) = if i < AFS2_SINGLE_END {
                    (0, i - AFS2_DIRECT_BLOCKS)
                } else {
                    let index = i - AFS2_SINGLE_END;
                    (1 + index / AFS2_INDIRECT_POINTERS, index % AFS2_INDIRECT_POINTERS)
                };
                if loaded_group != Some(group) {
                    let leaf = if group == 0 {
                        indirect_blk
                    } else {
                        if !self.valid_data_block(double_indirect) || self.read_fs_block(double_indirect, &mut indirect_buf).is_err() {
                            break;
                        }
                        let pointer = (group - 1) * size_of::<u32>();
                        u32::from_le_bytes(indirect_buf[pointer..pointer + 4].try_into().unwrap()) as u64
                    };
                    if !self.valid_data_block(leaf) || self.read_fs_block(leaf, &mut indirect_buf).is_err() {
                        break;
                    }
                    loaded_group = Some(group);
                }
                let pointer = index * size_of::<u32>();
                u32::from_le_bytes(indirect_buf[pointer..pointer + 4].try_into().unwrap()) as u64
            };
            if !self.valid_data_block(data_blk) {
                break;
            }

            if self.read_fs_block(data_blk, &mut block_buf).is_ok() {
                let off_in_blk = current_pos - blk_start;
                let avail_in_blk = AFS2_BLOCK_SIZE - off_in_blk;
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
        let max_ino = self.materialized_inodes();
        let chain = match self.dir_chain_blocks_from(self.root_block) {
            Ok(c) => c,
            Err(_) => return,
        };
        let limit = if self.version == 4 {
            PFS4_DIR_USABLE_BYTES
        } else {
            AFS2_BLOCK_SIZE
        };
        let mut dir_block = [0u8; AFS2_BLOCK_SIZE];
        for dblk in chain {
            if self.read_fs_block(dblk, &mut dir_block).is_err() {
                return;
            }
            let mut off = 0;
            while off + 8 <= limit {
                let ino = u32::from_le_bytes(dir_block[off..off + 4].try_into().unwrap());
                let rec_len =
                    u16::from_le_bytes(dir_block[off + 4..off + 6].try_into().unwrap()) as usize;
                let name_len = dir_block[off + 6] as usize;
                let ftype = dir_block[off + 7];

                if rec_len == 0
                    || rec_len < 8 + name_len
                    || rec_len % 4 != 0
                    || rec_len > limit - off
                {
                    break;
                }
                if ino != 0 && ino < max_ino && name_len > 0 && name_len <= rec_len - 8 {
                    if let Ok(name_str) =
                        core::str::from_utf8(&dir_block[off + 8..off + 8 + name_len])
                    {
                        if name_str != "." && name_str != ".." {
                            let blk_idx = self.inode_start + (ino / 32) as u64;
                            let ino_off = ((ino % 32) * 128) as usize;
                            let mut inode_block = [0u8; AFS2_BLOCK_SIZE];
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
        let max_name = if self.version == 4 { PFS4_MAX_FILENAME_LEN } else { 55 };
        if clean.len() > max_name {
            return Err("Filename exceeds the AegisFS name limit");
        }
        if let Some(existing) = self.lookup(clean) {
            return Ok(existing);
        }

        // Find free inode across dynamic inode table; auto-grow on v4 if full.
        let mut free_ino = None;
        let mut target_blk = 0;
        let mut target_ino_off = 0;
        let mut inode_block = [0u8; AFS2_BLOCK_SIZE];

        for _attempt in 0..2 {
            let limit_ino = self.materialized_inodes();
            for ino in 2..limit_ino {
                let blk = self.inode_start + (ino / 32) as u64;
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
            if free_ino.is_some() || self.version != 4 {
                break;
            }
            let _ = self.grow_inode_table_v4();
        }

        let new_ino: u32 = free_ino.ok_or("No free inodes available")?;

        // Initialize regular inode and commit inode + dynamic dirent chain atomically.
        inode_block[target_ino_off..target_ino_off + 128].fill(0);
        inode_block[target_ino_off..target_ino_off + 2]
            .copy_from_slice(&(0x8000u16 | (mode & 0o7777)).to_le_bytes());
        inode_block[target_ino_off + 2..target_ino_off + 4].copy_from_slice(&uid.to_le_bytes());
        inode_block[target_ino_off + 4..target_ino_off + 6].copy_from_slice(&gid.to_le_bytes());
        inode_block[target_ino_off + 6..target_ino_off + 8].copy_from_slice(&1u16.to_le_bytes());
        inode_block[target_ino_off + 8..target_ino_off + 16].copy_from_slice(&0u64.to_le_bytes());
        if self.version == 4 {
            inode_block[target_ino_off + 0x64] = 2;
        }
        inode_block[target_ino_off + 0x6C..target_ino_off + 0x70]
            .copy_from_slice(&(self.generation as u32).to_le_bytes());
        Self::stamp_inode_crc(&mut inode_block, target_ino_off);

        self.commit_new_dirent_v4(new_ino, clean, 1, target_blk, &inode_block)?;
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
            return Err("Directory path exceeds the AegisFS limit");
        }
        if self.lookup(clean).is_some() {
            return Err("Directory already exists");
        }

        // Find free inode across dynamic inode table; auto-grow on v4 if full.
        let mut free_ino = None;
        let mut target_blk = 0;
        let mut target_ino_off = 0;
        let mut inode_block = [0u8; AFS2_BLOCK_SIZE];

        for _attempt in 0..2 {
            let limit_ino = self.materialized_inodes();
            for ino in 2..limit_ino {
                let blk = self.inode_start + (ino / 32) as u64;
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
            if free_ino.is_some() || self.version != 4 {
                break;
            }
            let _ = self.grow_inode_table_v4();
        }

        let new_ino: u32 = free_ino.ok_or("No free inodes available")?;

        // Initialize directory inode and commit into the (possibly chained) root directory.
        inode_block[target_ino_off..target_ino_off + 128].fill(0);
        inode_block[target_ino_off..target_ino_off + 2]
            .copy_from_slice(&(0x4000u16 | (mode & 0o7777)).to_le_bytes());
        inode_block[target_ino_off + 2..target_ino_off + 4].copy_from_slice(&uid.to_le_bytes());
        inode_block[target_ino_off + 4..target_ino_off + 6].copy_from_slice(&gid.to_le_bytes());
        inode_block[target_ino_off + 6..target_ino_off + 8].copy_from_slice(&2u16.to_le_bytes());
        inode_block[target_ino_off + 8..target_ino_off + 16]
            .copy_from_slice(&(AFS2_BLOCK_SIZE as u64).to_le_bytes());
        inode_block[target_ino_off + 0x6C..target_ino_off + 0x70]
            .copy_from_slice(&(self.generation as u32).to_le_bytes());
        Self::stamp_inode_crc(&mut inode_block, target_ino_off);

        self.commit_new_dirent_v4(new_ino, clean, 2, target_blk, &inode_block)?;
        Ok(new_ino)
    }

    pub fn rmdir(&mut self, dirname: &str) -> Result<(), &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        let clean = dirname.trim_start_matches('/').trim_end_matches('/');
        let ino = self.lookup(clean).ok_or("Directory not found")?;
        if ino == AFS2_ROOT_INODE {
            return Err("Cannot remove the root directory");
        }

        // Read inode to verify it is a directory
        let blk_idx = self.inode_start + (ino / 32) as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut inode_block = [0u8; AFS2_BLOCK_SIZE];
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

        let mut dir_block = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(self.root_block, &mut dir_block)?;
        let (offset, len) = Self::find_dirent(&dir_block, ino)?;
        Self::clear_dirent(&mut dir_block, offset, len);
        inode_block[ino_off..ino_off + 128].fill(0);
        self.commit_metadata_tx(&[
            (self.root_block, &dir_block),
            (blk_idx, &inode_block),
        ])?;
        Ok(())
    }

    pub fn write_file(&mut self, filename: &str, content: &[u8]) -> Result<usize, &'static str> {
        self.write_file_at(filename, 0, content)
    }

    fn allocate_file_block(
        &mut self,
        bitmap: &mut [u8; AFS2_BLOCK_SIZE],
    ) -> Result<u64, &'static str> {
        let reserve = self.reserved_headroom_blocks();
        if reserve > 0 {
            let mut free_now = 0u64;
            for b in (AFS2_FIRST_DATA_BLOCK as u64)..self.journal_start {
                let byte = (b / 8) as usize;
                let bit = b % 8;
                if byte < bitmap.len() && bitmap[byte] & (1 << bit) == 0 {
                    free_now += 1;
                }
            }
            if free_now <= reserve {
                self.notify_fill_limit_reached();
                return Err("Filesystem 92% safety fill limit reached (8% headroom reserved)");
            }
        }
        for block in (AFS2_FIRST_DATA_BLOCK as u64)..self.journal_start {
            let byte = (block / 8) as usize;
            let bit = block % 8;
            if byte < bitmap.len() && bitmap[byte] & (1 << bit) == 0 {
                // Snapshot exclusion (v3): a block visible in any snapshot's
                // frozen bitmap must never be reused while that snapshot lives.
                let mut pinned = false;
                for snap_bmp in &self.snap_bitmaps {
                    if snap_bmp[byte] & (1 << bit) != 0 {
                        pinned = true;
                        break;
                    }
                }
                if !pinned {
                    bitmap[byte] |= 1 << bit;
                    return Ok(block);
                }
            }
        }
        Err("No free data blocks available")
    }

    fn allocate_pointer_block(
        &mut self,
        bitmap: &mut [u8; AFS2_BLOCK_SIZE],
    ) -> Result<u64, &'static str> {
        let block = self.allocate_file_block(bitmap)?;
        self.write_fs_block(block, &[0; AFS2_BLOCK_SIZE])?;
        Ok(block)
    }

    /// Collect every legacy pointer-table block (single-indirect,
    /// double-indirect root and leaves) referenced by `ino` as frozen
    /// in any live snapshot. The legacy write path clones any of these
    /// before mutating it in place, so snapshot contents stay intact
    /// (mirrors the v4 tree pointer-page COW). Fails closed on a
    /// corrupt frozen pointer.
    fn snapshot_legacy_tables(
        &mut self,
        ino: u32,
    ) -> Result<alloc::collections::BTreeSet<u64>, &'static str> {
        let mut out = alloc::collections::BTreeSet::new();
        let blk_off = (ino / 32) as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut page = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let mut roots_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        for desc in self.snap_descs.clone() {
            let ib: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *page).try_into().unwrap();
            self.read_fs_block(desc.inode_start + blk_off, ib)?;
            let mode = u16::from_le_bytes(ib[ino_off..ino_off + 2].try_into().unwrap());
            if (mode & 0xF000) != 0x8000 {
                continue;
            }
            let rd32 = |off: usize| u32::from_le_bytes(ib[off..off + 4].try_into().unwrap()) as u64;
            let single = rd32(ino_off + 0x5C);
            if single != 0 {
                if !self.valid_data_block(single) {
                    return Err("Corrupt snapshot inode");
                }
                out.insert(single);
            }
            let dbl = rd32(ino_off + 0x60);
            if dbl != 0 {
                if !self.valid_data_block(dbl) {
                    return Err("Corrupt snapshot inode");
                }
                out.insert(dbl);
                let roots: &mut [u8; AFS2_BLOCK_SIZE] =
                    (&mut *roots_page).try_into().unwrap();
                self.read_fs_block(dbl, roots)?;
                for group in 0..AFS2_INDIRECT_POINTERS {
                    let leaf =
                        u32::from_le_bytes(roots[group * 4..group * 4 + 4].try_into().unwrap())
                            as u64;
                    if leaf != 0 {
                        if !self.valid_data_block(leaf) {
                            return Err("Corrupt snapshot inode");
                        }
                        out.insert(leaf);
                    }
                }
            }
        }
        Ok(out)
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
            return Err("Filename exceeds the AegisFS 55-byte limit");
        }
        let end = offset.checked_add(content.len()).ok_or("File size overflow")?;
        let max_bytes: u64 = if self.version == 4 {
            PFS4_MAX_FILE_BLOCKS * AFS2_BLOCK_SIZE as u64
        } else {
            (AFS2_MAX_FILE_BLOCKS * AFS2_BLOCK_SIZE) as u64
        };
        if end as u64 > max_bytes {
            return Err("File exceeds AegisFS indirect-addressing capacity");
        }
        // Final metadata commit needs 3 journal slots; check BEFORE touch or
        // any data/pointer write so a short journal fails cleanly.
        self.ensure_journal_capacity(3)?;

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

        let blk_idx = self.inode_start + (ino / 32) as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut inode_block = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(blk_idx, &mut inode_block)?;
        let mode = u16::from_le_bytes(inode_block[ino_off..ino_off + 2].try_into().unwrap());
        if (mode & 0xF000) != 0x8000 {
            return Err("Target inode is not a regular file");
        }

        let mut current_size =
            u64::from_le_bytes(inode_block[ino_off + 8..ino_off + 16].try_into().unwrap()) as usize;

        let flag = inode_block[ino_off + 0x64];
        if flag == 3 || flag == AFS_COMP_FLAG {
            // Splice path handles both legacy (1) and tree (3) compressed.
            if flag == AFS_COMP_FLAG && self.version == 4 {
                return Err("Legacy-mapped file on v4 volume must be migrated via copy");
            }
            return self.write_compressed_spliced(clean, ino, offset, content);
        }
        if self.version == 4 {
            if flag == 2 {
                return self.write_tree_file_at(ino, offset, content);
            }
            return Err("Legacy-mapped file on v4 volume must be migrated via copy");
        }

        if offset > current_size {
            let zeros = [0u8; AFS2_BLOCK_SIZE];
            while current_size < offset {
                let chunk = (offset - current_size).min(AFS2_BLOCK_SIZE);
                let written = self.write_file_at_owned(filename, current_size, &zeros[..chunk], uid, gid)?;
                if written != chunk {
                    return Err("Unable to allocate blocks for sparse file region");
                }
                current_size += written;
            }
            self.read_fs_block(blk_idx, &mut inode_block)?;
        }
        // Phase 1b-B transactional write semantics: atomicity granularity
        // is ONE logical block. Each block stages into a newly allocated
        // block (copy-on-write for overwrites), then bitmap+inode+
        // superblock+modified pointer tables commit in a single journal
        // transaction (<=6 entries). Readers observe the last committed
        // prefix; a failed/crashed block leaves the previous block, size,
        // and bitmap intact (staged data sits in still-free space). A
        // multi-block write therefore commits a coherent prefix and then
        // returns Err - Err does NOT mean zero effect. Whole-write
        // atomicity is impossible in one 7-entry journal tx and is not
        // claimed.
        if !self.dev.flush_is_durable() {
            return Err("Block device flush is not durable");
        }
        // Snapshot-shared legacy pointer tables (single/double-indirect
        // blocks referenced by a frozen inode) must be cloned before
        // in-place mutation, or the snapshot would observe live writes.
        let snap_tables: alloc::collections::BTreeSet<u64> = if self.snap_descs.is_empty() {
            alloc::collections::BTreeSet::new()
        } else {
            self.snapshot_legacy_tables(ino)?
        };
        let mut bitmap = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(self.bitmap_block, &mut bitmap)?;
        // Data/table staging buffers live in PMM pages, not on the kernel
        // task stack (this function also recurses for sparse gaps).
        let mut data_page = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let mut single_page = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let mut roots_page = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let mut leaf_page = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let mut bytes_written = 0usize;

        while bytes_written < content.len() {
            let cur_pos = offset + bytes_written;
            let logical = cur_pos / AFS2_BLOCK_SIZE;
            let block_offset = cur_pos % AFS2_BLOCK_SIZE;
            let chunk_len = (content.len() - bytes_written).min(AFS2_BLOCK_SIZE - block_offset);
            let direct_base = ino_off + 0x2C;
            let mut single_modified = false;
            let mut single_blk: u64 = 0;
            let mut single_entry_off: usize = 0;
            let mut roots_modified = false;
            let mut root_blk: u64 = 0;
            let mut leaf_modified = false;
            let mut leaf_blk: u64 = 0;
            let mut leaf_entry_off: usize = 0;

            let data_block = if logical < AFS2_DIRECT_BLOCKS {
                let pointer = direct_base + logical * size_of::<u32>();
                let block = u32::from_le_bytes(inode_block[pointer..pointer + 4].try_into().unwrap()) as u64;
                if block != 0 && (block < AFS2_FIRST_DATA_BLOCK as u64 || block >= self.journal_start) {
                    return Err("Corrupt direct block pointer");
                }
                block
            } else if logical < AFS2_SINGLE_END {
                let pointer_offset = ino_off + 0x5C;
                let single_buf: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *single_page).try_into().unwrap();
                let mut table = u32::from_le_bytes(inode_block[pointer_offset..pointer_offset + 4].try_into().unwrap()) as u64;
                if table == 0 {
                    table = self.allocate_pointer_block(&mut bitmap)?;
                    inode_block[pointer_offset..pointer_offset + 4].copy_from_slice(&(table as u32).to_le_bytes());
                    single_buf.fill(0);
                    single_modified = true;
                } else if table < AFS2_FIRST_DATA_BLOCK as u64 || table >= self.journal_start {
                    return Err("Corrupt indirect block pointer");
                }
                single_blk = table;
                if !single_modified {
                    self.read_fs_block(table, single_buf)?;
                    if snap_tables.contains(&table) {
                        // Shared with a snapshot: clone the table and
                        // swing the inode pointer at the clone. The
                        // buffer already holds the copied contents and
                        // publishes to the clone in this tx below.
                        let clone = self.allocate_file_block(&mut bitmap)?;
                        inode_block[pointer_offset..pointer_offset + 4]
                            .copy_from_slice(&(clone as u32).to_le_bytes());
                        single_blk = clone;
                        single_modified = true;
                    }
                }
                let index = logical - AFS2_DIRECT_BLOCKS;
                single_entry_off = index * size_of::<u32>();
                let block = u32::from_le_bytes(single_buf[single_entry_off..single_entry_off + 4].try_into().unwrap()) as u64;
                if block != 0 && (block < AFS2_FIRST_DATA_BLOCK as u64 || block >= self.journal_start) {
                    return Err("Corrupt indirect data block pointer");
                }
                block
            } else {
                let root_offset = ino_off + 0x60;
                let roots_buf: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *roots_page).try_into().unwrap();
                let leaf_buf: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *leaf_page).try_into().unwrap();
                let mut root = u32::from_le_bytes(inode_block[root_offset..root_offset + 4].try_into().unwrap()) as u64;
                if root == 0 {
                    root = self.allocate_pointer_block(&mut bitmap)?;
                    inode_block[root_offset..root_offset + 4].copy_from_slice(&(root as u32).to_le_bytes());
                    roots_buf.fill(0);
                    roots_modified = true;
                } else if root < AFS2_FIRST_DATA_BLOCK as u64 || root >= self.journal_start {
                    return Err("Corrupt double-indirect root pointer");
                }
                root_blk = root;
                if !roots_modified {
                    self.read_fs_block(root, roots_buf)?;
                    if snap_tables.contains(&root) {
                        let clone = self.allocate_file_block(&mut bitmap)?;
                        inode_block[root_offset..root_offset + 4]
                            .copy_from_slice(&(clone as u32).to_le_bytes());
                        root_blk = clone;
                        roots_modified = true;
                    }
                }
                let index = logical - AFS2_SINGLE_END;
                let group = index / AFS2_INDIRECT_POINTERS;
                if group >= AFS2_INDIRECT_POINTERS {
                    return Err("File exceeds double-indirect pointer range");
                }
                let root_pointer = group * size_of::<u32>();
                let mut leaf = u32::from_le_bytes(roots_buf[root_pointer..root_pointer + 4].try_into().unwrap()) as u64;
                if leaf == 0 {
                    leaf = self.allocate_pointer_block(&mut bitmap)?;
                    roots_buf[root_pointer..root_pointer + 4].copy_from_slice(&(leaf as u32).to_le_bytes());
                    roots_modified = true;
                    leaf_buf.fill(0);
                    leaf_modified = true;
                } else if leaf < AFS2_FIRST_DATA_BLOCK as u64 || leaf >= self.journal_start {
                    return Err("Corrupt double-indirect leaf pointer");
                }
                leaf_blk = leaf;
                if !leaf_modified {
                    self.read_fs_block(leaf, leaf_buf)?;
                    if snap_tables.contains(&leaf) {
                        let clone = self.allocate_file_block(&mut bitmap)?;
                        roots_buf[root_pointer..root_pointer + 4]
                            .copy_from_slice(&(clone as u32).to_le_bytes());
                        leaf_blk = clone;
                        leaf_modified = true;
                        roots_modified = true;
                    }
                }
                leaf_entry_off = (index % AFS2_INDIRECT_POINTERS) * size_of::<u32>();
                let block = u32::from_le_bytes(leaf_buf[leaf_entry_off..leaf_entry_off + 4].try_into().unwrap()) as u64;
                if block != 0 && (block < AFS2_FIRST_DATA_BLOCK as u64 || block >= self.journal_start) {
                    return Err("Corrupt double-indirect data pointer");
                }
                block
            };

            let data: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *data_page).try_into().unwrap();
            data.fill(0);
            if block_offset != 0 || chunk_len != AFS2_BLOCK_SIZE {
                // Propagate instead of treating a failed read as zeros,
                // which would silently corrupt the preserved block tail.
                // A zero old pointer (extension) reads as zeros, never as
                // whatever garbage a freshly allocated block contains.
                if data_block != 0 {
                    self.read_fs_block(data_block, data)?;
                }
            }
            data[block_offset..block_offset + chunk_len]
                .copy_from_slice(&content[bytes_written..bytes_written + chunk_len]);
            let new_block = self.allocate_file_block(&mut bitmap)?;
            // Stage contents into the still-unreferenced new block first.
            // The journal commit's staging flush makes it durable before
            // the COMMITTED record publishes the pointer switch; until
            // then no committed pointer references this block.
            self.write_fs_block(new_block, &data)?;
            if logical < AFS2_DIRECT_BLOCKS {
                let pointer = direct_base + logical * size_of::<u32>();
                inode_block[pointer..pointer + 4].copy_from_slice(&(new_block as u32).to_le_bytes());
            } else if logical < AFS2_SINGLE_END {
                let single_buf: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *single_page).try_into().unwrap();
                single_buf[single_entry_off..single_entry_off + 4]
                    .copy_from_slice(&(new_block as u32).to_le_bytes());
                single_modified = true;
            } else {
                let leaf_buf: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *leaf_page).try_into().unwrap();
                leaf_buf[leaf_entry_off..leaf_entry_off + 4]
                    .copy_from_slice(&(new_block as u32).to_le_bytes());
                leaf_modified = true;
            }
            if data_block != 0 {
                bitmap[(data_block / 8) as usize] &= !(1 << ((data_block % 8) as u8));
            }
            let new_size = current_size.max(cur_pos + chunk_len);
            inode_block[ino_off + 8..ino_off + 16].copy_from_slice(&(new_size as u64).to_le_bytes());
            Self::stamp_inode_crc(&mut inode_block, ino_off);
            let sb = self.build_updated_superblock(&bitmap)?;
            let mut entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> = alloc::vec::Vec::new();
            entries.push((self.bitmap_block, &bitmap));
            entries.push((blk_idx, &inode_block));
            entries.push((0, &sb));
            if single_modified {
                entries.push((single_blk, (&*single_page).try_into().unwrap()));
            }
            if leaf_modified {
                entries.push((leaf_blk, (&*leaf_page).try_into().unwrap()));
            }
            if roots_modified {
                entries.push((root_blk, (&*roots_page).try_into().unwrap()));
            }
            self.commit_metadata_tx(&entries)?;
            current_size = new_size;
            bytes_written += chunk_len;
        }

        Ok(bytes_written)
    }

    fn bitmap_begin(&self) -> BitmapTxn {
        BitmapTxn {
            dir_root: self.bitmap_dir_root,
            base_free: self.free_blocks,
            free_delta: 0,
            dirty: alloc::vec::Vec::new(),
            reserved: alloc::vec::Vec::new(),
            l1_buf: None,
            l1_dirty: false,
            l2_idx: u64::MAX,
            l2_blk: 0,
            l2_buf: None,
            l2_dirty: false,
            l3_idx: u64::MAX,
            l3_blk: 0,
            l3_buf: None,
            l3_dirty: false,
            seg_idx: u64::MAX,
            seg_blk: 0,
            seg_buf: None,
            seg_dirty: false,
            resolved: alloc::vec::Vec::new(),
        }
    }

    fn txn_put_dirty(txn: &mut BitmapTxn, blk: u64, page: crate::mm::pmm::PageBuffer) {
        if let Some(e) = txn.dirty.iter_mut().find(|(b, _)| *b == blk) {
            e.1 = page;
        } else {
            txn.dirty.push((blk, page));
        }
    }

    fn txn_read_block(
        &mut self,
        txn: &BitmapTxn,
        blk: u64,
    ) -> Result<crate::mm::pmm::PageBuffer, &'static str> {
        let mut page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        if let Some((_, dirty_page)) = txn.dirty.iter().find(|(b, _)| *b == blk) {
            page[..].copy_from_slice(&dirty_page[..]);
            return Ok(page);
        }
        self.read_fs_block(blk, (&mut *page).try_into().unwrap())?;
        Ok(page)
    }

    fn txn_flush_seg_cache(&mut self, txn: &mut BitmapTxn) {
        if txn.seg_dirty {
            if let Some(buf) = txn.seg_buf.take() {
                Self::txn_put_dirty(txn, txn.seg_blk, buf);
            }
        }
        txn.seg_dirty = false;
    }

    fn txn_flush_l3_cache(&mut self, txn: &mut BitmapTxn) {
        if txn.l3_dirty {
            if let Some(buf) = txn.l3_buf.take() {
                Self::txn_put_dirty(txn, txn.l3_blk, buf);
            }
        }
        txn.l3_dirty = false;
    }

    fn txn_flush_l2_cache(&mut self, txn: &mut BitmapTxn) {
        self.txn_flush_l3_cache(txn);
        if txn.l2_dirty {
            if let Some(buf) = txn.l2_buf.take() {
                Self::txn_put_dirty(txn, txn.l2_blk, buf);
            }
        }
        txn.l2_dirty = false;
    }

    fn txn_ensure_l1(&mut self, txn: &mut BitmapTxn) -> Result<(), &'static str> {
        if txn.l1_buf.is_none() {
            txn.l1_buf = Some(self.txn_read_block(txn, txn.dir_root)?);
        }
        Ok(())
    }

    fn txn_l2_ptr(&mut self, txn: &mut BitmapTxn, l2_idx: u64) -> Result<u64, &'static str> {
        self.txn_ensure_l1(txn)?;
        let l1 = txn.l1_buf.as_ref().ok_or("Bitmap L1 buffer missing")?;
        let off = (l2_idx as usize) * 8;
        Ok(u64::from_le_bytes(l1[off..off + 8].try_into().unwrap()))
    }

    /// Load the L2 block identified by combined key `l2_key`
    /// (= seg_idx/512 = l1_idx*512 + l2_idx).
    fn txn_load_l2(&mut self, txn: &mut BitmapTxn, l2_key: u64) -> Result<u64, &'static str> {
        if txn.l2_idx == l2_key && txn.l2_buf.is_some() {
            return Ok(txn.l2_blk);
        }
        self.txn_flush_l2_cache(txn);
        txn.l2_idx = l2_key;
        txn.l2_blk = self.txn_l2_ptr(txn, l2_key / PFS4_PTRS_PER_BLOCK as u64)?;
        if txn.l2_blk == 0 {
            txn.l2_buf = None;
        } else {
            txn.l2_buf = Some(self.txn_read_block(txn, txn.l2_blk)?);
        }
        txn.l2_dirty = false;
        Ok(txn.l2_blk)
    }

    /// Load the L3 block covering `seg_idx` (key = seg_idx/512).
    fn txn_load_l3(&mut self, txn: &mut BitmapTxn, seg_idx: u64) -> Result<u64, &'static str> {
        let key = seg_idx / PFS4_PTRS_PER_BLOCK as u64;
        if txn.l3_idx == key && txn.l3_buf.is_some() {
            return Ok(txn.l3_blk);
        }
        self.txn_flush_l3_cache(txn);
        let l2_blk = self.txn_load_l2(txn, key)?;
        txn.l3_idx = key;
        if l2_blk == 0 {
            txn.l3_blk = 0;
            txn.l3_buf = None;
            return Ok(0);
        }
        let l2_off = ((seg_idx / PFS4_PTRS_PER_BLOCK as u64) % PFS4_PTRS_PER_BLOCK as u64) as usize * 8;
        let entry = u64::from_le_bytes(
            txn.l2_buf.as_ref().ok_or("Bitmap L2 buffer missing")?[l2_off..l2_off + 8]
                .try_into()
                .unwrap(),
        );
        txn.l3_blk = entry;
        txn.l3_buf = if entry == 0 {
            None
        } else {
            Some(self.txn_read_block(txn, entry)?)
        };
        txn.l3_dirty = false;
        Ok(entry)
    }

    /// Segment pointer for `seg_idx` under an arbitrary bitmap directory
    /// root (live or frozen snapshot root). 0 = absent segment.
    fn dir_segment_ptr(&mut self, dir_root: u64, seg_idx: u64) -> Result<u64, &'static str> {
        let mut l1_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        self.read_fs_block(dir_root, (&mut *l1_page).try_into().unwrap())?;
        let l1_idx = (seg_idx / (PFS4_PTRS_PER_BLOCK as u64 * PFS4_PTRS_PER_BLOCK as u64)) as usize;
        let l2_blk = u64::from_le_bytes(
            l1_page[l1_idx * 8..l1_idx * 8 + 8].try_into().unwrap(),
        );
        if l2_blk == 0 {
            return Ok(0);
        }
        let mut l2_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        self.read_fs_block(l2_blk, (&mut *l2_page).try_into().unwrap())?;
        let l2_idx = ((seg_idx / PFS4_PTRS_PER_BLOCK as u64) % PFS4_PTRS_PER_BLOCK as u64) as usize;
        let l3_blk = u64::from_le_bytes(
            l2_page[l2_idx * 8..l2_idx * 8 + 8].try_into().unwrap(),
        );
        if l3_blk == 0 {
            return Ok(0);
        }
        let mut l3_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        self.read_fs_block(l3_blk, (&mut *l3_page).try_into().unwrap())?;
        let off = (seg_idx % PFS4_PTRS_PER_BLOCK as u64) as usize * 8;
        Ok(u64::from_le_bytes(l3_page[off..off + 8].try_into().unwrap()))
    }

    fn seg_referenced_by_snapshot(
        &mut self,
        seg_idx: u64,
        seg_blk: u64,
    ) -> Result<bool, &'static str> {
        for desc in self.snap_descs.clone() {
            if self.dir_segment_ptr(desc.bitmap_blk, seg_idx)? == seg_blk {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn snapshot_union_mask(
        &mut self,
        seg_idx: u64,
        out: &mut [u8; AFS2_BLOCK_SIZE],
    ) -> Result<(), &'static str> {
        out.fill(0);
        for desc in self.snap_descs.clone() {
            let sblk = self.dir_segment_ptr(desc.bitmap_blk, seg_idx)?;
            if sblk != 0 {
                let mut page =
                    crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
                self.read_fs_block(sblk, (&mut *page).try_into().unwrap())?;
                for i in 0..AFS2_BLOCK_SIZE {
                    out[i] |= page[i];
                }
            }
        }
        Ok(())
    }

    fn txn_find_free(
        &mut self,
        txn: &mut BitmapTxn,
        require_existing_l2: bool,
    ) -> Result<u64, &'static str> {
        let seg_count = self.total_blocks.div_ceil(PFS4_SEG_BLOCKS);
        let mut snap_mask_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let snap_mask: &mut [u8; AFS2_BLOCK_SIZE] =
            (&mut *snap_mask_page).try_into().unwrap();
        for seg_idx in 0..seg_count {
            let seg_start = seg_idx * PFS4_SEG_BLOCKS;
            if seg_start >= self.journal_start {
                break;
            }
            let l1_idx = seg_idx / (PFS4_PTRS_PER_BLOCK as u64 * PFS4_PTRS_PER_BLOCK as u64);
            let l2_blk = self.txn_l2_ptr(txn, l1_idx)?;
            if require_existing_l2 {
                // Only allocate from segments whose full directory path
                // exists (prevents recursive directory creation).
                let path_ok = l2_blk != 0 && {
                    let key = seg_idx / PFS4_PTRS_PER_BLOCK as u64;
                    if self.txn_load_l2(txn, key)? == 0 {
                        false
                    } else {
                        let l2_off = ((seg_idx / PFS4_PTRS_PER_BLOCK as u64)
                            % PFS4_PTRS_PER_BLOCK as u64) as usize
                            * 8;
                        u64::from_le_bytes(
                            txn.l2_buf.as_ref().ok_or("Bitmap L2 buffer missing")?[l2_off..l2_off + 8]
                                .try_into()
                                .unwrap(),
                        ) != 0
                    }
                };
                if !path_ok {
                    continue;
                }
            }
            let seg_blk = self.txn_segment_ptr(txn, seg_idx)?;
            self.snapshot_union_mask(seg_idx, snap_mask)?;
            let lo = seg_start.max(AFS2_FIRST_DATA_BLOCK as u64);
            let hi = (seg_start + PFS4_SEG_BLOCKS).min(self.journal_start);
            if seg_blk == 0 {
                if lo < hi
                    && !txn.reserved.contains(&lo)
                    && snap_mask[((lo % PFS4_SEG_BLOCKS) / 8) as usize]
                        & (1u8 << ((lo % 8) as u8))
                        == 0
                {
                    return Ok(lo);
                }
                continue;
            }
            let seg_page = self.txn_read_logical(txn, seg_blk)?;
            for blk in lo..hi {
                let off = ((blk % PFS4_SEG_BLOCKS) / 8) as usize;
                let bit = 1u8 << ((blk % 8) as u8);
                if seg_page[off] & bit == 0
                    && snap_mask[off] & bit == 0
                    && !txn.reserved.contains(&blk)
                {
                    return Ok(blk);
                }
            }
        }
        Err("No free data blocks available")
    }

    /// Ensure L2+L3 directory blocks exist for `seg_idx`; returns
    /// (l2_blk, l3_blk). New blocks are allocated from segments whose
    /// directory path already exists (see txn_find_free).
    fn txn_ensure_path(
        &mut self,
        txn: &mut BitmapTxn,
        seg_idx: u64,
    ) -> Result<(u64, u64), &'static str> {
        let l2_key = seg_idx / PFS4_PTRS_PER_BLOCK as u64;
        let l1_idx = l2_key / PFS4_PTRS_PER_BLOCK as u64;
        let l2_idx = l2_key % PFS4_PTRS_PER_BLOCK as u64;
        let mut l2_blk = self.txn_load_l2(txn, l2_key)?;
        if l2_blk == 0 {
            let new_blk = self.txn_find_free(txn, true)?;
            txn.reserved.push(new_blk);
            let zero =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            txn.l2_idx = l2_key;
            txn.l2_blk = new_blk;
            txn.l2_buf = Some(zero);
            txn.l2_dirty = true;
            self.txn_set_bit_depth(txn, new_blk, 0)?;
            txn.reserved.retain(|b| *b != new_blk);
            self.txn_load_l2(txn, l2_key)?;
            self.txn_ensure_l1(txn)?;
            let l1 = txn.l1_buf.as_mut().ok_or("Bitmap L1 buffer missing")?;
            let off = (l1_idx as usize) * 8;
            l1[off..off + 8].copy_from_slice(&new_blk.to_le_bytes());
            txn.l1_dirty = true;
            l2_blk = new_blk;
        }
        let l2_off = (l2_idx as usize) * 8;
        let mut l3_blk = u64::from_le_bytes(
            txn.l2_buf.as_ref().ok_or("Bitmap L2 buffer missing")?[l2_off..l2_off + 8]
                .try_into()
                .unwrap(),
        );
        if l3_blk == 0 {
            let new_blk = self.txn_find_free(txn, true)?;
            txn.reserved.push(new_blk);
            let zero =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            txn.l3_idx = seg_idx / PFS4_PTRS_PER_BLOCK as u64;
            txn.l3_blk = new_blk;
            txn.l3_buf = Some(zero);
            txn.l3_dirty = true;
            self.txn_set_bit_depth(txn, new_blk, 0)?;
            txn.reserved.retain(|b| *b != new_blk);
            self.txn_load_l2(txn, l2_key)?;
            let l2 = txn.l2_buf.as_mut().ok_or("Bitmap L2 buffer missing")?;
            l2[l2_off..l2_off + 8].copy_from_slice(&new_blk.to_le_bytes());
            txn.l2_dirty = true;
            l3_blk = new_blk;
        }
        Ok((l2_blk, l3_blk))
    }

    fn txn_install_segment(
        &mut self,
        txn: &mut BitmapTxn,
        seg_idx: u64,
        seg_blk: u64,
        content: crate::mm::pmm::PageBuffer,
    ) -> Result<(), &'static str> {
        self.txn_ensure_path(txn, seg_idx)?;
        self.txn_flush_seg_cache(txn);
        self.txn_load_l3(txn, seg_idx)?;
        let l3 = txn.l3_buf.as_mut().ok_or("Bitmap L3 buffer missing")?;
        let off = ((seg_idx % PFS4_PTRS_PER_BLOCK as u64) as usize) * 8;
        l3[off..off + 8].copy_from_slice(&seg_blk.to_le_bytes());
        txn.l3_dirty = true;
        txn.seg_idx = seg_idx;
        txn.seg_blk = seg_blk;
        txn.seg_buf = Some(content);
        txn.seg_dirty = true;
        txn.resolved.retain(|(i, _, _)| *i != seg_idx);
        Ok(())
    }

    fn txn_resolve_segment(
        &mut self,
        txn: &mut BitmapTxn,
        seg_idx: u64,
        for_write: bool,
        depth: u32,
    ) -> Result<u64, &'static str> {
        if depth > 8 {
            return Err("Bitmap COW resolution too deep");
        }
        let mut seg_blk = match txn.resolved.iter().find(|(i, _, _)| *i == seg_idx) {
            Some(&(_, b, cow_done)) => {
                if cow_done || !for_write {
                    return Ok(b);
                }
                // Read-resolved earlier in this txn: COW still owed.
                b
            }
            None => self.txn_segment_ptr(txn, seg_idx)?,
        };
        if for_write {
            if seg_blk == 0 {
                self.txn_ensure_path(txn, seg_idx)?;
                let new_blk = self.txn_find_free(txn, false)?;
                txn.reserved.push(new_blk);
                let zero =
                    crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
                self.txn_install_segment(txn, seg_idx, new_blk, zero)?;
                seg_blk = new_blk;
                // Self-mark the container block in its home segment so the
                // allocator can never reissue it as data while the
                // directory references it (mirrors the COW branch below).
                if new_blk / PFS4_SEG_BLOCKS == seg_idx {
                    let buf = txn.seg_buf.as_mut().ok_or("Bitmap segment buffer missing")?;
                    let off = ((new_blk % PFS4_SEG_BLOCKS) / 8) as usize;
                    let bit = 1u8 << ((new_blk % 8) as u8);
                    if buf[off] & bit == 0 {
                        buf[off] |= bit;
                        txn.seg_dirty = true;
                        txn.free_delta = txn
                            .free_delta
                            .checked_sub(1)
                            .ok_or("Bitmap free-count underflow")?;
                    }
                    txn.reserved.retain(|b| *b != new_blk);
                } else {
                    self.txn_set_bit_depth(txn, new_blk, depth + 1)?;
                }
            } else if self.seg_referenced_by_snapshot(seg_idx, seg_blk)? {
                // Copy-on-write: snapshot shares this segment block.
                let new_blk = self.txn_find_free(txn, false)?;
                txn.reserved.push(new_blk);
                let content = self.txn_read_logical(txn, seg_blk)?;
                self.txn_install_segment(txn, seg_idx, new_blk, content)?;
                seg_blk = new_blk;
                if new_blk / PFS4_SEG_BLOCKS == seg_idx {
                    let buf = txn.seg_buf.as_mut().ok_or("Bitmap segment buffer missing")?;
                    let off = ((new_blk % PFS4_SEG_BLOCKS) / 8) as usize;
                    buf[off] |= 1u8 << ((new_blk % 8) as u8);
                    txn.seg_dirty = true;
                    txn.free_delta = txn
                        .free_delta
                        .checked_sub(1)
                        .ok_or("Bitmap free-count underflow")?;
                    txn.reserved.retain(|b| *b != new_blk);
                } else {
                    self.txn_set_bit_depth(txn, new_blk, depth + 1)?;
                }
            }
        }
        txn.resolved.retain(|(i, _, _)| *i != seg_idx);
        txn.resolved.push((seg_idx, seg_blk, for_write));
        Ok(seg_blk)
    }

    fn txn_segment_ptr(&mut self, txn: &mut BitmapTxn, seg_idx: u64) -> Result<u64, &'static str> {
        if self.txn_load_l3(txn, seg_idx)? == 0 {
            return Ok(0);
        }
        let l3 = txn.l3_buf.as_ref().ok_or("Bitmap L3 buffer missing")?;
        let off = ((seg_idx % PFS4_PTRS_PER_BLOCK as u64) as usize) * 8;
        Ok(u64::from_le_bytes(l3[off..off + 8].try_into().unwrap()))
    }

    fn txn_load_segment(
        &mut self,
        txn: &mut BitmapTxn,
        seg_idx: u64,
        for_write: bool,
    ) -> Result<u64, &'static str> {
        self.txn_load_segment_depth(txn, seg_idx, for_write, 0)
    }

    fn txn_load_segment_depth(
        &mut self,
        txn: &mut BitmapTxn,
        seg_idx: u64,
        for_write: bool,
        depth: u32,
    ) -> Result<u64, &'static str> {
        let seg_blk = self.txn_resolve_segment(txn, seg_idx, for_write, depth)?;
        if txn.seg_idx == seg_idx && txn.seg_buf.is_some() {
            return Ok(seg_blk);
        }
        self.txn_flush_seg_cache(txn);
        txn.seg_idx = seg_idx;
        txn.seg_blk = seg_blk;
        txn.seg_buf = Some(if seg_blk == 0 {
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?
        } else {
            self.txn_read_block(txn, seg_blk)?
        });
        txn.seg_dirty = false;
        Ok(seg_blk)
    }

    fn txn_get_bit(&mut self, txn: &mut BitmapTxn, blk: u64) -> Result<bool, &'static str> {
        let seg_idx = blk / PFS4_SEG_BLOCKS;
        if self.txn_resolve_segment(txn, seg_idx, false, 0)? == 0 {
            return Ok(false);
        }
        self.txn_load_segment(txn, seg_idx, false)?;
        let buf = txn.seg_buf.as_ref().ok_or("Bitmap segment buffer missing")?;
        let off = ((blk % PFS4_SEG_BLOCKS) / 8) as usize;
        Ok(buf[off] & (1u8 << ((blk % 8) as u8)) != 0)
    }

    fn txn_set_bit_depth(
        &mut self,
        txn: &mut BitmapTxn,
        blk: u64,
        depth: u32,
    ) -> Result<bool, &'static str> {
        let seg_idx = blk / PFS4_SEG_BLOCKS;
        self.txn_load_segment_depth(txn, seg_idx, true, depth)?;
        let buf = txn.seg_buf.as_mut().ok_or("Bitmap segment buffer missing")?;
        let off = ((blk % PFS4_SEG_BLOCKS) / 8) as usize;
        let bit = 1u8 << ((blk % 8) as u8);
        let was = buf[off] & bit != 0;
        if !was {
            buf[off] |= bit;
            txn.seg_dirty = true;
            txn.free_delta = txn
                .free_delta
                .checked_sub(1)
                .ok_or("Bitmap free-count underflow")?;
            txn.reserved.retain(|b| *b != blk);
        }
        Ok(!was)
    }

    fn txn_set_bit(&mut self, txn: &mut BitmapTxn, blk: u64) -> Result<bool, &'static str> {
        self.txn_set_bit_depth(txn, blk, 0)
    }

    fn txn_clear_bit(&mut self, txn: &mut BitmapTxn, blk: u64) -> Result<bool, &'static str> {
        let seg_idx = blk / PFS4_SEG_BLOCKS;
        self.txn_load_segment(txn, seg_idx, true)?;
        let buf = txn.seg_buf.as_mut().ok_or("Bitmap segment buffer missing")?;
        let off = ((blk % PFS4_SEG_BLOCKS) / 8) as usize;
        let bit = 1u8 << ((blk % 8) as u8);
        let was = buf[off] & bit != 0;
        if was {
            buf[off] &= !bit;
            txn.seg_dirty = true;
            txn.free_delta = txn
                .free_delta
                .checked_add(1)
                .ok_or("Bitmap free-count overflow")?;
        }
        Ok(was)
    }

    /// Trigger a frosted-glass amber warning popup on the desktop (rate-limited to once per 5s)
    /// whenever a real mounted volume hits the 92% safety fill ceiling.
    fn notify_fill_limit_reached(&self) {
        if self.start_lba == 0 {
            return;
        }
        let now = crate::drivers::pit::get_ticks();
        let prev = LAST_FILL_WARN_TICK.load(core::sync::atomic::Ordering::Relaxed);
        if prev != 0 && crate::drivers::pit::ticks_to_millis(now.saturating_sub(prev)) < 5000 {
            return;
        }
        LAST_FILL_WARN_TICK.store(now, core::sync::atomic::Ordering::Relaxed);
        let _ = crate::kernel::desktop_services::notify(
            "Storage Safety Lock (92%)",
            "Drive at 92% cap (8% reserved).",
            crate::kernel::desktop_services::NotificationLevel::Warning,
        );
    }

    fn check_fill_headroom_txn(&self, txn: &BitmapTxn, needed: u64) -> Result<(), &'static str> {
        let reserve = self.reserved_headroom_blocks();
        if reserve == 0 {
            return Ok(());
        }
        let projected_free = (txn.base_free as i128 + txn.free_delta as i128) - (needed as i128);
        if projected_free < reserve as i128 {
            self.notify_fill_limit_reached();
            return Err("Filesystem 92% safety fill limit reached (8% headroom reserved)");
        }
        Ok(())
    }

    fn txn_alloc(&mut self, txn: &mut BitmapTxn) -> Result<u64, &'static str> {
        self.check_fill_headroom_txn(txn, 1)?;
        let blk = self.txn_find_free(txn, false)?;
        txn.reserved.push(blk);
        let res = self.txn_set_bit(txn, blk);
        txn.reserved.retain(|b| *b != blk);
        res?;
        Ok(blk)
    }

    fn txn_snapshot_pinned(&mut self, blk: u64) -> Result<bool, &'static str> {
        let seg_idx = blk / PFS4_SEG_BLOCKS;
        for desc in self.snap_descs.clone() {
            let sblk = self.dir_segment_ptr(desc.bitmap_blk, seg_idx)?;
            if sblk != 0 {
                let mut page =
                    crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
                self.read_fs_block(sblk, (&mut *page).try_into().unwrap())?;
                let off = ((blk % PFS4_SEG_BLOCKS) / 8) as usize;
                if page[off] & (1u8 << ((blk % 8) as u8)) != 0 {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn txn_alloc_contiguous(
        &mut self,
        txn: &mut BitmapTxn,
        n: u64,
    ) -> Result<u64, &'static str> {
        if n == 0 || self.journal_start < AFS2_FIRST_DATA_BLOCK as u64 + n {
            return Err("No contiguous free blocks available");
        }
        self.check_fill_headroom_txn(txn, n)?;
        let mut start = AFS2_FIRST_DATA_BLOCK as u64;
        while start + n <= self.journal_start {
            let mut ok = true;
            for blk in start..start + n {
                if txn.reserved.contains(&blk)
                    || self.txn_get_bit(txn, blk)?
                    || self.txn_snapshot_pinned(blk)?
                {
                    ok = false;
                    break;
                }
            }
            if ok {
                for blk in start..start + n {
                    self.txn_set_bit(txn, blk)?;
                }
                return Ok(start);
            }
            start += 1;
        }
        Err("No contiguous free blocks available")
    }

    fn txn_range_allocated(
        &mut self,
        txn: &mut BitmapTxn,
        start: u64,
        len: u64,
    ) -> Result<bool, &'static str> {
        if len == 0 {
            return Ok(true);
        }
        let end = start
            .checked_add(len)
            .ok_or("Block range overflow")?;
        let mut blk = start;
        while blk < end {
            let seg_idx = blk / PFS4_SEG_BLOCKS;
            if self.txn_resolve_segment(txn, seg_idx, false, 0)? == 0 {
                return Ok(false);
            }
            self.txn_load_segment(txn, seg_idx, false)?;
            let seg_end = ((seg_idx + 1) * PFS4_SEG_BLOCKS).min(end);
            let buf = txn.seg_buf.as_ref().ok_or("Bitmap segment buffer missing")?;
            let mut b = blk;
            while b < seg_end {
                let byte_off = ((b % PFS4_SEG_BLOCKS) / 8) as usize;
                let bit_in_byte = (b % 8) as usize;
                let take = ((seg_end - b) as usize).min(8 - bit_in_byte);
                let mask = (((1u16 << take) - 1) << bit_in_byte) as u8;
                if buf[byte_off] & mask != mask {
                    return Ok(false);
                }
                b += take as u64;
            }
            blk = seg_end;
        }
        Ok(true)
    }

    /// Clear a block range word-wise (COW-aware via segment loads).
    /// Returns the number of bits transitioned 1→0.
    fn txn_clear_range(
        &mut self,
        txn: &mut BitmapTxn,
        start: u64,
        len: u64,
    ) -> Result<u64, &'static str> {
        if len == 0 {
            return Ok(0);
        }
        let end = start
            .checked_add(len)
            .ok_or("Block range overflow")?;
        let mut cleared = 0u64;
        let mut blk = start;
        while blk < end {
            let seg_idx = blk / PFS4_SEG_BLOCKS;
            self.txn_load_segment(txn, seg_idx, true)?;
            let seg_end = ((seg_idx + 1) * PFS4_SEG_BLOCKS).min(end);
            let buf = txn.seg_buf.as_mut().ok_or("Bitmap segment buffer missing")?;
            let mut b = blk;
            while b < seg_end {
                let byte_off = ((b % PFS4_SEG_BLOCKS) / 8) as usize;
                let bit_in_byte = (b % 8) as usize;
                let take = ((seg_end - b) as usize).min(8 - bit_in_byte);
                let mask = (((1u16 << take) - 1) << bit_in_byte) as u8;
                let old = buf[byte_off];
                let new = old & !mask;
                if new != old {
                    cleared += (old & mask).count_ones() as u64;
                    buf[byte_off] = new;
                    txn.seg_dirty = true;
                }
                b += take as u64;
            }
            blk = seg_end;
        }
        if cleared > 0 {
            txn.free_delta = txn
                .free_delta
                .checked_add(i64::try_from(cleared).map_err(|_| "Bitmap free-count overflow")?)
                .ok_or("Bitmap free-count overflow")?;
        }
        Ok(cleared)
    }

    fn txn_free_count(&self, txn: &BitmapTxn) -> u64 {
        let v = txn.base_free as i128 + txn.free_delta as i128;
        if v < 0 {
            0
        } else {
            v as u64
        }
    }

    fn txn_finalize(&mut self, txn: &mut BitmapTxn) {
        self.txn_flush_seg_cache(txn);
        self.txn_flush_l3_cache(txn);
        self.txn_flush_l2_cache(txn);
        if txn.l1_dirty {
            if let Some(buf) = txn.l1_buf.take() {
                Self::txn_put_dirty(txn, txn.dir_root, buf);
            }
            txn.l1_dirty = false;
        }
    }

    fn txn_append_entries<'b>(
        txn: &'b BitmapTxn,
        entries: &mut alloc::vec::Vec<(u64, &'b [u8; AFS2_BLOCK_SIZE])>,
    ) {
        for (blk, page) in &txn.dirty {
            entries.push((*blk, (&page[..]).try_into().unwrap()));
        }
    }

    /// Strictly validate one inode's block layout from on-disk state.
    /// Rejects (without any mutation): invalid flag bytes, size/stored-len
    /// over the format caps, out-of-range pointers at any level, duplicate
    /// references within the inode (data or table blocks), stale non-zero
    /// data pointers beyond the referenced block count (retained all-zero
    /// table blocks beyond EOF are allowed, matching truncate's boundary
    /// retention), directories carrying
    /// data pointers, and — when `bitmap` is given — referenced blocks not
    /// marked allocated. This is the single validation rule set shared by
    /// destructive operations (replacement publish, reclaim); the checker
    /// applies the same rules diagnostically. Empty (mode 0) and directory
    /// inodes return empty layouts.
    fn inode_layout(
        &mut self,
        ino: u32,
        bitmap: Option<&[u8; AFS2_BLOCK_SIZE]>,
    ) -> Result<InodeLayout, &'static str> {
        let blk_idx = self.inode_start + (ino / 32) as u64 as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut iblock_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let iblock: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *iblock_page).try_into().unwrap();
        self.read_fs_block(blk_idx, iblock)?;
        let rd32 = |off: usize| u32::from_le_bytes(iblock[off..off + 4].try_into().unwrap()) as u64;
        let mode = u16::from_le_bytes(iblock[ino_off..ino_off + 2].try_into().unwrap());
        let mut layout = InodeLayout {
            mode,
            size: 0,
            compressed: false,
            stored_len: 0,
            phys_blocks: alloc::vec::Vec::new(),
            table_blocks: alloc::vec::Vec::new(),
        };
        if mode == 0 {
            return Ok(layout);
        }
        let kind = mode & 0xF000;
        if kind == 0x4000 {
            let any_ptr = (0..AFS2_DIRECT_BLOCKS).any(|i| rd32(ino_off + 0x2C + i * 4) != 0)
                || rd32(ino_off + 0x5C) != 0
                || rd32(ino_off + 0x60) != 0;
            if any_ptr {
                return Err("Directory inode has data pointers");
            }
            return Ok(layout);
        }
        if kind != 0x8000 {
            return Err("Invalid inode type");
        }
        let size = u64::from_le_bytes(iblock[ino_off + 8..ino_off + 16].try_into().unwrap()) as usize;
        let flag = iblock[ino_off + 0x64];
        if flag > 1 {
            return Err("Invalid inode compression flags");
        }
        let compressed = flag == AFS_COMP_FLAG;
        let stored_len =
            u32::from_le_bytes(iblock[ino_off + 0x68..ino_off + 0x6C].try_into().unwrap()) as usize;
        let n = if compressed {
            if stored_len < AFS_COMP_HEADER {
                return Err("Compressed file has invalid stored length");
            }
            if stored_len > AFS_COMP_MAX_STREAM || size > AFS_COMP_MAX_LOGICAL {
                return Err("Compressed file exceeds size limits");
            }
            stored_len.div_ceil(AFS2_BLOCK_SIZE)
        } else {
            let n = size.div_ceil(AFS2_BLOCK_SIZE);
            if n > AFS2_MAX_FILE_BLOCKS {
                return Err("File exceeds maximum size");
            }
            n
        };
        layout.size = size;
        layout.compressed = compressed;
        layout.stored_len = stored_len;
        let mut seen_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let seen: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *seen_page).try_into().unwrap();
        let mut scratch_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let mut roots_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        macro_rules! mark {
            ($blk:expr) => {
                if !self.valid_data_block($blk) {
                    return Err("Invalid block pointer in inode");
                }
                if Self::mark_block(seen, $blk) {
                    return Err("Duplicate block reference in inode");
                }
            };
        }
        for i in 0..AFS2_DIRECT_BLOCKS {
            let ptr = rd32(ino_off + 0x2C + i * 4);
            if i < n {
                mark!(ptr);
                layout.phys_blocks.push(ptr);
            } else if ptr != 0 {
                return Err("Stale block pointer beyond EOF");
            }
        }
        let s_ptr = rd32(ino_off + 0x5C);
        if n > AFS2_DIRECT_BLOCKS {
            mark!(s_ptr);
            layout.table_blocks.push(s_ptr);
            let tbl: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *scratch_page).try_into().unwrap();
            self.read_fs_block(s_ptr, tbl)?;
            for idx in 0..AFS2_INDIRECT_POINTERS {
                let ptr = u32::from_le_bytes(tbl[idx * 4..idx * 4 + 4].try_into().unwrap()) as u64;
                if AFS2_DIRECT_BLOCKS + idx < n {
                    mark!(ptr);
                    layout.phys_blocks.push(ptr);
                } else if ptr != 0 {
                    return Err("Stale block pointer beyond EOF");
                }
            }
        } else if s_ptr != 0 {
            // Retained empty table beyond EOF (truncate keeps zeroed
            // boundary tables): allowed iff valid and content-free.
            if !self.valid_data_block(s_ptr) {
                return Err("Stale block pointer beyond EOF");
            }
            mark!(s_ptr);
            layout.table_blocks.push(s_ptr);
            let tbl: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *scratch_page).try_into().unwrap();
            self.read_fs_block(s_ptr, tbl)?;
            if tbl.iter().any(|&b| b != 0) {
                return Err("Stale block pointer beyond EOF");
            }
        }
        let d_ptr = rd32(ino_off + 0x60);
        if n > AFS2_SINGLE_END {
            mark!(d_ptr);
            layout.table_blocks.push(d_ptr);
            let roots: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *roots_page).try_into().unwrap();
            self.read_fs_block(d_ptr, roots)?;
            let need_groups = (n - AFS2_SINGLE_END).div_ceil(AFS2_INDIRECT_POINTERS);
            for group in 0..AFS2_INDIRECT_POINTERS {
                let leaf = u32::from_le_bytes(roots[group * 4..group * 4 + 4].try_into().unwrap()) as u64;
                if group < need_groups {
                    mark!(leaf);
                    layout.table_blocks.push(leaf);
                    let tbl: &mut [u8; AFS2_BLOCK_SIZE] =
                        (&mut *scratch_page).try_into().unwrap();
                    self.read_fs_block(leaf, tbl)?;
                    for idx in 0..AFS2_INDIRECT_POINTERS {
                        let ptr =
                            u32::from_le_bytes(tbl[idx * 4..idx * 4 + 4].try_into().unwrap()) as u64;
                        if AFS2_SINGLE_END + group * AFS2_INDIRECT_POINTERS + idx < n {
                            mark!(ptr);
                            layout.phys_blocks.push(ptr);
                        } else if ptr != 0 {
                            return Err("Stale block pointer beyond EOF");
                        }
                    }
                } else if leaf != 0 {
                    // Retained empty boundary leaf (see single-table note).
                    if !self.valid_data_block(leaf) {
                        return Err("Stale block pointer beyond EOF");
                    }
                    mark!(leaf);
                    layout.table_blocks.push(leaf);
                    let tbl: &mut [u8; AFS2_BLOCK_SIZE] =
                        (&mut *scratch_page).try_into().unwrap();
                    self.read_fs_block(leaf, tbl)?;
                    if tbl.iter().any(|&b| b != 0) {
                        return Err("Stale block pointer beyond EOF");
                    }
                }
            }
        } else if d_ptr != 0 {
            if !self.valid_data_block(d_ptr) {
                return Err("Stale block pointer beyond EOF");
            }
            mark!(d_ptr);
            layout.table_blocks.push(d_ptr);
            let roots: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *roots_page).try_into().unwrap();
            self.read_fs_block(d_ptr, roots)?;
            if roots.iter().any(|&b| b != 0) {
                return Err("Stale block pointer beyond EOF");
            }
        }
        if let Some(bm) = bitmap {
            for &b in layout.phys_blocks.iter().chain(layout.table_blocks.iter()) {
                if !Self::block_marked(bm, b) {
                    return Err("Referenced block not allocated");
                }
            }
        }
        Ok(layout)
    }

    /// Every block referenced by any live regular inode except `exclude`,
    /// strictly validated (without bitmap checks). Used before freeing a
    /// file's blocks so a block shared with another file is never freed.
    /// Fails if any other inode's layout cannot be proven.
    fn referenced_by_others(&mut self, exclude: u32) -> Result<alloc::vec::Vec<u64>, &'static str> {
        let mut out = alloc::vec::Vec::new();
        for ino in 2..AFS2_MAX_INODES {
            if ino == exclude {
                continue;
            }
            let layout = self.inode_layout(ino, None)?;
            out.extend_from_slice(&layout.phys_blocks);
            out.extend_from_slice(&layout.table_blocks);
        }
        Ok(out)
    }

    fn tree_root_of(iblock: &[u8; AFS2_BLOCK_SIZE], ino_off: usize) -> u64 {
        u64::from_le_bytes(iblock[ino_off + 0x70..ino_off + 0x78].try_into().unwrap())
    }

    fn tree_span(level: u32) -> u64 {
        1u64 << (9 * (level - 1))
    }

    /// Resolve one logical block through a v4 tree. 0 = hole.
    fn tree_resolve(
        &mut self,
        root: u64,
        logical: u64,
        meta: &alloc::collections::BTreeSet<u64>,
    ) -> Result<u64, &'static str> {
        if root == 0 {
            return Ok(0);
        }
        let mut blk = root;
        let mut level = 4u32;
        loop {
            // PF-01 hardening: intermediate pointers (and the root)
            // must be in-range data-region blocks and must never
            // alias filesystem metadata before being followed.
            if !self.valid_data_block(blk) || meta.contains(&blk) {
                return Err("Invalid tree pointer");
            }
            let mut page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            self.read_fs_block(blk, (&mut *page).try_into().unwrap())?;
            let shift = 9 * (level - 1);
            let idx = ((logical >> shift) & 511) as usize;
            let entry = u64::from_le_bytes(page[idx * 8..idx * 8 + 8].try_into().unwrap());
            if level == 1 {
                // PF-01: never hand an unchecked leaf reference to a
                // reader (reserved/journal/out-of-range blocks must
                // not be exposed as file data). 0 = sparse hole.
                if entry != 0 && !self.valid_data_block(entry) {
                    return Err("Invalid tree data pointer");
                }
                return Ok(entry);
            }
            if entry == 0 {
                return Ok(0);
            }
            blk = entry;
            level -= 1;
        }
    }

    /// Collect physical/pointer blocks under a tree subtree, enforcing
    /// that data entries at logical >= limit are zero. Returns the number
    /// of physical blocks found in the subtree.
    fn tree_collect(
        &mut self,
        blk: u64,
        level: u32,
        base: u64,
        limit: u64,
        phys: &mut alloc::vec::Vec<(u64, u64)>,
        ptrs: &mut alloc::vec::Vec<u64>,
    ) -> Result<u64, &'static str> {
        if !self.valid_data_block(blk) {
            return Err("Invalid tree pointer");
        }
        ptrs.push(blk);
        let mut page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        self.read_fs_block(blk, (&mut *page).try_into().unwrap())?;
        let span = Self::tree_span(level);
        let mut count = 0u64;
        for idx in 0..PFS4_PTRS_PER_BLOCK {
            let entry = u64::from_le_bytes(page[idx * 8..idx * 8 + 8].try_into().unwrap());
            if entry == 0 {
                continue;
            }
            let sub_base = base + idx as u64 * span;
            if level == 1 {
                if sub_base >= limit {
                    return Err("Stale block pointer beyond EOF");
                }
                if !self.valid_data_block(entry) {
                    return Err("Invalid tree data pointer");
                }
                push_interval(phys, entry);
                count += 1;
            } else {
                count += self.tree_collect(entry, level - 1, sub_base, limit, phys, ptrs)?;
            }
        }
        Ok(count)
    }

    fn validate_tree_inode(
        &mut self,
        ino: u32,
        txn: Option<&mut BitmapTxn>,
    ) -> Result<TreeLayout, &'static str> {
        let blk_idx = self.inode_start + (ino / 32) as u64;
        let mut iblock_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let iblock: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *iblock_page).try_into().unwrap();
        self.read_fs_block(blk_idx, iblock)?;
        self.validate_tree_inode_inner(ino, txn, iblock)
    }

    fn validate_tree_inode_inner(
        &mut self,
        ino: u32,
        txn: Option<&mut BitmapTxn>,
        iblock: &[u8; AFS2_BLOCK_SIZE],
    ) -> Result<TreeLayout, &'static str> {
        let ino_off = ((ino % 32) * 128) as usize;
        let mode = u16::from_le_bytes(iblock[ino_off..ino_off + 2].try_into().unwrap());
        if mode & 0xF000 != 0x8000 {
            return Err("Target inode is not a regular file");
        }
        let flag = iblock[ino_off + 0x64];
        if flag != 2 && flag != 3 {
            return Err("Not a tree-mapped inode");
        }
        let compressed = flag == 3;
        let size = u64::from_le_bytes(iblock[ino_off + 8..ino_off + 16].try_into().unwrap());
        let stored_len =
            u32::from_le_bytes(iblock[ino_off + 0x68..ino_off + 0x6C].try_into().unwrap()) as u64;
        if size > PFS4_MAX_FILE_BLOCKS * AFS2_BLOCK_SIZE as u64 {
            return Err("File exceeds maximum size");
        }
        let limit = if compressed {
            if stored_len < AFS_COMP_HEADER as u64
                || stored_len > AFS_COMP_MAX_STREAM as u64
                || size > AFS_COMP_MAX_LOGICAL as u64
            {
                return Err("Compressed file exceeds size limits");
            }
            stored_len.div_ceil(AFS2_BLOCK_SIZE as u64)
        } else {
            size.div_ceil(AFS2_BLOCK_SIZE as u64)
        };
        let root = Self::tree_root_of(iblock, ino_off);
        let mut layout = TreeLayout {
            size,
            compressed,
            stored_len,
            root,
            phys_intervals: alloc::vec::Vec::new(),
            ptr_blocks: alloc::vec::Vec::new(),
        };
        if root != 0 {
            self.tree_collect(root, 4, 0, limit, &mut layout.phys_intervals, &mut layout.ptr_blocks)?;
        }
        if first_overlap(&layout.phys_intervals, &layout.ptr_blocks).is_some() {
            return Err("Duplicate block reference in inode");
        }
        if let Some(txn) = txn {
            for &(s, l) in &layout.phys_intervals {
                if !self.txn_range_allocated(txn, s, l)? {
                    return Err("Referenced block not allocated");
                }
            }
            for &b in &layout.ptr_blocks {
                if !self.txn_get_bit(txn, b)? {
                    return Err("Referenced block not allocated");
                }
            }
        }
        Ok(layout)
    }

    /// Collect a legacy-mapped inode's blocks on a v4 volume (u32 fields
    /// zero-extended; strict range/duplicate/stale checks).
    fn collect_legacy_v4(
        &mut self,
        ino: u32,
        txn: Option<&mut BitmapTxn>,
    ) -> Result<LegacyLayoutV4, &'static str> {
        let blk_idx = self.inode_start + (ino / 32) as u64;
        let mut iblock_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let iblock: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *iblock_page).try_into().unwrap();
        self.read_fs_block(blk_idx, iblock)?;
        self.collect_legacy_v4_inner(ino, txn, iblock)
    }

    fn collect_legacy_v4_inner(
        &mut self,
        ino: u32,
        txn: Option<&mut BitmapTxn>,
        iblock: &[u8; AFS2_BLOCK_SIZE],
    ) -> Result<LegacyLayoutV4, &'static str> {
        let ino_off = ((ino % 32) * 128) as usize;
        let rd32 = |off: usize| u32::from_le_bytes(iblock[off..off + 4].try_into().unwrap()) as u64;
        let flag = iblock[ino_off + 0x64];
        if flag > 1 {
            return Err("Invalid inode compression flags");
        }
        let size = u64::from_le_bytes(iblock[ino_off + 8..ino_off + 16].try_into().unwrap());
        let stored_len =
            u32::from_le_bytes(iblock[ino_off + 0x68..ino_off + 0x6C].try_into().unwrap()) as u64;
        let n = if flag == AFS_COMP_FLAG {
            if stored_len < AFS_COMP_HEADER as u64 || stored_len > AFS_COMP_MAX_STREAM as u64 || size > AFS_COMP_MAX_LOGICAL as u64 {
                return Err("Compressed file exceeds size limits");
            }
            stored_len.div_ceil(AFS2_BLOCK_SIZE as u64)
        } else {
            let n = size.div_ceil(AFS2_BLOCK_SIZE as u64);
            if n > AFS2_MAX_FILE_BLOCKS as u64 {
                return Err("File exceeds maximum size");
            }
            n
        };
        let mut out = LegacyLayoutV4 {
            phys_intervals: alloc::vec::Vec::new(),
            ptr_blocks: alloc::vec::Vec::new(),
        };
        macro_rules! markv4 {
            ($blk:expr) => {{
                if !self.valid_data_block($blk) {
                    return Err("Invalid block pointer in inode");
                }
            }};
        }
        for i in 0..AFS2_DIRECT_BLOCKS {
            let ptr = rd32(ino_off + 0x2C + i * 4);
            if (i as u64) < n {
                markv4!(ptr);
                push_interval(&mut out.phys_intervals, ptr);
            } else if ptr != 0 {
                return Err("Stale block pointer beyond EOF");
            }
        }
        let mut scratch_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let s_ptr = rd32(ino_off + 0x5C);
        if n > AFS2_DIRECT_BLOCKS as u64 {
            markv4!(s_ptr);
            out.ptr_blocks.push(s_ptr);
            let tbl: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *scratch_page).try_into().unwrap();
            self.read_fs_block(s_ptr, tbl)?;
            for idx in 0..AFS2_INDIRECT_POINTERS {
                let ptr = u32::from_le_bytes(tbl[idx * 4..idx * 4 + 4].try_into().unwrap()) as u64;
                if (AFS2_DIRECT_BLOCKS as u64 + idx as u64) < n {
                    markv4!(ptr);
                    push_interval(&mut out.phys_intervals, ptr);
                } else if ptr != 0 {
                    return Err("Stale block pointer beyond EOF");
                }
            }
        } else if s_ptr != 0 {
            return Err("Stale block pointer beyond EOF");
        }
        let d_ptr = rd32(ino_off + 0x60);
        if n > AFS2_SINGLE_END as u64 {
            markv4!(d_ptr);
            out.ptr_blocks.push(d_ptr);
            let mut roots_page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            let roots: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *roots_page).try_into().unwrap();
            self.read_fs_block(d_ptr, roots)?;
            let need = (n - AFS2_SINGLE_END as u64).div_ceil(AFS2_INDIRECT_POINTERS as u64);
            for group in 0..AFS2_INDIRECT_POINTERS {
                let leaf = u32::from_le_bytes(roots[group * 4..group * 4 + 4].try_into().unwrap()) as u64;
                if (group as u64) < need {
                    markv4!(leaf);
                    out.ptr_blocks.push(leaf);
                    let tbl: &mut [u8; AFS2_BLOCK_SIZE] =
                        (&mut *scratch_page).try_into().unwrap();
                    self.read_fs_block(leaf, tbl)?;
                    for idx in 0..AFS2_INDIRECT_POINTERS {
                        let ptr =
                            u32::from_le_bytes(tbl[idx * 4..idx * 4 + 4].try_into().unwrap()) as u64;
                        if (AFS2_SINGLE_END as u64 + group as u64 * AFS2_INDIRECT_POINTERS as u64 + idx as u64) < n {
                            markv4!(ptr);
                            push_interval(&mut out.phys_intervals, ptr);
                        } else if ptr != 0 {
                            return Err("Stale block pointer beyond EOF");
                        }
                    }
                } else if leaf != 0 {
                    return Err("Stale block pointer beyond EOF");
                }
            }
        } else if d_ptr != 0 {
            return Err("Stale block pointer beyond EOF");
        }
        if first_overlap(&out.phys_intervals, &out.ptr_blocks).is_some() {
            return Err("Duplicate block reference in inode");
        }
        if let Some(txn) = txn {
            for &(s, l) in &out.phys_intervals {
                if !self.txn_range_allocated(txn, s, l)? {
                    return Err("Referenced block not allocated");
                }
            }
            for &b in &out.ptr_blocks {
                if !self.txn_get_bit(txn, b)? {
                    return Err("Referenced block not allocated");
                }
            }
        }
        Ok(out)
    }

    /// All blocks referenced by live inodes other than `exclude` (v4):
    /// tree and legacy layouts both collected strictly (no bitmap check).
    fn referenced_by_others_v4(
        &mut self,
        exclude: u32,
    ) -> Result<alloc::vec::Vec<(u64, u64)>, &'static str> {
        let mut all: alloc::vec::Vec<(u64, u64)> = alloc::vec::Vec::new();
        // Perf: read each inode-table block once and share it with the
        // per-inode collectors (8 device reads instead of up to 254).
        // This runs on every tree read (PF-01 ownership check), so the
        // walk must stay cheap when most inodes are empty.
        for grp in 0..(AFS2_MAX_INODES / 32) {
            let blk_idx = self.inode_start + grp as u64;
            let mut page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            self.read_fs_block(blk_idx, (&mut *page).try_into().unwrap())?;
            let page_arr: &[u8; AFS2_BLOCK_SIZE] = (&page[..]).try_into().unwrap();
            for slot in 0..32u32 {
                let ino = grp * 32 + slot;
                if ino < 2 || ino == exclude {
                    continue;
                }
                let ino_off = (slot as usize) * 128;
                let mode = u16::from_le_bytes(page_arr[ino_off..ino_off + 2].try_into().unwrap());
                if mode == 0 {
                    continue;
                }
                if mode & 0xF000 == 0x4000 {
                    let any_ptr = page_arr[ino_off + 0x2C..ino_off + 0x64]
                        .iter()
                        .any(|&b| b != 0)
                        || Self::tree_root_of(page_arr, ino_off) != 0;
                    if any_ptr {
                        return Err("Directory inode has data pointers");
                    }
                    continue;
                }
                let flag = page_arr[ino_off + 0x64];
                if flag >= 2 {
                    let l = self.validate_tree_inode_inner(ino, None, page_arr)?;
                    all.extend(l.phys_intervals);
                    all.extend(l.ptr_blocks.iter().map(|&b| (b, 1)));
                } else {
                    let l = self.collect_legacy_v4_inner(ino, None, page_arr)?;
                    all.extend(l.phys_intervals);
                    all.extend(l.ptr_blocks.iter().map(|&b| (b, 1)));
                }
            }
        }
        Ok(sort_merge_intervals(all))
    }

    /// Allocated (logical, physical) runs of a tree file, coalesced.
    /// Used by sparse-aware copy: holes are never materialized.
    fn tree_runs(&mut self, ino: u32) -> Result<alloc::vec::Vec<(u64, u64, u64)>, &'static str> {
        let layout = self.validate_tree_inode(ino, None)?;
        // Re-walk with logical positions (validate collected phys only).
        fn walk(
            fs: &mut AegisFsV4,
            blk: u64,
            level: u32,
            base: u64,
            runs: &mut alloc::vec::Vec<(u64, u64, u64)>,
        ) -> Result<(), &'static str> {
            let mut page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            fs.read_fs_block(blk, (&mut *page).try_into().unwrap())?;
            let child_span = AegisFsV4::tree_span(level);
            for idx in 0..PFS4_PTRS_PER_BLOCK {
                let entry = u64::from_le_bytes(page[idx * 8..idx * 8 + 8].try_into().unwrap());
                if entry == 0 {
                    continue;
                }
                let sub = base + idx as u64 * child_span;
                if level == 1 {
                    // Coalesce on the fly: memory is O(runs), not O(blocks).
                    if let Some(last) = runs.last_mut() {
                        let (ls, ps, len) = *last;
                        if ls + len == sub && ps + len == entry {
                            last.2 += 1;
                            continue;
                        }
                    }
                    runs.push((sub, entry, 1));
                } else {
                    walk(fs, entry, level - 1, sub, runs)?;
                }
            }
            Ok(())
        }
        let mut runs: alloc::vec::Vec<(u64, u64, u64)> = alloc::vec::Vec::new();
        if layout.root != 0 {
            walk(self, layout.root, 4, 0, &mut runs)?;
        }
        Ok(runs)
    }

    fn set_inode_size(&mut self, ino: u32, size: u64) -> Result<(), &'static str> {
        let blk_idx = self.inode_start + (ino / 32) as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let iblock: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *page).try_into().unwrap();
        self.read_fs_block(blk_idx, iblock)?;
        iblock[ino_off + 8..ino_off + 16].copy_from_slice(&size.to_le_bytes());
        Self::stamp_inode_crc(iblock, ino_off);
        self.commit_metadata_tx(&[(blk_idx, iblock)])
    }

    /// PF-01: live + snapshot-retained metadata block set. A file-data
    /// leaf must never alias any of these blocks.
    fn v4_meta_set(&mut self) -> Result<alloc::collections::BTreeSet<u64>, &'static str> {
        let mut meta = alloc::collections::BTreeSet::new();
        self.collect_dir_blocks(self.bitmap_dir_root, &mut meta)?;
        for i in 0..self.inode_block_count {
            meta.insert(self.inode_start + i);
        }
        if let Ok(dchain) = self.dir_chain_blocks_from(self.root_block) {
            for db in dchain {
                meta.insert(db);
            }
        } else {
            meta.insert(self.root_block);
        }
        if self.snap_table_block != PFS4_NO_SNAPSHOT_TABLE {
            meta.insert(self.snap_table_block);
        }
        self.collect_sec_and_csum_blocks_v4(&mut meta);
        for desc in self.snap_descs.clone() {
            self.collect_dir_blocks(desc.bitmap_blk, &mut meta)?;
            for i in 0..8u64 {
                meta.insert(desc.inode_start + i);
            }
            meta.insert(desc.root_blk);
        }
        Ok(meta)
    }

    /// PF-01: is `blk` marked allocated in the live segment bitmap?
    /// `cache` carries (seg_idx, segment page) across sequential reads.
    fn v4_live_block_allocated(
        &mut self,
        blk: u64,
        cache: &mut Option<(u64, crate::mm::pmm::PageBuffer)>,
    ) -> Result<bool, &'static str> {
        let seg_idx = blk / PFS4_SEG_BLOCKS;
        let hit = matches!(cache, Some((s, _)) if *s == seg_idx);
        if !hit {
            let sblk = self.dir_segment_ptr(self.bitmap_dir_root, seg_idx)?;
            if sblk == 0 {
                *cache = None;
                return Ok(false);
            }
            let mut page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            self.read_fs_block(sblk, (&mut *page).try_into().unwrap())?;
            *cache = Some((seg_idx, page));
        }
        let page = &cache.as_ref().ok_or("Segment cache missing")?.1;
        let off = ((blk % PFS4_SEG_BLOCKS) / 8) as usize;
        Ok(page[off] & (1u8 << ((blk % 8) as u8)) != 0)
    }

    /// Pointer-page blocks of `ino`'s tree referenced by any snapshot
    /// (via that snapshot's frozen inode copy). Live mutations must
    /// COW-clone these blocks instead of modifying them in place.
    fn snapshot_tree_ptrs(
        &mut self,
        ino: u32,
    ) -> Result<alloc::collections::BTreeSet<u64>, &'static str> {
        let mut out = alloc::collections::BTreeSet::new();
        if self.version != 4 {
            return Ok(out);
        }
        for desc in self.snap_descs.clone() {
            let blk_idx = desc.inode_start + (ino / 32) as u64;
            let ino_off = ((ino % 32) * 128) as usize;
            let mut page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            self.read_fs_block(blk_idx, (&mut *page).try_into().unwrap())?;
            let arr: &[u8; AFS2_BLOCK_SIZE] = (&page[..]).try_into().unwrap();
            let mode = u16::from_le_bytes(arr[ino_off..ino_off + 2].try_into().unwrap());
            if mode == 0 || mode & 0xF000 != 0x8000 {
                continue;
            }
            let flag = arr[ino_off + 0x64];
            if flag < 2 {
                continue;
            }
            let root = Self::tree_root_of(arr, ino_off);
            if root == 0 {
                continue;
            }
            let limit = if flag == 3 {
                let stored =
                    u32::from_le_bytes(arr[ino_off + 0x68..ino_off + 0x6C].try_into().unwrap());
                (stored as u64).div_ceil(AFS2_BLOCK_SIZE as u64)
            } else {
                u64::from_le_bytes(arr[ino_off + 8..ino_off + 16].try_into().unwrap())
                    .div_ceil(AFS2_BLOCK_SIZE as u64)
            };
            let mut phys: alloc::vec::Vec<(u64, u64)> = alloc::vec::Vec::new();
            let mut ptrs: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
            self.tree_collect(root, 4, 0, limit, &mut phys, &mut ptrs)?;
            out.extend(ptrs);
        }
        // Also protect tree pointer pages shared with other live reflinked inodes.
        if self.inode_is_reflinked(ino) {
            for other_ino in 2..self.materialized_inodes() {
                if other_ino == ino {
                    continue;
                }
                let blk_idx = self.inode_start + (other_ino / 32) as u64;
                let ino_off = ((other_ino % 32) * 128) as usize;
                let mut page =
                    crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
                if self.read_fs_block(blk_idx, (&mut *page).try_into().unwrap()).is_err() {
                    continue;
                }
                let arr: &[u8; AFS2_BLOCK_SIZE] = (&page[..]).try_into().unwrap();
                let mode = u16::from_le_bytes(arr[ino_off..ino_off + 2].try_into().unwrap());
                if mode == 0 || mode & 0xF000 != 0x8000 || arr[ino_off + PFS4_INODE_REFLINK_OFFSET] == 0 {
                    continue;
                }
                let flag = arr[ino_off + 0x64];
                if flag < 2 {
                    continue;
                }
                let root = Self::tree_root_of(arr, ino_off);
                if root == 0 {
                    continue;
                }
                let limit = u64::from_le_bytes(arr[ino_off + 8..ino_off + 16].try_into().unwrap())
                    .div_ceil(AFS2_BLOCK_SIZE as u64);
                let mut phys: alloc::vec::Vec<(u64, u64)> = alloc::vec::Vec::new();
                let mut ptrs: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
                if self.tree_collect(root, 4, 0, limit, &mut phys, &mut ptrs).is_ok() {
                    out.extend(ptrs);
                }
            }
        }
        Ok(out)
    }

    fn inode_is_reflinked(&mut self, ino: u32) -> bool {
        if self.version != 4 || ino < 2 || ino >= self.max_inodes() {
            return false;
        }
        let mut page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
            Some(p) => p,
            None => return false,
        };
        let ib: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *page).try_into().unwrap();
        if self.read_fs_block(self.inode_start + (ino / 32) as u64, ib).is_err() {
            return false;
        }
        ib[((ino % 32) * 128) as usize + PFS4_INODE_REFLINK_OFFSET] != 0
    }

    fn tree_read_range(
        &mut self,
        ino: u32,
        root: u64,
        size: u64,
        offset: usize,
        buf: &mut [u8],
    ) -> usize {
        if buf.is_empty() || offset as u64 >= size {
            return 0;
        }
        let want = buf.len().min((size - offset as u64) as usize);
        // PF-01: fail closed (returning 0 bytes read) if the metadata
        // set cannot be established; per-leaf checks below reject
        // metadata aliases and unallocated blocks.
        let meta = match self.v4_meta_set() {
            Ok(m) => m,
            Err(_) => return 0,
        };
        // Cross-inode ownership: blocks referenced by any other live
        // inode must never be exposed through this inode, even if a
        // corrupted leaf points at them. Computed once per read call
        // (merged intervals); only blocks actually touched by this
        // read are checked against it.
        let is_reflink = self.inode_is_reflinked(ino);
        let others = if is_reflink {
            alloc::vec::Vec::new()
        } else {
            match self.referenced_by_others_v4(ino) {
                Ok(o) => o,
                Err(_) => return 0,
            }
        };
        let mut seg_cache: Option<(u64, crate::mm::pmm::PageBuffer)> = None;
        let mut done = 0usize;
        let mut block_page =
            match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                Some(p) => p,
                None => return 0,
            };
        while done < want {
            let pos = offset + done;
            let logical = (pos / AFS2_BLOCK_SIZE) as u64;
            let in_blk = pos % AFS2_BLOCK_SIZE;
            let chunk = (AFS2_BLOCK_SIZE - in_blk).min(want - done);
            match self.tree_resolve(root, logical, &meta) {
                Ok(0) => {
                    buf[done..done + chunk].fill(0);
                }
                Ok(phys) => {
                    // PF-01: valid_data_block is enforced in
                    // tree_resolve; additionally reject metadata
                    // aliases, blocks owned by other inodes, and
                    // blocks not allocated live.
                    let idx_o = others.partition_point(|&(s, l)| s + l <= phys);
                    let owned_by_other =
                        idx_o < others.len() && others[idx_o].0 <= phys;
                    let m_hit = meta.contains(&phys);
                    let live_ok = self.v4_live_block_allocated(phys, &mut seg_cache).unwrap_or(false);
                    if m_hit || owned_by_other || !live_ok {
                        crate::kprintln!("[aegisfs] tree_read fail pos={pos} logical={logical} phys={phys} meta={m_hit} other={owned_by_other} live={live_ok}");
                        break;
                    }
                    if self
                        .read_fs_block(phys, (&mut *block_page).try_into().unwrap())
                        .is_err()
                    {
                        break;
                    }
                    if let Err(e) = crate::fs::aegisfs_csum::verify_block_checksum(phys, &*block_page) {
                        crate::kprintln!("[aegisfs] tree_read csum fail pos={pos} phys={phys} err={e}");
                        break;
                    }
                    buf[done..done + chunk]
                        .copy_from_slice(&block_page[in_blk..in_blk + chunk]);
                }
                Err(e) => {
                    crate::kprintln!("[aegisfs] tree_read resolve fail pos={pos} logical={logical} err={e}");
                    break;
                }
            }
            done += chunk;
        }
        done
    }

    /// Prune a tree subtree to `keep` logical blocks. Collects freed
    /// physical/pointer blocks and stages modified pointer-block
    /// copies. Snapshot COW: a modified page still referenced by a
    /// snapshot is cloned (fresh `txn_alloc` block staged instead)
    /// and the returned block swings the parent reference; the
    /// shared original is never written. Returns the (possibly
    /// cloned) block identity for this subtree root.
    #[allow(clippy::too_many_arguments)]
    fn tree_prune(
        &mut self,
        txn: &mut BitmapTxn,
        shared_ptrs: &alloc::collections::BTreeSet<u64>,
        blk: u64,
        level: u32,
        base: u64,
        keep: u64,
        staged: &mut alloc::vec::Vec<(u64, crate::mm::pmm::PageBuffer)>,
        freed_phys: &mut alloc::vec::Vec<(u64, u64)>,
        freed_ptrs: &mut alloc::vec::Vec<u64>,
    ) -> Result<u64, &'static str> {
        if blk == 0 {
            return Ok(0);
        }
        if !self.valid_data_block(blk) {
            return Err("Invalid tree pointer");
        }
        let mut page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        self.read_fs_block(blk, (&mut *page).try_into().unwrap())?;
        let child_span = Self::tree_span(level);
        let mut changed = false;
        for idx in 0..PFS4_PTRS_PER_BLOCK {
            let entry = u64::from_le_bytes(page[idx * 8..idx * 8 + 8].try_into().unwrap());
            if entry == 0 {
                continue;
            }
            let sub_base = base + idx as u64 * child_span;
            if sub_base >= keep {
                if level == 1 {
                    push_interval(freed_phys, entry);
                } else {
                    self.tree_collect_free(entry, level - 1, freed_phys, freed_ptrs)?;
                }
                page[idx * 8..idx * 8 + 8].copy_from_slice(&0u64.to_le_bytes());
                changed = true;
            } else if level > 1 && sub_base + child_span > keep {
                let child_new = self.tree_prune(
                    txn,
                    shared_ptrs,
                    entry,
                    level - 1,
                    sub_base,
                    keep,
                    staged,
                    freed_phys,
                    freed_ptrs,
                )?;
                if child_new != entry {
                    page[idx * 8..idx * 8 + 8].copy_from_slice(&child_new.to_le_bytes());
                    changed = true;
                }
            }
        }
        if !changed {
            return Ok(blk);
        }
        if shared_ptrs.contains(&blk) {
            let nb = self.txn_alloc(txn)?;
            staged.push((nb, page));
            Ok(nb)
        } else {
            staged.push((blk, page));
            Ok(blk)
        }
    }

    fn tree_collect_free(
        &mut self,
        blk: u64,
        level: u32,
        freed_phys: &mut alloc::vec::Vec<(u64, u64)>,
        freed_ptrs: &mut alloc::vec::Vec<u64>,
    ) -> Result<(), &'static str> {
        if !self.valid_data_block(blk) {
            return Err("Invalid tree pointer");
        }
        freed_ptrs.push(blk);
        let mut page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        self.read_fs_block(blk, (&mut *page).try_into().unwrap())?;
        for idx in 0..PFS4_PTRS_PER_BLOCK {
            let entry = u64::from_le_bytes(page[idx * 8..idx * 8 + 8].try_into().unwrap());
            if entry == 0 {
                continue;
            }
            if level == 1 {
                push_interval(freed_phys, entry);
            } else {
                self.tree_collect_free(entry, level - 1, freed_phys, freed_ptrs)?;
            }
        }
        Ok(())
    }

    fn truncate_tree_file(&mut self, ino: u32, new_size: u64) -> Result<(), &'static str> {
        // Chunked: each step frees at most ~8 bitmap segments' worth of
        // logical blocks, so one journal tx never exceeds capacity on
        // multi-segment spans. Each step is atomic; a crash/failure
        // midway leaves a valid shorter file.
        loop {
            let layout = self.validate_tree_inode(ino, None)?;
            if new_size >= layout.size {
                return Ok(());
            }
            let chunk_bytes = 8 * PFS4_SEG_BLOCKS * AFS2_BLOCK_SIZE as u64;
            let target = if layout.size - new_size > chunk_bytes {
                layout.size - chunk_bytes
            } else {
                new_size
            };
            self.truncate_tree_file_once(ino, target)?;
            if target == new_size {
                return Ok(());
            }
        }
    }

    fn truncate_tree_file_once(&mut self, ino: u32, new_size: u64) -> Result<(), &'static str> {
        let mut txn = self.bitmap_begin();
        let layout = self.validate_tree_inode(ino, Some(&mut txn))?;
        if new_size >= layout.size {
            return Ok(());
        }
        let is_reflink = self.inode_is_reflinked(ino);
        let others = self.referenced_by_others_v4(ino)?;
        if !is_reflink {
            let mut mine: alloc::vec::Vec<(u64, u64)> = layout.phys_intervals.clone();
            mine.extend(layout.ptr_blocks.iter().map(|&b| (b, 1)));
            mine.sort_by_key(|&(s, _)| s);
            for &(s, l) in &mine {
                let idx = others.partition_point(|&(os, ol)| os + ol <= s);
                if idx < others.len() && others[idx].0 < s + l {
                    return Err("Block shared with another file");
                }
            }
        }
        let keep = new_size.div_ceil(AFS2_BLOCK_SIZE as u64);
        let mut freed_phys: alloc::vec::Vec<(u64, u64)> = alloc::vec::Vec::new();
        let mut freed_ptrs: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        let mut staged: alloc::vec::Vec<(u64, crate::mm::pmm::PageBuffer)> = alloc::vec::Vec::new();
        // Snapshot COW for prune (see tree_prune).
        let shared_ptrs = self.snapshot_tree_ptrs(ino)?;
        let new_root = if keep == 0 {
            freed_phys.extend_from_slice(&layout.phys_intervals);
            freed_ptrs.extend_from_slice(&layout.ptr_blocks);
            0
        } else if layout.root == 0 {
            0
        } else {
            self.tree_prune(
                &mut txn,
                &shared_ptrs,
                layout.root,
                4,
                0,
                keep,
                &mut staged,
                &mut freed_phys,
                &mut freed_ptrs,
            )?
        };
        for &(s, l) in &freed_phys {
            if !is_reflink {
                self.txn_clear_range(&mut txn, s, l)?;
            } else {
                for b in s..(s + l) {
                    let idx = others.partition_point(|&(os, ol)| os + ol <= b);
                    let shared = idx < others.len() && others[idx].0 <= b && b < others[idx].0 + others[idx].1;
                    if !shared {
                        self.txn_clear_bit(&mut txn, b)?;
                    }
                }
            }
        }
        for &b in &freed_ptrs {
            if !is_reflink {
                self.txn_clear_bit(&mut txn, b)?;
            } else {
                let idx = others.partition_point(|&(os, ol)| os + ol <= b);
                let shared = idx < others.len() && others[idx].0 <= b && b < others[idx].0 + others[idx].1;
                if !shared {
                    self.txn_clear_bit(&mut txn, b)?;
                }
            }
        }
        let blk_idx = self.inode_start + (ino / 32) as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut inode_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let inode_block: &mut [u8; AFS2_BLOCK_SIZE] =
            (&mut *inode_page).try_into().unwrap();
        self.read_fs_block(blk_idx, inode_block)?;
        inode_block[ino_off + 8..ino_off + 16].copy_from_slice(&new_size.to_le_bytes());
        inode_block[ino_off + 0x70..ino_off + 0x78].copy_from_slice(&new_root.to_le_bytes());
        Self::stamp_inode_crc(inode_block, ino_off);
        self.txn_finalize(&mut txn);
        let free = self.txn_free_count(&txn);
        let sb = self.build_updated_superblock_v4(free)?;
        let mut entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> = alloc::vec::Vec::new();
        Self::txn_append_entries(&txn, &mut entries);
        for (b, page) in &staged {
            entries.push((*b, (&page[..]).try_into().unwrap()));
        }
        entries.push((blk_idx, inode_block));
        entries.push((0, &sb));
        self.commit_metadata_tx(&entries)
    }

    /// Per-block COW write for tree-mapped files (v4). Sparse holes are
    /// never materialized. Mirrors legacy write semantics: committed
    /// prefix on failure, old block intact until the publish tx.
    fn write_tree_file_at(
        &mut self,
        ino: u32,
        offset: usize,
        content: &[u8],
    ) -> Result<usize, &'static str> {
        if content.is_empty() {
            return Ok(0);
        }
        self.ensure_journal_capacity(16)?;
        if !self.dev.flush_is_durable() {
            return Err("Block device flush is not durable");
        }
        let blk_idx = self.inode_start + (ino / 32) as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut inode_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let inode_block: &mut [u8; AFS2_BLOCK_SIZE] =
            (&mut *inode_page).try_into().unwrap();
        self.read_fs_block(blk_idx, inode_block)?;
        let mut current_size =
            u64::from_le_bytes(inode_block[ino_off + 8..ino_off + 16].try_into().unwrap());
        let mut txn = self.bitmap_begin();
        // Fail closed on a corrupt/crafted existing tree before any
        // pointer page is followed or rewritten: full tree validation
        // (range, duplicate, allocated checks) runs in this same txn;
        // later writes still COW shared segments (txn_resolve_segment
        // cow_done tracking).
        self.validate_tree_inode(ino, Some(&mut txn))?;
        // Snapshot COW: pointer pages referenced by any snapshot must
        // never be modified in place. Computed once per write call;
        // snapshot references do not change during the call.
        let shared_ptrs = self.snapshot_tree_ptrs(ino)?;
        let is_reflink = inode_block[ino_off + PFS4_INODE_REFLINK_OFFSET] != 0;
        let other_live_refs = if is_reflink {
            self.referenced_by_others_v4(ino)?
        } else {
            alloc::vec::Vec::new()
        };
        let mut data_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let mut bytes_written = 0usize;
        while bytes_written < content.len() {
            let cur_pos = offset + bytes_written;
            let first_logical = (cur_pos / AFS2_BLOCK_SIZE) as u64;
            let leaf_group = first_logical >> 9;
            // Load or create the pointer path (stages 0=root..3=leaf) once
            // per 512-block (2 MiB) leaf group and batch all consecutive writes
            // in that leaf into a single atomic journal commit.
            let mut stages: alloc::vec::Vec<(u64, crate::mm::pmm::PageBuffer)> =
                alloc::vec::Vec::new();
            let mut cur_blk = Self::tree_root_of(inode_block, ino_off);
            for stage in 0..4u32 {
                let shift = 9 * (3 - stage);
                let idx = ((first_logical >> shift) & 511) as usize;
                let (blk, buf) = if cur_blk == 0 {
                    let nb = self.txn_alloc(&mut txn)?;
                    (nb, crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?)
                } else {
                    if !self.valid_data_block(cur_blk) {
                        return Err("Invalid tree pointer");
                    }
                    if !self.txn_get_bit(&mut txn, cur_blk)? {
                        return Err("Referenced block not allocated");
                    }
                    let mut pg =
                        crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
                    self.read_fs_block(cur_blk, (&mut *pg).try_into().unwrap())?;
                    if shared_ptrs.contains(&cur_blk) {
                        // COW: clone the shared pointer page; the
                        // parent entry (written below from `blk`)
                        // and/or the inode root swing to the clone in
                        // the same journal transaction. The original
                        // block stays snapshot-owned and untouched.
                        let nb = self.txn_alloc(&mut txn)?;
                        (nb, pg)
                    } else {
                        (cur_blk, pg)
                    }
                };
                if stage > 0 {
                    let parent = &mut stages[(stage - 1) as usize].1;
                    let pshift = 9 * (3 - (stage - 1));
                    let pidx = ((first_logical >> pshift) & 511) as usize;
                    parent[pidx * 8..pidx * 8 + 8].copy_from_slice(&blk.to_le_bytes());
                }
                if stage < 3 {
                    cur_blk = u64::from_le_bytes(buf[idx * 8..idx * 8 + 8].try_into().unwrap());
                    if cur_blk != 0 && !self.valid_data_block(cur_blk) {
                        return Err("Invalid tree pointer");
                    }
                }
                stages.push((blk, buf));
            }
            let mut batch_new_size = current_size;
            while bytes_written < content.len() {
                let p = offset + bytes_written;
                let logical = (p / AFS2_BLOCK_SIZE) as u64;
                if (logical >> 9) != leaf_group {
                    break;
                }
                // Keep well inside PFS4_JRNL_MAX_ENTRIES (63) after adding
                // 4 radix-tree pages + inode + superblock.
                if txn.dirty.len() >= 48 {
                    break;
                }
                let block_offset = p % AFS2_BLOCK_SIZE;
                let chunk_len =
                    (content.len() - bytes_written).min(AFS2_BLOCK_SIZE - block_offset);
                let leaf_idx = (logical & 511) as usize;
                let old_phys = u64::from_le_bytes(
                    stages[3].1[leaf_idx * 8..leaf_idx * 8 + 8].try_into().unwrap(),
                );
                if old_phys != 0 {
                    if !self.valid_data_block(old_phys) {
                        return Err("Invalid tree data pointer");
                    }
                    if !self.txn_get_bit(&mut txn, old_phys)? {
                        return Err("Referenced block not allocated");
                    }
                }
                data_page.fill(0);
                if (block_offset != 0 || chunk_len != AFS2_BLOCK_SIZE) && old_phys != 0 {
                    self.read_fs_block(old_phys, (&mut *data_page).try_into().unwrap())?;
                }
                data_page[block_offset..block_offset + chunk_len]
                    .copy_from_slice(&content[bytes_written..bytes_written + chunk_len]);
                let new_phys = self.txn_alloc(&mut txn)?;
                self.write_fs_block(new_phys, (&*data_page).try_into().unwrap())?;
                crate::fs::aegisfs_csum::record_block_checksum(new_phys, &*data_page);
                if old_phys != 0 {
                    let shared_live = is_reflink && {
                        let idx = other_live_refs.partition_point(|&(os, ol)| os + ol <= old_phys);
                        idx < other_live_refs.len()
                            && other_live_refs[idx].0 <= old_phys
                            && old_phys < other_live_refs[idx].0 + other_live_refs[idx].1
                    };
                    if !shared_live {
                        self.txn_clear_bit(&mut txn, old_phys)?;
                    }
                }
                stages[3].1[leaf_idx * 8..leaf_idx * 8 + 8]
                    .copy_from_slice(&new_phys.to_le_bytes());
                batch_new_size = batch_new_size.max((p + chunk_len) as u64);
                let prev_mb = bytes_written / (32 * 1024 * 1024);
                bytes_written += chunk_len;
                if bytes_written / (32 * 1024 * 1024) > prev_mb && content.len() >= 16 * 1024 * 1024 {
                    crate::kprintln!(
                        "[aegisfs] write {}/{} MiB",
                        bytes_written / (1024 * 1024),
                        content.len() / (1024 * 1024)
                    );
                }
            }
            inode_block[ino_off + 8..ino_off + 16].copy_from_slice(&batch_new_size.to_le_bytes());
            inode_block[ino_off + 0x70..ino_off + 0x78]
                .copy_from_slice(&stages[0].0.to_le_bytes());
            Self::stamp_inode_crc(inode_block, ino_off);
            self.txn_finalize(&mut txn);
            let free = self.txn_free_count(&txn);
            let sb = self.build_updated_superblock_v4(free)?;
            let mut entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> =
                alloc::vec::Vec::new();
            Self::txn_append_entries(&txn, &mut entries);
            for (b, page) in &stages {
                entries.push((*b, (&page[..]).try_into().unwrap()));
            }
            entries.push((blk_idx, inode_block));
            entries.push((0, &sb));
            self.commit_metadata_tx(&entries)?;
            txn.dirty.clear();
            txn.base_free = self.free_blocks;
            txn.free_delta = 0;
            current_size = batch_new_size;
        }
        Ok(bytes_written)
    }

    /// Tree variant of `publish_replacement` for v4 volumes: stage the
    /// new physical bytes as a fresh tree, verify by read-back, publish
    /// inode+bitmap+SB+pointer blocks in one tx, freeing the old layout
    /// (tree or legacy) in the same commit.
    fn publish_replacement_tree(
        &mut self,
        ino: u32,
        physical: &[u8],
        logical_len: usize,
        compressed: bool,
    ) -> Result<(), &'static str> {
        let phys_needed = physical.len().div_ceil(AFS2_BLOCK_SIZE) as u64;
        let mut txn = self.bitmap_begin();
        let blk_idx = self.inode_start + (ino / 32) as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut inode_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let inode_block: &mut [u8; AFS2_BLOCK_SIZE] =
            (&mut *inode_page).try_into().unwrap();
        self.read_fs_block(blk_idx, inode_block)?;
        let old_flag = inode_block[ino_off + 0x64];
        let (old_phys, old_ptrs): (alloc::vec::Vec<(u64, u64)>, alloc::vec::Vec<u64>) = if old_flag >= 2 {
            let l = self.validate_tree_inode(ino, Some(&mut txn))?;
            (l.phys_intervals, l.ptr_blocks)
        } else {
            let l = self.collect_legacy_v4(ino, Some(&mut txn))?;
            (l.phys_intervals, l.ptr_blocks)
        };
        let others = self.referenced_by_others_v4(ino)?;
        {
            let mut mine: alloc::vec::Vec<(u64, u64)> = old_phys.clone();
            mine.extend(old_ptrs.iter().map(|&b| (b, 1)));
            mine.sort_by_key(|&(s, _)| s);
            for &(s, l) in &mine {
                let idx = others.partition_point(|&(os, ol)| os + ol <= s);
                if idx < others.len() && others[idx].0 < s + l {
                    return Err("Block shared with another file");
                }
            }
        }
        // Allocate staged data and pointer blocks (old bits still set).
        let mut new_phys: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        for _ in 0..phys_needed {
            new_phys.push(self.txn_alloc(&mut txn)?);
        }
        let leaf_count = phys_needed.div_ceil(512);
        let l2_count = leaf_count.div_ceil(512);
        let l3_count = l2_count.div_ceil(512);
        let mut leaf_blks: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        for _ in 0..leaf_count {
            leaf_blks.push(self.txn_alloc(&mut txn)?);
        }
        let mut l2_blks: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        for _ in 0..l2_count {
            l2_blks.push(self.txn_alloc(&mut txn)?);
        }
        let mut l3_blks: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        for _ in 0..l3_count {
            l3_blks.push(self.txn_alloc(&mut txn)?);
        }
        let root_blk = if phys_needed > 0 {
            self.txn_alloc(&mut txn)?
        } else {
            0
        };
        for &(s, l) in &old_phys {
            self.txn_clear_range(&mut txn, s, l)?;
        }
        for &b in &old_ptrs {
            self.txn_clear_bit(&mut txn, b)?;
        }
        // Build pointer-block contents.
        let mut leaf_pages: alloc::vec::Vec<crate::mm::pmm::PageBuffer> = alloc::vec::Vec::new();
        for _ in 0..leaf_count {
            leaf_pages.push(
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?,
            );
        }
        let mut l2_pages: alloc::vec::Vec<crate::mm::pmm::PageBuffer> = alloc::vec::Vec::new();
        for _ in 0..l2_count {
            l2_pages.push(
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?,
            );
        }
        let mut l3_pages: alloc::vec::Vec<crate::mm::pmm::PageBuffer> = alloc::vec::Vec::new();
        for _ in 0..l3_count {
            l3_pages.push(
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?,
            );
        }
        let mut root_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        for (i, &p) in new_phys.iter().enumerate() {
            leaf_pages[i / 512][(i % 512) * 8..(i % 512) * 8 + 8].copy_from_slice(&p.to_le_bytes());
        }
        for (i, &b) in leaf_blks.iter().enumerate() {
            l2_pages[i / 512][(i % 512) * 8..(i % 512) * 8 + 8].copy_from_slice(&b.to_le_bytes());
        }
        for (i, &b) in l2_blks.iter().enumerate() {
            l3_pages[i / 512][(i % 512) * 8..(i % 512) * 8 + 8].copy_from_slice(&b.to_le_bytes());
        }
        for (i, &b) in l3_blks.iter().enumerate() {
            root_page[i * 8..i * 8 + 8].copy_from_slice(&b.to_le_bytes());
        }
        // Entry-count preflight BEFORE staging writes to disk.
        self.txn_finalize(&mut txn);
        let ptr_total = leaf_blks.len() + l2_blks.len() + l3_blks.len() + usize::from(root_blk != 0);
        if txn.dirty.len() + ptr_total + 2 > self.journal_max_entries() {
            return Err("Transaction exceeds journal capacity");
        }
        let free = self.txn_free_count(&txn);
        // Stage data + pointer blocks, flush, verify by read-back.
        let mut data_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        for (idx, &blk) in new_phys.iter().enumerate() {
            data_page.fill(0);
            let start = idx * AFS2_BLOCK_SIZE;
            let end = (start + AFS2_BLOCK_SIZE).min(physical.len());
            data_page[..end - start].copy_from_slice(&physical[start..end]);
            self.write_fs_block(blk, (&*data_page).try_into().unwrap())?;
            crate::fs::aegisfs_csum::record_block_checksum(blk, &*data_page);
        }
        for (i, &b) in leaf_blks.iter().enumerate() {
            self.write_fs_block(b, (&*leaf_pages[i]).try_into().unwrap())?;
        }
        for (i, &b) in l2_blks.iter().enumerate() {
            self.write_fs_block(b, (&*l2_pages[i]).try_into().unwrap())?;
        }
        for (i, &b) in l3_blks.iter().enumerate() {
            self.write_fs_block(b, (&*l3_pages[i]).try_into().unwrap())?;
        }
        if root_blk != 0 {
            self.write_fs_block(root_blk, (&*root_page).try_into().unwrap())?;
        }
        self.flush_device()?;
        let mut verify_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        for (idx, &blk) in new_phys.iter().enumerate() {
            let verify: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *verify_page).try_into().unwrap();
            self.read_fs_block(blk, verify)?;
            data_page.fill(0);
            let start = idx * AFS2_BLOCK_SIZE;
            let end = (start + AFS2_BLOCK_SIZE).min(physical.len());
            data_page[..end - start].copy_from_slice(&physical[start..end]);
            if verify[..] != data_page[..] {
                return Err("Staged replacement verification failed");
            }
        }
        // Publish atomically.
        inode_block[ino_off + 0x2C..ino_off + 0x5C].fill(0);
        inode_block[ino_off + 0x5C..ino_off + 0x64].fill(0);
        inode_block[ino_off + 0x64] = if compressed { 3 } else { 2 };
        let stored = if compressed { physical.len() as u32 } else { 0 };
        inode_block[ino_off + 0x68..ino_off + 0x6C].copy_from_slice(&stored.to_le_bytes());
        inode_block[ino_off + 8..ino_off + 16].copy_from_slice(&(logical_len as u64).to_le_bytes());
        inode_block[ino_off + 0x70..ino_off + 0x78].copy_from_slice(&root_blk.to_le_bytes());
        Self::stamp_inode_crc(inode_block, ino_off);
        let sb = self.build_updated_superblock_v4(free)?;
        let mut entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> = alloc::vec::Vec::new();
        Self::txn_append_entries(&txn, &mut entries);
        for (i, &b) in leaf_blks.iter().enumerate() {
            entries.push((b, (&*leaf_pages[i]).try_into().unwrap()));
        }
        for (i, &b) in l2_blks.iter().enumerate() {
            entries.push((b, (&*l2_pages[i]).try_into().unwrap()));
        }
        for (i, &b) in l3_blks.iter().enumerate() {
            entries.push((b, (&*l3_pages[i]).try_into().unwrap()));
        }
        if root_blk != 0 {
            entries.push((root_blk, (&*root_page).try_into().unwrap()));
        }
        entries.push((blk_idx, inode_block));
        entries.push((0, &sb));
        self.commit_metadata_tx(&entries)
    }

    /// Crash-safe whole-file replacement (compression enable/disable,
    /// compressed splice/truncate, plain materialized copies): stage the
    /// new physical contents into freshly allocated blocks, verify them by
    /// read-back, then publish inode pointers+representation+bitmap (old
    /// blocks freed) in ONE journal transaction. The old representation
    /// stays fully readable until that commit; a crash before it leaves
    /// the old file intact (staged blocks are free on disk), a crash
    /// during it is journal-atomic. Never exposes intermediate content.
    fn publish_replacement(
        &mut self,
        ino: u32,
        physical: &[u8],
        logical_len: usize,
        compressed: bool,
    ) -> Result<(), &'static str> {
        let phys_needed = physical.len().div_ceil(AFS2_BLOCK_SIZE);
        let leaf_count = if phys_needed > AFS2_SINGLE_END {
            (phys_needed - AFS2_SINGLE_END).div_ceil(AFS2_INDIRECT_POINTERS)
        } else {
            0
        };
        let entries_needed = 3
            + usize::from(phys_needed > AFS2_DIRECT_BLOCKS)
            + usize::from(phys_needed > AFS2_SINGLE_END)
            + leaf_count;
        self.ensure_journal_capacity(entries_needed)?;
        let blk_idx = self.inode_start + (ino / 32) as u64 as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut bitmap_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let bitmap: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *bitmap_page).try_into().unwrap();
        self.read_fs_block(self.bitmap_block, bitmap)?;
        // Validate the old representation before anything is staged/freed.
        let old = self.inode_layout(ino, Some(bitmap))?;
        if old.mode & 0xF000 != 0x8000 {
            return Err("Target inode is not a regular file");
        }
        let others = self.referenced_by_others(ino)?;
        for b in old.phys_blocks.iter().chain(old.table_blocks.iter()) {
            if others.contains(b) {
                return Err("Block shared with another file");
            }
        }
        let mut inode_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let inode_block: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *inode_page).try_into().unwrap();
        self.read_fs_block(blk_idx, inode_block)?;
        // Allocate staged blocks while old bits are still set (disjoint).
        // Snapshot exclusion inside allocate_file_block protects pinned
        // snapshot blocks; publish frees old bits in the same tx.
        let mut new_phys: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        for _ in 0..phys_needed {
            new_phys.push(self.allocate_file_block(bitmap)?);
        }
        let single_blk = if phys_needed > AFS2_DIRECT_BLOCKS {
            self.allocate_file_block(bitmap)?
        } else {
            0
        };
        let root_blk = if phys_needed > AFS2_SINGLE_END {
            self.allocate_file_block(bitmap)?
        } else {
            0
        };
        let mut leaf_blks: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        for _ in 0..leaf_count {
            leaf_blks.push(self.allocate_file_block(bitmap)?);
        }
        for &b in old.phys_blocks.iter().chain(old.table_blocks.iter()) {
            bitmap[(b / 8) as usize] &= !(1u8 << ((b % 8) as u8));
        }
        // Build new pointer-table contents in RAM.
        let mut single_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let mut roots_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let mut leaf_pages: alloc::vec::Vec<crate::mm::pmm::PageBuffer> = alloc::vec::Vec::new();
        for _ in 0..leaf_count {
            leaf_pages.push(
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?,
            );
        }
        for i in AFS2_DIRECT_BLOCKS..phys_needed.min(AFS2_SINGLE_END) {
            let idx = i - AFS2_DIRECT_BLOCKS;
            single_page[idx * 4..idx * 4 + 4].copy_from_slice(&(new_phys[i] as u32).to_le_bytes());
        }
        for (g, &lb) in leaf_blks.iter().enumerate() {
            roots_page[g * 4..g * 4 + 4].copy_from_slice(&(lb as u32).to_le_bytes());
            for idx in 0..AFS2_INDIRECT_POINTERS {
                let phys = AFS2_SINGLE_END + g * AFS2_INDIRECT_POINTERS + idx;
                if phys < phys_needed {
                    leaf_pages[g][idx * 4..idx * 4 + 4]
                        .copy_from_slice(&(new_phys[phys] as u32).to_le_bytes());
                }
            }
        }
        // Stage data + tables plain, then flush before publication.
        let mut data_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        for (idx, &blk) in new_phys.iter().enumerate() {
            data_page.fill(0);
            let start = idx * AFS2_BLOCK_SIZE;
            let end = (start + AFS2_BLOCK_SIZE).min(physical.len());
            data_page[..end - start].copy_from_slice(&physical[start..end]);
            self.write_fs_block(blk, (&*data_page).try_into().unwrap())?;
            crate::fs::aegisfs_csum::record_block_checksum(blk, &*data_page);
        }
        if single_blk != 0 {
            self.write_fs_block(single_blk, (&*single_page).try_into().unwrap())?;
        }
        if root_blk != 0 {
            self.write_fs_block(root_blk, (&*roots_page).try_into().unwrap())?;
        }
        for (g, &lb) in leaf_blks.iter().enumerate() {
            self.write_fs_block(lb, (&*leaf_pages[g]).try_into().unwrap())?;
        }
        self.flush_device()?;
        // Read-back verification of the staged representation.
        let mut verify_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        for (idx, &blk) in new_phys.iter().enumerate() {
            let verify: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *verify_page).try_into().unwrap();
            self.read_fs_block(blk, verify)?;
            data_page.fill(0);
            let start = idx * AFS2_BLOCK_SIZE;
            let end = (start + AFS2_BLOCK_SIZE).min(physical.len());
            data_page[..end - start].copy_from_slice(&physical[start..end]);
            if verify[..] != data_page[..] {
                return Err("Staged replacement verification failed");
            }
        }
        if single_blk != 0 {
            let verify: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *verify_page).try_into().unwrap();
            self.read_fs_block(single_blk, verify)?;
            if verify[..] != single_page[..] {
                return Err("Staged replacement verification failed");
            }
        }
        if root_blk != 0 {
            let verify: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *verify_page).try_into().unwrap();
            self.read_fs_block(root_blk, verify)?;
            if verify[..] != roots_page[..] {
                return Err("Staged replacement verification failed");
            }
            for (g, &lb) in leaf_blks.iter().enumerate() {
                let verify: &mut [u8; AFS2_BLOCK_SIZE] =
                    (&mut *verify_page).try_into().unwrap();
                self.read_fs_block(lb, verify)?;
                if verify[..] != leaf_pages[g][..] {
                    return Err("Staged replacement verification failed");
                }
            }
        }
        // Publish atomically: new pointers/representation + bitmap swap.
        for i in 0..AFS2_DIRECT_BLOCKS {
            let v = if i < phys_needed { new_phys[i] } else { 0 };
            inode_block[ino_off + 0x2C + i * 4..ino_off + 0x2C + i * 4 + 4]
                .copy_from_slice(&(v as u32).to_le_bytes());
        }
        inode_block[ino_off + 0x5C..ino_off + 0x60].copy_from_slice(&(single_blk as u32).to_le_bytes());
        inode_block[ino_off + 0x60..ino_off + 0x64].copy_from_slice(&(root_blk as u32).to_le_bytes());
        inode_block[ino_off + 0x64] = if compressed { AFS_COMP_FLAG } else { 0 };
        let stored = if compressed { physical.len() as u32 } else { 0 };
        inode_block[ino_off + 0x68..ino_off + 0x6C].copy_from_slice(&stored.to_le_bytes());
        inode_block[ino_off + 8..ino_off + 16].copy_from_slice(&(logical_len as u64).to_le_bytes());
        Self::stamp_inode_crc(inode_block, ino_off);
        let sb = self.build_updated_superblock(bitmap)?;
        let mut entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> = alloc::vec::Vec::new();
        entries.push((self.bitmap_block, bitmap));
        entries.push((blk_idx, inode_block));
        entries.push((0, &sb));
        if single_blk != 0 {
            entries.push((single_blk, (&*single_page).try_into().unwrap()));
        }
        if root_blk != 0 {
            entries.push((root_blk, (&*roots_page).try_into().unwrap()));
        }
        for (g, &lb) in leaf_blks.iter().enumerate() {
            entries.push((lb, (&*leaf_pages[g]).try_into().unwrap()));
        }
        self.commit_metadata_tx(&entries)
    }

    /// Store `logical` as the file's (compressed) physical stream.
    /// Crash-safe replacement (see `publish_replacement`): compress and
    /// validate in RAM, stage into fresh blocks, then publish inode
    /// mapping + representation + bitmap swap in one journal transaction.
    /// The previous representation stays readable and unchanged until
    /// that commit; recovery yields exactly the old or the new file.
    fn store_compressed(
        &mut self,
        _clean: &str,
        ino: u32,
        logical: &[u8],
    ) -> Result<(), &'static str> {
        if logical.len() > AFS_COMP_MAX_LOGICAL {
            return Err("Compressed file too large");
        }
        self.ensure_journal_capacity(2)?;
        let cap = logical.len().saturating_mul(2).saturating_add(128);
        let mut comp_page =
            crate::mm::pmm::PageBuffer::new(cap.max(1)).ok_or("Out of memory")?;
        let payload_len = lz_compress(logical, &mut comp_page).ok_or("Compression failed")?;
        let stream_len = AFS_COMP_HEADER + payload_len;
        let mut stream_page =
            crate::mm::pmm::PageBuffer::new(stream_len.max(1)).ok_or("Out of memory")?;
        stream_page[0..4].copy_from_slice(AFS_COMP_MAGIC);
        stream_page[4..8].copy_from_slice(&(logical.len() as u32).to_le_bytes());
        stream_page[8..12].copy_from_slice(&crc32(logical).to_le_bytes());
        stream_page[AFS_COMP_HEADER..stream_len].copy_from_slice(&comp_page[..payload_len]);
        // Validate the compressed payload round-trips to the exact logical
        // bytes before any on-disk state is touched.
        let mut check_page =
            crate::mm::pmm::PageBuffer::new(logical.len().max(1)).ok_or("Out of memory")?;
        if lz_decompress(&comp_page[..payload_len], &mut check_page[..logical.len()])
            != Some(logical.len())
            || check_page[..logical.len()] != logical[..]
        {
            return Err("Compression failed");
        }
        if self.version == 4 {
            self.publish_replacement_tree(ino, &stream_page[..stream_len], logical.len(), true)
        } else {
            self.publish_replacement(ino, &stream_page[..stream_len], logical.len(), true)
        }
    }

    fn write_compressed_spliced(
        &mut self,
        clean: &str,
        ino: u32,
        offset: usize,
        content: &[u8],
    ) -> Result<usize, &'static str> {
        let (old_page, old_len) = self
            .read_compressed_logical(ino)
            .ok_or("Corrupt compressed file")?;
        let new_len = old_len.max(
            offset
                .checked_add(content.len())
                .ok_or("File size overflow")?,
        );
        if new_len > AFS_COMP_MAX_LOGICAL {
            return Err("Compressed file too large");
        }
        let mut buf_page =
            crate::mm::pmm::PageBuffer::new(new_len.max(1)).ok_or("Out of memory")?;
        buf_page[..new_len].fill(0);
        buf_page[..old_len].copy_from_slice(&old_page[..old_len]);
        buf_page[offset..offset + content.len()].copy_from_slice(content);
        self.store_compressed(clean, ino, &buf_page[..new_len])?;
        Ok(content.len())
    }

    /// Enable/disable transparent whole-file compression (v3 only).
    pub fn set_compressed(&mut self, name: &str, enable: bool) -> Result<(), &'static str> {
        let comp_ok = (self.version == 3 && self.features & AFS3_FEATURE_COMPRESSION != 0)
            || (self.version == 4 && self.features & PFS4_FEATURE_COMPRESSION != 0);
        if !comp_ok {
            return Err("Compression requires AegisFS v3");
        }
        let clean = name.trim_start_matches('/');
        let ino = self.lookup(clean).ok_or("File not found")?;
        let blk_idx = self.inode_start + (ino / 32) as u64 as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut iblock_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let iblock: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *iblock_page).try_into().unwrap();
        self.read_fs_block(blk_idx, iblock)?;
        if iblock[ino_off + 0x64] > 3 {
            return Err("Invalid inode compression flags");
        }
        let is_comp = iblock[ino_off + 0x64] == AFS_COMP_FLAG || iblock[ino_off + 0x64] == 3;
        if is_comp == enable {
            return Ok(());
        }
        if enable {
            let size = u64::from_le_bytes(iblock[ino_off + 8..ino_off + 16].try_into().unwrap()) as usize;
            if size > AFS_COMP_MAX_LOGICAL {
                return Err("Compressed file too large");
            }
            let mut buf_page =
                crate::mm::pmm::PageBuffer::new(size.max(1)).ok_or("Out of memory")?;
            if size > 0 && self.read_file_at(ino, 0, &mut buf_page[..size]) != size {
                return Err("Short read during compression");
            }
            self.store_compressed(clean, ino, &buf_page[..size])
        } else {
            let (page, len) = self
                .read_compressed_logical(ino)
                .ok_or("Corrupt compressed file")?;
            // Atomic COW replacement with the plain representation; the
            // compressed file stays intact until the publish commit.
            if self.version == 4 {
                self.publish_replacement_tree(ino, &page[..len], len, false)
            } else {
                self.publish_replacement(ino, &page[..len], len, false)
            }
        }
    }

    pub fn truncate_file(&mut self, filename: &str, new_size: usize) -> Result<(), &'static str> {
        let filename = filename.trim_start_matches('/');
        let ino = self.lookup(filename).ok_or("File not found")?;
        if ino < 2 || ino >= self.max_inodes() {
            return Err("Invalid inode");
        }
        let blk_idx = self.inode_start + (ino / 32) as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut inode_block = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(blk_idx, &mut inode_block)?;
        let current_size =
            u64::from_le_bytes(inode_block[ino_off + 8..ino_off + 16].try_into().unwrap()) as usize;
        if new_size >= current_size {
            return Ok(());
        }
        let flag = inode_block[ino_off + 0x64];
        if flag == AFS_COMP_FLAG || flag == 3 {
            let (page, _logical_len) = self
                .read_compressed_logical(ino)
                .ok_or("Corrupt compressed file")?;
            return self.store_compressed(filename, ino, &page[..new_size]);
        }
        if self.version == 4 {
            if flag == 2 {
                return self.truncate_tree_file(ino, new_size as u64);
            }
            return Err("Legacy-mapped file on v4 volume must be migrated via copy");
        }
        // Strict layout validation with the shared destructive-operation
        // rules: invalid/stale/duplicate pointers or unallocated
        // references reject here, before any mutation.
        {
            let mut bitmap_page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            let bm: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *bitmap_page).try_into().unwrap();
            self.read_fs_block(self.bitmap_block, bm)?;
            self.inode_layout(ino, Some(bm))?;
        }
        let keep_blocks = new_size.div_ceil(AFS2_BLOCK_SIZE);
        // F2 pass 1 (read-only): classify every referenced block as retained
        // or freed and reject duplicates/shared references before any
        // mutation. A block referenced from both ranges must never be freed.
        {
            let js = self.journal_start;
            let mut retained_page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            let mut freed_page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            let retained_set: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *retained_page).try_into().unwrap();
            retained_set.fill(0);
            let freed_set: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *freed_page).try_into().unwrap();
            freed_set.fill(0);
            let mut dup_freed = false;
            let mut dup_retained = false;
            for logical in 0..AFS2_DIRECT_BLOCKS {
                let p = ino_off + 0x2C + logical * size_of::<u32>();
                let blk = u32::from_le_bytes(inode_block[p..p + 4].try_into().unwrap()) as u64;
                Self::classify_block(retained_set, freed_set, &mut dup_freed, &mut dup_retained, blk, logical < keep_blocks, js);
            }
            let s_off = ino_off + 0x2C + AFS2_DIRECT_BLOCKS * size_of::<u32>();
            let s_tbl = u32::from_le_bytes(inode_block[s_off..s_off + 4].try_into().unwrap()) as u64;
            if self.valid_data_block(s_tbl) {
                // L1: a retained table block already referenced as retained
                // (data or another table) is corrupt aliasing - reject here,
                // read-only, before any mutation or journal entry exists.
                if keep_blocks > AFS2_DIRECT_BLOCKS && Self::block_marked(&retained_set, s_tbl) {
                    return Err("Duplicate block reference in truncate range");
                }
                Self::classify_block(retained_set, freed_set, &mut dup_freed, &mut dup_retained, s_tbl, keep_blocks > AFS2_DIRECT_BLOCKS, js);
                let mut table = [0u8; AFS2_BLOCK_SIZE];
                self.read_fs_block(s_tbl, &mut table)?;
                for idx in 0..AFS2_INDIRECT_POINTERS {
                    let p = idx * size_of::<u32>();
                    let blk = u32::from_le_bytes(table[p..p + 4].try_into().unwrap()) as u64;
                    Self::classify_block(retained_set, freed_set, &mut dup_freed, &mut dup_retained, blk, AFS2_DIRECT_BLOCKS + idx < keep_blocks, js);
                }
            }
            let d_off = s_off + size_of::<u32>();
            let d_root = u32::from_le_bytes(inode_block[d_off..d_off + 4].try_into().unwrap()) as u64;
            if self.valid_data_block(d_root) {
                if keep_blocks > AFS2_SINGLE_END && Self::block_marked(&retained_set, d_root) {
                    return Err("Duplicate block reference in truncate range");
                }
                Self::classify_block(retained_set, freed_set, &mut dup_freed, &mut dup_retained, d_root, keep_blocks > AFS2_SINGLE_END, js);
                let keep_group_v = if keep_blocks > AFS2_SINGLE_END {
                    (keep_blocks - AFS2_SINGLE_END) / AFS2_INDIRECT_POINTERS
                } else {
                    usize::MAX
                };
                let mut roots_v = [0u8; AFS2_BLOCK_SIZE];
                self.read_fs_block(d_root, &mut roots_v)?;
                for group in 0..AFS2_INDIRECT_POINTERS {
                    let rp = group * size_of::<u32>();
                    let leaf = u32::from_le_bytes(roots_v[rp..rp + 4].try_into().unwrap()) as u64;
                    if !self.valid_data_block(leaf) {
                        continue;
                    }
                    if keep_blocks > AFS2_SINGLE_END && group <= keep_group_v && Self::block_marked(&retained_set, leaf) {
                        return Err("Duplicate block reference in truncate range");
                    }
                    Self::classify_block(retained_set, freed_set, &mut dup_freed, &mut dup_retained, leaf, keep_blocks > AFS2_SINGLE_END && group <= keep_group_v, js);
                    let mut table = [0u8; AFS2_BLOCK_SIZE];
                    self.read_fs_block(leaf, &mut table)?;
                    for idx in 0..AFS2_INDIRECT_POINTERS {
                        let p = idx * size_of::<u32>();
                        let blk = u32::from_le_bytes(table[p..p + 4].try_into().unwrap()) as u64;
                        Self::classify_block(retained_set, freed_set, &mut dup_freed, &mut dup_retained, blk, AFS2_SINGLE_END + group * AFS2_INDIRECT_POINTERS + idx < keep_blocks, js);
                    }
                }
            }
            if dup_freed || dup_retained {
                return Err("Duplicate block reference in truncate range");
            }
            for blk in (AFS2_FIRST_DATA_BLOCK as u64)..js {
                if Self::block_marked(&retained_set, blk) && Self::block_marked(&freed_set, blk) {
                    return Err("Duplicate block reference in truncate range");
                }
            }
            // Ownership: every block about to be freed must be allocated in
            // the live bitmap and must not be referenced by any other file.
            let mut bitmap_page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            {
                let bm: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *bitmap_page).try_into().unwrap();
                self.read_fs_block(self.bitmap_block, bm)?;
                for blk in (AFS2_FIRST_DATA_BLOCK as u64)..js {
                    if Self::block_marked(&freed_set, blk) && !Self::block_marked(bm, blk) {
                        return Err("Freed block not allocated in truncate range");
                    }
                }
            }
            let others = self.referenced_by_others(ino)?;
            for blk in (AFS2_FIRST_DATA_BLOCK as u64)..js {
                if Self::block_marked(&freed_set, blk) && others.contains(&blk) {
                    return Err("Block shared with another file");
                }
            }
        }
        let mut bitmap = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(self.bitmap_block, &mut bitmap)?;
        let journal_start = self.journal_start;
        let mut free_block = |blk: u64| {
            if blk >= AFS2_FIRST_DATA_BLOCK as u64 && blk < journal_start {
                bitmap[(blk / 8) as usize] &= !(1 << ((blk % 8) as u8));
            }
        };
        for logical in keep_blocks..AFS2_DIRECT_BLOCKS {
            let pointer = ino_off + 0x2C + logical * size_of::<u32>();
            let block = u32::from_le_bytes(inode_block[pointer..pointer + 4].try_into().unwrap()) as u64;
            free_block(block);
            inode_block[pointer..pointer + 4].copy_from_slice(&0u32.to_le_bytes());
        }
        // Free indirect ranges beyond keep_blocks (previously leaked).
        // F3: no pointer-table block is written in place before the commit.
        // Modified tables that remain live are buffered here and journaled
        // in the single commit below; fully-freed tables are never written
        // (their contents become irrelevant once freed and dereferenced).
        let mut single_buf = [0u8; AFS2_BLOCK_SIZE];
        let mut single_modified = false;
        let mut leaf_buf = [0u8; AFS2_BLOCK_SIZE];
        let mut leaf_modified = false;
        let mut keep_leaf_blk: u64 = 0;
        let mut roots_buf = [0u8; AFS2_BLOCK_SIZE];
        let mut roots_modified = false;
        let single_off = ino_off + 0x2C + AFS2_DIRECT_BLOCKS * size_of::<u32>();
        let single = u32::from_le_bytes(inode_block[single_off..single_off + 4].try_into().unwrap()) as u64;
        if single != 0 {
            if self.valid_data_block(single) {
                let mut table = [0u8; AFS2_BLOCK_SIZE];
                self.read_fs_block(single, &mut table)?;
                if keep_blocks <= AFS2_DIRECT_BLOCKS {
                    for ptr in table.chunks_exact(size_of::<u32>()) {
                        free_block(u32::from_le_bytes(ptr.try_into().unwrap()) as u64);
                    }
                    free_block(single);
                    inode_block[single_off..single_off + 4].copy_from_slice(&0u32.to_le_bytes());
                } else if keep_blocks < AFS2_SINGLE_END {
                    for idx in (keep_blocks - AFS2_DIRECT_BLOCKS)..AFS2_INDIRECT_POINTERS {
                        let p = idx * size_of::<u32>();
                        free_block(u32::from_le_bytes(table[p..p + 4].try_into().unwrap()) as u64);
                        table[p..p + 4].copy_from_slice(&0u32.to_le_bytes());
                    }
                    single_buf.copy_from_slice(&table);
                    single_modified = true;
                }
            } else {
                inode_block[single_off..single_off + 4].copy_from_slice(&0u32.to_le_bytes());
            }
        }
        let double_off = single_off + size_of::<u32>();
        let double = u32::from_le_bytes(inode_block[double_off..double_off + 4].try_into().unwrap()) as u64;
        if double != 0 {
            if self.valid_data_block(double) {
                let mut roots = [0u8; AFS2_BLOCK_SIZE];
                self.read_fs_block(double, &mut roots)?;
                if keep_blocks <= AFS2_SINGLE_END {
                    for ptr in roots.chunks_exact(size_of::<u32>()) {
                        let leaf = u32::from_le_bytes(ptr.try_into().unwrap()) as u64;
                        if self.valid_data_block(leaf) {
                            let mut table = [0u8; AFS2_BLOCK_SIZE];
                            self.read_fs_block(leaf, &mut table)?;
                            for entry in table.chunks_exact(size_of::<u32>()) {
                                free_block(u32::from_le_bytes(entry.try_into().unwrap()) as u64);
                            }
                            free_block(leaf);
                        }
                    }
                    free_block(double);
                    inode_block[double_off..double_off + 4].copy_from_slice(&0u32.to_le_bytes());
                } else {
                    let keep_idx = keep_blocks - AFS2_SINGLE_END;
                    let keep_group = keep_idx / AFS2_INDIRECT_POINTERS;
                    let keep_leaf_idx = keep_idx % AFS2_INDIRECT_POINTERS;
                    let mut roots_changed = false;
                    for group in 0..AFS2_INDIRECT_POINTERS {
                        let rp = group * size_of::<u32>();
                        let leaf = u32::from_le_bytes(roots[rp..rp + 4].try_into().unwrap()) as u64;
                        if leaf == 0 || group < keep_group {
                            continue;
                        }
                        if !self.valid_data_block(leaf) {
                            roots[rp..rp + 4].copy_from_slice(&0u32.to_le_bytes());
                            roots_changed = true;
                            continue;
                        }
                        let mut table = [0u8; AFS2_BLOCK_SIZE];
                        self.read_fs_block(leaf, &mut table)?;
                        let start = if group == keep_group { keep_leaf_idx } else { 0 };
                        for idx in start..AFS2_INDIRECT_POINTERS {
                            let p = idx * size_of::<u32>();
                            free_block(u32::from_le_bytes(table[p..p + 4].try_into().unwrap()) as u64);
                            table[p..p + 4].copy_from_slice(&0u32.to_le_bytes());
                        }
                        if group == keep_group {
                            leaf_buf.copy_from_slice(&table);
                            leaf_modified = true;
                            keep_leaf_blk = leaf;
                        } else {
                            free_block(leaf);
                            roots[rp..rp + 4].copy_from_slice(&0u32.to_le_bytes());
                            roots_changed = true;
                        }
                    }
                    if roots_changed {
                        roots_buf.copy_from_slice(&roots);
                        roots_modified = true;
                    }
                }
            } else {
                inode_block[double_off..double_off + 4].copy_from_slice(&0u32.to_le_bytes());
            }
        }
        inode_block[ino_off + 8..ino_off + 16].copy_from_slice(&(new_size as u64).to_le_bytes());
        Self::stamp_inode_crc(&mut inode_block, ino_off);
        let sb = self.build_updated_superblock(&bitmap)?;
        // F3: bitmap, inode, superblock, and every modified live pointer
        // table commit in this single journal transaction (bounded at
        // 3 + 3 = 6 entries, within the 7-slot journal). Nothing was
        // written in place before this point, so a failure or crash before
        // COMMITTED leaves the previous file state fully intact.
        let mut entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> = alloc::vec::Vec::new();
        entries.push((self.bitmap_block, &bitmap));
        entries.push((blk_idx, &inode_block));
        entries.push((0, &sb));
        if single_modified {
            entries.push((single, &single_buf));
        }
        if leaf_modified {
            entries.push((keep_leaf_blk, &leaf_buf));
        }
        if roots_modified {
            entries.push((double, &roots_buf));
        }
        self.ensure_journal_capacity(entries.len())?;
        self.commit_metadata_tx(&entries)?;
        Ok(())
    }

    /// Zero-copy O(1) CoW reflink clone for AegisFS v4 tree-mapped regular files.
    /// Shares the 4-level extent tree root between `src_name` and `dst_name` and
    /// marks both inodes as reflinked so subsequent writes or truncates CoW-clone
    /// modified blocks and pointer pages without duplicating unchanged data.
    pub fn reflink_file(&mut self, src_name: &str, dst_name: &str) -> Result<usize, &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        if self.version != 4 {
            return Err("Reflinks require AegisFS v4");
        }
        let src_clean = src_name.trim_start_matches('/');
        let dst_clean = dst_name.trim_start_matches('/');
        let src_ino = self.lookup(src_clean).ok_or("Source file not found")?;
        if self.lookup(dst_clean) == Some(src_ino) {
            return Ok(self.get_file_size(src_ino).unwrap_or(0));
        }
        let src_blk_idx = self.inode_start + (src_ino / 32) as u64;
        let src_off = ((src_ino % 32) * 128) as usize;
        let mut src_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        self.read_fs_block(src_blk_idx, (&mut *src_page).try_into().unwrap())?;
        let src_mode = u16::from_le_bytes(src_page[src_off..src_off + 2].try_into().unwrap());
        if src_mode & 0xF000 != 0x8000 {
            return Err("Source is not a regular file");
        }
        let src_flag = src_page[src_off + 0x64];
        if src_flag != 2 {
            // Fall back to regular copy for compressed or legacy-mapped files.
            return self.copy_file(src_name, dst_name);
        }
        let src_size = u64::from_le_bytes(src_page[src_off + 8..src_off + 16].try_into().unwrap());
        let src_root = Self::tree_root_of((&src_page[..]).try_into().unwrap(), src_off);
        let dst_ino = match self.lookup(dst_clean) {
            Some(i) => {
                self.truncate_file(dst_clean, 0)?;
                i
            }
            None => self.touch_owned(
                dst_clean,
                0,
                0,
                if dst_clean.starts_with("Users/") { 0o600 } else { 0o644 },
            )?,
        };
        let dst_blk_idx = self.inode_start + (dst_ino / 32) as u64;
        let dst_off = ((dst_ino % 32) * 128) as usize;
        self.ensure_journal_capacity(4)?;
        // Re-read src_page in case touch_owned modified the same inode block.
        self.read_fs_block(src_blk_idx, (&mut *src_page).try_into().unwrap())?;
        src_page[src_off + PFS4_INODE_REFLINK_OFFSET] = 1;
        Self::stamp_inode_crc((&mut *src_page).try_into().unwrap(), src_off);
        if dst_blk_idx == src_blk_idx {
            src_page[dst_off + 8..dst_off + 16].copy_from_slice(&src_size.to_le_bytes());
            src_page[dst_off + 0x64] = 2;
            src_page[dst_off + PFS4_INODE_REFLINK_OFFSET] = 1;
            src_page[dst_off + 0x70..dst_off + 0x78].copy_from_slice(&src_root.to_le_bytes());
            Self::stamp_inode_crc((&mut *src_page).try_into().unwrap(), dst_off);
            self.commit_metadata_tx(&[(src_blk_idx, (&*src_page).try_into().unwrap())])?;
        } else {
            let mut dst_page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            self.read_fs_block(dst_blk_idx, (&mut *dst_page).try_into().unwrap())?;
            dst_page[dst_off + 8..dst_off + 16].copy_from_slice(&src_size.to_le_bytes());
            dst_page[dst_off + 0x64] = 2;
            dst_page[dst_off + PFS4_INODE_REFLINK_OFFSET] = 1;
            dst_page[dst_off + 0x70..dst_off + 0x78].copy_from_slice(&src_root.to_le_bytes());
            Self::stamp_inode_crc((&mut *dst_page).try_into().unwrap(), dst_off);
            self.commit_metadata_tx(&[
                (src_blk_idx, (&*src_page).try_into().unwrap()),
                (dst_blk_idx, (&*dst_page).try_into().unwrap()),
            ])?;
        }
        Ok(src_size as usize)
    }

    pub fn copy_file(&mut self, src_name: &str, dst_name: &str) -> Result<usize, &'static str> {
        self.copy_file_owned(src_name, dst_name, 0, 0)
    }

    fn inode_flag(&mut self, ino: u32) -> u8 {
        let mut page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
            Some(p) => p,
            None => return 0,
        };
        let ib: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *page).try_into().unwrap();
        if self.read_fs_block(self.inode_start + (ino / 32) as u64, ib).is_err() {
            return 0;
        }
        ib[((ino % 32) * 128) as usize + 0x64]
    }

    fn inode_is_compressed(&mut self, ino: u32) -> bool {
        let mut page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
            Some(p) => p,
            None => return false,
        };
        let ib: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *page).try_into().unwrap();
        if self.read_fs_block(self.inode_start + (ino / 32) as u64 as u64, ib).is_err() {
            return false;
        }
        let f = ib[((ino % 32) * 128) as usize + 0x64];
        f == AFS_COMP_FLAG || f == 3
    }

    pub fn copy_file_owned(&mut self, src_name: &str, dst_name: &str, uid: u16, gid: u16) -> Result<usize, &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        let ino = self.lookup(src_name).ok_or("Source file not found")?;
        let file_size = self.get_file_size(ino).ok_or("Failed to get file size")?;

        if file_size == 0 {
            // An empty source still creates/truncates the destination to
            // empty (previously returned Ok(0) having created nothing, which
            // let the VFS rename fallback delete the source and lose the
            // file — F1). An existing destination must be a regular file;
            // touch_owned alone would silently succeed on directories and
            // leave a longer destination's contents in place.
            let dst_clean = dst_name.trim_start_matches('/');
            match self.metadata(dst_clean) {
                Some(meta) => {
                    if meta.mode & 0xF000 != 0x8000 {
                        return Err("Destination is not a regular file");
                    }
                    if self.version == 4 {
                        let dino = self
                            .lookup(dst_clean)
                            .ok_or("Destination metadata unreadable or corrupt")?;
                        let dflag = self.inode_flag(dino);
                        if dflag < 2 && dflag != AFS_COMP_FLAG {
                            self.publish_replacement_tree(dino, &[], 0, false)?;
                        } else {
                            self.truncate_file(dst_clean, 0)?;
                        }
                    } else {
                        self.truncate_file(dst_clean, 0)?;
                    }
                }
                None => {
                    // L3: metadata() conflates not-found with read failure /
                    // invalid inode. Only a verifiably absent destination
                    // (no dirent at all, dir block readable and well-formed)
                    // may be created; anything else is an error, never a
                    // false success via touch_owned's existing-inode return.
                    if self.dirent_exists(dst_clean)? {
                        return Err("Destination metadata unreadable or corrupt");
                    }
                    self.touch_owned(
                        dst_clean,
                        uid,
                        gid,
                        if dst_clean.starts_with("Users/") { 0o600 } else { 0o644 },
                    )?;
                }
            }
            return Ok(0);
        }

        // Copy semantics (documented): the destination receives the
        // source's logical contents. Self-copy is a no-op success. A
        // compressed source is materialized ONCE (corruption detected
        // before the destination is touched) and published atomically as
        // a plain file via publish_replacement. A plain source is
        // streamed chunk-wise with per-block journal commits; on failure
        // the destination deterministically holds the committed prefix.
        // The source is never modified.
        let dst_clean = dst_name.trim_start_matches('/');
        if self.lookup(dst_clean) == Some(ino) {
            return Ok(file_size);
        }
        if self.inode_is_compressed(ino) {
            let (page, len) = self
                .read_compressed_logical(ino)
                .ok_or("Corrupt compressed file")?;
            let dst_ino = match self.lookup(dst_clean) {
                Some(i) => {
                    let meta = self
                        .metadata(dst_clean)
                        .ok_or("Destination metadata unreadable or corrupt")?;
                    if meta.mode & 0xF000 != 0x8000 {
                        return Err("Destination is not a regular file");
                    }
                    i
                }
                None => self.touch_owned(
                    dst_clean,
                    uid,
                    gid,
                    if dst_clean.starts_with("Users/") { 0o600 } else { 0o644 },
                )?,
            };
            if self.version == 4 {
                self.publish_replacement_tree(dst_ino, &page[..len], len, false)?;
            } else {
                self.publish_replacement(dst_ino, &page[..len], len, false)?;
            }
            return Ok(len);
        }
        // Plain source streaming: convert an existing compressed
        // destination to plain first so chunk writes stay plain COW
        // (no whole-file splice per chunk).
        if let Some(dino) = self.lookup(dst_clean) {
            if self.inode_is_compressed(dino) {
                self.set_compressed(dst_clean, false)?;
            } else if self.version == 4 && self.inode_flag(dino) < 2 {
                // Legacy-mapped destination on v4: convert to an empty
                // tree file first so streaming writes below stay in the
                // tree path (documented partial-copy semantics apply).
                self.publish_replacement_tree(dino, &[], 0, false)?;
            }
        }
        if self.version == 4 && self.inode_flag(ino) == 2 {
            // Tree source: copy allocated runs only; holes stay holes
            // (O(allocated) work, not O(logical size)). Clear any
            // pre-existing destination first so holes read as zeros,
            // not stale destination bytes.
            if self.lookup(dst_clean).is_some() {
                self.truncate_file(dst_clean, 0)?;
            }
            let runs = self.tree_runs(ino)?;
            let mut chunk_buf = [0u8; AFS2_BLOCK_SIZE];
            for &(logical_start, phys_start, len_blocks) in &runs {
                for j in 0..len_blocks {
                    let logical = logical_start + j;
                    let offset = (logical * AFS2_BLOCK_SIZE as u64) as usize;
                    let want = (file_size - offset).min(AFS2_BLOCK_SIZE);
                    self.read_fs_block(
                        phys_start + j,
                        (&mut chunk_buf).try_into().unwrap(),
                    )?;
                    self.write_file_at_owned(dst_name, offset, &chunk_buf[..want], uid, gid)?;
                }
            }
            let dino2 = match self.lookup(dst_clean) {
                Some(i) => i,
                None => {
                    // All-hole source: no write created the destination.
                    self.touch_owned(
                        dst_clean,
                        uid,
                        gid,
                        if dst_clean.starts_with("Users/") { 0o600 } else { 0o644 },
                    )?;
                    self.lookup(dst_clean)
                        .ok_or("Destination metadata unreadable or corrupt")?
                }
            };
            if self.get_file_size(dino2).unwrap_or(0) < file_size {
                self.set_inode_size(dino2, file_size as u64)?;
            }
            self.truncate_file(dst_name, file_size)?;
            return Ok(file_size);
        }
        let mut total_copied = 0;
        let mut chunk_buf = [0u8; AFS2_BLOCK_SIZE];
        while total_copied < file_size {
            let to_read = (file_size - total_copied).min(AFS2_BLOCK_SIZE);
            let n = self.read_file_at(ino, total_copied, &mut chunk_buf[..to_read]);
            if n < to_read {
                // Short read = corruption/IO error, not EOF (previously
                // reported as a successful short copy).
                return Err("Short read during copy");
            }
            self.write_file_at_owned(dst_name, total_copied, &chunk_buf[..n], uid, gid)?;
            total_copied += n;
        }
        // A longer pre-existing destination is truncated to the source size
        // so the copy result is byte-identical to the source.
        self.truncate_file(dst_name, total_copied)?;
        Ok(total_copied)
    }

    pub fn move_file(&mut self, src_name: &str, dst_name: &str) -> Result<(), &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        let ino = self.lookup(src_name).ok_or("Source file not found")?;
        if ino == AFS2_ROOT_INODE {
            return Err("Cannot rename the root directory");
        }
        if self.lookup(dst_name).is_some() {
            return Err("Destination file already exists");
        }

        let mut dir_block = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(self.root_block, &mut dir_block)?;
        let (offset, len) = Self::find_dirent(&dir_block, ino)?;
        let name = dst_name.as_bytes();
        if name.is_empty() || name.len() > len - 8 {
            return Err("New name does not fit the existing directory entry");
        }
        dir_block[offset + 6] = name.len() as u8;
        dir_block[offset + 8..offset + len].fill(0);
        dir_block[offset + 8..offset + 8 + name.len()].copy_from_slice(name);

        self.commit_metadata_tx(&[(self.root_block, &dir_block)])?;
        let tag = self.dir_index_tag();
        crate::fs::aegisfs_scale::dir_index_remove(tag, src_name.trim_start_matches('/'));
        crate::fs::aegisfs_scale::dir_index_insert(tag, dst_name.trim_start_matches('/'), ino);
        Ok(())
    }

    fn delete_file_v4(&mut self, filename: &str) -> Result<(), &'static str> {
        self.ensure_journal_capacity(8)?;
        let ino = self.lookup(filename).ok_or("File not found")?;
        let blk_idx = self.inode_start + (ino / 32) as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut inode_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let inode_block: &mut [u8; AFS2_BLOCK_SIZE] =
            (&mut *inode_page).try_into().unwrap();
        self.read_fs_block(blk_idx, inode_block)?;
        let mode = u16::from_le_bytes(inode_block[ino_off..ino_off + 2].try_into().unwrap());
        if mode & 0xF000 != 0x8000 {
            return Err("Not a regular file");
        }
        let mut dir_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let chain = self.dir_chain_blocks_from(self.root_block)?;
        let mut target_dir_blk = self.root_block;
        let mut found_entry: Option<(usize, usize)> = None;
        for dblk in chain {
            {
                let dir_block: &mut [u8; AFS2_BLOCK_SIZE] =
                    (&mut *dir_page).try_into().unwrap();
                self.read_fs_block(dblk, dir_block)?;
            }
            let dir_arr: &[u8; AFS2_BLOCK_SIZE] = (&dir_page[..]).try_into().unwrap();
            if let Ok(pos) = Self::find_dirent(dir_arr, ino) {
                target_dir_blk = dblk;
                found_entry = Some(pos);
                break;
            }
        }
        let (entry_offset, entry_len) = found_entry.ok_or("Directory entry not found")?;
        if inode_block[ino_off + 0x64] >= 2 {
            // Tree file: free blocks via chunked truncate first (each
            // step atomic, journal-bounded), then remove dirent+inode
            // in one small tx. A crash midway leaves a valid shorter
            // file; never a dangling reference.
            self.truncate_tree_file(ino, 0)?;
            {
                let dir_block: &mut [u8; AFS2_BLOCK_SIZE] =
                    (&mut *dir_page).try_into().unwrap();
                Self::clear_dirent(dir_block, entry_offset, entry_len);
            }
            inode_block[ino_off..ino_off + 128].fill(0);
            let free_now = self.free_blocks;
            let sb = self.build_updated_superblock_v4(free_now)?;
            let entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> = alloc::vec::Vec::from([
                (target_dir_blk, (&dir_page[..]).try_into().unwrap()),
                (blk_idx, &*inode_block),
                (0, &sb),
            ]);
            self.commit_metadata_tx(&entries)?;
            let clean = filename.trim_start_matches('/');
            crate::fs::aegisfs_scale::dir_index_remove(self.dir_index_tag(), clean);
            crate::fs::aegisfs_scale::recycle_inode(ino);
            return Ok(());
        }
        let mut txn = self.bitmap_begin();
        let flag = inode_block[ino_off + 0x64];
        let (phys_intervals, ptr_blocks): (alloc::vec::Vec<(u64, u64)>, alloc::vec::Vec<u64>) = if flag >= 2 {
            let l = self.validate_tree_inode(ino, Some(&mut txn))?;
            (l.phys_intervals, l.ptr_blocks)
        } else {
            let l = self.collect_legacy_v4(ino, Some(&mut txn))?;
            (l.phys_intervals, l.ptr_blocks)
        };
        let others = self.referenced_by_others_v4(ino)?;
        {
            let mut mine: alloc::vec::Vec<(u64, u64)> = phys_intervals.clone();
            mine.extend(ptr_blocks.iter().map(|&b| (b, 1)));
            mine.sort_by_key(|&(s, _)| s);
            for &(s, l) in &mine {
                let idx = others.partition_point(|&(os, ol)| os + ol <= s);
                if idx < others.len() && others[idx].0 < s + l {
                    return Err("Block shared with another file");
                }
            }
        }
        for &(s, l) in &phys_intervals {
            self.txn_clear_range(&mut txn, s, l)?;
        }
        for &b in &ptr_blocks {
            self.txn_clear_bit(&mut txn, b)?;
        }
        {
            let dir_block: &mut [u8; AFS2_BLOCK_SIZE] =
                (&mut *dir_page).try_into().unwrap();
            Self::clear_dirent(dir_block, entry_offset, entry_len);
        }
        inode_block[ino_off..ino_off + 128].fill(0);
        self.txn_finalize(&mut txn);
        let free = self.txn_free_count(&txn);
        let sb = self.build_updated_superblock_v4(free)?;
        let mut entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> = alloc::vec::Vec::new();
        Self::txn_append_entries(&txn, &mut entries);
        entries.push((self.root_block, (&dir_page[..]).try_into().unwrap()));
        entries.push((blk_idx, inode_block));
        entries.push((0, &sb));
        self.commit_metadata_tx(&entries)
    }

    pub fn delete_file(&mut self, filename: &str) -> Result<(), &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        if self.version == 4 {
            return self.delete_file_v4(filename);
        }
        self.ensure_journal_capacity(4)?;
        let ino = self.lookup(filename).ok_or("File not found")?;

        let blk_idx = self.inode_start + (ino / 32) as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut inode_block = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(blk_idx, &mut inode_block)?;
        let mode = u16::from_le_bytes(inode_block[ino_off..ino_off + 2].try_into().unwrap());
        if mode & 0xF000 != 0x8000 {
            return Err("Not a regular file");
        }

        let mut dir_block = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(self.root_block, &mut dir_block)?;
        let (entry_offset, entry_len) = Self::find_dirent(&dir_block, ino)?;

        let mut bitmap = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(self.bitmap_block, &mut bitmap)?;
        let data_end = self.journal_start as usize;
        let mut release = |blk: u64| -> Result<(), &'static str> {
            let blk = blk as usize;
            if blk != 0 {
                if blk < AFS2_FIRST_DATA_BLOCK as usize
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

        let direct_end = ino_off + 0x2C + AFS2_DIRECT_BLOCKS * size_of::<u32>();
        for ptr in inode_block[ino_off + 0x2C..direct_end].chunks_exact(size_of::<u32>()) {
            release(u32::from_le_bytes(ptr.try_into().unwrap()) as u64)?;
        }
        let indirect = u32::from_le_bytes(
            inode_block[direct_end..direct_end + size_of::<u32>()]
                .try_into()
                .unwrap(),
        ) as u64;
        if indirect != 0 {
            release(indirect)?;
            self.read_fs_block(indirect, &mut dir_block)?;
            for ptr in dir_block.chunks_exact(size_of::<u32>()) {
                release(u32::from_le_bytes(ptr.try_into().unwrap()) as u64)?;
            }
        }
        let double_indirect = u32::from_le_bytes(
            inode_block[direct_end + 4..direct_end + 8].try_into().unwrap(),
        ) as u64;
        if double_indirect != 0 {
            release(double_indirect)?;
            let mut pointers = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE)
                .ok_or("Not enough memory to remove indirect blocks")?;
            let pointers: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *pointers).try_into().unwrap();
            self.read_fs_block(double_indirect, pointers)?;
            for pointer in pointers.chunks_exact(4) {
                let leaf = u32::from_le_bytes(pointer.try_into().unwrap()) as u64;
                if leaf == 0 {
                    continue;
                }
                release(leaf)?;
                self.read_fs_block(leaf, &mut dir_block)?;
                for pointer in dir_block.chunks_exact(4) {
                    release(u32::from_le_bytes(pointer.try_into().unwrap()) as u64)?;
                }
            }
        }

        // Remove the reference before allowing the inode or any data blocks to be reused.
        if indirect != 0 || double_indirect != 0 {
            self.read_fs_block(self.root_block, &mut dir_block)?;
        }
        Self::clear_dirent(&mut dir_block, entry_offset, entry_len);
        inode_block[ino_off..ino_off + 128].fill(0);
        let sb = self.build_updated_superblock(&bitmap)?;
        self.commit_metadata_tx(&[
            (self.root_block, &dir_block),
            (blk_idx, &inode_block),
            (self.bitmap_block, &bitmap),
            (0, &sb),
        ])?;
        crate::fs::aegisfs_scale::dir_index_remove(self.root_block, filename);

        Ok(())
    }

    fn find_dirent(
        block: &[u8; AFS2_BLOCK_SIZE],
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

    fn clear_dirent(block: &mut [u8; AFS2_BLOCK_SIZE], offset: usize, len: usize) {
        block[offset..offset + len].fill(0);
        block[offset + 4..offset + 6].copy_from_slice(&(len as u16).to_le_bytes());
    }

    pub fn sync(&mut self) -> Result<(), &'static str> {
        if !self.read_only && crate::fs::aegisfs_csum::is_dirty() {
            if self.flush_data_checksums_v4().is_ok() {
                crate::fs::aegisfs_csum::clear_dirty();
            }
        }
        self.flush_device()
    }

    /// Live volume generation from the superblock extension. It
    /// increments on snapshot create and restore and is never rolled
    /// back by a restore (the frozen descriptors keep their own older
    /// generation), which makes it a usable snapshot-event witness.
    pub fn volume_generation(&self) -> u64 {
        self.generation
    }

    /// Count of unused inodes (mode == 0) across the inode table.
    pub fn free_inode_count(&mut self) -> usize {
        let mut count = 0usize;
        let mut block = [0u8; AFS2_BLOCK_SIZE];
        for b in 0..self.inode_block_count {
            if self.read_fs_block(self.inode_start + b, &mut block).is_err() {
                break;
            }
            for off in (0..AFS2_BLOCK_SIZE).step_by(128) {
                let mode = u16::from_le_bytes(block[off..off + 2].try_into().unwrap());
                if mode == 0 {
                    count += 1;
                }
            }
        }
        count
    }

    /// Free bytes in the single root directory block. Deleted entries
    /// keep their record length with inode 0; the tail after the last
    /// record is free as well.
    pub fn free_dirent_bytes(&mut self) -> usize {
        let mut block = [0u8; AFS2_BLOCK_SIZE];
        if self.read_fs_block(self.root_block, &mut block).is_err() {
            return 0;
        }
        let mut free = 0usize;
        let mut off = 0usize;
        while off + 8 <= AFS2_BLOCK_SIZE {
            let ino = u32::from_le_bytes(block[off..off + 4].try_into().unwrap());
            let rec_len =
                u16::from_le_bytes(block[off + 4..off + 6].try_into().unwrap()) as usize;
            if rec_len == 0 || rec_len < 8 || rec_len % 4 != 0 || rec_len > AFS2_BLOCK_SIZE - off
            {
                free += AFS2_BLOCK_SIZE - off;
                break;
            }
            if ino == 0 {
                free += rec_len;
            }
            off += rec_len;
        }
        free
    }

    fn patch_sb_ext(
        sb: &mut [u8; AFS2_BLOCK_SIZE],
        features: u32,
        generation: u64,
        active_meta: u32,
        snap_table: u64,
        alt_bitmap: u64,
        alt_inode: u64,
        alt_root: u64,
        snap_count: u32,
    ) {
        let e = AFS3_EXT_OFFSET;
        sb[e..e + 4].copy_from_slice(&AFS3_EXT_MAGIC.to_le_bytes());
        sb[e + 4..e + 8].copy_from_slice(&features.to_le_bytes());
        sb[e + 8..e + 16].copy_from_slice(&generation.to_le_bytes());
        sb[e + 16..e + 20].copy_from_slice(&active_meta.to_le_bytes());
        sb[e + 20..e + 24].copy_from_slice(&(snap_table as u32).to_le_bytes());
        sb[e + 24..e + 28].copy_from_slice(&(alt_bitmap as u32).to_le_bytes());
        sb[e + 28..e + 32].copy_from_slice(&(alt_inode as u32).to_le_bytes());
        sb[e + 32..e + 36].copy_from_slice(&(alt_root as u32).to_le_bytes());
        sb[e + 36..e + 40].copy_from_slice(&snap_count.to_le_bytes());
        sb[e + 40..e + 52].fill(0);
        let crc = crc32(&sb[e..e + 52]);
        sb[e + 52..e + 56].copy_from_slice(&crc.to_le_bytes());
    }

    fn alloc_contiguous(
        &mut self,
        bitmap: &mut [u8; AFS2_BLOCK_SIZE],
        n: u32,
    ) -> Result<u64, &'static str> {
        if n == 0 || self.journal_start < AFS2_FIRST_DATA_BLOCK as u64 + n as u64 {
            return Err("No contiguous free blocks available");
        }
        for start in (AFS2_FIRST_DATA_BLOCK as u64)..=(self.journal_start - n as u64) {
            let mut ok = true;
            for blk in start..start + n as u64 {
                let byte = (blk / 8) as usize;
                let bit = 1u8 << ((blk % 8) as u8);
                if bitmap[byte] & bit != 0 {
                    ok = false;
                    break;
                }
                for sbmp in &self.snap_bitmaps {
                    if sbmp[byte] & bit != 0 {
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    break;
                }
            }
            if ok {
                for blk in start..start + n as u64 {
                    bitmap[(blk / 8) as usize] |= 1u8 << ((blk % 8) as u8);
                }
                return Ok(start);
            }
        }
        Err("No contiguous free blocks available")
    }

    fn load_snapshot_table(&mut self) -> Result<(), &'static str> {
        self.snap_descs.clear();
        self.snap_bitmaps.clear();
        if self.snap_table_block == AFS3_NO_SNAPSHOT_TABLE {
            return Ok(());
        }
        let mut table_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let table: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *table_page).try_into().unwrap();
        self.read_fs_block(self.snap_table_block, table)?;
        let mut descs: alloc::vec::Vec<SnapshotDesc> = alloc::vec::Vec::new();
        let mut bitmaps: alloc::vec::Vec<[u8; AFS2_BLOCK_SIZE]> = alloc::vec::Vec::new();
        for slot in 0..64usize {
            let base = slot * 64;
            let state = table[base + 24];
            if state == 0 {
                continue;
            }
            if state != 1 {
                return Err("Invalid snapshot descriptor state");
            }
            if descs.len() >= AFS3_MAX_SNAPSHOTS {
                return Err("Too many snapshot descriptors");
            }
            let rd32 = |o: usize| u32::from_le_bytes(table[base + o..base + o + 4].try_into().unwrap()) as u64;
            let desc = SnapshotDesc {
                id: u64::from_le_bytes(table[base..base + 8].try_into().unwrap()),
                generation: u64::from_le_bytes(table[base + 8..base + 16].try_into().unwrap()),
                bitmap_blk: rd32(28),
                inode_start: rd32(32),
                root_blk: rd32(36),
                name: table[base + 40..base + 64].try_into().unwrap(),
                name_len: table[base + 25],
            };
            if desc.name_len > 24
                || desc.bitmap_blk < AFS2_FIRST_DATA_BLOCK as u64
                || desc.bitmap_blk >= self.journal_start
                || desc.inode_start < AFS2_FIRST_DATA_BLOCK as u64
                || desc.inode_start as u64 + 8 > self.journal_start as u64
                || desc.root_blk < AFS2_FIRST_DATA_BLOCK as u64
                || desc.root_blk >= self.journal_start
            {
                return Err("Invalid snapshot descriptor location");
            }
            let mut bmp = [0u8; AFS2_BLOCK_SIZE];
            self.read_fs_block(desc.bitmap_blk, &mut bmp)?;
            descs.push(desc);
            bitmaps.push(bmp);
        }
        self.snap_descs = descs;
        self.snap_bitmaps = bitmaps;
        Ok(())
    }

    pub fn list_snapshots(&self) -> alloc::vec::Vec<SnapshotDesc> {
        self.snap_descs.clone()
    }

    /// Create a point-in-time snapshot: frozen copies of the live bitmap,
    /// inode table, and root directory are allocated, written, flushed, and
    /// only then published by a descriptor+superblock journal commit.
    /// Blocks visible in any snapshot are excluded from future allocation.
    fn txn_read_logical(
        &mut self,
        txn: &BitmapTxn,
        blk: u64,
    ) -> Result<crate::mm::pmm::PageBuffer, &'static str> {
        let mut page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        if blk == txn.dir_root {
            if let Some(b) = &txn.l1_buf {
                page[..].copy_from_slice(&b[..]);
                return Ok(page);
            }
        }
        if blk == txn.l2_blk {
            if let Some(b) = &txn.l2_buf {
                page[..].copy_from_slice(&b[..]);
                return Ok(page);
            }
        }
        if blk == txn.l3_blk {
            if let Some(b) = &txn.l3_buf {
                page[..].copy_from_slice(&b[..]);
                return Ok(page);
            }
        }
        if blk == txn.seg_blk {
            if let Some(b) = &txn.seg_buf {
                page[..].copy_from_slice(&b[..]);
                return Ok(page);
            }
        }
        self.txn_read_block(txn, blk)
    }

    fn dir_segment_ptr_logical(
        &mut self,
        txn: &BitmapTxn,
        dir_root: u64,
        seg_idx: u64,
    ) -> Result<u64, &'static str> {
        let l1 = self.txn_read_logical(txn, dir_root)?;
        let l1_idx = (seg_idx / (PFS4_PTRS_PER_BLOCK as u64 * PFS4_PTRS_PER_BLOCK as u64)) as usize;
        let l2_blk = u64::from_le_bytes(l1[l1_idx * 8..l1_idx * 8 + 8].try_into().unwrap());
        if l2_blk == 0 {
            return Ok(0);
        }
        let l2 = self.txn_read_logical(txn, l2_blk)?;
        let l2_idx = ((seg_idx / PFS4_PTRS_PER_BLOCK as u64) % PFS4_PTRS_PER_BLOCK as u64) as usize;
        let l3_blk = u64::from_le_bytes(l2[l2_idx * 8..l2_idx * 8 + 8].try_into().unwrap());
        if l3_blk == 0 {
            return Ok(0);
        }
        let l3 = self.txn_read_logical(txn, l3_blk)?;
        let off = ((seg_idx % PFS4_PTRS_PER_BLOCK as u64) as usize) * 8;
        Ok(u64::from_le_bytes(l3[off..off + 8].try_into().unwrap()))
    }

    /// Clone a bitmap directory (L1 + L2 blocks) into fresh blocks.
    /// Returns (new root, staged blocks to write plain before publish).
    /// Segment blocks stay shared; `ensure_bits_in_clone` copies the
    /// segments that must gain bits for the clone's own metadata.
    fn clone_bitmap_directory(
        &mut self,
        txn: &mut BitmapTxn,
        src_root: u64,
    ) -> Result<(u64, alloc::vec::Vec<(u64, crate::mm::pmm::PageBuffer)>), &'static str> {
        let src_l1 = self.txn_read_logical(txn, src_root)?;
        let new_l1_blk = self.txn_alloc(txn)?;
        let mut staged: alloc::vec::Vec<(u64, crate::mm::pmm::PageBuffer)> =
            alloc::vec![(new_l1_blk, src_l1)];
        for l1_idx in 0..PFS4_PTRS_PER_BLOCK as u64 {
            let old_l2 = u64::from_le_bytes(
                staged[0].1[(l1_idx as usize) * 8..(l1_idx as usize) * 8 + 8]
                    .try_into()
                    .unwrap(),
            );
            if old_l2 == 0 {
                continue;
            }
            let l2_content = self.txn_read_logical(txn, old_l2)?;
            let new_l2 = self.txn_alloc(txn)?;
            staged[0].1[(l1_idx as usize) * 8..(l1_idx as usize) * 8 + 8]
                .copy_from_slice(&new_l2.to_le_bytes());
            // Clone each L3 block referenced by this L2 copy.
            let l2_pos = staged.len();
            staged.push((new_l2, l2_content));
            for l2_idx in 0..PFS4_PTRS_PER_BLOCK as u64 {
                let old_l3 = u64::from_le_bytes(
                    staged[l2_pos].1[(l2_idx as usize) * 8..(l2_idx as usize) * 8 + 8]
                        .try_into()
                        .unwrap(),
                );
                if old_l3 == 0 {
                    continue;
                }
                let content = self.txn_read_logical(txn, old_l3)?;
                let new_l3 = self.txn_alloc(txn)?;
                staged[l2_pos].1[(l2_idx as usize) * 8..(l2_idx as usize) * 8 + 8]
                    .copy_from_slice(&new_l3.to_le_bytes());
                staged.push((new_l3, content));
            }
        }
        Ok((new_l1_blk, staged))
    }

    fn ensure_bits_in_clone(
        &mut self,
        txn: &mut BitmapTxn,
        staged: &mut alloc::vec::Vec<(u64, crate::mm::pmm::PageBuffer)>,
        src_root: u64,
        blocks: &[u64],
    ) -> Result<(), &'static str> {
        let mut segs: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        for &b in blocks {
            let s = b / PFS4_SEG_BLOCKS;
            if !segs.contains(&s) {
                segs.push(s);
            }
        }
        let mut seg_copies: alloc::vec::Vec<(u64, u64)> = alloc::vec::Vec::new();
        for seg_idx in segs {
            let src_seg = self.dir_segment_ptr_logical(txn, src_root, seg_idx)?;
            let mut content = if src_seg == 0 {
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?
            } else {
                self.txn_read_logical(txn, src_seg)?
            };
            let copy_blk = self.txn_alloc(txn)?;
            seg_copies.push((seg_idx, copy_blk));
            for &b in blocks {
                if b / PFS4_SEG_BLOCKS == seg_idx {
                    let off = ((b % PFS4_SEG_BLOCKS) / 8) as usize;
                    content[off] |= 1u8 << ((b % 8) as u8);
                }
            }
            // Point the clone's L3 entry at the copy.
            let l1_idx =
                (seg_idx / (PFS4_PTRS_PER_BLOCK as u64 * PFS4_PTRS_PER_BLOCK as u64)) as usize;
            let l2_idx = ((seg_idx / PFS4_PTRS_PER_BLOCK as u64)
                % PFS4_PTRS_PER_BLOCK as u64) as usize;
            let l2_blk = u64::from_le_bytes(
                staged[0].1[l1_idx * 8..l1_idx * 8 + 8].try_into().unwrap(),
            );
            let l2_entry = staged
                .iter()
                .position(|(b, _)| *b == l2_blk)
                .ok_or("Cloned bitmap directory missing L2 block")?;
            let l3_blk = u64::from_le_bytes(
                staged[l2_entry].1[l2_idx * 8..l2_idx * 8 + 8]
                    .try_into()
                    .unwrap(),
            );
            let l3_entry = staged
                .iter()
                .position(|(b, _)| *b == l3_blk)
                .ok_or("Cloned bitmap directory missing L3 block")?;
            let off = ((seg_idx % PFS4_PTRS_PER_BLOCK as u64) as usize) * 8;
            staged[l3_entry].1[off..off + 8].copy_from_slice(&copy_blk.to_le_bytes());
            staged.push((copy_blk, content));
        }
        // Segment-copy blocks must mark themselves allocated in the
        // bitmap copy that contains their segment; otherwise the live
        // allocator can later hand the copy block out and overwrite the
        // frozen segment. (The live bitmap already has the bit via
        // txn_alloc; this sets it in the clone's segment contents.)
        // If a copy block's home segment was not itself copied, create
        // that copy now (and repeat until every copy is self-marked).
        let mut ci = 0usize;
        while ci < seg_copies.len() {
            let copy_blk = seg_copies[ci].1;
            let home_seg = copy_blk / PFS4_SEG_BLOCKS;
            if !seg_copies.iter().any(|&(s, _)| s == home_seg) {
                let src_seg = self.dir_segment_ptr_logical(txn, src_root, home_seg)?;
                let mut content = if src_seg == 0 {
                    crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?
                } else {
                    self.txn_read_logical(txn, src_seg)?
                };
                let home_copy = self.txn_alloc(txn)?;
                let off = ((copy_blk % PFS4_SEG_BLOCKS) / 8) as usize;
                content[off] |= 1u8 << ((copy_blk % 8) as u8);
                seg_copies.push((home_seg, home_copy));
                // Point the clone's L3 entry at the new home copy,
                // creating missing L2/L3 directory copies along the way.
                let l1_idx =
                    (home_seg / (PFS4_PTRS_PER_BLOCK as u64 * PFS4_PTRS_PER_BLOCK as u64)) as usize;
                let l2_idx =
                    ((home_seg / PFS4_PTRS_PER_BLOCK as u64) % PFS4_PTRS_PER_BLOCK as u64) as usize;
                let mut l2_blk = u64::from_le_bytes(
                    staged[0].1[l1_idx * 8..l1_idx * 8 + 8].try_into().unwrap(),
                );
                if l2_blk == 0 {
                    let nb = self.txn_alloc(txn)?;
                    let zb = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE)
                        .ok_or("Out of memory")?;
                    staged[0].1[l1_idx * 8..l1_idx * 8 + 8].copy_from_slice(&nb.to_le_bytes());
                    staged.push((nb, zb));
                    l2_blk = nb;
                }
                let l2_entry = staged
                    .iter()
                    .position(|(b, _)| *b == l2_blk)
                    .ok_or("Cloned bitmap directory missing L2 block")?;
                let mut l3_blk = u64::from_le_bytes(
                    staged[l2_entry].1[l2_idx * 8..l2_idx * 8 + 8]
                        .try_into()
                        .unwrap(),
                );
                if l3_blk == 0 {
                    let nb = self.txn_alloc(txn)?;
                    let zb = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE)
                        .ok_or("Out of memory")?;
                    staged[l2_entry].1[l2_idx * 8..l2_idx * 8 + 8]
                        .copy_from_slice(&nb.to_le_bytes());
                    staged.push((nb, zb));
                    l3_blk = nb;
                }
                let l3_entry = staged
                    .iter()
                    .position(|(b, _)| *b == l3_blk)
                    .ok_or("Cloned bitmap directory missing L3 block")?;
                let l3_off = ((home_seg % PFS4_PTRS_PER_BLOCK as u64) as usize) * 8;
                staged[l3_entry].1[l3_off..l3_off + 8].copy_from_slice(&home_copy.to_le_bytes());
                staged.push((home_copy, content));
            } else {
                let home_copy = seg_copies
                    .iter()
                    .find(|&&(s, _)| s == home_seg)
                    .unwrap()
                    .1;
                if let Some(entry) = staged.iter_mut().find(|(b, _)| *b == home_copy) {
                    let off = ((copy_blk % PFS4_SEG_BLOCKS) / 8) as usize;
                    entry.1[off] |= 1u8 << ((copy_blk % 8) as u8);
                }
            }
            ci += 1;
        }
        Ok(())
    }

    fn validate_snapshot_desc_v4(&mut self, desc: &SnapshotDesc) -> Result<(), &'static str> {
        // PF-03: checked inode-range arithmetic (no u64 wraparound),
        // plus the same identity/name rules enforced at load time.
        let inode_end_ok = desc
            .inode_start
            .checked_add(8)
            .map_or(false, |e| e <= self.journal_start);
        let name_ok = desc.name_len >= 1
            && (desc.name_len as usize) <= 24
            && desc.name[..desc.name_len as usize]
                .iter()
                .all(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if desc.id == 0
            || !name_ok
            || desc.bitmap_blk < AFS2_FIRST_DATA_BLOCK as u64
            || desc.bitmap_blk >= self.journal_start
            || desc.inode_start < AFS2_FIRST_DATA_BLOCK as u64
            || !inode_end_ok
            || desc.root_blk < AFS2_FIRST_DATA_BLOCK as u64
            || desc.root_blk >= self.journal_start
        {
            return Err("Invalid snapshot descriptor location");
        }
        let in_inodes = |b: u64| b >= desc.inode_start && b < desc.inode_start + 8;
        if desc.bitmap_blk == desc.root_blk
            || in_inodes(desc.bitmap_blk)
            || in_inodes(desc.root_blk)
            || (self.snap_table_block != PFS4_NO_SNAPSHOT_TABLE
                && (desc.bitmap_blk == self.snap_table_block
                    || in_inodes(self.snap_table_block)
                    || desc.root_blk == self.snap_table_block))
        {
            return Err("Invalid snapshot descriptor ownership");
        }
        let mut meta: alloc::vec::Vec<u64> = alloc::vec![desc.bitmap_blk, desc.root_blk];
        for i in 0..8u64 {
            meta.push(desc.inode_start + i);
        }
        for &b in &meta {
            let seg_idx = b / PFS4_SEG_BLOCKS;
            let sblk = self.dir_segment_ptr(desc.bitmap_blk, seg_idx)?;
            if sblk == 0 {
                return Err("Snapshot metadata not allocated in frozen bitmap");
            }
            let mut page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            self.read_fs_block(sblk, (&mut *page).try_into().unwrap())?;
            let off = ((b % PFS4_SEG_BLOCKS) / 8) as usize;
            if page[off] & (1u8 << ((b % 8) as u8)) == 0 {
                return Err("Snapshot metadata not allocated in frozen bitmap");
            }
        }
        Ok(())
    }

    fn dir_free_count(&mut self, dir_root: u64) -> Result<u64, &'static str> {
        let seg_count = self.total_blocks.div_ceil(PFS4_SEG_BLOCKS);
        let mut free = 0u64;
        for seg_idx in 0..seg_count {
            let seg_start = seg_idx * PFS4_SEG_BLOCKS;
            let lo = seg_start.max(AFS2_FIRST_DATA_BLOCK as u64);
            let hi = (seg_start + PFS4_SEG_BLOCKS).min(self.journal_start);
            if lo >= hi {
                continue;
            }
            let sblk = self.dir_segment_ptr(dir_root, seg_idx)?;
            if sblk == 0 {
                free += hi - lo;
                continue;
            }
            let mut page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            self.read_fs_block(sblk, (&mut *page).try_into().unwrap())?;
            for blk in lo..hi {
                let off = ((blk % PFS4_SEG_BLOCKS) / 8) as usize;
                if page[off] & (1u8 << ((blk % 8) as u8)) == 0 {
                    free += 1;
                }
            }
        }
        Ok(free)
    }

    fn create_snapshot_v4(&mut self, name: &str) -> Result<u64, &'static str> {
        let nb = name.as_bytes();
        if nb.is_empty() || nb.len() > 24 || !nb.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err("Invalid snapshot name");
        }
        if self.snap_descs.len() >= PFS4_MAX_SNAPSHOTS {
            return Err("Snapshot limit reached");
        }
        // PF-03: names are unique lookup keys (enforced at load too).
        if self
            .snap_descs
            .iter()
            .any(|d| d.name_len as usize == nb.len() && &d.name[..nb.len()] == nb)
        {
            return Err("Snapshot name already exists");
        }
        if self.generation == u64::MAX {
            return Err("Snapshot generation exhausted");
        }
        self.ensure_journal_capacity(20)?;
        let mut txn = self.bitmap_begin();
        let frozen_inode_blk = self.txn_alloc_contiguous(&mut txn, 8)?;
        let frozen_root_blk = self.txn_alloc(&mut txn)?;
        let table_blk = if self.snap_table_block == PFS4_NO_SNAPSHOT_TABLE {
            self.txn_alloc(&mut txn)?
        } else {
            self.snap_table_block
        };
        let (frozen_dir_root, mut staged) =
            self.clone_bitmap_directory(&mut txn, self.bitmap_dir_root)?;
        let mut meta: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        for &(b, _) in &staged {
            meta.push(b);
        }
        for i in 0..8u64 {
            meta.push(frozen_inode_blk + i);
        }
        meta.push(frozen_root_blk);
        meta.push(table_blk);
        self.ensure_bits_in_clone(&mut txn, &mut staged, self.bitmap_dir_root, &meta)?;
        // Write frozen copies plain, then flush before publishing.
        let mut scratch_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        for i in 0..8u64 {
            let sbuf: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *scratch_page).try_into().unwrap();
            self.read_fs_block(self.inode_start + i, sbuf)?;
            self.write_fs_block(frozen_inode_blk + i, sbuf)?;
        }
        {
            let sbuf: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *scratch_page).try_into().unwrap();
            self.read_fs_block(self.root_block, sbuf)?;
            self.write_fs_block(frozen_root_blk, sbuf)?;
        }
        for (b, page) in &staged {
            self.write_fs_block(*b, (&page[..]).try_into().unwrap())?;
        }
        self.flush_device()?;
        let new_generation = self.generation.saturating_add(1);
        let mut table_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        if self.snap_table_block != PFS4_NO_SNAPSHOT_TABLE {
            let t: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *table_page).try_into().unwrap();
            self.read_fs_block(table_blk, t)?;
        }
        let table: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *table_page).try_into().unwrap();
        let slot = (0..32usize)
            .find(|&sg| table[sg * 128 + 16] == 0)
            .ok_or("Snapshot table full")?;
        let base = slot * 128;
        table[base..base + 8].copy_from_slice(&new_generation.to_le_bytes());
        table[base + 8..base + 16].copy_from_slice(&new_generation.to_le_bytes());
        table[base + 16] = 1;
        table[base + 17] = nb.len() as u8;
        table[base + 24..base + 32].copy_from_slice(&frozen_dir_root.to_le_bytes());
        table[base + 32..base + 40].copy_from_slice(&frozen_inode_blk.to_le_bytes());
        table[base + 40..base + 48].copy_from_slice(&frozen_root_blk.to_le_bytes());
        table[base + 48..base + 48 + nb.len()].copy_from_slice(nb);
        self.txn_finalize(&mut txn);
        let free = self.txn_free_count(&txn);
        let mut sb = self.build_updated_superblock_v4(free)?;
        Self::patch_sb_ext4(
            &mut sb,
            self.features,
            self.total_blocks,
            free,
            self.journal_start,
            self.journal_blocks,
            self.bitmap_dir_root,
            self.inode_start,
            self.inode_block_count,
            self.root_block,
            table_blk,
            (self.snap_descs.len() + 1) as u64,
            new_generation,
        );
        let mut entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> = alloc::vec::Vec::new();
        Self::txn_append_entries(&txn, &mut entries);
        entries.push((table_blk, table));
        entries.push((0, &sb));
        self.commit_metadata_tx(&entries)?;
        let mut name_arr = [0u8; 24];
        name_arr[..nb.len()].copy_from_slice(nb);
        self.generation = new_generation;
        self.snap_table_block = table_blk;
        self.snap_descs.push(SnapshotDesc {
            id: new_generation,
            generation: new_generation,
            bitmap_blk: frozen_dir_root,
            inode_start: frozen_inode_blk,
            root_blk: frozen_root_blk,
            name: name_arr,
            name_len: nb.len() as u8,
        });
        Ok(new_generation)
    }

    fn restore_snapshot_v4(&mut self, id: u64) -> Result<(), &'static str> {
        let desc = self
            .snap_descs
            .iter()
            .find(|d| d.id == id)
            .copied()
            .ok_or("Snapshot not found")?;
        self.validate_snapshot_desc_v4(&desc)?;
        let mut txn = self.bitmap_begin();
        let fresh_inode_blk = self.txn_alloc_contiguous(&mut txn, 8)?;
        let fresh_root_blk = self.txn_alloc(&mut txn)?;
        let (fresh_dir_root, mut staged) =
            self.clone_bitmap_directory(&mut txn, desc.bitmap_blk)?;
        let mut meta: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        for &(b, _) in &staged {
            meta.push(b);
        }
        for i in 0..8u64 {
            meta.push(fresh_inode_blk + i);
        }
        meta.push(fresh_root_blk);
        // The cloned bitmap is the restored snapshot's frozen bitmap,
        // which predates metadata allocated for snapshots created after
        // it (their frozen bitmap directories, inode/root blocks and
        // segment copies). Those blocks are still live-retained
        // metadata (the integrity checker expects their bits set), so
        // mark them in the clone as well; otherwise restoring an older
        // snapshot leaves a newer snapshot's blocks unallocated.
        if self.snap_table_block != PFS4_NO_SNAPSHOT_TABLE {
            meta.push(self.snap_table_block);
        }
        for sdesc in self.snap_descs.clone() {
            let mut snap_meta = alloc::collections::BTreeSet::new();
            self.collect_dir_blocks(sdesc.bitmap_blk, &mut snap_meta)?;
            meta.extend(snap_meta.iter().copied());
            for i in 0..8u64 {
                meta.push(sdesc.inode_start + i);
            }
            meta.push(sdesc.root_blk);
        }
        self.ensure_bits_in_clone(&mut txn, &mut staged, desc.bitmap_blk, &meta)?;
        let mut scratch_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        for i in 0..8u64 {
            let sbuf: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *scratch_page).try_into().unwrap();
            self.read_fs_block(desc.inode_start + i, sbuf)?;
            self.write_fs_block(fresh_inode_blk + i, sbuf)?;
        }
        {
            let sbuf: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *scratch_page).try_into().unwrap();
            self.read_fs_block(desc.root_blk, sbuf)?;
            self.write_fs_block(fresh_root_blk, sbuf)?;
        }
        for (b, page) in &staged {
            self.write_fs_block(*b, (&page[..]).try_into().unwrap())?;
        }
        self.flush_device()?;
        // Authoritative free count: count zero bits in the fresh cloned
        // bitmap itself (staged blocks are already written plain above).
        // Subtracting a fresh-block count from the frozen free count
        // would double-subtract blocks whose frozen bit was already 1.
        let fresh_free = self.dir_free_count(fresh_dir_root)?;
        let new_generation = self.generation.saturating_add(1);
        let mut sb = self.build_updated_superblock_v4(fresh_free)?;
        Self::patch_sb_ext4(
            &mut sb,
            self.features,
            self.total_blocks,
            fresh_free,
            self.journal_start,
            self.journal_blocks,
            fresh_dir_root,
            fresh_inode_blk,
            self.inode_block_count,
            fresh_root_blk,
            self.snap_table_block,
            self.snap_descs.len() as u64,
            new_generation,
        );
        self.commit_metadata_tx(&[(0, &sb)])?;
        self.generation = new_generation;
        self.bitmap_dir_root = fresh_dir_root;
        self.bitmap_block = fresh_dir_root;
        self.inode_start = fresh_inode_blk;
        self.root_block = fresh_root_blk;
        crate::fs::aegisfs_scale::invalidate_all(self.dir_index_tag());
        Ok(())
    }

    fn delete_snapshot_v4(&mut self, id: u64) -> Result<(), &'static str> {
        let pos = self
            .snap_descs
            .iter()
            .position(|d| d.id == id)
            .ok_or("Snapshot not found")?;
        let desc = self.snap_descs[pos];
        self.validate_snapshot_desc_v4(&desc)?;
        let mut table_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let table: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *table_page).try_into().unwrap();
        self.read_fs_block(self.snap_table_block, table)?;
        let mut slot_found = false;
        for slot in 0..32usize {
            if table[slot * 128 + 16] == 1
                && u64::from_le_bytes(table[slot * 128..slot * 128 + 8].try_into().unwrap()) == id
            {
                table[slot * 128 + 16] = 0;
                slot_found = true;
                break;
            }
        }
        if !slot_found {
            return Err("Snapshot not found");
        }
        let mut sb = self.build_updated_superblock_v4(self.free_blocks)?;
        Self::patch_sb_ext4(
            &mut sb,
            self.features,
            self.total_blocks,
            self.free_blocks,
            self.journal_start,
            self.journal_blocks,
            self.bitmap_dir_root,
            self.inode_start,
            self.inode_block_count,
            self.root_block,
            self.snap_table_block,
            (self.snap_descs.len() - 1) as u64,
            self.generation,
        );
        self.commit_metadata_tx(&[(self.snap_table_block, table), (0, &sb)])?;
        self.snap_descs.remove(pos);
        // Automatically reclaim now-unreferenced snapshot metadata & data blocks.
        let _ = self.reclaim_orphan_blocks_v4();
        Ok(())
    }

    /// Count blocks that are free in the live bitmap but still pinned from
    /// reallocation by one or more active snapshots.
    pub fn snapshot_pinned_blocks(&mut self) -> Result<u64, &'static str> {
        if self.version != 4 || self.snap_descs.is_empty() {
            return Ok(0);
        }
        let seg_count = self.total_blocks.div_ceil(PFS4_SEG_BLOCKS);
        let mut snap_mask_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let mut live_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let snap_mask: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *snap_mask_page).try_into().unwrap();
        let live_buf: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *live_page).try_into().unwrap();
        let mut pinned = 0u64;
        for seg_idx in 0..seg_count {
            let seg_start = seg_idx * PFS4_SEG_BLOCKS;
            let lo = seg_start.max(AFS2_FIRST_DATA_BLOCK as u64);
            let hi = (seg_start + PFS4_SEG_BLOCKS).min(self.journal_start);
            if lo >= hi {
                continue;
            }
            self.snapshot_union_mask(seg_idx, snap_mask)?;
            let live_blk = self.dir_segment_ptr(self.bitmap_dir_root, seg_idx)?;
            if live_blk == 0 {
                live_buf.fill(0);
            } else {
                self.read_fs_block(live_blk, live_buf)?;
            }
            for blk in lo..hi {
                let off = ((blk % PFS4_SEG_BLOCKS) / 8) as usize;
                let bit = 1u8 << ((blk % 8) as u8);
                if (live_buf[off] & bit) == 0 && (snap_mask[off] & bit) != 0 {
                    pinned += 1;
                }
            }
        }
        Ok(pinned)
    }

    /// Truly allocatable free blocks (live-free minus snapshot-pinned blocks).
    pub fn allocatable_free_blocks(&mut self) -> Result<u64, &'static str> {
        let pinned = self.snapshot_pinned_blocks()?;
        Ok(self.free_blocks.saturating_sub(pinned))
    }

    /// Blocks permanently reserved as safety headroom (8%, enforcing the 92% fill ceiling).
    pub fn reserved_headroom_blocks(&self) -> u64 {
        let data_blocks = self.journal_start.saturating_sub(AFS2_FIRST_DATA_BLOCK as u64);
        let reserve_pct = (100 - AFS_MAX_FILL_PERCENT) as u64;
        (data_blocks.saturating_mul(reserve_pct).saturating_add(99)) / 100
    }

    /// Free blocks available to normal user writes after enforcing the 92% safety lock.
    pub fn user_available_blocks(&mut self) -> Result<u64, &'static str> {
        let allocatable = self.allocatable_free_blocks()?;
        Ok(allocatable.saturating_sub(self.reserved_headroom_blocks()))
    }

    /// Current data-region utilization percentage (0..=100).
    pub fn fill_percent(&self) -> u8 {
        let data_blocks = self.journal_start.saturating_sub(AFS2_FIRST_DATA_BLOCK as u64);
        if data_blocks == 0 {
            return 100;
        }
        let used = data_blocks.saturating_sub(self.free_blocks);
        ((used.saturating_mul(100)) / data_blocks).min(100) as u8
    }

    pub fn create_snapshot(&mut self, name: &str) -> Result<u64, &'static str> {
        if self.version == 4 {
            if self.features & PFS4_FEATURE_SNAPSHOTS == 0 {
                return Err("Snapshots require AegisFS v3");
            }
            if self.read_only {
                return Err("Filesystem is mounted read-only");
            }
            return self.create_snapshot_v4(name);
        }
        if self.version != 3 || self.features & AFS3_FEATURE_SNAPSHOTS == 0 {
            return Err("Snapshots require AegisFS v3");
        }
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        let nb = name.as_bytes();
        if nb.is_empty() || nb.len() > 24 || !nb.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err("Invalid snapshot name");
        }
        if self.snap_descs.len() >= AFS3_MAX_SNAPSHOTS {
            return Err("Snapshot limit reached");
        }
        self.ensure_journal_capacity(3)?;
        let mut bitmap = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(self.bitmap_block, &mut bitmap)?;
        let snap_bitmap_blk = self.allocate_file_block(&mut bitmap)?;
        let snap_inode_blk = self.alloc_contiguous(&mut bitmap, 8)?;
        let snap_root_blk = self.allocate_file_block(&mut bitmap)?;
        let table_blk = if self.snap_table_block == AFS3_NO_SNAPSHOT_TABLE {
            self.allocate_file_block(&mut bitmap)?
        } else {
            self.snap_table_block
        };
        // Frozen bitmap content includes the snapshot's own metadata blocks.
        let mut scratch = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        self.write_fs_block(snap_bitmap_blk, &bitmap)?;
        for i in 0..8u32 {
            let sbuf: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *scratch).try_into().unwrap();
            self.read_fs_block(self.inode_start + i as u64 as u64, sbuf)?;
            self.write_fs_block(snap_inode_blk + i as u64, sbuf)?;
        }
        {
            let sbuf: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *scratch).try_into().unwrap();
            self.read_fs_block(self.root_block, sbuf)?;
            self.write_fs_block(snap_root_blk, sbuf)?;
        }
        self.flush_device()?;
        // Descriptor table update (single-block journal entry with bitmap+SB).
        let mut table_page = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let table: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *table_page).try_into().unwrap();
        if self.snap_table_block == AFS3_NO_SNAPSHOT_TABLE {
            table.fill(0);
        } else {
            self.read_fs_block(table_blk, table)?;
        }
        let slot = (0..64usize)
            .find(|&s| table[s * 64 + 24] == 0)
            .ok_or("Snapshot table full")?;
        let new_generation = self.generation + 1;
        let base = slot * 64;
        table[base..base + 8].copy_from_slice(&new_generation.to_le_bytes());
        table[base + 8..base + 16].copy_from_slice(&new_generation.to_le_bytes());
        table[base + 16..base + 24].copy_from_slice(&new_generation.to_le_bytes());
        table[base + 24] = 1;
        table[base + 25] = nb.len() as u8;
        table[base + 28..base + 32].copy_from_slice(&(snap_bitmap_blk as u32).to_le_bytes());
        table[base + 32..base + 36].copy_from_slice(&(snap_inode_blk as u32).to_le_bytes());
        table[base + 36..base + 40].copy_from_slice(&(snap_root_blk as u32).to_le_bytes());
        table[base + 40..base + 40 + nb.len()].copy_from_slice(nb);
        let mut sb = self.build_updated_superblock(&bitmap)?;
        let active_meta = if self.bitmap_block == 1 && self.inode_start == 2 && self.root_block == AFS2_ROOT_DIR_BLOCK as u64 {
            0
        } else {
            1
        };
        Self::patch_sb_ext(
            &mut sb,
            self.features,
            new_generation,
            active_meta,
            table_blk,
            self.bitmap_block,
            self.inode_start,
            self.root_block,
            (self.snap_descs.len() + 1) as u32,
        );
        // SB CRC covers only [0..0x80]; ext lives beyond it, unchanged.
        self.commit_metadata_tx(&[
            (self.bitmap_block, &bitmap),
            (table_blk, table),
            (0, &sb),
        ])?;
        let mut name_arr = [0u8; 24];
        name_arr[..nb.len()].copy_from_slice(nb);
        self.generation = new_generation;
        self.snap_table_block = table_blk;
        self.snap_descs.push(SnapshotDesc {
            id: new_generation,
            generation: new_generation,
            bitmap_blk: snap_bitmap_blk,
            inode_start: snap_inode_blk,
            root_blk: snap_root_blk,
            name: name_arr,
            name_len: nb.len() as u8,
        });
        self.snap_bitmaps.push(bitmap);
        Ok(new_generation)
    }

    /// Validate one snapshot descriptor's ranges/ownership and return its
    /// frozen bitmap. Rejects descriptors whose metadata blocks overlap
    /// each other or the snapshot table, or whose frozen bitmap does not
    /// mark the snapshot's own metadata blocks allocated.
    fn validate_snapshot_desc(
        &mut self,
        desc: &SnapshotDesc,
    ) -> Result<[u8; AFS2_BLOCK_SIZE], &'static str> {
        let inode_end = (desc.inode_start as u64)
            .checked_add(8)
            .ok_or("Invalid snapshot descriptor location")?;
        if desc.bitmap_blk < AFS2_FIRST_DATA_BLOCK as u64
            || desc.bitmap_blk >= self.journal_start
            || desc.inode_start < AFS2_FIRST_DATA_BLOCK as u64
            || inode_end > self.journal_start as u64
            || desc.root_blk < AFS2_FIRST_DATA_BLOCK as u64
            || desc.root_blk >= self.journal_start
        {
            return Err("Invalid snapshot descriptor location");
        }
        let in_inodes = |b: u64| b >= desc.inode_start && b < desc.inode_start + 8;
        if desc.bitmap_blk == desc.root_blk
            || in_inodes(desc.bitmap_blk)
            || in_inodes(desc.root_blk)
            || (self.snap_table_block != AFS3_NO_SNAPSHOT_TABLE
                && (desc.bitmap_blk == self.snap_table_block
                    || in_inodes(self.snap_table_block)
                    || desc.root_blk == self.snap_table_block))
        {
            return Err("Invalid snapshot descriptor ownership");
        }
        let mut frozen = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(desc.bitmap_blk, &mut frozen)?;
        if !Self::block_marked(&frozen, desc.bitmap_blk) {
            return Err("Snapshot metadata not allocated in frozen bitmap");
        }
        for i in 0..8u32 {
            if !Self::block_marked(&frozen, desc.inode_start + i as u64 as u64) {
                return Err("Snapshot metadata not allocated in frozen bitmap");
            }
        }
        if !Self::block_marked(&frozen, desc.root_blk) {
            return Err("Snapshot metadata not allocated in frozen bitmap");
        }
        Ok(frozen)
    }

    /// Restore a snapshot WITHOUT consuming it: copy the frozen metadata
    /// set into freshly allocated blocks, flush, then publish those fresh
    /// blocks as the active set in a single-block journal transaction
    /// (superblock only). The snapshot's frozen blocks are never made
    /// live or writable, so the same snapshot can be restored repeatedly
    /// and stays byte-identical across later live mutations and remounts.
    pub fn restore_snapshot(&mut self, id: u64) -> Result<(), &'static str> {
        if self.version == 4 {
            if self.features & PFS4_FEATURE_SNAPSHOTS == 0 {
                return Err("Snapshots require AegisFS v3");
            }
            if self.read_only {
                return Err("Filesystem is mounted read-only");
            }
            return self.restore_snapshot_v4(id);
        }
        if self.version != 3 || self.features & AFS3_FEATURE_SNAPSHOTS == 0 {
            return Err("Snapshots require AegisFS v3");
        }
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        let desc = self
            .snap_descs
            .iter()
            .find(|d| d.id == id)
            .copied()
            .ok_or("Snapshot not found")?;
        let frozen_bitmap = self.validate_snapshot_desc(&desc)?;
        // Allocate the fresh active metadata set against the live bitmap
        // (allocator exclusion keeps snapshot-owned blocks untouched).
        let mut live_bitmap_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let live_bitmap: &mut [u8; AFS2_BLOCK_SIZE] =
            (&mut *live_bitmap_page).try_into().unwrap();
        self.read_fs_block(self.bitmap_block, live_bitmap)?;
        let fresh_bitmap_blk = self.allocate_file_block(live_bitmap)?;
        let fresh_inode_blk = self.alloc_contiguous(live_bitmap, 8)?;
        let fresh_root_blk = self.allocate_file_block(live_bitmap)?;
        // Fresh bitmap = frozen bitmap + bits for the fresh set itself.
        let mut fresh_bitmap = frozen_bitmap;
        for &b in [fresh_bitmap_blk, fresh_root_blk].iter() {
            fresh_bitmap[(b / 8) as usize] |= 1u8 << ((b % 8) as u8);
        }
        for i in 0..8u32 {
            let b = fresh_inode_blk + i as u64;
            fresh_bitmap[(b / 8) as usize] |= 1u8 << ((b % 8) as u8);
        }
        // Copy frozen metadata into the fresh blocks and flush before the
        // superblock flip publishes them.
        let mut scratch_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        for i in 0..8u32 {
            let sbuf: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *scratch_page).try_into().unwrap();
            self.read_fs_block(desc.inode_start + i as u64 as u64, sbuf)?;
            self.write_fs_block(fresh_inode_blk + i as u64, sbuf)?;
        }
        {
            let sbuf: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *scratch_page).try_into().unwrap();
            self.read_fs_block(desc.root_blk, sbuf)?;
            self.write_fs_block(fresh_root_blk, sbuf)?;
        }
        self.write_fs_block(fresh_bitmap_blk, &fresh_bitmap)?;
        self.flush_device()?;
        let mut sb = self.build_updated_superblock(&fresh_bitmap)?;
        let new_generation = self.generation.saturating_add(1);
        Self::patch_sb_ext(
            &mut sb,
            self.features,
            new_generation,
            1,
            self.snap_table_block,
            fresh_bitmap_blk,
            fresh_inode_blk,
            fresh_root_blk,
            self.snap_descs.len() as u32,
        );
        self.commit_metadata_tx(&[(0, &sb)])?;
        self.generation = new_generation;
        self.bitmap_block = fresh_bitmap_blk;
        self.inode_start = fresh_inode_blk;
        self.root_block = fresh_root_blk;
        Ok(())
    }

    pub fn delete_snapshot(&mut self, id: u64) -> Result<(), &'static str> {
        if self.version == 4 {
            if self.features & PFS4_FEATURE_SNAPSHOTS == 0 {
                return Err("Snapshots require AegisFS v3");
            }
            if self.read_only {
                return Err("Filesystem is mounted read-only");
            }
            return self.delete_snapshot_v4(id);
        }
        if self.version != 3 || self.features & AFS3_FEATURE_SNAPSHOTS == 0 {
            return Err("Snapshots require AegisFS v3");
        }
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        let pos = self
            .snap_descs
            .iter()
            .position(|d| d.id == id)
            .ok_or("Snapshot not found")?;
        let desc = self.snap_descs[pos];
        self.validate_snapshot_desc(&desc)?;
        let mut table_page = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let table: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *table_page).try_into().unwrap();
        self.read_fs_block(self.snap_table_block, table)?;
        // Find this id's slot and tombstone it.
        let mut slot_found = false;
        for slot in 0..64usize {
            if table[slot * 64 + 24] == 1
                && u64::from_le_bytes(table[slot * 64..slot * 64 + 8].try_into().unwrap()) == id
            {
                table[slot * 64 + 24] = 0;
                slot_found = true;
                break;
            }
        }
        if !slot_found {
            return Err("Snapshot not found");
        }
        let mut bitmap = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(self.bitmap_block, &mut bitmap)?;
        let mut sb = self.build_updated_superblock(&bitmap)?;
        let active_meta = if self.bitmap_block == 1 && self.inode_start == 2 && self.root_block == AFS2_ROOT_DIR_BLOCK as u64 {
            0
        } else {
            1
        };
        Self::patch_sb_ext(
            &mut sb,
            self.features,
            self.generation,
            active_meta,
            self.snap_table_block,
            self.bitmap_block,
            self.inode_start,
            self.root_block,
            (self.snap_descs.len() - 1) as u32,
        );
        self.commit_metadata_tx(&[(self.snap_table_block, table), (0, &sb)])?;
        self.snap_descs.remove(pos);
        self.snap_bitmaps.remove(pos);
        Ok(())
    }

    /// In-place v2 -> v3 upgrade: allocates the snapshot table block and
    /// publishes version 3 + extension in one journal transaction.
    /// Idempotent (no-op on v3). Callers should remount afterwards.
    pub fn upgrade_to_v3(&mut self) -> Result<(), &'static str> {
        if self.version == 3 {
            return Ok(());
        }
        if self.version != 2 {
            return Err("Unsupported filesystem version for upgrade");
        }
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        self.ensure_journal_capacity(2)?;
        let mut bitmap = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(self.bitmap_block, &mut bitmap)?;
        let table_blk = self.allocate_file_block(&mut bitmap)?;
        self.write_fs_block(table_blk, &[0u8; AFS2_BLOCK_SIZE])?;
        let mut sb = self.build_updated_superblock(&bitmap)?;
        sb[11] = b'3';
        sb[16..20].copy_from_slice(&3u32.to_le_bytes());
        let crc = crc32(&sb[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        sb[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        Self::patch_sb_ext(
            &mut sb,
            AFS3_FEATURE_SNAPSHOTS | AFS3_FEATURE_COMPRESSION,
            1,
            0,
            table_blk,
            0,
            0,
            0,
            0,
        );
        self.commit_metadata_tx(&[(self.bitmap_block, &bitmap), (0, &sb)])?;
        self.version = 3;
        self.features = AFS3_FEATURE_SNAPSHOTS | AFS3_FEATURE_COMPRESSION;
        self.generation = 1;
        self.snap_table_block = table_blk;
        Ok(())
    }

    fn collect_dir_blocks(
        &mut self,
        dir_root: u64,
        meta: &mut alloc::collections::BTreeSet<u64>,
    ) -> Result<(), &'static str> {
        meta.insert(dir_root);
        let mut l1_page =
            crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        self.read_fs_block(dir_root, (&mut *l1_page).try_into().unwrap())?;
        for l1_idx in 0..PFS4_PTRS_PER_BLOCK {
            let l2_blk =
                u64::from_le_bytes(l1_page[l1_idx * 8..l1_idx * 8 + 8].try_into().unwrap());
            if l2_blk == 0 {
                continue;
            }
            meta.insert(l2_blk);
            let mut l2_page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            self.read_fs_block(l2_blk, (&mut *l2_page).try_into().unwrap())?;
            for l2_idx in 0..PFS4_PTRS_PER_BLOCK {
                let l3_blk =
                    u64::from_le_bytes(l2_page[l2_idx * 8..l2_idx * 8 + 8].try_into().unwrap());
                if l3_blk == 0 {
                    continue;
                }
                meta.insert(l3_blk);
                let mut l3_page =
                    crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
                self.read_fs_block(l3_blk, (&mut *l3_page).try_into().unwrap())?;
                for s in 0..PFS4_PTRS_PER_BLOCK {
                    let sb = u64::from_le_bytes(l3_page[s * 8..s * 8 + 8].try_into().unwrap());
                    if sb != 0 {
                        meta.insert(sb);
                    }
                }
            }
        }
        Ok(())
    }

    fn reclaim_orphan_blocks_v4(&mut self) -> Result<usize, &'static str> {
        let mut refs: alloc::vec::Vec<(u64, u64)> = alloc::vec::Vec::new();
        let mut meta = alloc::collections::BTreeSet::new();
        self.collect_dir_blocks(self.bitmap_dir_root, &mut meta)?;
        for i in 0..self.inode_block_count {
            meta.insert(self.inode_start + i);
        }
        if let Ok(dchain) = self.dir_chain_blocks_from(self.root_block) {
            for db in dchain {
                meta.insert(db);
            }
        } else {
            meta.insert(self.root_block);
        }
        if self.snap_table_block != PFS4_NO_SNAPSHOT_TABLE {
            meta.insert(self.snap_table_block);
        }
        self.collect_sec_and_csum_blocks_v4(&mut meta);
        let seg_count = self.total_blocks.div_ceil(PFS4_SEG_BLOCKS);
        for desc in self.snap_descs.clone() {
            self.validate_snapshot_desc_v4(&desc)?;
            self.collect_dir_blocks(desc.bitmap_blk, &mut meta)?;
            for i in 0..8u64 {
                meta.insert(desc.inode_start + i);
            }
            meta.insert(desc.root_blk);
            for seg_idx in 0..seg_count {
                let sblk = self.dir_segment_ptr(desc.bitmap_blk, seg_idx)?;
                if sblk == 0 {
                    continue;
                }
                let mut page =
                    crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
                self.read_fs_block(sblk, (&mut *page).try_into().unwrap())?;
                let lo = (seg_idx * PFS4_SEG_BLOCKS).max(AFS2_FIRST_DATA_BLOCK as u64);
                let hi = (seg_idx * PFS4_SEG_BLOCKS + PFS4_SEG_BLOCKS).min(self.journal_start);
                for blk in lo..hi {
                    let off = ((blk % PFS4_SEG_BLOCKS) / 8) as usize;
                    if page[off] & (1u8 << ((blk % 8) as u8)) != 0 {
                        push_interval(&mut refs, blk);
                    }
                }
            }
        }
        let max_ino = self.materialized_inodes();
        for ino in 2..max_ino {
            let blk_idx = self.inode_start + (ino / 32) as u64;
            let ino_off = ((ino % 32) * 128) as usize;
            let mut ipage =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            self.read_fs_block(blk_idx, (&mut *ipage).try_into().unwrap())?;
            let mode = u16::from_le_bytes(ipage[ino_off..ino_off + 2].try_into().unwrap());
            if mode == 0 {
                continue;
            }
            if mode & 0xF000 == 0x4000 {
                let ib_arr: &[u8; AFS2_BLOCK_SIZE] = (&ipage[..]).try_into().unwrap();
                let any_ptr = ib_arr[ino_off + 0x2C..ino_off + 0x64].iter().any(|&b| b != 0)
                    || Self::tree_root_of(ib_arr, ino_off) != 0;
                if any_ptr {
                    return Err("Directory inode has data pointers");
                }
                continue;
            }
            if mode & 0xF000 != 0x8000 {
                return Err("Invalid inode type");
            }
            let flag = ipage[ino_off + 0x64];
            if flag >= 2 {
                let l = self.validate_tree_inode(ino, None)?;
                refs.extend(l.phys_intervals);
                refs.extend(l.ptr_blocks.iter().map(|&b| (b, 1)));
            } else {
                let l = self.collect_legacy_v4(ino, None)?;
                refs.extend(l.phys_intervals);
                refs.extend(l.ptr_blocks.iter().map(|&b| (b, 1)));
            }
        }
        let refs = sort_merge_intervals(refs);
        let mut txn = self.bitmap_begin();
        let mut reclaimed = 0usize;
        for seg_idx in 0..seg_count {
            let seg_blk = self.dir_segment_ptr(self.bitmap_dir_root, seg_idx)?;
            if seg_blk == 0 {
                continue;
            }
            let lo = (seg_idx * PFS4_SEG_BLOCKS).max(AFS2_FIRST_DATA_BLOCK as u64);
            let hi = (seg_idx * PFS4_SEG_BLOCKS + PFS4_SEG_BLOCKS).min(self.journal_start);
            let mut seg_page =
                crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
            self.read_fs_block(seg_blk, (&mut *seg_page).try_into().unwrap())?;
            let mut run_start: u64 = 0;
            let mut run_len: u64 = 0;
            for blk in lo..hi {
                let off = ((blk % PFS4_SEG_BLOCKS) / 8) as usize;
                let allocated = seg_page[off] & (1u8 << ((blk % 8) as u8)) != 0;
                let idx = refs.partition_point(|&(s, l)| s + l <= blk);
                let referenced = idx < refs.len() && refs[idx].0 <= blk && blk < refs[idx].0 + refs[idx].1;
                let unwanted = allocated && !referenced && !meta.contains(&blk);
                if unwanted {
                    if run_len == 0 {
                        run_start = blk;
                    }
                    run_len += 1;
                } else if run_len > 0 {
                    self.txn_clear_range(&mut txn, run_start, run_len)?;
                    reclaimed += run_len as usize;
                    run_len = 0;
                }
            }
            if run_len > 0 {
                self.txn_clear_range(&mut txn, run_start, run_len)?;
                reclaimed += run_len as usize;
            }
            // Batch commits: keep each journal tx well under capacity
            // on multi-segment spans. Each batch is atomic with a
            // consistent SB free count; a failure midway leaves the
            // already-committed batches valid and reclaim idempotent.
            if txn.dirty.len() >= 40 {
                self.txn_finalize(&mut txn);
                let free_b = self.txn_free_count(&txn);
                let sb_b = self.build_updated_superblock_v4(free_b)?;
                let mut b_entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> =
                    alloc::vec::Vec::new();
                Self::txn_append_entries(&txn, &mut b_entries);
                b_entries.push((0, &sb_b));
                self.commit_metadata_tx(&b_entries)?;
                txn = self.bitmap_begin();
            }
        }
        if reclaimed == 0 {
            return Ok(0);
        }
        self.txn_finalize(&mut txn);
        let free = self.txn_free_count(&txn);
        let sb = self.build_updated_superblock_v4(free)?;
        let mut entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> = alloc::vec::Vec::new();
        Self::txn_append_entries(&txn, &mut entries);
        entries.push((0, &sb));
        self.commit_metadata_tx(&entries)?;
        Ok(reclaimed)
    }

    /// Reclaim allocated-but-unreferenced data blocks (e.g. a deleted
    /// snapshot's metadata/data blocks, which delete leaves allocated) in
    /// one journal transaction. A snapshot creation interrupted before
    /// its publishing transaction leaves no on-disk allocation at all
    /// (the bitmap bits exist only in RAM until publish), so it needs
    /// no reclaim.
    /// Reference set = live walk ∪ snapshot bitmaps ∪ metadata blocks.
    /// Returns the number of blocks reclaimed. Fails without mutation on
    /// malformed metadata.
    pub fn reclaim_orphan_blocks(&mut self) -> Result<usize, &'static str> {
        if self.read_only {
            return Err("Filesystem is mounted read-only");
        }
        if self.version == 4 {
            return self.reclaim_orphan_blocks_v4();
        }
        let mut bitmap = [0u8; AFS2_BLOCK_SIZE];
        self.read_fs_block(self.bitmap_block, &mut bitmap)?;
        let mut ref_page = crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE).ok_or("Out of memory")?;
        let refbits: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *ref_page).try_into().unwrap();
        refbits.fill(0);
        let journal_start = self.journal_start;
        let mark = |blk: u64, refbits: &mut [u8; AFS2_BLOCK_SIZE]| {
            if blk >= AFS2_FIRST_DATA_BLOCK as u64 && blk < journal_start {
                refbits[(blk / 8) as usize] |= 1u8 << ((blk % 8) as u8);
            }
        };
        if self.snap_table_block != AFS3_NO_SNAPSHOT_TABLE {
            mark(self.snap_table_block, refbits);
        }
        mark(self.bitmap_block, refbits);
        for i in 0..8u32 {
            mark(self.inode_start + i as u64 as u64, refbits);
        }
        mark(self.root_block, refbits);
        let descs = self.snap_descs.clone();
        for desc in &descs {
            mark(desc.bitmap_blk, refbits);
            for i in 0..8u32 {
                mark(desc.inode_start + i as u64 as u64, refbits);
            }
            mark(desc.root_blk, refbits);
        }
        for snap_bmp in &self.snap_bitmaps {
            for blk in (AFS2_FIRST_DATA_BLOCK as u64)..self.journal_start {
                if snap_bmp[(blk / 8) as usize] & (1u8 << ((blk % 8) as u8)) != 0 {
                    mark(blk, refbits);
                }
            }
        }
        // Live walk: strict layout validation per inode (same rules as
        // destructive operations). Any malformed layout aborts the whole
        // reclaim before mutation — ownership must be provable to free.
        for ino in 2..AFS2_MAX_INODES {
            let layout = self.inode_layout(ino, Some(&bitmap))?;
            for &b in layout.phys_blocks.iter().chain(layout.table_blocks.iter()) {
                mark(b, refbits);
            }
        }
        let mut reclaimed = 0usize;
        for blk in (AFS2_FIRST_DATA_BLOCK as u64)..self.journal_start {
            let allocated = bitmap[(blk / 8) as usize] & (1u8 << ((blk % 8) as u8)) != 0;
            let referenced = refbits[(blk / 8) as usize] & (1u8 << ((blk % 8) as u8)) != 0;
            if allocated && !referenced {
                bitmap[(blk / 8) as usize] &= !(1u8 << ((blk % 8) as u8));
                reclaimed += 1;
            }
        }
        if reclaimed == 0 {
            return Ok(0);
        }
        self.ensure_journal_capacity(2)?;
        let sb = self.build_updated_superblock(&bitmap)?;
        self.commit_metadata_tx(&[(self.bitmap_block, &bitmap), (0, &sb)])?;
        Ok(reclaimed)
    }

    fn check_integrity_v4(&mut self) -> FsckReport {
        let mut rep = FsckReport {
            ok: true,
            errors: 0,
            checked_inodes: 0,
            allocated_blocks: 0,
            referenced_blocks: 0,
            orphan_blocks: 0,
            first_error: "",
        };
        macro_rules! fail {
            ($msg:expr) => {{
                rep.errors += 1;
                rep.ok = false;
                if rep.first_error.is_empty() {
                    rep.first_error = $msg;
                }
            }};
        }
        let mut sb = [0u8; AFS2_BLOCK_SIZE];
        if self.read_fs_block(0, &mut sb).is_err() {
            fail!("superblock unreadable");
            return rep;
        }
        if &sb[0..8] != &AFS2_MAGIC {
            fail!("invalid superblock magic");
        }
        if sb[11] != b'4' {
            fail!("v4 signature mismatch");
        }
        let stored_crc = u32::from_le_bytes(sb[0x80..0x84].try_into().unwrap());
        if crc32(&sb[..AFS2_SUPERBLOCK_CRC_OFFSET]) != stored_crc {
            fail!("superblock CRC mismatch");
        }
        if u32::from_le_bytes(sb[16..20].try_into().unwrap()) != 4
            || u32::from_le_bytes(sb[20..24].try_into().unwrap()) != AFS2_BLOCK_SIZE as u32
        {
            fail!("unsupported superblock version or block size");
        }
        let e4 = PFS4_EXT_OFFSET;
        let ext4_rd64 = |o: usize| u64::from_le_bytes(sb[e4 + o..e4 + o + 8].try_into().unwrap());
        let sb_free_ext = ext4_rd64(16);
        let sb_gen = ext4_rd64(88);
        let sb_snap_count = ext4_rd64(80);
        if u32::from_le_bytes(sb[e4..e4 + 4].try_into().unwrap()) != PFS4_EXT_MAGIC
            || crc32(&sb[e4..e4 + 120])
                != u32::from_le_bytes(sb[e4 + 120..e4 + 124].try_into().unwrap())
        {
            fail!("invalid v4 superblock extension");
        } else {
            let feats = u32::from_le_bytes(sb[e4 + 4..e4 + 8].try_into().unwrap());
            if feats & !(PFS4_FEATURE_SNAPSHOTS | PFS4_FEATURE_COMPRESSION | PFS4_FEATURE_TREE | PFS4_FEATURE_SEGMAP) != 0
                || feats & (PFS4_FEATURE_TREE | PFS4_FEATURE_SEGMAP)
                    != (PFS4_FEATURE_TREE | PFS4_FEATURE_SEGMAP)
            {
                fail!("unsupported v4 feature bits");
            }
            if ext4_rd64(8) > PFS4_MAX_VOLUME_BLOCKS
                || ext4_rd64(8) != self.total_blocks
                || ext4_rd64(24) != self.journal_start
                || ext4_rd64(40) != self.bitmap_dir_root
                || ext4_rd64(48) != self.inode_start
                || ext4_rd64(64) != self.root_block
            {
                fail!("v4 extension geometry mismatch");
            }
        }
        // Journal header sanity (post-mount should be IDLE).
        if self.journal_blocks >= 2 {
            let mut hdr = [0u8; AFS2_BLOCK_SIZE];
            if self.read_fs_block(self.journal_start, &mut hdr).is_err() {
                fail!("journal header unreadable");
            } else if &hdr[0..8] == b"PFS4JRNL" {
                if crc32(&hdr[..532])
                    != u32::from_le_bytes(hdr[532..536].try_into().unwrap())
                {
                    fail!("journal header CRC mismatch");
                }
                let state = u32::from_le_bytes(hdr[16..20].try_into().unwrap());
                let count = u32::from_le_bytes(hdr[20..24].try_into().unwrap()) as usize;
                if state != AFS2_JRNL_IDLE {
                    fail!("journal not idle after mount");
                }
                if count > self.journal_max_entries() {
                    fail!("journal entry count out of range");
                }
                let mut seen_t: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
                for i in 0..count.min(PFS4_JRNL_MAX_ENTRIES) {
                    let t = u64::from_le_bytes(hdr[24 + i * 8..24 + i * 8 + 8].try_into().unwrap());
                    if t >= self.journal_start || seen_t.contains(&t) {
                        fail!("invalid or duplicate journal target");
                    }
                    seen_t.push(t);
                }
            }
        }
        // Dirents (walk full multi-block chained root directory with dynamic inode limit).
        let max_ino_dir = self.materialized_inodes();
        let mut dir_inos: alloc::vec::Vec<u32> = alloc::vec::Vec::new();
        let mut dir_types: alloc::vec::Vec<u8> = alloc::vec::Vec::new();
        {
            let chain = match self.dir_chain_blocks_from(self.root_block) {
                Ok(c) => c,
                Err(_) => {
                    fail!("root directory unreadable");
                    return rep;
                }
            };
            let mut seen_names: alloc::collections::BTreeSet<alloc::vec::Vec<u8>> =
                alloc::collections::BTreeSet::new();
            let mut dir_page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                Some(p) => p,
                None => {
                    fail!("out of memory in checker");
                    return rep;
                }
            };
            let dir_block: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *dir_page).try_into().unwrap();
            for dblk in chain {
                if self.read_fs_block(dblk, dir_block).is_err() {
                    fail!("root directory unreadable");
                    return rep;
                }
                let usable = if Self::dir_next_block(dir_block) != 0 {
                    PFS4_DIR_USABLE_BYTES
                } else {
                    AFS2_BLOCK_SIZE
                };
                let mut off = 0usize;
                while off + 8 <= usable {
                    let ino = u32::from_le_bytes(dir_block[off..off + 4].try_into().unwrap());
                    let rec_len = u16::from_le_bytes(dir_block[off + 4..off + 6].try_into().unwrap()) as usize;
                    let name_len = dir_block[off + 6] as usize;
                    if rec_len == 0 {
                        break;
                    }
                    if rec_len < 8 + name_len || rec_len % 4 != 0 || rec_len > usable - off {
                        fail!("invalid root directory entry");
                        break;
                    }
                    if ino != 0 {
                        if ino >= max_ino_dir {
                            fail!("dirent references invalid inode");
                        } else if name_len == 0 || name_len > rec_len - 8 {
                            fail!("invalid dirent name length");
                        } else {
                            dir_inos.push(ino);
                            dir_types.push(dir_block[off + 7]);
                            let name_vec = dir_block[off + 8..off + 8 + name_len].to_vec();
                            if !seen_names.insert(name_vec) {
                                fail!("duplicate directory name");
                            }
                        }
                    }
                    off += rec_len;
                }
            }
        }
        let dir_count = dir_inos.len();
        // Metadata sets.
        let mut meta = alloc::collections::BTreeSet::new();
        if self.collect_dir_blocks(self.bitmap_dir_root, &mut meta).is_err() {
            fail!("live bitmap directory unreadable");
        }
        for i in 0..self.inode_block_count {
            meta.insert(self.inode_start + i);
        }
        if let Ok(dchain) = self.dir_chain_blocks_from(self.root_block) {
            for db in dchain {
                meta.insert(db);
            }
        } else {
            meta.insert(self.root_block);
        }
        if self.snap_table_block != PFS4_NO_SNAPSHOT_TABLE {
            meta.insert(self.snap_table_block);
        }
        self.collect_sec_and_csum_blocks_v4(&mut meta);
        // Inode walk. References are coalesced physical intervals
        // (memory ∝ runs/metadata, not referenced blocks).
        let mut refs: alloc::vec::Vec<(u64, u64)> = alloc::vec::Vec::new();
        let mut non_reflink_refs: alloc::vec::Vec<(u64, u64)> = alloc::vec::Vec::new();
        let max_ino = self.materialized_inodes();
        let mut live_is_dir = alloc::vec![false; max_ino as usize];
        let mut live = alloc::vec![false; max_ino as usize];
        for ino in 1..max_ino {
            let blk_idx = self.inode_start + (ino / 32) as u64;
            let ino_off = ((ino % 32) * 128) as usize;
            let mut iblock = [0u8; AFS2_BLOCK_SIZE];
            if self.read_fs_block(blk_idx, &mut iblock).is_err() {
                fail!("inode table unreadable");
                return rep;
            }
            let mode = u16::from_le_bytes(iblock[ino_off..ino_off + 2].try_into().unwrap());
            if mode == 0 {
                continue;
            }
            live[ino as usize] = true;
            rep.checked_inodes += 1;
            let kind = mode & 0xF000;
            if kind != 0x8000 && kind != 0x4000 {
                fail!("invalid inode type");
                continue;
            }
            live_is_dir[ino as usize] = kind == 0x4000;
            if ino == AFS2_ROOT_INODE {
                continue;
            }
            let stored = u32::from_le_bytes(iblock[ino_off + 0x7C..ino_off + 0x80].try_into().unwrap());
            if crc32(&iblock[ino_off..ino_off + 0x7C]) != stored {
                fail!("inode CRC mismatch");
            }
            let igen = u32::from_le_bytes(iblock[ino_off + 0x6C..ino_off + 0x70].try_into().unwrap()) as u64;
            if igen > sb_gen {
                fail!("inode generation newer than volume");
            }
            let flag = iblock[ino_off + 0x64];
            if kind == 0x4000 {
                let any_ptr = iblock[ino_off + 0x2C..ino_off + 0x64].iter().any(|&b| b != 0)
                    || Self::tree_root_of(&iblock, ino_off) != 0;
                if any_ptr {
                    fail!("directory inode has data pointers");
                }
                continue;
            }
            if flag > 3 {
                fail!("invalid inode compression flags");
                continue;
            }
            if flag >= 2 {
                match self.validate_tree_inode(ino, None) {
                    Ok(l) => {
                        rep.referenced_blocks += l
                            .phys_intervals
                            .iter()
                            .map(|&(_, len)| len as usize)
                            .sum::<usize>()
                            + l.ptr_blocks.len();
                        let is_rl = iblock[ino_off + PFS4_INODE_REFLINK_OFFSET] != 0;
                        if !is_rl {
                            non_reflink_refs.extend(l.phys_intervals.iter().copied());
                            non_reflink_refs.extend(l.ptr_blocks.iter().map(|&b| (b, 1)));
                        }
                        refs.extend(l.phys_intervals);
                        refs.extend(l.ptr_blocks.iter().map(|&b| (b, 1)));
                        if flag == 3 && self.read_compressed_logical(ino).is_none() {
                            fail!("compressed stream invalid");
                        }
                    }
                    Err(e) => fail!(e),
                }
            } else {
                match self.collect_legacy_v4(ino, None) {
                    Ok(l) => {
                        rep.referenced_blocks += l
                            .phys_intervals
                            .iter()
                            .map(|&(_, len)| len as usize)
                            .sum::<usize>()
                            + l.ptr_blocks.len();
                        refs.extend(l.phys_intervals);
                        refs.extend(l.ptr_blocks.iter().map(|&b| (b, 1)));
                        if flag == 1 && self.read_compressed_logical(ino).is_none() {
                            fail!("compressed stream invalid");
                        }
                    }
                    Err(e) => fail!(e),
                }
            }
        }
        // Cross-inode duplicate detection over live references only
        // (snapshot sharing legitimately overlaps and is merged later).
        if first_overlap(&non_reflink_refs, &[]).is_some() {
            fail!("duplicate block ownership");
        }
        // Snapshots: count, aliasing, frozen refs. Frozen bits are
        // kept in a separate interval set (see agreement below).
        let mut frozen_refs: alloc::vec::Vec<(u64, u64)> = alloc::vec::Vec::new();
        if self.features & PFS4_FEATURE_SNAPSHOTS != 0 {
            if sb_snap_count as usize != self.snap_descs.len() {
                fail!("snapshot count mismatch");
            }
            // Live directory L1/L2/L3 blocks (segments excluded: a
            // frozen segment may legitimately be the live segment
            // until COW, but no snapshot L/inode/root/desc block may
            // ever alias any live metadata block).
            let mut live_dir_nonseg = alloc::collections::BTreeSet::new();
            live_dir_nonseg.insert(self.bitmap_dir_root);
            {
                let mut l1p = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                    Some(p) => p,
                    None => {
                        fail!("out of memory in checker");
                        return rep;
                    }
                };
                if self
                    .read_fs_block(self.bitmap_dir_root, (&mut *l1p).try_into().unwrap())
                    .is_ok()
                {
                    for idx in 0..PFS4_PTRS_PER_BLOCK {
                        let l2b =
                            u64::from_le_bytes(l1p[idx * 8..idx * 8 + 8].try_into().unwrap());
                        if l2b == 0 {
                            continue;
                        }
                        live_dir_nonseg.insert(l2b);
                        let mut l2p =
                            match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                                Some(p) => p,
                                None => continue,
                            };
                        if self
                            .read_fs_block(l2b, (&mut *l2p).try_into().unwrap())
                            .is_ok()
                        {
                            for j in 0..PFS4_PTRS_PER_BLOCK {
                                let l3b = u64::from_le_bytes(
                                    l2p[j * 8..j * 8 + 8].try_into().unwrap(),
                                );
                                if l3b != 0 {
                                    live_dir_nonseg.insert(l3b);
                                }
                            }
                        }
                    }
                }
            }
            let mut snap_dir_seen = alloc::collections::BTreeSet::new();
            let mut alias_reported = false;
            for desc in self.snap_descs.clone() {
                if let Err(e) = self.validate_snapshot_desc_v4(&desc) {
                    fail!(e);
                }
                let mut desc_meta = alloc::collections::BTreeSet::new();
                let desc_dir_ok =
                    self.collect_dir_blocks(desc.bitmap_blk, &mut desc_meta).is_ok();
                if !desc_dir_ok {
                    fail!("snapshot bitmap directory unreadable");
                }
                if desc_dir_ok {
                    // Directory copies must be disjoint from live directory
                    // blocks and from other snapshots' directory blocks.
                    // (Segment blocks are shared by design and excluded by
                    // checking only L1/L2 members: they are the dir blocks
                    // whose numbers also appear as L1/L2 entries — checked
                    // via the frozen root chain below.)
                    let mut check_blocks: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
                    check_blocks.push(desc.bitmap_blk);
                    let mut l1_page =
                        match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                            Some(p) => p,
                            None => continue,
                        };
                    if self.read_fs_block(desc.bitmap_blk, (&mut *l1_page).try_into().unwrap()).is_ok() {
                        for idx in 0..PFS4_PTRS_PER_BLOCK {
                            let l2b = u64::from_le_bytes(l1_page[idx * 8..idx * 8 + 8].try_into().unwrap());
                            if l2b != 0 {
                                check_blocks.push(l2b);
                                let mut l2_page =
                                    match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                                        Some(p) => p,
                                        None => continue,
                                    };
                                if self
                                    .read_fs_block(l2b, (&mut *l2_page).try_into().unwrap())
                                    .is_ok()
                                {
                                    for j in 0..PFS4_PTRS_PER_BLOCK {
                                        let l3b = u64::from_le_bytes(
                                            l2_page[j * 8..j * 8 + 8].try_into().unwrap(),
                                        );
                                        if l3b != 0 {
                                            check_blocks.push(l3b);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    for b in check_blocks {
                        if (b >= self.inode_start && b < self.inode_start + 8)
                            || b == self.root_block
                            || b == self.bitmap_dir_root
                            || live_dir_nonseg.contains(&b)
                            || meta.contains(&b)
                            || (b == self.snap_table_block
                                && self.snap_table_block != PFS4_NO_SNAPSHOT_TABLE)
                            || snap_dir_seen.contains(&b)
                        {
                            if !alias_reported {
                                fail!("snapshot metadata aliases live metadata");
                                alias_reported = true;
                            }
                        }
                        snap_dir_seen.insert(b);
                    }
                    // Descriptor inode/root blocks must likewise be
                    // disjoint from the live set and other snapshots.
                    let mut desc_meta_blocks: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
                    for i in 0..8u64 {
                        desc_meta_blocks.push(desc.inode_start + i);
                    }
                    desc_meta_blocks.push(desc.root_blk);
                    for b in desc_meta_blocks {
                        if (b >= self.inode_start && b < self.inode_start + 8)
                            || b == self.root_block
                            || b == self.bitmap_dir_root
                            || live_dir_nonseg.contains(&b)
                            || meta.contains(&b)
                            || (b == self.snap_table_block
                                && self.snap_table_block != PFS4_NO_SNAPSHOT_TABLE)
                            || snap_dir_seen.contains(&b)
                        {
                            if !alias_reported {
                                fail!("snapshot metadata aliases live metadata");
                                alias_reported = true;
                            }
                        }
                        snap_dir_seen.insert(b);
                    }
                }
                // All snapshot directory blocks (L1/L2/L3/segments)
                // are live-allocated metadata retained for the
                // snapshot; their bits must be expected in agreement.
                meta.extend(desc_meta.iter().copied());
                for i in 0..8u64 {
                    meta.insert(desc.inode_start + i);
                }
                meta.insert(desc.root_blk);
                meta.insert(desc.bitmap_blk);
                // Frozen segment bits are references (shared legitimately).
                let seg_count = self.total_blocks.div_ceil(PFS4_SEG_BLOCKS);
                for seg_idx in 0..seg_count {
                    let sblk = match self.dir_segment_ptr(desc.bitmap_blk, seg_idx) {
                        Ok(b) => b,
                        Err(e) => {
                            fail!(e);
                            continue;
                        }
                    };
                    if sblk == 0 {
                        continue;
                    }
                    // Segment sharing live↔snapshot↔snapshot is
                    // legitimate (COW), but a segment block must never
                    // alias inode/root/dir/snap-table metadata.
                    if (sblk >= self.inode_start && sblk < self.inode_start + 8)
                        || sblk == self.root_block
                        || live_dir_nonseg.contains(&sblk)
                        || snap_dir_seen.contains(&sblk)
                        || (sblk == self.snap_table_block
                            && self.snap_table_block != PFS4_NO_SNAPSHOT_TABLE)
                    {
                        if !alias_reported {
                            fail!("snapshot segment aliases metadata");
                            alias_reported = true;
                        }
                    }
                    meta.insert(sblk);
                    let mut page =
                        match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                            Some(p) => p,
                            None => {
                                fail!("out of memory in checker");
                                return rep;
                            }
                        };
                    if self.read_fs_block(sblk, (&mut *page).try_into().unwrap()).is_err() {
                        fail!("snapshot bitmap unreadable");
                        continue;
                    }
                    // Frozen bits go to frozen_refs, NOT the live
                    // expected set: a block freed in live but pinned
                    // by this snapshot has live bit 0 (frozen segment
                    // preserves bit 1; allocators mask pinned blocks),
                    // so expecting it live-allocated would falsely
                    // report dangling. Conversely a live-allocated
                    // block whose bit exists only frozen (e.g. stale
                    // snapshot-time metadata bits carried by a
                    // restored bitmap, reclaimable after deletion)
                    // is explained for orphan purposes below.
                    {
                        let lo = (seg_idx * PFS4_SEG_BLOCKS)
                            .max(AFS2_FIRST_DATA_BLOCK as u64);
                        let hi = (seg_idx * PFS4_SEG_BLOCKS + PFS4_SEG_BLOCKS)
                            .min(self.journal_start);
                        for blk in lo..hi {
                            let off = ((blk % PFS4_SEG_BLOCKS) / 8) as usize;
                            if page[off] & (1u8 << ((blk % 8) as u8)) != 0 {
                                push_interval(&mut frozen_refs, blk);
                            }
                        }
                    }
                }
            }
        }
        // Bitmap agreement (segment-wise; absent segments are all-zero).
        let refs = sort_merge_intervals(refs);
        let frozen_refs = sort_merge_intervals(frozen_refs);
        let seg_count = self.total_blocks.div_ceil(PFS4_SEG_BLOCKS);
        let mut free_count = 0u64;
        let mut mismatch_reported = false;
        let mut dangling_reported = false;
        for seg_idx in 0..seg_count {
            let seg_start = seg_idx * PFS4_SEG_BLOCKS;
            let lo = seg_start.max(AFS2_FIRST_DATA_BLOCK as u64);
            let hi = (seg_start + PFS4_SEG_BLOCKS).min(self.journal_start);
            if lo >= hi {
                continue;
            }
            let seg_blk = match self.dir_segment_ptr(self.bitmap_dir_root, seg_idx) {
                Ok(b) => b,
                Err(e) => {
                    fail!(e);
                    continue;
                }
            };
            if seg_blk == 0 {
                free_count += hi - lo;
                let idx = refs.partition_point(|&(s, l)| s + l <= lo);
                let dangling = (idx < refs.len() && refs[idx].0 < hi)
                    || meta.range(lo..hi).next().is_some();
                if dangling && !dangling_reported {
                    fail!("referenced block not allocated");
                    dangling_reported = true;
                }
                continue;
            }
            let mut page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                Some(p) => p,
                None => {
                    fail!("out of memory in checker");
                    return rep;
                }
            };
            if self.read_fs_block(seg_blk, (&mut *page).try_into().unwrap()).is_err() {
                fail!("bitmap segment unreadable");
                return rep;
            }
            // Expected bits for this segment from merged intervals + meta.
            let mut expected_page =
                match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                    Some(p) => p,
                    None => {
                        fail!("out of memory in checker");
                        return rep;
                    }
                };
            {
                let mut idx = refs.partition_point(|&(s, l)| s + l <= lo);
                while idx < refs.len() && refs[idx].0 < hi {
                    let (s, l) = refs[idx];
                    let cs = s.max(lo);
                    let ce = (s + l).min(hi);
                    for blk in cs..ce {
                        let off = ((blk % PFS4_SEG_BLOCKS) / 8) as usize;
                        expected_page[off] |= 1u8 << ((blk % 8) as u8);
                    }
                    idx += 1;
                }
                for &b in meta.range(seg_start..seg_start + PFS4_SEG_BLOCKS) {
                    if b >= lo && b < hi {
                        let off = ((b % PFS4_SEG_BLOCKS) / 8) as usize;
                        expected_page[off] |= 1u8 << ((b % 8) as u8);
                    }
                }
            }
            // Frozen-expected page (orphan explanation only).
            let mut frozen_page =
                match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                    Some(p) => p,
                    None => {
                        fail!("out of memory in checker");
                        return rep;
                    }
                };
            {
                let mut idx = frozen_refs.partition_point(|&(s, l)| s + l <= lo);
                while idx < frozen_refs.len() && frozen_refs[idx].0 < hi {
                    let (s, l) = frozen_refs[idx];
                    let cs = s.max(lo);
                    let ce = (s + l).min(hi);
                    for blk in cs..ce {
                        let off = ((blk % PFS4_SEG_BLOCKS) / 8) as usize;
                        frozen_page[off] |= 1u8 << ((blk % 8) as u8);
                    }
                    idx += 1;
                }
            }
            for blk in lo..hi {
                let off = ((blk % PFS4_SEG_BLOCKS) / 8) as usize;
                let allocated = page[off] & (1u8 << ((blk % 8) as u8)) != 0;
                let expected = expected_page[off] & (1u8 << ((blk % 8) as u8)) != 0;
                let frozen_expected =
                    frozen_page[off] & (1u8 << ((blk % 8) as u8)) != 0;
                if allocated {
                    rep.allocated_blocks += 1;
                } else {
                    free_count += 1;
                }
                if allocated && !expected && !frozen_expected {
                    rep.orphan_blocks += 1;
                    if !mismatch_reported {
                        fail!("orphaned allocated block");
                        mismatch_reported = true;
                    }
                } else if expected && !allocated && !dangling_reported {
                    fail!("referenced block not allocated");
                    dangling_reported = true;
                }
            }
        }
        if free_count != sb_free_ext {
            fail!("superblock free-block count mismatch");
        }
        // Dirent <-> inode correspondence.
        for i in 0..dir_count {
            let ino = dir_inos[i] as usize;
            if ino >= max_ino as usize || !live[ino] {
                fail!("dirent references missing inode");
                continue;
            }
            let expect_dir = dir_types[i] == 2;
            if dir_types[i] != 1 && dir_types[i] != 2 {
                fail!("invalid dirent type");
            } else if expect_dir != live_is_dir[ino] {
                fail!("dirent type does not match inode");
            }
        }
        for ino in 2..max_ino as usize {
            if live[ino] && !dir_inos[..dir_count].contains(&(ino as u32)) {
                fail!("live inode has no directory entry");
            }
        }
        rep.ok = rep.errors == 0;
        rep
    }

    /// Read-only filesystem integrity check (Phase 1b): validates the
    /// superblock CRC/free-count, journal header sanity, every dirent and
    /// live inode (type, CRC, pointer ranges, size-vs-reachability),
    /// duplicate block ownership, bitmap-vs-reachability agreement in both
    /// directions (dangling and orphaned blocks), and dirent/inode
    /// correspondence. It never writes to the device (mount-time journal
    /// recovery, if any, has already happened in `mount`), never trusts a
    /// corrupt pointer by following it outside the data region, and all
    /// loops are bounded by format constants. Diagnostics are counted;
    /// the first error string is retained.
    pub fn check_integrity(&mut self) -> FsckReport {
        if self.version == 4 {
            return self.check_integrity_v4();
        }
        #[cfg(not(feature = "fs-selftest"))]
        return FsckReport {
            ok: false,
            errors: 1,
            checked_inodes: 0,
            allocated_blocks: 0,
            referenced_blocks: 0,
            orphan_blocks: 0,
            first_error: "unsupported AegisFS version (AegisFS v4 only)",
        };
        let mut rep = FsckReport {
            ok: true,
            errors: 0,
            checked_inodes: 0,
            allocated_blocks: 0,
            referenced_blocks: 0,
            orphan_blocks: 0,
            first_error: "",
        };
        macro_rules! fail {
            ($msg:expr) => {{
                rep.errors += 1;
                rep.ok = false;
                if rep.first_error.is_empty() {
                    rep.first_error = $msg;
                }
            }};
        }
        // Superblock revalidation + free-count vs bitmap agreement.
        let mut sb = [0u8; AFS2_BLOCK_SIZE];
        if self.read_fs_block(0, &mut sb).is_err() {
            fail!("superblock unreadable");
            return rep;
        }
        if &sb[0..8] != &AFS2_MAGIC {
            fail!("invalid superblock magic");
        }
        let stored_crc = u32::from_le_bytes(sb[0x80..0x84].try_into().unwrap());
        if crc32(&sb[..AFS2_SUPERBLOCK_CRC_OFFSET]) != stored_crc {
            fail!("superblock CRC mismatch");
        }
        let sb_version = u32::from_le_bytes(sb[16..20].try_into().unwrap());
        if !(sb_version == 2 || sb_version == 3)
            || u32::from_le_bytes(sb[20..24].try_into().unwrap()) != AFS2_BLOCK_SIZE as u32
        {
            fail!("unsupported superblock version or block size");
        }
        let mut sb_generation: u64 = 0;
        let mut sb_features: u32 = 0;
        let mut sb_active_meta: u32 = 0;
        let mut sb_table: u64 = AFS3_NO_SNAPSHOT_TABLE;
        let mut sb_snap_count: u32 = 0;
        if sb_version == 3 {
            let ext = &sb[AFS3_EXT_OFFSET..AFS3_EXT_OFFSET + 56];
            let ext_crc = u32::from_le_bytes(ext[52..56].try_into().unwrap());
            if u32::from_le_bytes(ext[0..4].try_into().unwrap()) != AFS3_EXT_MAGIC
                || crc32(&ext[..52]) != ext_crc
            {
                fail!("invalid v3 superblock extension");
            } else {
                sb_generation = u64::from_le_bytes(ext[8..16].try_into().unwrap());
                sb_features = u32::from_le_bytes(ext[4..8].try_into().unwrap());
                sb_active_meta = u32::from_le_bytes(ext[16..20].try_into().unwrap());
                sb_table = u32::from_le_bytes(ext[20..24].try_into().unwrap()) as u64;
                sb_snap_count = u32::from_le_bytes(ext[36..40].try_into().unwrap());
                if sb_features & !(AFS3_FEATURE_SNAPSHOTS | AFS3_FEATURE_COMPRESSION) != 0 {
                    fail!("unknown v3 feature bits");
                }
                if sb_active_meta > 1 {
                    fail!("invalid v3 active metadata selector");
                } else if sb_active_meta == 1 {
                    let alt_bitmap = u32::from_le_bytes(ext[24..28].try_into().unwrap()) as u64;
                    let alt_inode = u32::from_le_bytes(ext[28..32].try_into().unwrap()) as u64;
                    let alt_root = u32::from_le_bytes(ext[32..36].try_into().unwrap()) as u64;
                    if alt_bitmap < AFS2_FIRST_DATA_BLOCK as u64
                        || alt_bitmap >= self.journal_start
                        || alt_inode < AFS2_FIRST_DATA_BLOCK as u64
                        || (alt_inode as u64) + 8 > self.journal_start as u64
                        || alt_root < AFS2_FIRST_DATA_BLOCK as u64
                        || alt_root >= self.journal_start
                    {
                        fail!("invalid v3 alternate metadata location");
                    }
                }
                if sb_table != AFS3_NO_SNAPSHOT_TABLE
                    && (sb_table < AFS2_FIRST_DATA_BLOCK as u64 || sb_table >= self.journal_start)
                {
                    fail!("invalid v3 snapshot table location");
                }
            }
        }
        let sb_free = u32::from_le_bytes(sb[28..32].try_into().unwrap());
        // Journal header sanity (post-mount state should be IDLE/absent).
        if self.journal_blocks >= 2 {
            let mut hdr = [0u8; AFS2_BLOCK_SIZE];
            if self.read_fs_block(self.journal_start, &mut hdr).is_err() {
                fail!("journal header unreadable");
            } else if &hdr[0..8] == &AFS2_JOURNAL_MAGIC {
                let hcrc = u32::from_le_bytes(hdr[56..60].try_into().unwrap());
                if crc32(&hdr[..56]) != hcrc {
                    fail!("journal header CRC mismatch");
                }
                let state = u32::from_le_bytes(hdr[16..20].try_into().unwrap());
                let count = u32::from_le_bytes(hdr[20..24].try_into().unwrap()) as usize;
                let max_slots = ((self.journal_blocks as usize) - 1).min(AFS2_JRNL_MAX_ENTRIES);
                if state != AFS2_JRNL_IDLE {
                    fail!("journal not idle after mount");
                }
                if count > max_slots {
                    fail!("journal entry count out of range");
                }
                let mut seen_targets = [0u64; AFS2_JRNL_MAX_ENTRIES];
                for i in 0..count.min(AFS2_JRNL_MAX_ENTRIES) {
                    let t = u32::from_le_bytes(hdr[24 + i * 4..28 + i * 4].try_into().unwrap()) as u64;
                    if t >= self.journal_start || seen_targets[..i].contains(&t) {
                        fail!("invalid or duplicate journal target");
                    }
                    seen_targets[i] = t;
                }
            }
        }
        // Bitmap snapshot (heap-backed to keep this frame small).
        let mut bitmap_page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
            Some(p) => p,
            None => {
                fail!("out of memory in checker");
                return rep;
            }
        };
        let bitmap: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *bitmap_page).try_into().unwrap();
        if self.read_fs_block(self.bitmap_block, bitmap).is_err() {
            fail!("allocation bitmap unreadable");
            return rep;
        }
        let bit_set = |blk: u64| bitmap[(blk / 8) as usize] & (1u8 << ((blk % 8) as u8)) != 0;
        let mut bitmap_free: u32 = 0;
        for blk in (AFS2_FIRST_DATA_BLOCK as u64)..self.journal_start {
            if bit_set(blk) {
                rep.allocated_blocks += 1;
            } else {
                bitmap_free += 1;
            }
        }
        if bitmap_free != sb_free {
            fail!("superblock free-block count mismatch");
        }
        // Referenced-block bitset (heap-backed).
        let mut ref_page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
            Some(p) => p,
            None => {
                fail!("out of memory in checker");
                return rep;
            }
        };
        let refbits: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *ref_page).try_into().unwrap();
        refbits.fill(0);
        let refbit = |blk: u64, bits: &mut [u8; AFS2_BLOCK_SIZE]| -> bool {
            let already = bits[(blk / 8) as usize] & (1u8 << ((blk % 8) as u8)) != 0;
            bits[(blk / 8) as usize] |= 1u8 << ((blk % 8) as u8);
            already
        };
        // Dirents: collect (ino, ftype) and check names for duplicates.
        let mut dir_inos = [0u32; 128];
        let mut dir_types = [0u8; 128];
        let mut dir_count = 0usize;
        let mut names_ok = true;
        {
            let mut dir_block = [0u8; AFS2_BLOCK_SIZE];
            if self.read_fs_block(self.root_block, &mut dir_block).is_err() {
                fail!("root directory unreadable");
                return rep;
            }
            let mut off = 0usize;
            while off + 32 <= AFS2_BLOCK_SIZE {
                let ino = u32::from_le_bytes(dir_block[off..off + 4].try_into().unwrap());
                let rec_len = u16::from_le_bytes(dir_block[off + 4..off + 6].try_into().unwrap()) as usize;
                let name_len = dir_block[off + 6] as usize;
                if rec_len == 0 {
                    break;
                }
                if rec_len < 8 + name_len || rec_len % 4 != 0 || rec_len > AFS2_BLOCK_SIZE - off {
                    fail!("invalid root directory entry");
                    names_ok = false;
                    break;
                }
                if ino != 0 {
                    if ino >= AFS2_MAX_INODES {
                        fail!("dirent references invalid inode");
                    } else if name_len == 0 || name_len > rec_len - 8 {
                        fail!("invalid dirent name length");
                    } else {
                        if dir_count < 128 {
                            dir_inos[dir_count] = ino;
                            dir_types[dir_count] = dir_block[off + 7];
                            dir_count += 1;
                        } else {
                            fail!("too many directory entries");
                        }
                    }
                }
                off += rec_len;
            }
            // Duplicate-name check (bounded pairs over collected names is
            // done via a second scan comparing name bytes by offset pairs).
            let mut offsets = [0usize; 128];
            let mut lens = [0usize; 128];
            let mut n = 0usize;
            let mut off = 0usize;
            while off + 32 <= AFS2_BLOCK_SIZE && n < 128 {
                let ino = u32::from_le_bytes(dir_block[off..off + 4].try_into().unwrap());
                let rec_len = u16::from_le_bytes(dir_block[off + 4..off + 6].try_into().unwrap()) as usize;
                let name_len = dir_block[off + 6] as usize;
                if rec_len == 0 {
                    break;
                }
                if ino != 0 && name_len > 0 && name_len <= rec_len - 8 {
                    offsets[n] = off;
                    lens[n] = name_len;
                    n += 1;
                }
                off += rec_len;
            }
            for i in 0..n {
                for j in (i + 1)..n {
                    let a = &dir_block[offsets[i] + 8..offsets[i] + 8 + lens[i]];
                    let b = &dir_block[offsets[j] + 8..offsets[j] + 8 + lens[j]];
                    if a == b {
                        fail!("duplicate directory name");
                    }
                }
            }
            let _ = names_ok;
        }
        // Inode walk.
        let mut live_is_dir = [false; 256];
        let mut live = [false; 256];
        for ino in 1..AFS2_MAX_INODES {
            let blk_idx = self.inode_start + (ino / 32) as u64 as u64;
            let ino_off = ((ino % 32) * 128) as usize;
            let mut iblock = [0u8; AFS2_BLOCK_SIZE];
            if self.read_fs_block(blk_idx, &mut iblock).is_err() {
                fail!("inode table unreadable");
                return rep;
            }
            let mode = u16::from_le_bytes(iblock[ino_off..ino_off + 2].try_into().unwrap());
            if mode == 0 {
                live[ino as usize] = false;
                continue;
            }
            live[ino as usize] = true;
            rep.checked_inodes += 1;
            let kind = mode & 0xF000;
            if kind != 0x8000 && kind != 0x4000 {
                fail!("invalid inode type");
                continue;
            }
            live_is_dir[ino as usize] = kind == 0x4000;
            if ino == AFS2_ROOT_INODE {
                continue;
            }
            // CRC over 0x00..0x7C (builder + Phase 1a stamping).
            let stored = u32::from_le_bytes(iblock[ino_off + 0x7C..ino_off + 0x80].try_into().unwrap());
            if crc32(&iblock[ino_off..ino_off + 0x7C]) != stored {
                fail!("inode CRC mismatch");
            }
            if sb_version == 3 {
                let igen = u32::from_le_bytes(iblock[ino_off + 0x6C..ino_off + 0x70].try_into().unwrap()) as u64;
                if igen > sb_generation {
                    fail!("inode generation newer than volume");
                }
            }
            let size = u64::from_le_bytes(iblock[ino_off + 8..ino_off + 16].try_into().unwrap()) as usize;
            if kind == 0x4000 {
                let mut nonzero = false;
                for k in 0..12 {
                    let p = ino_off + 0x2C + k * 4;
                    if u32::from_le_bytes(iblock[p..p + 4].try_into().unwrap()) != 0 {
                        nonzero = true;
                    }
                }
                if u32::from_le_bytes(iblock[ino_off + 0x5C..ino_off + 0x60].try_into().unwrap()) != 0
                    || u32::from_le_bytes(iblock[ino_off + 0x60..ino_off + 0x64].try_into().unwrap()) != 0
                {
                    nonzero = true;
                }
                if nonzero {
                    fail!("directory inode has data pointers");
                }
                continue;
            }
            let comp_flag = iblock[ino_off + 0x64];
            let stored_len = u32::from_le_bytes(iblock[ino_off + 0x68..ino_off + 0x6C].try_into().unwrap()) as usize;
            if comp_flag > 1 {
                fail!("invalid inode compression flags");
            }
            let size_blocks = if comp_flag == 1 {
                if stored_len == 0 {
                    fail!("compressed inode has zero stored length");
                    0
                } else {
                    stored_len.div_ceil(AFS2_BLOCK_SIZE)
                }
            } else {
                size.div_ceil(AFS2_BLOCK_SIZE)
            };
            if comp_flag == 1 && self.read_compressed_logical(ino).is_none() {
                fail!("compressed stream invalid");
            }
            // Direct
            for i in 0..AFS2_DIRECT_BLOCKS {
                let p = ino_off + 0x2C + i * 4;
                let ptr = u32::from_le_bytes(iblock[p..p + 4].try_into().unwrap()) as u64;
                if i < size_blocks {
                    if !self.valid_data_block(ptr) {
                        fail!("referenced block out of range");
                    } else if refbit(ptr, refbits) {
                        fail!("duplicate block ownership");
                    } else if !bit_set(ptr) {
                        fail!("referenced block not allocated");
                    } else {
                        rep.referenced_blocks += 1;
                    }
                } else if ptr != 0 {
                    fail!("stale pointer beyond file size");
                }
            }
            // Single-indirect
            let s_off = ino_off + 0x5C;
            let stable = u32::from_le_bytes(iblock[s_off..s_off + 4].try_into().unwrap()) as u64;
            if size_blocks <= AFS2_DIRECT_BLOCKS {
                if stable != 0 {
                    fail!("stale indirect pointer beyond file size");
                }
            } else if !self.valid_data_block(stable) {
                fail!("indirect table out of range");
            } else {
                if refbit(stable, refbits) {
                    fail!("duplicate block ownership");
                } else if !bit_set(stable) {
                    fail!("referenced block not allocated");
                } else {
                    rep.referenced_blocks += 1;
                }
                let mut table = [0u8; AFS2_BLOCK_SIZE];
                if self.read_fs_block(stable, &mut table).is_err() {
                    fail!("indirect table unreadable");
                } else {
                    for idx in 0..AFS2_INDIRECT_POINTERS {
                        let p = idx * 4;
                        let ptr = u32::from_le_bytes(table[p..p + 4].try_into().unwrap()) as u64;
                        if AFS2_DIRECT_BLOCKS + idx < size_blocks {
                            if !self.valid_data_block(ptr) {
                                fail!("referenced block out of range");
                            } else if refbit(ptr, refbits) {
                                fail!("duplicate block ownership");
                            } else if !bit_set(ptr) {
                                fail!("referenced block not allocated");
                            } else {
                                rep.referenced_blocks += 1;
                            }
                        } else if ptr != 0 {
                            fail!("stale pointer beyond file size");
                        }
                    }
                }
            }
            // Double-indirect
            let d_off = s_off + 4;
            let droot = u32::from_le_bytes(iblock[d_off..d_off + 4].try_into().unwrap()) as u64;
            if size_blocks <= AFS2_SINGLE_END {
                if droot != 0 {
                    fail!("stale double-indirect pointer beyond file size");
                }
            } else if !self.valid_data_block(droot) {
                fail!("double-indirect root out of range");
            } else {
                if refbit(droot, refbits) {
                    fail!("duplicate block ownership");
                } else if !bit_set(droot) {
                    fail!("referenced block not allocated");
                } else {
                    rep.referenced_blocks += 1;
                }
                let mut roots = [0u8; AFS2_BLOCK_SIZE];
                if self.read_fs_block(droot, &mut roots).is_err() {
                    fail!("double-indirect root unreadable");
                } else {
                    for group in 0..AFS2_INDIRECT_POINTERS {
                        let rp = group * 4;
                        let leaf = u32::from_le_bytes(roots[rp..rp + 4].try_into().unwrap()) as u64;
                        let first_logical = AFS2_SINGLE_END + group * AFS2_INDIRECT_POINTERS;
                        if first_logical >= size_blocks {
                            if leaf != 0 {
                                fail!("stale leaf pointer beyond file size");
                            }
                            continue;
                        }
                        if !self.valid_data_block(leaf) {
                            fail!("leaf table out of range");
                            continue;
                        }
                        if refbit(leaf, refbits) {
                            fail!("duplicate block ownership");
                        } else if !bit_set(leaf) {
                            fail!("referenced block not allocated");
                        } else {
                            rep.referenced_blocks += 1;
                        }
                        let mut table = [0u8; AFS2_BLOCK_SIZE];
                        if self.read_fs_block(leaf, &mut table).is_err() {
                            fail!("leaf table unreadable");
                            continue;
                        }
                        for idx in 0..AFS2_INDIRECT_POINTERS {
                            let p = idx * 4;
                            let ptr = u32::from_le_bytes(table[p..p + 4].try_into().unwrap()) as u64;
                            if first_logical + idx < size_blocks {
                                if !self.valid_data_block(ptr) {
                                    fail!("referenced block out of range");
                                } else if refbit(ptr, refbits) {
                                    fail!("duplicate block ownership");
                                } else if !bit_set(ptr) {
                                    fail!("referenced block not allocated");
                                } else {
                                    rep.referenced_blocks += 1;
                                }
                            } else if ptr != 0 {
                                fail!("stale pointer beyond file size");
                            }
                        }
                    }
                }
            }
        }
        // Snapshot-referenced blocks are not orphans (v3): union of frozen
        // snapshot bitmaps plus all snapshot metadata blocks.
        {
            let descs = self.snap_descs.clone();
            if self.snap_table_block != AFS3_NO_SNAPSHOT_TABLE {
                Self::mark_block(refbits, self.snap_table_block);
            }
            if self.bitmap_block >= AFS2_FIRST_DATA_BLOCK as u64 {
                Self::mark_block(refbits, self.bitmap_block);
            }
            for i in 0..8u32 {
                Self::mark_block(refbits, self.inode_start + i as u64 as u64);
            }
            Self::mark_block(refbits, self.root_block);
            for desc in &descs {
                Self::mark_block(refbits, desc.bitmap_blk);
                for i in 0..8u32 {
                    Self::mark_block(refbits, desc.inode_start + i as u64 as u64);
                }
                Self::mark_block(refbits, desc.root_blk);
                let mut sbmp = [0u8; AFS2_BLOCK_SIZE];
                if self.read_fs_block(desc.bitmap_blk, &mut sbmp).is_err() {
                    fail!("snapshot bitmap unreadable");
                    continue;
                }
                for blk in (AFS2_FIRST_DATA_BLOCK as u64)..self.journal_start {
                    if sbmp[(blk / 8) as usize] & (1u8 << ((blk % 8) as u8)) != 0 {
                        Self::mark_block(refbits, blk);
                    }
                }
            }
        }
        // Snapshot count consistency + live/snapshot metadata aliasing:
        // a snapshot's frozen blocks must never be the live (writable)
        // metadata set or a table owned by another snapshot.
        if sb_version == 3 && sb_features & AFS3_FEATURE_SNAPSHOTS != 0 {
            if sb_snap_count as usize != self.snap_descs.len() {
                fail!("snapshot count mismatch");
            }
            let mut seen_page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                Some(p) => p,
                None => {
                    fail!("out of memory in checker");
                    return rep;
                }
            };
            let seen: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *seen_page).try_into().unwrap();
            let mut alias_reported = false;
            let mut shared_reported = false;
            for desc in &self.snap_descs {
                let mut blocks = alloc::vec::Vec::new();
                blocks.push(desc.bitmap_blk);
                for i in 0..8u32 {
                    blocks.push(desc.inode_start + i as u64 as u64);
                }
                blocks.push(desc.root_blk);
                for b in blocks {
                    if (b == self.bitmap_block
                        || b == self.root_block
                        || (b >= self.inode_start && b < self.inode_start + 8)
                        || (sb_table != AFS3_NO_SNAPSHOT_TABLE && b == sb_table))
                        && !alias_reported
                    {
                        fail!("snapshot metadata aliases live metadata");
                        alias_reported = true;
                    }
                    if (b as usize) < AFS2_BLOCK_SIZE * 8 && Self::mark_block(seen, b) && !shared_reported {
                        fail!("snapshot metadata blocks shared between snapshots");
                        shared_reported = true;
                    }
                }
            }
            let _ = sb_active_meta;
        }
        // Orphans: allocated but never referenced.
        for blk in (AFS2_FIRST_DATA_BLOCK as u64)..self.journal_start {
            let allocated = bit_set(blk);
            let referenced = refbits[(blk / 8) as usize] & (1u8 << ((blk % 8) as u8)) != 0;
            if allocated && !referenced {
                rep.orphan_blocks += 1;
                fail!("orphaned allocated block");
            }
        }
        // Dirent <-> inode correspondence.
        for i in 0..dir_count {
            let ino = dir_inos[i] as usize;
            if ino >= 256 || !live[ino] {
                fail!("dirent references missing inode");
                continue;
            }
            let expect_dir = dir_types[i] == 2;
            if dir_types[i] != 1 && dir_types[i] != 2 {
                fail!("invalid dirent type");
            } else if expect_dir != live_is_dir[ino] {
                fail!("dirent type does not match inode");
            }
        }
        for ino in 2..AFS2_MAX_INODES as usize {
            if live[ino] && !dir_inos[..dir_count].contains(&(ino as u32)) {
                fail!("live inode has no directory entry");
            }
        }
        rep.ok = rep.errors == 0;
        rep
    }
}

#[cfg(not(feature = "fs-selftest"))]
pub fn run_journal_fault_tests() -> bool {
    true
}

#[cfg(feature = "fs-selftest")]
mod journal_fault_tests {
    use super::*;

struct FaultRamDisk<'a> {
    data: &'a mut [u8],
    write_ops: usize,
    flush_ops: usize,
    fail_on_write: Option<usize>,
    fail_on_flush: Option<usize>,
    fail_read_lba: Option<u64>,
    durable: bool,
}

impl<'a> FaultRamDisk<'a> {
    fn new(data: &'a mut [u8]) -> Self {
        Self {
            data,
            write_ops: 0,
            flush_ops: 0,
            fail_on_write: None,
            fail_on_flush: None,
            fail_read_lba: None,
            durable: true,
        }
    }
}

impl<'a> BlockDevice for FaultRamDisk<'a> {
    fn name(&self) -> &str {
        "fault_ram0"
    }
    fn block_size(&self) -> u32 {
        AFS2_SECTOR_SIZE as u32
    }
    fn total_blocks(&self) -> u64 {
        (self.data.len() / AFS2_SECTOR_SIZE) as u64
    }
    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        if let Some(fail_lba) = self.fail_read_lba {
            if fail_lba >= lba && fail_lba < lba.saturating_add(count as u64) {
                return -1;
            }
        }
        let start = (lba as usize) * AFS2_SECTOR_SIZE;
        let len = (count as usize) * AFS2_SECTOR_SIZE;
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
        let start = (lba as usize) * AFS2_SECTOR_SIZE;
        let len = (count as usize) * AFS2_SECTOR_SIZE;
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
    fn flush_is_durable(&self) -> bool {
        // RAM backing is instantly durable; flush only models failure
        // counts. Tests set durable=false to model USB/SD-style devices.
        self.durable
    }
}

/// Sparse in-memory block device for v4 capacity tests: unwritten
/// sectors read as zeros and only touched sectors consume RAM, so
/// 64 TiB volumes can be mounted in-kernel without real media.
struct SparseRamDisk {
    // Stored per 4 KiB filesystem block (missing = zero block), so heap
    // overhead scales with touched blocks, not sectors.
    blocks: alloc::collections::BTreeMap<u64, alloc::vec::Vec<u8>>,
    total_sectors: u64,
    write_ops: usize,
    fail_on_write: Option<usize>,
    flush_ops: usize,
    fail_on_flush: Option<usize>,
}

impl SparseRamDisk {
    fn new(total_sectors: u64) -> Self {
        Self {
            blocks: alloc::collections::BTreeMap::new(),
            total_sectors,
            write_ops: 0,
            fail_on_write: None,
            flush_ops: 0,
            fail_on_flush: None,
        }
    }
    fn write_block(&mut self, blk: u64, buf: &[u8; AFS2_BLOCK_SIZE]) {
        let _ = self.write_blocks(blk * 8, 8, buf);
    }
}

impl BlockDevice for SparseRamDisk {
    fn name(&self) -> &str {
        "sparse_ram0"
    }
    fn block_size(&self) -> u32 {
        AFS2_SECTOR_SIZE as u32
    }
    fn total_blocks(&self) -> u64 {
        self.total_sectors
    }
    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        let count64 = count as u64;
        if lba.checked_add(count64).map_or(true, |e| e > self.total_sectors)
            || buf.len() < (count64 * AFS2_SECTOR_SIZE as u64) as usize
        {
            return -1;
        }
        for s in lba..lba + count64 {
            let off = ((s - lba) * AFS2_SECTOR_SIZE as u64) as usize;
            let blk = s / 8;
            let boff = ((s % 8) * AFS2_SECTOR_SIZE as u64) as usize;
            match self.blocks.get(&blk) {
                Some(v) => buf[off..off + AFS2_SECTOR_SIZE].copy_from_slice(&v[boff..boff + AFS2_SECTOR_SIZE]),
                None => buf[off..off + AFS2_SECTOR_SIZE].fill(0),
            }
        }
        0
    }
    fn write_blocks(&mut self, lba: u64, count: u32, buf: &[u8]) -> i32 {
        self.write_ops += 1;
        if self.fail_on_write == Some(self.write_ops) {
            return -1;
        }
        let count64 = count as u64;
        if lba.checked_add(count64).map_or(true, |e| e > self.total_sectors)
            || buf.len() < (count64 * AFS2_SECTOR_SIZE as u64) as usize
        {
            return -1;
        }
        for s in lba..lba + count64 {
            let off = ((s - lba) * AFS2_SECTOR_SIZE as u64) as usize;
            let blk = s / 8;
            let boff = ((s % 8) * AFS2_SECTOR_SIZE as u64) as usize;
            let entry = self
                .blocks
                .entry(blk)
                .or_insert_with(|| alloc::vec![0u8; AFS2_BLOCK_SIZE]);
            entry[boff..boff + AFS2_SECTOR_SIZE].copy_from_slice(&buf[off..off + AFS2_SECTOR_SIZE]);
        }
        0
    }
    fn flush(&mut self) -> i32 {
        self.flush_ops += 1;
        if self.fail_on_flush == Some(self.flush_ops) {
            return -1;
        }
        0
    }
    fn flush_is_durable(&self) -> bool {
        true
    }
}

/// Format a sparse v4 volume on a SparseRamDisk (mirrors the builder
/// layout: L1=1, inodes 2..9, root 10, L2(l1=0)=11, L3/segment/data
/// from 13, journal (64 blocks) at the end).
fn format_sparse_v4(dev: &mut SparseRamDisk, total_blocks: u64) {
    let journal_blocks = 64u64;
    let journal_start = total_blocks - journal_blocks;
    let seg_of = |b: u64| b / PFS4_SEG_BLOCKS;
    let js_seg = seg_of(journal_start);
    // Directory/segment blocks.
    let l2_0_blk = 11u64;
    let mut cursor = 13u64;
    let l3_0_blk = cursor;
    cursor += 1;
    let seg0_blk = cursor;
    cursor += 1;
    let (l2j_blk, l3j_blk, segj_blk) = if js_seg != 0 {
        let l2 = cursor;
        cursor += 1;
        let l3 = cursor;
        cursor += 1;
        (l2, l3, journal_start - 1)
    } else {
        (0, 0, 0)
    };
    // Blocks with bits set in [11, journal_start) at format time:
    // 11 (L2_0), 13 (L3_0), 14 (seg0), optionally 15/16 (journal L2/L3)
    // and journal_start-1 (journal segment block).
    let allocated_in_range = (cursor - 12) + if js_seg != 0 { 1 } else { 0 };
    let free_blocks = (journal_start - 11) - allocated_in_range;
    let mut l1 = [0u8; AFS2_BLOCK_SIZE];
    l1[0..8].copy_from_slice(&l2_0_blk.to_le_bytes());
    let mut l2_0 = [0u8; AFS2_BLOCK_SIZE];
    l2_0[0..8].copy_from_slice(&l3_0_blk.to_le_bytes());
    let mut l3_0 = [0u8; AFS2_BLOCK_SIZE];
    l3_0[0..8].copy_from_slice(&seg0_blk.to_le_bytes());
    let mut seg0 = [0u8; AFS2_BLOCK_SIZE];
    let mut set_seg0_bit = |blk: u64| {
        seg0[(blk as usize) / 8] |= 1u8 << ((blk % 8) as u8);
    };
    for b in 0..11 {
        set_seg0_bit(b);
    }
    for b in [l2_0_blk, l3_0_blk, seg0_blk] {
        set_seg0_bit(b);
    }
    if js_seg != 0 {
        set_seg0_bit(l2j_blk);
        set_seg0_bit(l3j_blk);
    }
    if js_seg == 0 {
        for b in journal_start..total_blocks {
            set_seg0_bit(b);
        }
    }
    let mut l2j = [0u8; AFS2_BLOCK_SIZE];
    let mut l3j = [0u8; AFS2_BLOCK_SIZE];
    let mut segj = [0u8; AFS2_BLOCK_SIZE];
    if js_seg != 0 {
        let l1i = (js_seg / (PFS4_PTRS_PER_BLOCK as u64 * PFS4_PTRS_PER_BLOCK as u64)) as usize;
        let l2i = ((js_seg / PFS4_PTRS_PER_BLOCK as u64) % PFS4_PTRS_PER_BLOCK as u64) as usize;
        let l3i = (js_seg % PFS4_PTRS_PER_BLOCK as u64) as usize;
        l1[l1i * 8..l1i * 8 + 8].copy_from_slice(&l2j_blk.to_le_bytes());
        l2j[l2i * 8..l2i * 8 + 8].copy_from_slice(&l3j_blk.to_le_bytes());
        l3j[l3i * 8..l3i * 8 + 8].copy_from_slice(&segj_blk.to_le_bytes());
        for b in (journal_start - 1)..total_blocks {
            let off = ((b % PFS4_SEG_BLOCKS) / 8) as usize;
            segj[off] |= 1u8 << ((b % 8) as u8);
        }
    }
    // Inode table: zero except root inode (1) in block 2.
    let mut inode_table = [[0u8; AFS2_BLOCK_SIZE]; 8];
    {
        let ino = &mut inode_table[0][128..128 + 128];
        ino[0..2].copy_from_slice(&0x41EDu16.to_le_bytes());
        ino[6..8].copy_from_slice(&2u16.to_le_bytes());
        ino[8..16].copy_from_slice(&(AFS2_BLOCK_SIZE as u64).to_le_bytes());
        ino[0x2C..0x30].copy_from_slice(&10u32.to_le_bytes());
        let crc = crc32(&ino[..0x7C]);
        ino[0x7C..0x80].copy_from_slice(&crc.to_le_bytes());
    }
    // Root directory block.
    let mut dir_block = [0u8; AFS2_BLOCK_SIZE];
    for (off, name) in [(0usize, b"." as &[u8]), (32usize, b".." as &[u8])] {
        dir_block[off..off + 4].copy_from_slice(&1u32.to_le_bytes());
        dir_block[off + 4..off + 6].copy_from_slice(&32u16.to_le_bytes());
        dir_block[off + 6] = name.len() as u8;
        dir_block[off + 7] = 2;
        dir_block[off + 8..off + 8 + name.len()].copy_from_slice(name);
    }
    // Superblock.
    let mut sb = [0u8; AFS2_BLOCK_SIZE];
    sb[0..16].copy_from_slice(b"AEGISFS\0PFS4\0\0\0\0");
    let clamp32 = |v: u64| v.min(u32::MAX as u64) as u32;
    let fields32 = [
        4u32,
        AFS2_BLOCK_SIZE as u32,
        clamp32(total_blocks),
        clamp32(free_blocks),
        256,
        256,
        1,
        1,
        2,
        8,
        10,
        clamp32(journal_start),
    ];
    for (i, f) in fields32.iter().enumerate() {
        sb[16 + i * 4..20 + i * 4].copy_from_slice(&f.to_le_bytes());
    }
    sb[64..68].copy_from_slice(&(journal_blocks as u32).to_le_bytes());
    sb[68..72].copy_from_slice(&1u32.to_le_bytes());
    sb[92..96].copy_from_slice(&1u32.to_le_bytes());
    AegisFsV4::patch_sb_ext4(
        &mut sb,
        PFS4_FEATURE_SNAPSHOTS | PFS4_FEATURE_COMPRESSION | PFS4_FEATURE_TREE | PFS4_FEATURE_SEGMAP,
        total_blocks,
        free_blocks,
        journal_start,
        journal_blocks,
        1,
        2,
        8,
        10,
        PFS4_NO_SNAPSHOT_TABLE,
        0,
        1,
    );
    let crc = crc32(&sb[..AFS2_SUPERBLOCK_CRC_OFFSET]);
    sb[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
        .copy_from_slice(&crc.to_le_bytes());
    dev.write_block(0, &sb);
    dev.write_block(1, &l1);
    for i in 0..8u64 {
        dev.write_block(2 + i, &inode_table[i as usize]);
    }
    dev.write_block(10, &dir_block);
    dev.write_block(l2_0_blk, &l2_0);
    dev.write_block(l3_0_blk, &l3_0);
    dev.write_block(seg0_blk, &seg0);
    if js_seg != 0 {
        dev.write_block(l2j_blk, &l2j);
        dev.write_block(l3j_blk, &l3j);
        dev.write_block(segj_blk, &segj);
    }
    let jhdr = AegisFsV4::encode_journal_header_v4(1, AFS2_JRNL_IDLE, &[], 0);
    dev.write_block(journal_start, &jhdr);
}

/// Captured block numbers of a boundary-test file before any truncate.
struct BoundsSamples {
    d0: u32,
    d11: u32,
    stable: u32,
    sdata0: u32,
    root: u32,
    leaf0: u32,
    leaf1: u32,
}

/// Verify size, retained-data readback, EOF, sample bitmap fates, and full
/// pointer/bitmap consistency for a file truncated to `keep` blocks (Phase 1b-A).
fn verify_bounds(
    fs: &mut AegisFsV4,
    ino: u32,
    keep: usize,
    s: &BoundsSamples,
    initial_bitmap: &[u8; AFS2_BLOCK_SIZE],
    data_ptrs: &[u32; 2061],
) -> bool {
    let expected_size = keep * AFS2_BLOCK_SIZE;
    if fs.get_file_size(ino) != Some(expected_size) {
        return false;
    }
    let mut bitmap = [0u8; AFS2_BLOCK_SIZE];
    if fs.read_fs_block(1, &mut bitmap).is_err() {
        return false;
    }
    let bit = |blk: u64| bitmap[(blk / 8) as usize] & (1u8 << ((blk % 8) as u8)) != 0;
    let checks = [
        (s.d0, keep >= 1),
        (s.d11, keep >= 12),
        (s.stable, keep > 12),
        (s.sdata0, keep >= 13),
        (s.root, keep > 1036),
        (s.leaf0, keep > 1036),
        (s.leaf1, keep >= 2060),
    ];
    for (blk, exp) in checks {
        if blk == 0 || bit(blk as u64) != exp {
            return false;
        }
    }
    // A1: complete bitmap equality against the captured pre-truncate bitmap
    // minus exactly the blocks this truncate must free (data logical >= keep
    // plus fully-freed tables). Any unexpected allocation/free anywhere in
    // the volume fails this comparison.
    {
        // Heap buffers keep this verifier's stack frame small (it runs
        // nested inside the already-large fault-test frame).
        let mut expected_page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
            Some(p) => p,
            None => return false,
        };
        let expected: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *expected_page).try_into().unwrap();
        expected.copy_from_slice(initial_bitmap);
        for logical in keep..2061 {
            let blk = data_ptrs[logical];
            expected[(blk / 8) as usize] &= !(1u8 << ((blk % 8) as u8));
        }
        let freed_tables = [
            (s.stable, keep <= AFS2_DIRECT_BLOCKS),
            (s.root, keep <= AFS2_SINGLE_END),
            (s.leaf0, keep <= AFS2_SINGLE_END),
            (s.leaf1, keep < 2060),
        ];
        for (blk, freed) in freed_tables {
            if freed {
                expected[(blk / 8) as usize] &= !(1u8 << ((blk % 8) as u8));
            }
        }
        if bitmap != *expected {
            return false;
        }
    }
    // A2: full-block content verification for retained blocks at every
    // pointer level (first, last-direct, first-single, last-single,
    // first-double, last-retained) - every byte compared.
    if keep > 0 {
        let mut block_page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
            Some(p) => p,
            None => return false,
        };
        let block: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *block_page).try_into().unwrap();
        for logical in [0usize, 11, 12, 1035, 1036, keep - 1] {
            if logical >= keep {
                continue;
            }
            if fs.read_file_at(ino, logical * AFS2_BLOCK_SIZE, block) != AFS2_BLOCK_SIZE {
                return false;
            }
            if block.iter().any(|&b| b != (logical % 251) as u8) {
                return false;
            }
        }
    }
    let mut eof = [0u8; 4];
    if fs.read_file_at(ino, expected_size, &mut eof) != 0 {
        return false;
    }
    let blk_idx = 2u64 + (ino / 32) as u64;
    let ino_off = ((ino % 32) * 128) as usize;
    let mut iblock = [0u8; AFS2_BLOCK_SIZE];
    if fs.read_fs_block(blk_idx, &mut iblock).is_err() {
        return false;
    }
    for i in 0..AFS2_DIRECT_BLOCKS {
        let p = ino_off + 0x2C + i * 4;
        let ptr = u32::from_le_bytes(iblock[p..p + 4].try_into().unwrap()) as u64;
        if i < keep {
            if !fs.valid_data_block(ptr) || !bit(ptr) {
                return false;
            }
        } else if ptr != 0 {
            return false;
        }
    }
    let single_off = ino_off + 0x2C + AFS2_DIRECT_BLOCKS * 4;
    let single = u32::from_le_bytes(iblock[single_off..single_off + 4].try_into().unwrap()) as u64;
    if keep > AFS2_DIRECT_BLOCKS {
        if !fs.valid_data_block(single) || !bit(single) {
            return false;
        }
        let mut table = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_fs_block(single, &mut table).is_err() {
            return false;
        }
        for idx in 0..AFS2_INDIRECT_POINTERS {
            let p = idx * 4;
            let ptr = u32::from_le_bytes(table[p..p + 4].try_into().unwrap()) as u64;
            if AFS2_DIRECT_BLOCKS + idx < keep {
                if !fs.valid_data_block(ptr) || !bit(ptr) {
                    return false;
                }
            } else if ptr != 0 {
                return false;
            }
        }
    } else if single != 0 {
        return false;
    }
    let double_off = single_off + 4;
    let double = u32::from_le_bytes(iblock[double_off..double_off + 4].try_into().unwrap()) as u64;
    if keep > AFS2_SINGLE_END {
        if !fs.valid_data_block(double) || !bit(double) {
            return false;
        }
        let mut roots = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_fs_block(double, &mut roots).is_err() {
            return false;
        }
        let keep_group = (keep - AFS2_SINGLE_END) / AFS2_INDIRECT_POINTERS;
        for group in 0..AFS2_INDIRECT_POINTERS {
            let rp = group * 4;
            let leaf = u32::from_le_bytes(roots[rp..rp + 4].try_into().unwrap()) as u64;
            if group > keep_group {
                if leaf != 0 {
                    return false;
                }
                continue;
            }
            if !fs.valid_data_block(leaf) || !bit(leaf) {
                return false;
            }
            let mut table = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(leaf, &mut table).is_err() {
                return false;
            }
            for idx in 0..AFS2_INDIRECT_POINTERS {
                let p = idx * 4;
                let ptr = u32::from_le_bytes(table[p..p + 4].try_into().unwrap()) as u64;
                if AFS2_SINGLE_END + group * AFS2_INDIRECT_POINTERS + idx < keep {
                    if !fs.valid_data_block(ptr) || !bit(ptr) {
                        return false;
                    }
                } else if ptr != 0 {
                    return false;
                }
            }
        }
    } else if double != 0 {
        return false;
    }
    true
}

/// Test-only registered block device for the F4 flush-syscall regression.
/// Zero-filled 16-sector RAM; flush behavior models durable/non-durable
/// devices and injected flush failure without touching real storage.
// AUD-1 resolved: the device itself is a unit struct with no fields.
// All test state lives in these immutable statics (atomics are Sync), so
// the test never creates any reference to the registered device object —
// the registry's &'static mut (from the one-time leak at registration)
// is the sole reference to it, and the test configures/observes behavior
// exclusively through the statics below. No aliasing, no unsafe blocks.
static FTD_DURABLE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);
static FTD_FAIL_FLUSH: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static FTD_FLUSH_CALLS: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

struct FlushTestDevice;

impl BlockDevice for FlushTestDevice {
    fn name(&self) -> &str {
        "flush_test0"
    }
    fn block_size(&self) -> u32 {
        AFS2_SECTOR_SIZE as u32
    }
    fn total_blocks(&self) -> u64 {
        16
    }
    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        if lba > 16 || (count as u64) > 16 - lba || buf.len() < (count as usize) * AFS2_SECTOR_SIZE {
            return crate::drivers::block_dev::BLOCK_DEV_ERR_BOUNDS;
        }
        for b in &mut buf[..(count as usize) * AFS2_SECTOR_SIZE] {
            *b = 0;
        }
        crate::drivers::block_dev::BLOCK_DEV_OK
    }
    fn write_blocks(&mut self, lba: u64, count: u32, _buf: &[u8]) -> i32 {
        if lba > 16 || (count as u64) > 16 - lba {
            return crate::drivers::block_dev::BLOCK_DEV_ERR_BOUNDS;
        }
        crate::drivers::block_dev::BLOCK_DEV_OK
    }
    fn flush(&mut self) -> i32 {
        FTD_FLUSH_CALLS.fetch_add(1, core::sync::atomic::Ordering::SeqCst);
        if FTD_FAIL_FLUSH.load(core::sync::atomic::Ordering::SeqCst) {
            crate::drivers::block_dev::BLOCK_DEV_ERR_IO
        } else {
            crate::drivers::block_dev::BLOCK_DEV_OK
        }
    }
    fn flush_is_durable(&self) -> bool {
        FTD_DURABLE.load(core::sync::atomic::Ordering::SeqCst)
    }
}

fn format_test_volume(buf: &mut [u8]) {
    buf.fill(0);
    let total_blocks = 32u32;
    let journal_start = 24u32;
    let journal_blocks = 8u32;
    let free_blocks = journal_start - AFS2_FIRST_DATA_BLOCK;
    buf[0..8].copy_from_slice(&AFS2_MAGIC);
    buf[8..12].copy_from_slice(b"PFS2");
    buf[16..20].copy_from_slice(&2u32.to_le_bytes());
    buf[20..24].copy_from_slice(&(AFS2_BLOCK_SIZE as u32).to_le_bytes());
    buf[24..28].copy_from_slice(&total_blocks.to_le_bytes());
    buf[28..32].copy_from_slice(&free_blocks.to_le_bytes());
    buf[32..36].copy_from_slice(&AFS2_MAX_INODES.to_le_bytes());
    buf[60..64].copy_from_slice(&journal_start.to_le_bytes());
    buf[64..68].copy_from_slice(&journal_blocks.to_le_bytes());
    let crc = crc32(&buf[..AFS2_SUPERBLOCK_CRC_OFFSET]);
    buf[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
        .copy_from_slice(&crc.to_le_bytes());

    // Mark blocks 0..11 allocated in bitmap (block 1) and journal blocks 24..32.
    let bm_off = AFS2_BLOCK_SIZE;
    for b in 0..AFS2_FIRST_DATA_BLOCK {
        buf[bm_off + (b / 8) as usize] |= 1 << (b % 8);
    }
    for b in journal_start..total_blocks {
        buf[bm_off + (b / 8) as usize] |= 1 << (b % 8);
    }
    // Root inode 1 (dir)
    let root_ino_off = 2 * AFS2_BLOCK_SIZE + 128;
    buf[root_ino_off..root_ino_off + 2].copy_from_slice(&0x41EDu16.to_le_bytes());
}

/// Deterministic block-device fault-injection tests for AegisFS v4 journal durability.
pub fn run_journal_fault_tests() -> bool {
    let total_bytes = 32 * AFS2_BLOCK_SIZE;
    let mut backing = match crate::mm::pmm::PageBuffer::new(total_bytes) {
        Some(b) => b,
        None => return false,
    };

    // 1. Uncommitted failure injection (before COMMITTED barrier): write_op 2 (staging)
    format_test_volume(&mut backing);
    {
        let mut dev = FaultRamDisk::new(&mut backing);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, (total_bytes / AFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        fs.dev.write_blocks(0, 0, &[]); // no-op to keep borrow simple
        drop(fs);
        dev.fail_on_write = Some(2);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, (total_bytes / AFS2_SECTOR_SIZE) as u64) {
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
        let mut fs = match AegisFsV4::mount(&mut dev, 0, (total_bytes / AFS2_SECTOR_SIZE) as u64) {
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
        let mut fs = match AegisFsV4::mount(&mut dev, 0, (total_bytes / AFS2_SECTOR_SIZE) as u64) {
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
        let mut fs = match AegisFsV4::mount(&mut dev, 0, (total_bytes / AFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        if fs.lookup("committed.txt").is_none() {
            return false;
        }
        // Corrupt journal header CRC and ensure mount rejects it safely!
        fs.read_only = false;
        let mut bad_hdr = [0u8; AFS2_BLOCK_SIZE];
        bad_hdr[0..8].copy_from_slice(&AFS2_JOURNAL_MAGIC);
        bad_hdr[16..20].copy_from_slice(&AFS2_JRNL_COMMITTED.to_le_bytes());
        bad_hdr[56..60].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        let _ = fs.write_raw_block(fs.journal_start, &bad_hdr);
    }
    {
        let mut dev = FaultRamDisk::new(&mut backing);
        if AegisFsV4::mount(&mut dev, 0, (total_bytes / AFS2_SECTOR_SIZE) as u64).is_ok() {
            return false;
        }
    }

    // 3. Flush failure during replay (flush_op 3) must replay on remount without losing data.
    format_test_volume(&mut backing);
    {
        let mut dev = FaultRamDisk::new(&mut backing);
        dev.fail_on_flush = Some(3);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, (total_bytes / AFS2_SECTOR_SIZE) as u64) {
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
        let mut fs = match AegisFsV4::mount(&mut dev, 0, (total_bytes / AFS2_SECTOR_SIZE) as u64) {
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

    crate::drivers::serial::println("PHASE1C4 start");
    // 4. Phase 1 correctness: truncate frees indirect blocks, empty copy
    // creates the destination, and corrupt block pointers are not followed.
    {
        let total2_blocks = 512usize;
        let total2_bytes = total2_blocks * AFS2_BLOCK_SIZE;
        let mut backing2 = match crate::mm::pmm::PageBuffer::new(total2_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing2);
        let journal2 = 504u32;
        backing2[24..28].copy_from_slice(&(total2_blocks as u32).to_le_bytes());
        backing2[28..32].copy_from_slice(&(journal2 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing2[60..64].copy_from_slice(&journal2.to_le_bytes());
        backing2[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing2[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing2[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        let bm_off2 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing2[bm_off2 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in journal2..(total2_blocks as u32) {
            backing2[bm_off2 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }

        let mut dev = FaultRamDisk::new(&mut backing2);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, (total2_bytes / AFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        let chunk = [0xA5u8; AFS2_BLOCK_SIZE];
        for i in 0..14usize {
            if fs.write_file_at_owned("big.bin", i * AFS2_BLOCK_SIZE, &chunk, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
        }
        let ino = match fs.lookup("big.bin") {
            Some(i) => i,
            None => return false,
        };
        let blk_idx = 2u64 + (ino / 32) as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut inode_block = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_fs_block(blk_idx, &mut inode_block).is_err() {
            return false;
        }
        let single_tbl = u32::from_le_bytes(inode_block[ino_off + 0x5C..ino_off + 0x60].try_into().unwrap()) as u64;
        let direct12 = u32::from_le_bytes(inode_block[ino_off + 0x2C + 12 * 4..ino_off + 0x2C + 13 * 4].try_into().unwrap());
        if single_tbl == 0 || direct12 == 0 {
            return false;
        }
        if fs.truncate_file("big.bin", AFS2_BLOCK_SIZE).is_err() {
            return false;
        }
        if fs.get_file_size(ino) != Some(AFS2_BLOCK_SIZE) {
            return false;
        }
        let mut bitmap = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_fs_block(1, &mut bitmap).is_err() {
            return false;
        }
        for freed in [single_tbl, direct12 as u64] {
            if bitmap[(freed / 8) as usize] & (1 << ((freed % 8) as u8)) != 0 {
                return false; // indirect table / data block still allocated
            }
        }
        let mut out = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_file(ino, &mut out) != AFS2_BLOCK_SIZE || out[0] != 0xA5 || out[AFS2_BLOCK_SIZE - 1] != 0xA5 {
            return false;
        }
        if fs.touch("empty.bin").is_err() || fs.copy_file_owned("empty.bin", "empty_copy.bin", 0, 0) != Ok(0) {
            return false;
        }
        if fs.lookup("empty_copy.bin").is_none() {
            return false;
        }
        // Corrupt direct[0] to point at the superblock: the read path must
        // refuse to follow it instead of returning superblock bytes.
        if fs.write_file_at_owned("victim.bin", 0, b"hello world", 0, 0) != Ok(11) {
            return false;
        }
        let vino = match fs.lookup("victim.bin") {
            Some(i) => i,
            None => return false,
        };
        let vblk = 2u64 + (vino / 32) as u64;
        let voff = ((vino % 32) * 128) as usize;
        let mut vblock = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_fs_block(vblk, &mut vblock).is_err() {
            return false;
        }
        vblock[voff + 0x2C..voff + 0x30].copy_from_slice(&0u32.to_le_bytes());
        let _ = fs.write_raw_block(vblk, &vblock);
        let mut vout = [0u8; 16];
        if fs.read_file(vino, &mut vout) != 0 {
            return false;
        }
    }

    // 5. F1/F2/F3/F4 regression: empty-copy truncation + directory rejection,
    // duplicate-pointer truncate rejection, failed-truncate atomicity, and
    // non-durable device commit rejection.
    {
        let total3_blocks = 512usize;
        let total3_bytes = total3_blocks * AFS2_BLOCK_SIZE;
        let mut backing3 = match crate::mm::pmm::PageBuffer::new(total3_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing3);
        let journal3 = 504u32;
        backing3[24..28].copy_from_slice(&(total3_blocks as u32).to_le_bytes());
        backing3[28..32].copy_from_slice(&(journal3 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing3[60..64].copy_from_slice(&journal3.to_le_bytes());
        backing3[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing3[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing3[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        let bm3 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing3[bm3 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in journal3..(total3_blocks as u32) {
            backing3[bm3 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }

        let chunk = [0xC3u8; AFS2_BLOCK_SIZE];
        {
            let mut dev = FaultRamDisk::new(&mut backing3);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total3_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            // F1: empty copy onto a longer existing destination truncates it;
            // empty copy onto a directory is rejected.
            if fs.write_file_at_owned("dst_long.bin", 0, &chunk, 0, 0) != Ok(AFS2_BLOCK_SIZE)
                || fs.write_file_at_owned("dst_long.bin", AFS2_BLOCK_SIZE, &chunk, 0, 0) != Ok(AFS2_BLOCK_SIZE)
                || fs.touch("empty_src.bin").is_err()
            {
                return false;
            }
            if fs.copy_file_owned("empty_src.bin", "dst_long.bin", 0, 0) != Ok(0) {
                return false;
            }
            let dino = match fs.lookup("dst_long.bin") {
                Some(i) => i,
                None => return false,
            };
            if fs.get_file_size(dino) != Some(0) {
                return false;
            }
            if fs.mkdir_owned_mode("destdir", 0, 0, 0o755).is_err()
                || fs.copy_file_owned("empty_src.bin", "destdir", 0, 0).is_ok()
            {
                return false;
            }
            // F2: direct[0] duplicated into the retained range while the
            // same block is also the first single-indirect data block.
            for i in 0..14usize {
                if fs.write_file_at_owned("dup.bin", i * AFS2_BLOCK_SIZE, &chunk, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                    return false;
                }
            }
            let dino2 = match fs.lookup("dup.bin") {
                Some(i) => i,
                None => return false,
            };
            let dblk = 2u64 + (dino2 / 32) as u64;
            let doff = ((dino2 % 32) * 128) as usize;
            let mut iblock = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(dblk, &mut iblock).is_err() {
                return false;
            }
            let single_tbl = u32::from_le_bytes(iblock[doff + 0x5C..doff + 0x60].try_into().unwrap()) as u64;
            let mut stable = [0u8; AFS2_BLOCK_SIZE];
            if single_tbl == 0 || fs.read_fs_block(single_tbl, &mut stable).is_err() {
                return false;
            }
            let data12 = u32::from_le_bytes(stable[0..4].try_into().unwrap());
            iblock[doff + 0x2C..doff + 0x2C + 4].copy_from_slice(&data12.to_le_bytes());
            let _ = fs.write_raw_block(dblk, &iblock);
            if fs.truncate_file("dup.bin", AFS2_BLOCK_SIZE).is_ok() {
                return false;
            }
            if fs.get_file_size(dino2) != Some(14 * AFS2_BLOCK_SIZE) {
                return false;
            }
            // Prepare the F3 victim file (distinct pattern).
            let chunk5a = [0x5Au8; AFS2_BLOCK_SIZE];
            for i in 0..14usize {
                if fs.write_file_at_owned("trunc.bin", i * AFS2_BLOCK_SIZE, &chunk5a, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                    return false;
                }
            }
        }
        // F3: fail during truncate commit staging (write 3 = second staged
        // payload). Remount must show the pre-truncate state fully intact:
        // size unchanged and single-indirect tail block readable.
        {
            let mut dev = FaultRamDisk::new(&mut backing3);
            dev.fail_on_write = Some(3);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total3_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            if fs.truncate_file("trunc.bin", AFS2_BLOCK_SIZE).is_ok() {
                return false;
            }
        }
        {
            let mut dev = FaultRamDisk::new(&mut backing3);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total3_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            let tino = match fs.lookup("trunc.bin") {
                Some(i) => i,
                None => return false,
            };
            if fs.get_file_size(tino) != Some(14 * AFS2_BLOCK_SIZE) {
                return false;
            }
            let mut tail = [0u8; 16];
            if fs.read_file_at(tino, 12 * AFS2_BLOCK_SIZE, &mut tail) != 16 || tail[0] != 0x5A {
                return false;
            }
            // F4 (FS level): commits on a non-durable device are rejected
            // before any journal write, leaving no file behind.
            drop(fs);
            dev.durable = false;
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total3_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            if fs.touch("nodur.bin").is_ok() {
                return false;
            }
            if fs.lookup("nodur.bin").is_some() {
                return false;
            }
        }
    }

    // 6. L1/L3 regression: retained root/leaf alias rejects truncate with no
    // mutation anywhere; corrupt destination dirent (invalid inode) makes
    // empty-source copy fail instead of false-succeeding.
    {
        let total4_blocks = 4096usize;
        let total4_bytes = total4_blocks * AFS2_BLOCK_SIZE;
        let mut backing4 = match crate::mm::pmm::PageBuffer::new(total4_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing4);
        let journal4 = 4088u32;
        backing4[24..28].copy_from_slice(&(total4_blocks as u32).to_le_bytes());
        backing4[28..32].copy_from_slice(&(journal4 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing4[60..64].copy_from_slice(&journal4.to_le_bytes());
        backing4[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing4[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing4[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        let bm4 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing4[bm4 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in journal4..(total4_blocks as u32) {
            backing4[bm4 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }

        let chunk = [0xD2u8; AFS2_BLOCK_SIZE];
        {
            let mut dev = FaultRamDisk::new(&mut backing4);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total4_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            for i in 0..1040usize {
                if fs.write_file_at_owned("big2.bin", i * AFS2_BLOCK_SIZE, &chunk, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                    return false;
                }
            }
            let ino = match fs.lookup("big2.bin") {
                Some(i) => i,
                None => return false,
            };
            let blk_idx = 2u64 + (ino / 32) as u64;
            let ino_off = ((ino % 32) * 128) as usize;
            let mut iblock = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(blk_idx, &mut iblock).is_err() {
                return false;
            }
            let d_root = u32::from_le_bytes(iblock[ino_off + 0x60..ino_off + 0x64].try_into().unwrap()) as u64;
            let mut roots = [0u8; AFS2_BLOCK_SIZE];
            if d_root == 0 || fs.read_fs_block(d_root, &mut roots).is_err() {
                return false;
            }
            // Alias leaf group 0 onto the root block itself (corrupt).
            roots[0..4].copy_from_slice(&(d_root as u32).to_le_bytes());
            let _ = fs.write_raw_block(d_root, &roots);
            let mut bitmap_before = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(1, &mut bitmap_before).is_err() {
                return false;
            }
            if fs.truncate_file("big2.bin", 1039 * AFS2_BLOCK_SIZE).is_ok() {
                return false;
            }
            if fs.get_file_size(ino) != Some(1040 * AFS2_BLOCK_SIZE) {
                return false;
            }
            let mut bitmap_after = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(1, &mut bitmap_after).is_err() || bitmap_after != bitmap_before {
                return false;
            }
            // L3: genuinely missing destination is created empty.
            if fs.touch("empty_src2.bin").is_err()
                || fs.copy_file_owned("empty_src2.bin", "fresh_dst.bin", 0, 0) != Ok(0)
            {
                return false;
            }
            match fs.lookup("fresh_dst.bin") {
                Some(fino) if fs.get_file_size(fino) == Some(0) => {}
                _ => return false,
            }
            // L3: destination dirent with an invalid inode number must be
            // an error, not a false success via the create path.
            if fs.write_file_at_owned("corrupt_dst.bin", 0, b"hello world", 0, 0) != Ok(11) {
                return false;
            }
            let mut dir_block = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(AFS2_ROOT_DIR_BLOCK as u64, &mut dir_block).is_err() {
                return false;
            }
            let mut off = 0usize;
            let mut corrupted = false;
            while off + 32 <= AFS2_BLOCK_SIZE {
                let rec_len = u16::from_le_bytes(dir_block[off + 4..off + 6].try_into().unwrap()) as usize;
                let name_len = dir_block[off + 6] as usize;
                if rec_len == 0 {
                    break;
                }
                if &dir_block[off + 8..off + 8 + name_len] == b"corrupt_dst.bin" {
                    dir_block[off..off + 4].copy_from_slice(&300u32.to_le_bytes());
                    corrupted = true;
                    break;
                }
                off += rec_len;
            }
            if !corrupted {
                return false;
            }
            let _ = fs.write_raw_block(AFS2_ROOT_DIR_BLOCK as u64, &dir_block);
            if fs.metadata("corrupt_dst.bin").is_some() {
                return false;
            }
            if fs.copy_file_owned("empty_src2.bin", "corrupt_dst.bin", 0, 0).is_ok() {
                return false;
            }
            if fs.dirent_exists("corrupt_dst.bin") != Ok(true) {
                return false;
            }
        }
        // Remount: volume still mounts, L1 victim size unchanged (no journal
        // transaction was committed by the rejected truncate).
        {
            let mut dev = FaultRamDisk::new(&mut backing4);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total4_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            match fs.lookup("big2.bin") {
                Some(ino) if fs.get_file_size(ino) == Some(1040 * AFS2_BLOCK_SIZE) => {}
                _ => return false,
            }
        }
    }

    // 7. L3 read-failure regression: destination dirent exists but its inode
    // block cannot be read, so metadata() fails. Empty-source copy must
    // error (not false-succeed, not create/truncate) and mutate nothing.
    {
        let total5_blocks = 512usize;
        let total5_bytes = total5_blocks * AFS2_BLOCK_SIZE;
        let mut backing5 = match crate::mm::pmm::PageBuffer::new(total5_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing5);
        let journal5 = 504u32;
        backing5[24..28].copy_from_slice(&(total5_blocks as u32).to_le_bytes());
        backing5[28..32].copy_from_slice(&(journal5 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing5[60..64].copy_from_slice(&journal5.to_le_bytes());
        backing5[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing5[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing5[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        let bm5 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing5[bm5 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in journal5..(total5_blocks as u32) {
            backing5[bm5 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }

        let fail_lba: u64;
        {
            let mut dev = FaultRamDisk::new(&mut backing5);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total5_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            if fs.touch("src_empty.bin").is_err() {
                return false;
            }
            // Pad inodes so the destination lands in inode-table block >=3,
            // distinct from the source's block 2.
            let mut nb = [b'f', b'0', b'0'];
            for i in 0..30u8 {
                nb[1] = b'0' + i / 10;
                nb[2] = b'0' + i % 10;
                let name = match core::str::from_utf8(&nb) {
                    Ok(n) => n,
                    Err(_) => return false,
                };
                if fs.touch(name).is_err() {
                    return false;
                }
            }
            if fs.write_file_at_owned("dstvictim.bin", 0, b"hello world", 0, 0) != Ok(11) {
                return false;
            }
            let dino = match fs.lookup("dstvictim.bin") {
                Some(i) if i >= 32 => i,
                _ => return false,
            };
            fail_lba = ((2 + dino / 32) as u64) * 8;
        }
        {
            let mut dev = FaultRamDisk::new(&mut backing5);
            dev.fail_read_lba = Some(fail_lba);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total5_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            let sino = match fs.lookup("src_empty.bin") {
                Some(i) => i,
                None => return false,
            };
            if fs.get_file_size(sino) != Some(0) {
                return false; // source path healthy; failure is destination-side
            }
            if fs.metadata("dstvictim.bin").is_some() {
                return false;
            }
            if fs.dirent_exists("dstvictim.bin") != Ok(true) {
                return false;
            }
            if fs.copy_file_owned("src_empty.bin", "dstvictim.bin", 0, 0).is_ok() {
                return false;
            }
        }
        {
            let mut dev = FaultRamDisk::new(&mut backing5);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total5_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            match fs.lookup("dstvictim.bin") {
                Some(ino) if fs.get_file_size(ino) == Some(11) => {}
                _ => return false,
            }
        }
    }

    crate::drivers::serial::println("PHASE1C8 start");
    // 8. Phase 1b-A executed valid truncate boundaries: descending
    // transitions 2060 -> 1037 -> 1036 -> 13 -> 12 -> 1 -> 0 on one file,
    // with remount verification at the double-indirect boundary and at 0.
    {
        let total6_blocks = 4096usize;
        let total6_bytes = total6_blocks * AFS2_BLOCK_SIZE;
        let mut backing6 = match crate::mm::pmm::PageBuffer::new(total6_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing6);
        let journal6 = 4088u32;
        backing6[24..28].copy_from_slice(&(total6_blocks as u32).to_le_bytes());
        backing6[28..32].copy_from_slice(&(journal6 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing6[60..64].copy_from_slice(&journal6.to_le_bytes());
        backing6[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing6[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing6[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        let bm6 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing6[bm6 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in journal6..(total6_blocks as u32) {
            backing6[bm6 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }

        let mut samples = BoundsSamples { d0: 0, d11: 0, stable: 0, sdata0: 0, root: 0, leaf0: 0, leaf1: 0 };
        let mut data_ptrs = [0u32; 2061];
        let mut initial_bitmap = [0u8; AFS2_BLOCK_SIZE];
        {
            let mut dev = FaultRamDisk::new(&mut backing6);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total6_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            let mut chunk = [0u8; AFS2_BLOCK_SIZE];
            for i in 0..2061usize {
                chunk.fill((i % 251) as u8);
                if fs.write_file_at_owned("bounds.bin", i * AFS2_BLOCK_SIZE, &chunk, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                    return false;
                }
            }
            let ino = match fs.lookup("bounds.bin") {
                Some(i) => i,
                None => return false,
            };
            let blk_idx = 2u64 + (ino / 32) as u64;
            let ino_off = ((ino % 32) * 128) as usize;
            let mut iblock = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(blk_idx, &mut iblock).is_err() {
                return false;
            }
            let rd = |b: &[u8; AFS2_BLOCK_SIZE], off: usize| u32::from_le_bytes(b[off..off + 4].try_into().unwrap());
            samples.d0 = rd(&iblock, ino_off + 0x2C);
            samples.d11 = rd(&iblock, ino_off + 0x2C + 11 * 4);
            samples.stable = rd(&iblock, ino_off + 0x5C);
            samples.root = rd(&iblock, ino_off + 0x60);
            let mut table = [0u8; AFS2_BLOCK_SIZE];
            if samples.stable == 0 || fs.read_fs_block(samples.stable as u64, &mut table).is_err() {
                return false;
            }
            samples.sdata0 = rd(&table, 0);
            let mut roots = [0u8; AFS2_BLOCK_SIZE];
            if samples.root == 0 || fs.read_fs_block(samples.root as u64, &mut roots).is_err() {
                return false;
            }
            samples.leaf0 = rd(&roots, 0);
            samples.leaf1 = rd(&roots, 4);
            if samples.d0 == 0 || samples.d11 == 0 || samples.sdata0 == 0 || samples.leaf0 == 0 || samples.leaf1 == 0 {
                return false;
            }
            // A1 capture: full logical->block map + pre-truncate bitmap, with
            // capture-time duplicate sanity over data and table blocks.
            for i in 0..12 {
                data_ptrs[i] = rd(&iblock, ino_off + 0x2C + i * 4);
            }
            for idx in 0..1024 {
                data_ptrs[12 + idx] = rd(&table, idx * 4);
            }
            let mut leaf_table = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(samples.leaf0 as u64, &mut leaf_table).is_err() {
                return false;
            }
            for idx in 0..1024 {
                data_ptrs[1036 + idx] = rd(&leaf_table, idx * 4);
            }
            if fs.read_fs_block(samples.leaf1 as u64, &mut leaf_table).is_err() {
                return false;
            }
            data_ptrs[2060] = rd(&leaf_table, 0);
            if data_ptrs.iter().any(|&b| b == 0) {
                return false;
            }
            let mut seen = [0u8; AFS2_BLOCK_SIZE];
            for &b in data_ptrs.iter().chain([samples.stable, samples.root, samples.leaf0, samples.leaf1].iter()) {
                if AegisFsV4::mark_block(&mut seen, b as u64) {
                    return false;
                }
            }
            if fs.read_fs_block(1, &mut initial_bitmap).is_err() {
                return false;
            }
        }
        {
            let mut dev = FaultRamDisk::new(&mut backing6);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total6_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            let ino = match fs.lookup("bounds.bin") {
                Some(i) => i,
                None => return false,
            };
            if fs.truncate_file("bounds.bin", 2060 * AFS2_BLOCK_SIZE).is_err()
                || !verify_bounds(&mut fs, ino, 2060, &samples, &initial_bitmap, &data_ptrs)
            {
                return false;
            }
            if fs.truncate_file("bounds.bin", 1037 * AFS2_BLOCK_SIZE).is_err()
                || !verify_bounds(&mut fs, ino, 1037, &samples, &initial_bitmap, &data_ptrs)
            {
                return false;
            }
        }
        {
            let mut dev = FaultRamDisk::new(&mut backing6);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total6_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            let ino = match fs.lookup("bounds.bin") {
                Some(i) => i,
                None => return false,
            };
            if !verify_bounds(&mut fs, ino, 1037, &samples, &initial_bitmap, &data_ptrs) {
                return false;
            }
            for keep in [1036usize, 13, 12, 1, 0] {
                if fs.truncate_file("bounds.bin", keep * AFS2_BLOCK_SIZE).is_err()
                    || !verify_bounds(&mut fs, ino, keep, &samples, &initial_bitmap, &data_ptrs)
                {
                    return false;
                }
            }
            if fs.truncate_file("bounds.bin", 0).is_err() || !verify_bounds(&mut fs, ino, 0, &samples, &initial_bitmap, &data_ptrs) {
                return false;
            }
        }
        {
            let mut dev = FaultRamDisk::new(&mut backing6);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total6_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            let ino = match fs.lookup("bounds.bin") {
                Some(i) => i,
                None => return false,
            };
            if !verify_bounds(&mut fs, ino, 0, &samples, &initial_bitmap, &data_ptrs) {
                return false;
            }
        }
    }

    // 9. Phase 1b-A registered-device F4 flush-syscall regression through
    // the real registry and SYS_PURPLE_STORAGE_FLUSH dispatch.
    {
        // AUD-1: the unit-struct device carries no state; all behavior is
        // driven by the FTD_* atomics above. The leak below is the only
        // reference ever created to the device object (consumed by
        // register); the test itself never references the device again.
        FTD_DURABLE.store(true, core::sync::atomic::Ordering::SeqCst);
        FTD_FAIL_FLUSH.store(false, core::sync::atomic::Ordering::SeqCst);
        FTD_FLUSH_CALLS.store(0, core::sync::atomic::Ordering::SeqCst);
        let dev: &'static mut FlushTestDevice =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(FlushTestDevice));
        crate::drivers::block_dev::register(dev);
        let mut found: Option<usize> = None;
        crate::drivers::block_dev::for_each_dev(|idx, _canon, d| {
            if d.name() == "flush_test0" {
                found = Some(idx);
            }
        });
        let idx = match found {
            Some(i) => i,
            None => return false,
        };
        crate::drivers::serial::println("PHASE1BA9 registered");
        let dispatch = |dev_idx: u64| {
            crate::kernel::purple_abi::dispatch_native_syscall(
                crate::kernel::purple_abi::SYS_PURPLE_STORAGE_FLUSH,
                dev_idx,
                0,
                0,
                0,
                0,
                0,
            )
        };
        use core::sync::atomic::Ordering::SeqCst;
        if dispatch(9999) != -crate::kernel::posix::ENODEV {
            return false;
        }
        crate::drivers::serial::println("PHASE1BA9 unknown-ok");
        FTD_DURABLE.store(true, SeqCst);
        FTD_FAIL_FLUSH.store(false, SeqCst);
        FTD_FLUSH_CALLS.store(0, SeqCst);
        if dispatch(idx as u64) != 0 || FTD_FLUSH_CALLS.load(SeqCst) != 1 {
            return false;
        }
        crate::drivers::serial::println("PHASE1BA9 durable-ok");
        FTD_FAIL_FLUSH.store(true, SeqCst);
        FTD_FLUSH_CALLS.store(0, SeqCst);
        if dispatch(idx as u64) != -crate::kernel::posix::EIO || FTD_FLUSH_CALLS.load(SeqCst) != 1 {
            return false;
        }
        crate::drivers::serial::println("PHASE1BA9 fail-ok");
        FTD_FAIL_FLUSH.store(false, SeqCst);
        FTD_DURABLE.store(false, SeqCst);
        FTD_FLUSH_CALLS.store(0, SeqCst);
        if dispatch(idx as u64) != -crate::kernel::posix::EOPNOTSUPP || FTD_FLUSH_CALLS.load(SeqCst) != 0 {
            return false;
        }
        crate::drivers::serial::println("PHASE1BA9 nondurable-ok");
        FTD_DURABLE.store(true, SeqCst);
        FTD_FAIL_FLUSH.store(false, SeqCst);
        FTD_FLUSH_CALLS.store(0, SeqCst);
        if !crate::drivers::block_dev::unregister_by_name("flush_test0") {
            return false;
        }
        if dispatch(idx as u64) != -crate::kernel::posix::ENODEV {
            return false;
        }
        crate::drivers::serial::println("PHASE1BA9 unregistered-ok");
    }

    // 10. Phase 1b-B transactional write_file_at_owned: per-block COW
    // commits. Overwrite/extension/sparse success, failure atomicity at
    // commit staging, committed-prefix semantics, RMW read failure, and
    // allocation exhaustion. (Simulated durability only - RAM disk.)
    {
        let total7_blocks = 512usize;
        let total7_bytes = total7_blocks * AFS2_BLOCK_SIZE;
        let mut backing7 = match crate::mm::pmm::PageBuffer::new(total7_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing7);
        let journal7 = 504u32;
        backing7[24..28].copy_from_slice(&(total7_blocks as u32).to_le_bytes());
        backing7[28..32].copy_from_slice(&(journal7 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing7[60..64].copy_from_slice(&journal7.to_le_bytes());
        backing7[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing7[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing7[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        let bm7 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing7[bm7 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in journal7..(total7_blocks as u32) {
            backing7[bm7 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }

        // Heap-backed patterns keep this giant test function's frame small.
        let mut chunk11_page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
            Some(p) => p,
            None => return false,
        };
        let chunk11: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *chunk11_page).try_into().unwrap();
        chunk11.fill(0x11);
        let mut chunk22_page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
            Some(p) => p,
            None => return false,
        };
        let chunk22: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *chunk22_page).try_into().unwrap();
        chunk22.fill(0x22);
        // Success: overwrite, partial overwrite, sparse extension, zero-len.
        {
            let mut dev = FaultRamDisk::new(&mut backing7);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total7_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            for i in 0..14usize {
                if fs.write_file_at_owned("w.bin", i * AFS2_BLOCK_SIZE, &chunk11[..], 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                    return false;
                }
            }
            crate::drivers::serial::println("PHASE1BA10 w-created");
            // AUD-2/3: capture bitmap + old block5 pointer before overwrite.
            let mut bitmap_before = [0u8; AFS2_BLOCK_SIZE];
            let ino_pre = match fs.lookup("w.bin") {
                Some(i) => i,
                None => return false,
            };
            let old5 = {
                let blk_idx = 2u64 + (ino_pre / 32) as u64;
                let ino_off = ((ino_pre % 32) * 128) as usize;
                let mut ib = [0u8; AFS2_BLOCK_SIZE];
                if fs.read_fs_block(1, &mut bitmap_before).is_err()
                    || fs.read_fs_block(blk_idx, &mut ib).is_err()
                {
                    return false;
                }
                u32::from_le_bytes(ib[ino_off + 0x2C + 5 * 4..ino_off + 0x2C + 6 * 4].try_into().unwrap())
            };
            if fs.write_file_at_owned("w.bin", 5 * AFS2_BLOCK_SIZE, &chunk22[..], 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
            let ino = match fs.lookup("w.bin") {
                Some(i) => i,
                None => return false,
            };
            let mut blk = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_file_at(ino, 5 * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
                || blk[..] != chunk22[..]
                || fs.read_file_at(ino, 4 * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
                || blk[..] != chunk11[..]
            {
                return false;
            }
            crate::drivers::serial::println("PHASE1BA10 overwrite-ok");
            let patch = [0x33u8; 100];
            if fs.write_file_at_owned("w.bin", 5 * AFS2_BLOCK_SIZE + 10, &patch, 0, 0) != Ok(100) {
                return false;
            }
            {
                // Full-block compare: 0x22 everywhere except patch range.
                let mut exp_page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                    Some(p) => p,
                    None => return false,
                };
                let exp: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *exp_page).try_into().unwrap();
                exp.fill(0x22);
                for b in &mut exp[10..110] {
                    *b = 0x33;
                }
                if fs.read_file_at(ino, 5 * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
                    || blk[..] != exp[..]
                {
                    return false;
                }
                // AUD-2: complete bitmap equality after both COW overwrites:
                // before, minus old block5, plus final block5, nothing else.
                let final5 = {
                    let blk_idx = 2u64 + (ino / 32) as u64;
                    let ino_off = ((ino % 32) * 128) as usize;
                    let mut ib = [0u8; AFS2_BLOCK_SIZE];
                    if fs.read_fs_block(blk_idx, &mut ib).is_err() {
                        return false;
                    }
                    u32::from_le_bytes(ib[ino_off + 0x2C + 5 * 4..ino_off + 0x2C + 6 * 4].try_into().unwrap())
                };
                let mut bitmap_after = [0u8; AFS2_BLOCK_SIZE];
                if final5 == 0 || fs.read_fs_block(1, &mut bitmap_after).is_err() {
                    return false;
                }
                let mut expected_bitmap = bitmap_before;
                expected_bitmap[(old5 / 8) as usize] &= !(1u8 << ((old5 % 8) as u8));
                expected_bitmap[(final5 / 8) as usize] |= 1u8 << ((final5 % 8) as u8);
                if bitmap_after != expected_bitmap {
                    return false;
                }
            }
            crate::drivers::serial::println("PHASE1BA10 patch-bitmap-ok");
            if fs.write_file_at_owned("w.bin", 20 * AFS2_BLOCK_SIZE, &[0x44], 0, 0) != Ok(1)
                || fs.get_file_size(ino) != Some(20 * AFS2_BLOCK_SIZE + 1)
            {
                return false;
            }
            if fs.read_file_at(ino, 15 * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
                || blk.iter().any(|&b| b != 0)
            {
                return false;
            }
            {
                // Sparse tail block: exactly one 0x44 byte, rest zero-fill.
                // read_file_at returns only 1 byte at EOF, so compare the
                // raw device block (via its single-indirect pointer) instead.
                let mut exp_page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                    Some(p) => p,
                    None => return false,
                };
                let exp: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *exp_page).try_into().unwrap();
                exp.fill(0);
                exp[0] = 0x44;
                let blk_idx = 2u64 + (ino / 32) as u64;
                let ino_off = ((ino % 32) * 128) as usize;
                let mut ib = [0u8; AFS2_BLOCK_SIZE];
                if fs.read_fs_block(blk_idx, &mut ib).is_err() {
                    return false;
                }
                let stable = u32::from_le_bytes(ib[ino_off + 0x5C..ino_off + 0x60].try_into().unwrap()) as u64;
                let mut tbl = [0u8; AFS2_BLOCK_SIZE];
                if stable == 0 || fs.read_fs_block(stable, &mut tbl).is_err() {
                    return false;
                }
                let blk20 = u32::from_le_bytes(tbl[8 * 4..9 * 4].try_into().unwrap()) as u64;
                if blk20 == 0 || fs.read_fs_block(blk20, &mut blk).is_err() || blk[..] != exp[..] {
                    return false;
                }
                if fs.read_file_at(ino, 20 * AFS2_BLOCK_SIZE, &mut blk[..1]) != 1 || blk[0] != 0x44 {
                    return false;
                }
            }
            crate::drivers::serial::println("PHASE1BA10 sparse-ok");
            if fs.write_file_at_owned("w.bin", 0, &[], 0, 0) != Ok(0)
                || fs.get_file_size(ino) != Some(20 * AFS2_BLOCK_SIZE + 1)
            {
                return false;
            }
            for i in 0..14usize {
                if fs.write_file_at_owned("victim.bin", i * AFS2_BLOCK_SIZE, &chunk11[..], 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                    return false;
                }
            }
            for i in 0..14usize {
                if fs.write_file_at_owned("ext.bin", i * AFS2_BLOCK_SIZE, &chunk11[..], 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                    return false;
                }
            }
            if !fs.check_integrity().ok {
                return false;
            }
            drop(fs);
            // Measured op counts for one clean 4-block single-call extension
            // (new impl: 4 per-block txs; the pre-1b-B code used 1 tx total).
            let w0 = dev.write_ops;
            let f0 = dev.flush_ops;
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total7_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            let mut big = match crate::mm::pmm::PageBuffer::new(4 * AFS2_BLOCK_SIZE) {
                Some(p) => p,
                None => return false,
            };
            big.fill(0x77);
            if fs.write_file_at_owned("perf.bin", 0, &big[..], 0, 0) != Ok(big.len()) {
                return false;
            }
            drop(fs);
            crate::drivers::serial::print("PHASE1BB_PERF_4BLK writes=");
            crate::drivers::serial::print_u64((dev.write_ops - w0) as u64);
            crate::drivers::serial::print(" flushes=");
            crate::drivers::serial::print_u64((dev.flush_ops - f0) as u64);
            crate::drivers::serial::println("");
        }
        crate::drivers::serial::println("PHASE1BB_STAGE victim-fail");
        // Failure atomicity: fail during commit staging of a 1-block
        // overwrite (writes: 1=data, 2=ACTIVE, 3=bitmap, 4=inode <- fail).
        {
            let mut dev = FaultRamDisk::new(&mut backing7);
            dev.fail_on_write = Some(4);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total7_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            let mut bitmap_before = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(1, &mut bitmap_before).is_err() {
                return false;
            }
            if fs.write_file_at_owned("victim.bin", 5 * AFS2_BLOCK_SIZE, &chunk22[..], 0, 0).is_ok() {
                return false;
            }
            let mut bitmap_after = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(1, &mut bitmap_after).is_err() || bitmap_after != bitmap_before {
                return false;
            }
        }
        {
            let mut dev = FaultRamDisk::new(&mut backing7);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total7_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            let ino = match fs.lookup("victim.bin") {
                Some(i) => i,
                None => return false,
            };
            let mut blk = [0u8; AFS2_BLOCK_SIZE];
            if fs.get_file_size(ino) != Some(14 * AFS2_BLOCK_SIZE)
                || fs.read_file_at(ino, 5 * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
                || blk[..] != chunk11[..]
            {
                return false;
            }
            if fs.write_file_at_owned("victim.bin", 5 * AFS2_BLOCK_SIZE, &chunk22[..], 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
            if fs.read_file_at(ino, 5 * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
                || blk[..] != chunk22[..]
            {
                return false;
            }
            if !fs.check_integrity().ok {
                return false;
            }
        }
        let mut bitmap_before_ext = [0u8; AFS2_BLOCK_SIZE];
        crate::drivers::serial::println("PHASE1BB_STAGE ext-fail");
        // Multi-block extension failure: first block commits, second fails
        // during its commit staging; remount shows the committed prefix.
        {
            // Fresh dev: mount performs no writes, so write numbering for
            // the extension starts at 1. Block 14 is single-indirect
            // (4-entry tx): data=1, ACTIVE=2, payloads 3-6, COMMITTED=7,
            // targets 8-11, IDLE=12. Block 15: data=13, ACTIVE=14 -> fail
            // #14 aborts its tx before any payload is staged.
            let mut dev = FaultRamDisk::new(&mut backing7);
            dev.fail_on_write = Some(14);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total7_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            let mut big = match crate::mm::pmm::PageBuffer::new(4 * AFS2_BLOCK_SIZE) {
                Some(p) => p,
                None => return false,
            };
            big.fill(0x77);
            if fs.read_fs_block(1, &mut bitmap_before_ext).is_err() {
                return false;
            }
            if fs.write_file_at_owned("ext.bin", 14 * AFS2_BLOCK_SIZE, &big[..], 0, 0).is_ok() {
                return false;
            }
        }
        {
            let mut dev = FaultRamDisk::new(&mut backing7);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total7_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            let ino = match fs.lookup("ext.bin") {
                Some(i) => i,
                None => return false,
            };
            let mut blk = [0u8; AFS2_BLOCK_SIZE];
            if fs.get_file_size(ino) != Some(15 * AFS2_BLOCK_SIZE)
                || fs.read_file_at(ino, 14 * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
                || blk.iter().any(|&b| b != 0x77)
                || fs.read_file_at(ino, 15 * AFS2_BLOCK_SIZE, &mut blk) != 0
                || fs.read_file_at(ino, 13 * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
                || blk[..] != chunk11[..]
            {
                return false;
            }
            {
                // AUD-2: bitmap = before + exactly block14's new data block.
                let blk_idx = 2u64 + (ino / 32) as u64;
                let ino_off = ((ino % 32) * 128) as usize;
                let mut ib = [0u8; AFS2_BLOCK_SIZE];
                let mut tbl = [0u8; AFS2_BLOCK_SIZE];
                if fs.read_fs_block(blk_idx, &mut ib).is_err() {
                    return false;
                }
                let stable = u32::from_le_bytes(ib[ino_off + 0x5C..ino_off + 0x60].try_into().unwrap()) as u64;
                if stable == 0 || fs.read_fs_block(stable, &mut tbl).is_err() {
                    return false;
                }
                let new14 = u32::from_le_bytes(tbl[2 * 4..3 * 4].try_into().unwrap());
                let mut bitmap_after = [0u8; AFS2_BLOCK_SIZE];
                if new14 == 0 || fs.read_fs_block(1, &mut bitmap_after).is_err() {
                    return false;
                }
                let mut expected_bitmap = bitmap_before_ext;
                expected_bitmap[(new14 / 8) as usize] |= 1u8 << ((new14 % 8) as u8);
                if bitmap_after != expected_bitmap {
                    return false;
                }
            }
            if !fs.check_integrity().ok {
                return false;
            }
        }
        crate::drivers::serial::println("PHASE1BB_STAGE rmw-fail");
        // RMW read failure: partial overwrite whose old-block read fails
        // must error and leave the old content intact.
        {
            let mut dev = FaultRamDisk::new(&mut backing7);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total7_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            let ino = match fs.lookup("victim.bin") {
                Some(i) => i,
                None => return false,
            };
            let blk_idx = 2u64 + (ino / 32) as u64;
            let ino_off = ((ino % 32) * 128) as usize;
            let mut iblock = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(blk_idx, &mut iblock).is_err() {
                return false;
            }
            let b5 = u32::from_le_bytes(iblock[ino_off + 0x2C + 5 * 4..ino_off + 0x2C + 6 * 4].try_into().unwrap());
            drop(fs);
            dev.fail_read_lba = Some(b5 as u64 * 8);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total7_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            let patch = [0x99u8; 100];
            if fs.write_file_at_owned("victim.bin", 5 * AFS2_BLOCK_SIZE + 10, &patch, 0, 0).is_ok() {
                return false;
            }
        }
        {
            let mut dev = FaultRamDisk::new(&mut backing7);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total7_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            let ino = match fs.lookup("victim.bin") {
                Some(i) => i,
                None => return false,
            };
            let mut blk = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_file_at(ino, 5 * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
                || blk[..] != chunk22[..]
            {
                return false;
            }
        }
        crate::drivers::serial::println("PHASE1BB_STAGE exhaustion");
        // Exhaustion: fill until allocation fails; committed size/content
        // stay coherent, and a further append fails without changing size.
        {
            let mut dev = FaultRamDisk::new(&mut backing7);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total7_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            let mut chunk99_page = match crate::mm::pmm::PageBuffer::new(AFS2_BLOCK_SIZE) {
                Some(p) => p,
                None => return false,
            };
            let chunk99: &mut [u8; AFS2_BLOCK_SIZE] = (&mut *chunk99_page).try_into().unwrap();
            chunk99.fill(0x99);
            let mut filled = 0usize;
            loop {
                match fs.write_file_at_owned("fill.bin", filled * AFS2_BLOCK_SIZE, &chunk99[..], 0, 0) {
                    Ok(_) => filled += 1,
                    Err(_) => break,
                }
                if filled % 25 == 0 {
                    crate::drivers::serial::print("PHASE1BB_FILL ");
                    crate::drivers::serial::print_u64(filled as u64);
                    crate::drivers::serial::println("");
                }
                if filled > 600 {
                    return false;
                }
            }
            if filled < 300 {
                return false;
            }
            let mut bitmap_full = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(1, &mut bitmap_full).is_err() {
                return false;
            }
            if fs.write_file_at_owned("fill.bin", filled * AFS2_BLOCK_SIZE, &chunk99[..], 0, 0).is_ok() {
                return false;
            }
            let mut bitmap_after_fail = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(1, &mut bitmap_after_fail).is_err() || bitmap_after_fail != bitmap_full {
                return false;
            }
            let ino = match fs.lookup("fill.bin") {
                Some(i) => i,
                None => return false,
            };
            if fs.get_file_size(ino) != Some(filled * AFS2_BLOCK_SIZE) {
                return false;
            }
            let mut blk = [0u8; AFS2_BLOCK_SIZE];
            if filled > 0
                && (fs.read_file_at(ino, (filled - 1) * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
                    || blk.iter().any(|&b| b != 0x99))
            {
                return false;
            }
            if !fs.check_integrity().ok {
                return false;
            }
        }
    }

    // 11. Integrity checker: healthy volume passes; each corruption class
    // is detected and the volume passes again after restoring the original
    // bytes; the live mounted root filesystem also passes.
    {
        let total8_blocks = 512usize;
        let total8_bytes = total8_blocks * AFS2_BLOCK_SIZE;
        let mut backing8 = match crate::mm::pmm::PageBuffer::new(total8_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing8);
        let journal8 = 504u32;
        backing8[24..28].copy_from_slice(&(total8_blocks as u32).to_le_bytes());
        backing8[28..32].copy_from_slice(&(journal8 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing8[60..64].copy_from_slice(&journal8.to_le_bytes());
        backing8[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing8[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing8[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        let bm8 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing8[bm8 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in journal8..(total8_blocks as u32) {
            backing8[bm8 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }

        let chunk = [0x66u8; AFS2_BLOCK_SIZE];
        let mut dev = FaultRamDisk::new(&mut backing8);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, (total8_bytes / AFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        if fs.write_file_at_owned("chk.bin", 0, &chunk, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("chk.bin", AFS2_BLOCK_SIZE, &chunk, 0, 0) != Ok(AFS2_BLOCK_SIZE)
        {
            return false;
        }
        let ino = match fs.lookup("chk.bin") {
            Some(i) => i,
            None => return false,
        };
        let blk_idx = 2u64 + (ino / 32) as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut orig_bitmap = [0u8; AFS2_BLOCK_SIZE];
        let mut orig_inode = [0u8; AFS2_BLOCK_SIZE];
        let mut orig_dir = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_fs_block(1, &mut orig_bitmap).is_err()
            || fs.read_fs_block(blk_idx, &mut orig_inode).is_err()
            || fs.read_fs_block(AFS2_ROOT_DIR_BLOCK as u64, &mut orig_dir).is_err()
        {
            return false;
        }
        let healthy = |fs: &mut AegisFsV4| {
            let rep = fs.check_integrity();
            rep.ok && rep.errors == 0 && rep.orphan_blocks == 0 && rep.checked_inodes >= 2
        };
        if !healthy(&mut fs) {
            return false;
        }
        // (a) Orphan: set a free data block's bitmap bit.
        {
            let mut bmp = orig_bitmap;
            let mut free_blk = 0u32;
            for b in AFS2_FIRST_DATA_BLOCK..journal8 {
                if bmp[(b / 8) as usize] & (1u8 << ((b % 8) as u8)) == 0 {
                    free_blk = b;
                    break;
                }
            }
            if free_blk == 0 {
                return false;
            }
            bmp[(free_blk / 8) as usize] |= 1u8 << ((free_blk % 8) as u8);
            let _ = fs.write_raw_block(1, &bmp);
            let rep = fs.check_integrity();
            if rep.ok || rep.orphan_blocks == 0 {
                return false;
            }
            let _ = fs.write_raw_block(1, &orig_bitmap);
            if !healthy(&mut fs) {
                return false;
            }
        }
        // (b) Dangling: clear the bitmap bit of direct[0]'s block.
        {
            let d0 = u32::from_le_bytes(orig_inode[ino_off + 0x2C..ino_off + 0x30].try_into().unwrap());
            let mut bmp = orig_bitmap;
            bmp[(d0 / 8) as usize] &= !(1u8 << ((d0 % 8) as u8));
            let _ = fs.write_raw_block(1, &bmp);
            if fs.check_integrity().ok {
                return false;
            }
            let _ = fs.write_raw_block(1, &orig_bitmap);
            if !healthy(&mut fs) {
                return false;
            }
        }
        // (c) Duplicate pointer: direct[1] := direct[0].
        {
            let mut ib = orig_inode;
            ib[ino_off + 0x30..ino_off + 0x34].copy_from_slice(&orig_inode[ino_off + 0x2C..ino_off + 0x30]);
            let _ = fs.write_raw_block(blk_idx, &ib);
            if fs.check_integrity().ok {
                return false;
            }
            let _ = fs.write_raw_block(blk_idx, &orig_inode);
            if !healthy(&mut fs) {
                return false;
            }
        }
        // (d) CRC corruption: flip a uid byte without restamping.
        {
            let mut ib = orig_inode;
            ib[ino_off + 2] ^= 0xFF;
            let _ = fs.write_raw_block(blk_idx, &ib);
            if fs.check_integrity().ok {
                return false;
            }
            let _ = fs.write_raw_block(blk_idx, &orig_inode);
            if !healthy(&mut fs) {
                return false;
            }
        }
        // (e) Invalid dirent inode reference (300).
        {
            let mut db = orig_dir;
            let mut off = 0usize;
            let mut corrupted = false;
            while off + 32 <= AFS2_BLOCK_SIZE {
                let rec_len = u16::from_le_bytes(db[off + 4..off + 6].try_into().unwrap()) as usize;
                let name_len = db[off + 6] as usize;
                if rec_len == 0 {
                    break;
                }
                if &db[off + 8..off + 8 + name_len] == b"chk.bin" {
                    db[off..off + 4].copy_from_slice(&300u32.to_le_bytes());
                    corrupted = true;
                    break;
                }
                off += rec_len;
            }
            if !corrupted {
                return false;
            }
            let _ = fs.write_raw_block(AFS2_ROOT_DIR_BLOCK as u64, &db);
            if fs.check_integrity().ok {
                return false;
            }
            let _ = fs.write_raw_block(AFS2_ROOT_DIR_BLOCK as u64, &orig_dir);
            if !healthy(&mut fs) {
                return false;
            }
        }
        drop(fs);
        crate::drivers::serial::println("PHASE1C11 checker-ok");
        // Live mounted root filesystem passes the checker.
        match crate::kernel::storage::with_fs(|fs| fs.check_integrity()) {
            Some(rep) if rep.ok => {}
            _ => return false,
        }
    }

    crate::drivers::serial::println("PHASE1C11 live-ok");
    // 12. Journal/mount corruption rejection + recovery idempotence:
    // duplicate COMMITTED targets, oversized entry count, payload CRC
    // corruption, superblock version/CRC corruption all refuse mount;
    // a commit interrupted at IDLE-write replays idempotently.
    {
        let total9_blocks = 512usize;
        let total9_bytes = total9_blocks * AFS2_BLOCK_SIZE;
        let mut backing9 = match crate::mm::pmm::PageBuffer::new(total9_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing9);
        let journal9 = 504u32;
        backing9[24..28].copy_from_slice(&(total9_blocks as u32).to_le_bytes());
        backing9[28..32].copy_from_slice(&(journal9 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing9[60..64].copy_from_slice(&journal9.to_le_bytes());
        backing9[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing9[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing9[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        let bm9 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing9[bm9 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in journal9..(total9_blocks as u32) {
            backing9[bm9 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }
        let zeros = [0u8; AFS2_BLOCK_SIZE];
        let chunk = [0x77u8; AFS2_BLOCK_SIZE];
        let expect_mount_err = |backing: &mut [u8]| -> bool {
            let mut dev = FaultRamDisk::new(backing);
            AegisFsV4::mount(&mut dev, 0, (total9_bytes / AFS2_SECTOR_SIZE) as u64).is_err()
        };
        let mut orig_hdr = [0u8; AFS2_BLOCK_SIZE];
        let mut orig_sb = [0u8; AFS2_BLOCK_SIZE];
        {
            let mut dev = FaultRamDisk::new(&mut backing9);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total9_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            if fs.write_file_at_owned("idem.bin", 0, &chunk, 0, 0) != Ok(AFS2_BLOCK_SIZE)
                || fs.read_fs_block(journal9 as u64, &mut orig_hdr).is_err()
                || fs.read_fs_block(0, &mut orig_sb).is_err()
            {
                return false;
            }
        }
        // (a) Duplicate COMMITTED targets.
        {
            let mut dev = FaultRamDisk::new(&mut backing9);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total9_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            let _ = fs.write_raw_block(journal9 as u64 + 1, &zeros);
            let _ = fs.write_raw_block(journal9 as u64 + 2, &zeros);
            drop(fs);
            let mut payload = match crate::mm::pmm::PageBuffer::new(2 * AFS2_BLOCK_SIZE) {
                Some(p) => p,
                None => return false,
            };
            payload.fill(0);
            let pcrc = crc32(&payload);
            let hdr = AegisFsV4::encode_journal_header(99, AFS2_JRNL_COMMITTED, &[20, 20], pcrc);
            backing9[(journal9 as usize) * AFS2_BLOCK_SIZE..(journal9 as usize + 1) * AFS2_BLOCK_SIZE]
                .copy_from_slice(&hdr);
            if !expect_mount_err(&mut backing9) {
                return false;
            }
            backing9[(journal9 as usize) * AFS2_BLOCK_SIZE..(journal9 as usize + 1) * AFS2_BLOCK_SIZE]
                .copy_from_slice(&orig_hdr);
        }
        crate::drivers::serial::println("PHASE1C12 dup-ok");
        // (b) Oversized COMMITTED entry count (8 > 7-slot journal).
        {
            let hdr = AegisFsV4::encode_journal_header(100, AFS2_JRNL_COMMITTED, &[20, 21, 22, 23, 24, 25, 26, 27], 0);
            backing9[(journal9 as usize) * AFS2_BLOCK_SIZE..(journal9 as usize + 1) * AFS2_BLOCK_SIZE]
                .copy_from_slice(&hdr);
            if !expect_mount_err(&mut backing9) {
                return false;
            }
            backing9[(journal9 as usize) * AFS2_BLOCK_SIZE..(journal9 as usize + 1) * AFS2_BLOCK_SIZE]
                .copy_from_slice(&orig_hdr);
        }
        crate::drivers::serial::println("PHASE1C12 count-ok");
        // (c) Payload CRC corruption (valid header CRC, wrong payload CRC).
        {
            let hdr = AegisFsV4::encode_journal_header(101, AFS2_JRNL_COMMITTED, &[20], 0xDEAD_BEEF);
            backing9[(journal9 as usize) * AFS2_BLOCK_SIZE..(journal9 as usize + 1) * AFS2_BLOCK_SIZE]
                .copy_from_slice(&hdr);
            if !expect_mount_err(&mut backing9) {
                return false;
            }
            backing9[(journal9 as usize) * AFS2_BLOCK_SIZE..(journal9 as usize + 1) * AFS2_BLOCK_SIZE]
                .copy_from_slice(&orig_hdr);
        }
        crate::drivers::serial::println("PHASE1C12 payload-ok");
        // (d) Superblock version 99 with recomputed CRC; then SB CRC corruption.
        {
            backing9[16..20].copy_from_slice(&99u32.to_le_bytes());
            let c = crc32(&backing9[..AFS2_SUPERBLOCK_CRC_OFFSET]);
            backing9[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
                .copy_from_slice(&c.to_le_bytes());
            if !expect_mount_err(&mut backing9) {
                return false;
            }
            backing9[..AFS2_BLOCK_SIZE].copy_from_slice(&orig_sb);
            backing9[0x40] ^= 0xFF;
            if !expect_mount_err(&mut backing9) {
                return false;
            }
            backing9[..AFS2_BLOCK_SIZE].copy_from_slice(&orig_sb);
        }
        crate::drivers::serial::println("PHASE1C12 sb-ok");
        // (e) Recovery idempotence: fail the IDLE cleanup write of a
        // 1-block overwrite (data=1, ACTIVE=2, payloads 3-5, COMMITTED=6,
        // targets 7-9, IDLE=10 <- fail). The write returns Err but the
        // transaction committed; remount replays it, and a second remount
        // observes the same state.
        {
            let mut dev = FaultRamDisk::new(&mut backing9);
            dev.fail_on_write = Some(10);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total9_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            let chunk2 = [0x55u8; AFS2_BLOCK_SIZE];
            if fs.write_file_at_owned("idem.bin", 0, &chunk2, 0, 0).is_ok() {
                return false;
            }
            crate::drivers::serial::println("PHASE1C12 idem-write-err-ok");
        }
        for _ in 0..2 {
            let mut dev = FaultRamDisk::new(&mut backing9);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total9_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            let ino = match fs.lookup("idem.bin") {
                Some(i) => i,
                None => return false,
            };
            let mut blk = [0u8; AFS2_BLOCK_SIZE];
            if fs.get_file_size(ino) != Some(AFS2_BLOCK_SIZE)
                || fs.read_file_at(ino, 0, &mut blk) != AFS2_BLOCK_SIZE
                || blk.iter().any(|&b| b != 0x55)
            {
                return false;
            }
            crate::drivers::serial::println("PHASE1C12 idem-remount-ok");
        }
    }

    crate::drivers::serial::println("PHASE1C12 journal-ok");
    // 13. Final-hardening regressions: retained duplicate data-block
    // rejection in truncate (with bitmap unchanged), small-journal clean
    // failure, and recovery interrupted during replay then completed.
    {
        let total10_blocks = 512usize;
        let total10_bytes = total10_blocks * AFS2_BLOCK_SIZE;
        let mut backing10 = match crate::mm::pmm::PageBuffer::new(total10_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing10);
        let journal10 = 504u32;
        backing10[24..28].copy_from_slice(&(total10_blocks as u32).to_le_bytes());
        backing10[28..32].copy_from_slice(&(journal10 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing10[60..64].copy_from_slice(&journal10.to_le_bytes());
        backing10[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing10[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing10[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        let bm10 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing10[bm10 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in journal10..(total10_blocks as u32) {
            backing10[bm10 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }
        let chunk = [0x66u8; AFS2_BLOCK_SIZE];
        {
            let mut dev = FaultRamDisk::new(&mut backing10);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total10_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            for i in 0..14usize {
                if fs.write_file_at_owned("rdup.bin", i * AFS2_BLOCK_SIZE, &chunk, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                    return false;
                }
            }
            let ino = match fs.lookup("rdup.bin") {
                Some(i) => i,
                None => return false,
            };
            let blk_idx = 2u64 + (ino / 32) as u64;
            let ino_off = ((ino % 32) * 128) as usize;
            let mut orig_inode = [0u8; AFS2_BLOCK_SIZE];
            let mut bitmap_before = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(blk_idx, &mut orig_inode).is_err()
                || fs.read_fs_block(1, &mut bitmap_before).is_err()
            {
                return false;
            }
            let mut ib = orig_inode;
            ib[ino_off + 0x30..ino_off + 0x34].copy_from_slice(&orig_inode[ino_off + 0x2C..ino_off + 0x30]);
            let _ = fs.write_raw_block(blk_idx, &ib);
            if fs.truncate_file("rdup.bin", 12 * AFS2_BLOCK_SIZE).is_ok() {
                return false;
            }
            let mut bitmap_after = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(1, &mut bitmap_after).is_err() || bitmap_after != bitmap_before {
                return false;
            }
            if fs.get_file_size(ino) != Some(14 * AFS2_BLOCK_SIZE) {
                return false;
            }
            if fs.check_integrity().ok {
                return false;
            }
            let _ = fs.write_raw_block(blk_idx, &orig_inode);
            if !fs.check_integrity().ok {
                return false;
            }
            crate::drivers::serial::println("PHASE1C13 rdup-ok");
        }
        // Small journal (capacity 1): write fails cleanly, nothing created.
        {
            let mut small = match crate::mm::pmm::PageBuffer::new(32 * AFS2_BLOCK_SIZE) {
                Some(b) => b,
                None => return false,
            };
            format_test_volume(&mut small);
            small[64..68].copy_from_slice(&2u32.to_le_bytes());
            let crc = crc32(&small[..AFS2_SUPERBLOCK_CRC_OFFSET]);
            small[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
                .copy_from_slice(&crc.to_le_bytes());
            let mut dev = FaultRamDisk::new(&mut small);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, ((32 * AFS2_BLOCK_SIZE) / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            if fs.write_file_at_owned("x.bin", 0, b"data", 0, 0).is_ok() {
                return false;
            }
            if fs.lookup("x.bin").is_some() {
                return false;
            }
        }
        crate::drivers::serial::println("PHASE1C13 small-ok");
        // Recovery interrupted during replay, then completed cleanly.
        {
            let mut dev = FaultRamDisk::new(&mut backing10);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total10_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            let c77 = [0x77u8; AFS2_BLOCK_SIZE];
            if fs.write_file_at_owned("idem2.bin", 0, &c77, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
            crate::drivers::serial::println("PHASE1C13 setup-ok");
        }
        {
            let mut dev = FaultRamDisk::new(&mut backing10);
            dev.fail_on_write = Some(10);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total10_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            let c55 = [0x55u8; AFS2_BLOCK_SIZE];
            if fs.write_file_at_owned("idem2.bin", 0, &c55, 0, 0).is_ok() {
                return false;
            }
            crate::drivers::serial::println("PHASE1C13 idem2-fail-ok");
        }
        {
            // Replay writes targets (ops 1-3), then IDLE cleanup (op 4);
            // failing op 4 must fail this mount but leave replayable state.
            let mut dev = FaultRamDisk::new(&mut backing10);
            dev.fail_on_write = Some(4);
            let mounted = AegisFsV4::mount(&mut dev, 0, (total10_bytes / AFS2_SECTOR_SIZE) as u64);
            if mounted.is_ok() {
                return false;
            }
            crate::drivers::serial::println("PHASE1C13 replayfail-ok");
        }
        {
            let mut dev = FaultRamDisk::new(&mut backing10);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total10_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            crate::drivers::serial::println("PHASE1C13 final-mount-ok");
            let ino = match fs.lookup("idem2.bin") {
                Some(i) => i,
                None => return false,
            };
            crate::drivers::serial::println("PHASE1C13 final-lookup-ok");
            let mut blk = [0u8; AFS2_BLOCK_SIZE];
            if fs.get_file_size(ino) != Some(AFS2_BLOCK_SIZE)
                || fs.read_file_at(ino, 0, &mut blk) != AFS2_BLOCK_SIZE
                || blk.iter().any(|&b| b != 0x55)
            {
                return false;
            }
            crate::drivers::serial::println("PHASE1C13 final-data-ok");
        }
    }

    crate::drivers::serial::println("PHASE1C14 start");
    // 14. v3 upgrade + snapshot lifecycle: v2 volume upgrades in place,
    // snapshot pins blocks against reuse, restore flips metadata back,
    // delete + reclaim frees the snapshot's blocks.
    {
        let total11_blocks = 1024usize;
        let total11_bytes = total11_blocks * AFS2_BLOCK_SIZE;
        let mut backing11 = match crate::mm::pmm::PageBuffer::new(total11_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing11);
        let journal11 = 1016u32;
        backing11[24..28].copy_from_slice(&(total11_blocks as u32).to_le_bytes());
        backing11[28..32].copy_from_slice(&(journal11 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing11[60..64].copy_from_slice(&journal11.to_le_bytes());
        backing11[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing11[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing11[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        let bm11 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing11[bm11 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in journal11..(total11_blocks as u32) {
            backing11[bm11 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }
        let chunk_a = [0xA1u8; AFS2_BLOCK_SIZE];
        let chunk_b = [0xB2u8; AFS2_BLOCK_SIZE];
        let snap_blk0: u32;
        let snap_id: u64;
        {
            let mut dev = FaultRamDisk::new(&mut backing11);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total11_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            if fs.version != 2 || fs.create_snapshot("early").is_ok() {
                return false;
            }
            if fs.upgrade_to_v3().is_err() || fs.version != 3 {
                return false;
            }
            for i in 0..14usize {
                if fs.write_file_at_owned("snap.bin", i * AFS2_BLOCK_SIZE, &chunk_a, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                    return false;
                }
            }
            crate::drivers::serial::println("PHASE1C14 upgraded");
            match fs.create_snapshot("s1") {
                Ok(id) => snap_id = id,
                Err(_) => return false,
            }
            crate::drivers::serial::println("PHASE1C14 created");
            if fs.list_snapshots().len() != 1 {
                return false;
            }
            crate::drivers::serial::println("PHASE1C14 listed");
            let ino = match fs.lookup("snap.bin") {
                Some(i) => i,
                None => return false,
            };
            let blk_idx = 2u64 + (ino / 32) as u64;
            let ino_off = ((ino % 32) * 128) as usize;
            let mut ib = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(blk_idx, &mut ib).is_err() {
                return false;
            }
            snap_blk0 = u32::from_le_bytes(ib[ino_off + 0x2C..ino_off + 0x30].try_into().unwrap());
            if snap_blk0 == 0 {
                return false;
            }
            crate::drivers::serial::println("PHASE1C14 captured");
            // Overwrite + new file: snapshot blocks must not be reused.
            if fs.write_file_at_owned("snap.bin", 0, &chunk_b, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
            for i in 0..20usize {
                if fs.write_file_at_owned("reuse.bin", i * AFS2_BLOCK_SIZE, &chunk_b, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                    return false;
                }
            }
            crate::drivers::serial::println("PHASE1C14 reuse-written");
            let rino = match fs.lookup("reuse.bin") {
                Some(i) => i,
                None => return false,
            };
            let rblk = 2u64 + (rino / 32) as u64;
            let roff = ((rino % 32) * 128) as usize;
            let mut rib = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(rblk, &mut rib).is_err() {
                return false;
            }
            if u32::from_le_bytes(rib[roff + 0x2C..roff + 0x30].try_into().unwrap()) == snap_blk0 {
                return false;
            }
            crate::drivers::serial::println("PHASE1C14 overwritten");
            if fs.restore_snapshot(snap_id).is_err() {
                return false;
            }
        }
        {
            // Remount (fresh mount reads ext active set): snapshot state.
            let mut dev = FaultRamDisk::new(&mut backing11);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total11_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            if fs.lookup("reuse.bin").is_some() {
                return false;
            }
            let ino = match fs.lookup("snap.bin") {
                Some(i) => i,
                None => return false,
            };
            let mut blk = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_file_at(ino, 0, &mut blk) != AFS2_BLOCK_SIZE || blk[..] != chunk_a[..] {
                return false;
            }
            if !fs.check_integrity().ok {
                return false;
            }
            crate::drivers::serial::print("PHASE1C14 snapcount=");
            crate::drivers::serial::print_u64(fs.list_snapshots().len() as u64);
            crate::drivers::serial::println("");
            crate::drivers::serial::println("PHASE1C14 restored");
            fs.read_only = false;
            if fs.delete_snapshot(snap_id).is_err() || !fs.list_snapshots().is_empty() {
                return false;
            }
            crate::drivers::serial::println("PHASE1C14 deleted");
            if fs.reclaim_orphan_blocks().is_err() || !fs.check_integrity().ok {
                return false;
            }
            crate::drivers::serial::println("PHASE1C14 reclaimed");
        }
    }

    crate::drivers::serial::println("PHASE1C14 ok");
    crate::drivers::serial::println("PHASE1C15 start");
    // 15. Per-file compression: enable, read/write/sparse/truncate through
    // the compressed representation, stream-corruption detection, disable.
    {
        let total12_blocks = 512usize;
        let total12_bytes = total12_blocks * AFS2_BLOCK_SIZE;
        let mut backing12 = match crate::mm::pmm::PageBuffer::new(total12_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing12);
        let journal12 = 504u32;
        backing12[24..28].copy_from_slice(&(total12_blocks as u32).to_le_bytes());
        backing12[28..32].copy_from_slice(&(journal12 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing12[60..64].copy_from_slice(&journal12.to_le_bytes());
        backing12[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing12[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing12[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        let bm12 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing12[bm12 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in journal12..(total12_blocks as u32) {
            backing12[bm12 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }
        let mut dev = FaultRamDisk::new(&mut backing12);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, (total12_bytes / AFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        if fs.upgrade_to_v3().is_err() {
            return false;
        }
        let mut chunk = [0u8; AFS2_BLOCK_SIZE];
        for i in 0..14usize {
            chunk.fill((i % 251) as u8);
            if fs.write_file_at_owned("comp.bin", i * AFS2_BLOCK_SIZE, &chunk, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
        }
        crate::drivers::serial::println("PHASE1C15 written");
        if fs.set_compressed("comp.bin", true).is_err() {
            return false;
        }
        crate::drivers::serial::println("PHASE1C15 enabled");
        let ino = match fs.lookup("comp.bin") {
            Some(i) => i,
            None => return false,
        };
        let mut blk = [0u8; AFS2_BLOCK_SIZE];
        for i in [0usize, 5, 13] {
            if fs.read_file_at(ino, i * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
                || blk.iter().any(|&b| b != (i % 251) as u8)
            {
                return false;
            }
        }
        if !fs.check_integrity().ok {
            return false;
        }
        crate::drivers::serial::println("PHASE1C15 enabled-readback-ok");
        // Partial overwrite + sparse byte through the compressed splice path.
        let patch = [0xEEu8; 100];
        if fs.write_file_at_owned("comp.bin", 5 * AFS2_BLOCK_SIZE + 10, &patch, 0, 0) != Ok(100)
            || fs.write_file_at_owned("comp.bin", 20 * AFS2_BLOCK_SIZE, &[0x44], 0, 0) != Ok(1)
        {
            return false;
        }
        if fs.read_file_at(ino, 5 * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
            || blk[9] != 5 || blk[10] != 0xEE || blk[109] != 0xEE || blk[110] != 5
        {
            return false;
        }
        if fs.read_file_at(ino, 15 * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
            || blk.iter().any(|&b| b != 0)
            || fs.read_file_at(ino, 20 * AFS2_BLOCK_SIZE, &mut blk[..1]) != 1 || blk[0] != 0x44
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C15 splice-ok");
        // Truncate compressed logical content, then verify prefix + EOF.
        // New size ends 10 bytes into block 5 (patch at +10 is excluded),
        // so a block-5 read returns exactly those 10 fill bytes.
        if fs.truncate_file("comp.bin", 5 * AFS2_BLOCK_SIZE + 10).is_err() {
            return false;
        }
        if fs.get_file_size(ino) != Some(5 * AFS2_BLOCK_SIZE + 10)
            || fs.read_file_at(ino, 5 * AFS2_BLOCK_SIZE + 10, &mut blk) != 0
            || fs.read_file_at(ino, 5 * AFS2_BLOCK_SIZE, &mut blk[..10]) != 10
            || blk[..10].iter().any(|&b| b != 5)
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C15 truncate-ok");
        // Corrupt one stream byte in the first physical block: reads must
        // fail (0 bytes) rather than return wrong data; restore and verify.
        let blk_idx = fs.inode_start + (ino / 32) as u64 as u64;
        let ino_off = ((ino % 32) * 128) as usize;
        let mut ib = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_fs_block(blk_idx, &mut ib).is_err() {
            return false;
        }
        let first_blk = u32::from_le_bytes(ib[ino_off + 0x2C..ino_off + 0x30].try_into().unwrap()) as u64;
        let mut raw = [0u8; AFS2_BLOCK_SIZE];
        if first_blk == 0 || fs.read_fs_block(first_blk, &mut raw).is_err() {
            return false;
        }
        let saved = raw;
        raw[20] ^= 0xFF;
        let _ = fs.write_raw_block(first_blk, &raw);
        if fs.read_file_at(ino, 0, &mut blk) != 0 {
            return false;
        }
        let _ = fs.write_raw_block(first_blk, &saved);
        if fs.read_file_at(ino, 0, &mut blk) != AFS2_BLOCK_SIZE || blk[10] != 0 {
            return false;
        }
        crate::drivers::serial::println("PHASE1C15 corrupt-ok");
        // Disable compression: logical contents survive, checker passes.
        if fs.set_compressed("comp.bin", false).is_err() {
            return false;
        }
        if fs.get_file_size(ino) != Some(5 * AFS2_BLOCK_SIZE + 10)
            || fs.read_file_at(ino, 5 * AFS2_BLOCK_SIZE, &mut blk[..10]) != 10
            || blk[..10].iter().any(|&b| b != 5)
            || !fs.check_integrity().ok
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C15 ok");
    }

    // 16. Compression replacement crash-safety sweep: fail each write/flush
    // point during enable (store) and during a splice write; after remount
    // the logical contents must be exactly the old or exactly the new
    // bytes (never an intermediate/garbage representation), checker clean.
    crate::drivers::serial::println("PHASE1C16 start");
    {
        let total13_blocks = 512usize;
        let total13_bytes = total13_blocks * AFS2_BLOCK_SIZE;
        let mut backing13 = match crate::mm::pmm::PageBuffer::new(total13_bytes) {
            Some(b) => b,
            None => return false,
        };
        let reformat13 = |backing: &mut [u8]| {
            format_test_volume(backing);
            backing[24..28].copy_from_slice(&512u32.to_le_bytes());
            backing[28..32].copy_from_slice(&(504u32 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
            backing[60..64].copy_from_slice(&504u32.to_le_bytes());
            backing[64..68].copy_from_slice(&8u32.to_le_bytes());
            let crc = crc32(&backing[..AFS2_SUPERBLOCK_CRC_OFFSET]);
            backing[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
                .copy_from_slice(&crc.to_le_bytes());
            let bm = AFS2_BLOCK_SIZE;
            for b in 24..32u32 {
                backing[bm + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
            }
            for b in 504..512u32 {
                backing[bm + (b / 8) as usize] |= 1 << ((b % 8) as u8);
            }
        };
        let pat16a = [0xA0u8; AFS2_BLOCK_SIZE];
        let pat16b = [0xB1u8; AFS2_BLOCK_SIZE];
        let pat16c = [0xC2u8; AFS2_BLOCK_SIZE];
        let pats16 = [&pat16a, &pat16b, &pat16c];
        // Enable-store sweep over write failures.
        for k in 1..=24usize {
            reformat13(&mut backing13);
            {
                let mut dev = FaultRamDisk::new(&mut backing13);
                let mut fs = match AegisFsV4::mount(&mut dev, 0, (total13_bytes / AFS2_SECTOR_SIZE) as u64) {
                    Ok(f) => f,
                    Err(_) => return false,
                };
                fs.read_only = false;
                if fs.upgrade_to_v3().is_err() {
                    return false;
                }
                for (i, p) in pats16.iter().enumerate() {
                    if fs.write_file_at_owned("comp.bin", i * AFS2_BLOCK_SIZE, &p[..], 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                        return false;
                    }
                }
            }
            {
                let mut dev = FaultRamDisk::new(&mut backing13);
                dev.fail_on_write = Some(k);
                let mut fs = match AegisFsV4::mount(&mut dev, 0, (total13_bytes / AFS2_SECTOR_SIZE) as u64) {
                    Ok(f) => f,
                    Err(_) => return false,
                };
                fs.read_only = false;
                let _ = fs.set_compressed("comp.bin", true);
            }
            {
                let mut dev = FaultRamDisk::new(&mut backing13);
                let mut fs = match AegisFsV4::mount(&mut dev, 0, (total13_bytes / AFS2_SECTOR_SIZE) as u64) {
                    Ok(f) => f,
                    Err(_) => return false,
                };
                let ino = match fs.lookup("comp.bin") {
                    Some(i) => i,
                    None => return false,
                };
                let mut blk = [0u8; AFS2_BLOCK_SIZE];
                for (i, p) in pats16.iter().enumerate() {
                    if fs.read_file_at(ino, i * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE || &blk[..] != &p[..] {
                        return false;
                    }
                }
                if !fs.check_integrity().ok {
                    return false;
                }
            }
        }
        // Enable-store sweep over flush failures.
        for k in 1..=6usize {
            reformat13(&mut backing13);
            {
                let mut dev = FaultRamDisk::new(&mut backing13);
                let mut fs = match AegisFsV4::mount(&mut dev, 0, (total13_bytes / AFS2_SECTOR_SIZE) as u64) {
                    Ok(f) => f,
                    Err(_) => return false,
                };
                fs.read_only = false;
                if fs.upgrade_to_v3().is_err() {
                    return false;
                }
                for (i, p) in pats16.iter().enumerate() {
                    if fs.write_file_at_owned("comp.bin", i * AFS2_BLOCK_SIZE, &p[..], 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                        return false;
                    }
                }
            }
            {
                let mut dev = FaultRamDisk::new(&mut backing13);
                dev.fail_on_flush = Some(k);
                let mut fs = match AegisFsV4::mount(&mut dev, 0, (total13_bytes / AFS2_SECTOR_SIZE) as u64) {
                    Ok(f) => f,
                    Err(_) => return false,
                };
                fs.read_only = false;
                let _ = fs.set_compressed("comp.bin", true);
            }
            {
                let mut dev = FaultRamDisk::new(&mut backing13);
                let mut fs = match AegisFsV4::mount(&mut dev, 0, (total13_bytes / AFS2_SECTOR_SIZE) as u64) {
                    Ok(f) => f,
                    Err(_) => return false,
                };
                let ino = match fs.lookup("comp.bin") {
                    Some(i) => i,
                    None => return false,
                };
                let mut blk = [0u8; AFS2_BLOCK_SIZE];
                for (i, p) in pats16.iter().enumerate() {
                    if fs.read_file_at(ino, i * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE || &blk[..] != &p[..] {
                        return false;
                    }
                }
                if !fs.check_integrity().ok {
                    return false;
                }
            }
        }
        crate::drivers::serial::println("PHASE1C16 enable-sweeps-ok");
        // Splice-write sweep: result must be exactly old or exactly new.
        let patch16 = [0xEEu8; 100];
        for k in 1..=24usize {
            reformat13(&mut backing13);
            {
                let mut dev = FaultRamDisk::new(&mut backing13);
                let mut fs = match AegisFsV4::mount(&mut dev, 0, (total13_bytes / AFS2_SECTOR_SIZE) as u64) {
                    Ok(f) => f,
                    Err(_) => return false,
                };
                fs.read_only = false;
                if fs.upgrade_to_v3().is_err() {
                    return false;
                }
                for (i, p) in pats16.iter().enumerate() {
                    if fs.write_file_at_owned("comp.bin", i * AFS2_BLOCK_SIZE, &p[..], 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                        return false;
                    }
                }
                if fs.set_compressed("comp.bin", true).is_err() {
                    return false;
                }
            }
            {
                let mut dev = FaultRamDisk::new(&mut backing13);
                dev.fail_on_write = Some(k);
                let mut fs = match AegisFsV4::mount(&mut dev, 0, (total13_bytes / AFS2_SECTOR_SIZE) as u64) {
                    Ok(f) => f,
                    Err(_) => return false,
                };
                fs.read_only = false;
                let _ = fs.write_file_at_owned("comp.bin", AFS2_BLOCK_SIZE + 10, &patch16, 0, 0);
            }
            {
                let mut dev = FaultRamDisk::new(&mut backing13);
                let mut fs = match AegisFsV4::mount(&mut dev, 0, (total13_bytes / AFS2_SECTOR_SIZE) as u64) {
                    Ok(f) => f,
                    Err(_) => return false,
                };
                let ino = match fs.lookup("comp.bin") {
                    Some(i) => i,
                    None => return false,
                };
                let mut blk = [0u8; AFS2_BLOCK_SIZE];
                if fs.read_file_at(ino, 0, &mut blk) != AFS2_BLOCK_SIZE || &blk[..] != &pat16a[..] {
                    return false;
                }
                if fs.read_file_at(ino, 2 * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE || &blk[..] != &pat16c[..] {
                    return false;
                }
                if fs.read_file_at(ino, AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE {
                    return false;
                }
                let is_old = &blk[..] == &pat16b[..];
                let is_new = blk[..10].iter().all(|&b| b == 0xB1)
                    && blk[10..110].iter().all(|&b| b == 0xEE)
                    && blk[110..].iter().all(|&b| b == 0xB1);
                if !is_old && !is_new {
                    return false;
                }
                if !fs.check_integrity().ok {
                    return false;
                }
            }
        }
        crate::drivers::serial::println("PHASE1C16 splice-sweep-ok");
    }
    crate::drivers::serial::println("PHASE1C16 ok");

    // 17. Snapshot immutability/reuse: restore -> write -> remount ->
    // restore the SAME snapshot again must recover the same state.
    crate::drivers::serial::println("PHASE1C17 start");
    {
        let total14_blocks = 1024usize;
        let total14_bytes = total14_blocks * AFS2_BLOCK_SIZE;
        let mut backing14 = match crate::mm::pmm::PageBuffer::new(total14_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing14);
        backing14[24..28].copy_from_slice(&(total14_blocks as u32).to_le_bytes());
        backing14[28..32].copy_from_slice(&(1016u32 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing14[60..64].copy_from_slice(&1016u32.to_le_bytes());
        backing14[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing14[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing14[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4].copy_from_slice(&crc.to_le_bytes());
        let bm14 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing14[bm14 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in 1016..(total14_blocks as u32) {
            backing14[bm14 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }
        let ca = [0xA1u8; AFS2_BLOCK_SIZE];
        let cb = [0xB2u8; AFS2_BLOCK_SIZE];
        let cc = [0xC3u8; AFS2_BLOCK_SIZE];
        let snap17: u64;
        {
            let mut dev = FaultRamDisk::new(&mut backing14);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total14_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            if fs.upgrade_to_v3().is_err() {
                return false;
            }
            for i in 0..14usize {
                if fs.write_file_at_owned("snap.bin", i * AFS2_BLOCK_SIZE, &ca, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                    return false;
                }
            }
            snap17 = match fs.create_snapshot("s1") {
                Ok(id) => id,
                Err(_) => return false,
            };
            if fs.write_file_at_owned("snap.bin", 0, &cb, 0, 0) != Ok(AFS2_BLOCK_SIZE)
                || fs.write_file_at_owned("reuse.bin", 0, &cb, 0, 0) != Ok(AFS2_BLOCK_SIZE)
                || fs.restore_snapshot(snap17).is_err()
            {
                return false;
            }
            // Live mutations after restore must not touch the snapshot.
            if fs.write_file_at_owned("snap.bin", 0, &cc, 0, 0) != Ok(AFS2_BLOCK_SIZE)
                || fs.write_file_at_owned("post.bin", 0, &cc, 0, 0) != Ok(AFS2_BLOCK_SIZE)
                || fs.restore_snapshot(snap17).is_err()
            {
                return false;
            }
        }
        {
            let mut dev = FaultRamDisk::new(&mut backing14);
            let mut fs = match AegisFsV4::mount(&mut dev, 0, (total14_bytes / AFS2_SECTOR_SIZE) as u64) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            if fs.list_snapshots().len() != 1 || fs.lookup("reuse.bin").is_some() || fs.lookup("post.bin").is_some() {
                return false;
            }
            let ino = match fs.lookup("snap.bin") {
                Some(i) => i,
                None => return false,
            };
            let mut blk = [0u8; AFS2_BLOCK_SIZE];
            for i in 0..14usize {
                if fs.read_file_at(ino, i * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE || &blk[..] != &ca[..] {
                    return false;
                }
            }
            if !fs.check_integrity().ok {
                return false;
            }
            // Delete-after-restore lifecycle: live tree survives, snapshot gone.
            if fs.delete_snapshot(snap17).is_err() || fs.reclaim_orphan_blocks().is_err() {
                return false;
            }
            if fs.restore_snapshot(snap17).is_ok() || fs.lookup("snap.bin") != Some(ino) {
                return false;
            }
            if fs.read_file_at(ino, 0, &mut blk) != AFS2_BLOCK_SIZE || &blk[..] != &ca[..] || !fs.check_integrity().ok {
                return false;
            }
        }
    }
    crate::drivers::serial::println("PHASE1C17 ok");

    // 18. Ownership validation: shared/duplicate/invalid pointers must make
    // destructive operations fail without freeing unrelated files' blocks.
    crate::drivers::serial::println("PHASE1C18 start");
    {
        let total15_blocks = 512usize;
        let total15_bytes = total15_blocks * AFS2_BLOCK_SIZE;
        let mut backing15 = match crate::mm::pmm::PageBuffer::new(total15_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing15);
        backing15[24..28].copy_from_slice(&(total15_blocks as u32).to_le_bytes());
        backing15[28..32].copy_from_slice(&(504u32 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing15[60..64].copy_from_slice(&504u32.to_le_bytes());
        backing15[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing15[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing15[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4].copy_from_slice(&crc.to_le_bytes());
        let bm15 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing15[bm15 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in 504..(total15_blocks as u32) {
            backing15[bm15 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }
        let pa = [0xA1u8; AFS2_BLOCK_SIZE];
        let pb = [0xB2u8; AFS2_BLOCK_SIZE];
        let pd = [0xD4u8; AFS2_BLOCK_SIZE];
        let mut dev = FaultRamDisk::new(&mut backing15);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, (total15_bytes / AFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        if fs.upgrade_to_v3().is_err() {
            return false;
        }
        for i in 0..3usize {
            if fs.write_file_at_owned("a.bin", i * AFS2_BLOCK_SIZE, &pa, 0, 0) != Ok(AFS2_BLOCK_SIZE)
                || fs.write_file_at_owned("b.bin", i * AFS2_BLOCK_SIZE, &pd, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            {
                return false;
            }
        }
        let aino = match fs.lookup("a.bin") {
            Some(i) => i,
            None => return false,
        };
        let bino = match fs.lookup("b.bin") {
            Some(i) => i,
            None => return false,
        };
        let ablk = fs.inode_start + (aino / 32) as u64 as u64;
        let aoff = ((aino % 32) * 128) as usize;
        let bblk = fs.inode_start + (bino / 32) as u64 as u64;
        let boff = ((bino % 32) * 128) as usize;
        let mut aib = [0u8; AFS2_BLOCK_SIZE];
        let mut bib = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_fs_block(ablk, &mut aib).is_err() || fs.read_fs_block(bblk, &mut bib).is_err() {
            return false;
        }
        let b_first = u32::from_le_bytes(bib[boff + 0x2C..boff + 0x30].try_into().unwrap()) as u64;
        let a_saved = aib;
        let mut blk = [0u8; AFS2_BLOCK_SIZE];
        // (a) Cross-file sharing: a.direct[1] = b.direct[0]. Truncate and
        // compress of a.bin must both reject; b.bin stays intact.
        aib[aoff + 0x2C + 4..aoff + 0x2C + 8].copy_from_slice(&(b_first as u32).to_le_bytes());
        AegisFsV4::stamp_inode_crc(&mut aib, aoff);
        if fs.write_raw_block(ablk, &aib).is_err() {
            return false;
        }
        crate::drivers::serial::println("PHASE1C18a corrupt-written");
        if fs.truncate_file("a.bin", 0).is_ok() || fs.set_compressed("a.bin", true).is_ok() {
            return false;
        }
        crate::drivers::serial::println("PHASE1C18a rejected");
        if fs.get_file_size(aino) != Some(3 * AFS2_BLOCK_SIZE) {
            return false;
        }
        for i in 0..3usize {
            if fs.read_file_at(bino, i * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE || &blk[..] != &pd[..] {
                return false;
            }
        }
        // (b) Duplicate within inode: a.direct[2] = a.direct[1] (restored).
        aib = a_saved;
        let a_d1 = u32::from_le_bytes(aib[aoff + 0x2C + 4..aoff + 0x2C + 8].try_into().unwrap()) as u64;
        aib[aoff + 0x2C + 8..aoff + 0x2C + 12].copy_from_slice(&(a_d1 as u32).to_le_bytes());
        AegisFsV4::stamp_inode_crc(&mut aib, aoff);
        if fs.write_raw_block(ablk, &aib).is_err() || fs.truncate_file("a.bin", 0).is_ok() {
            return false;
        }
        crate::drivers::serial::println("PHASE1C18b rejected");
        // (c) Invalid indirect pointer on a 14-block file.
        aib = a_saved;
        if fs.write_raw_block(ablk, &aib).is_err() {
            return false;
        }
        for i in 3..14usize {
            if fs.write_file_at_owned("a.bin", i * AFS2_BLOCK_SIZE, &pb, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
        }
        if fs.read_fs_block(ablk, &mut aib).is_err() {
            return false;
        }
        let a_saved2 = aib;
        aib[aoff + 0x5C..aoff + 0x60].copy_from_slice(&504u32.to_le_bytes());
        AegisFsV4::stamp_inode_crc(&mut aib, aoff);
        crate::drivers::serial::println("PHASE1C18c corrupt-written");
        if fs.write_raw_block(ablk, &aib).is_err()
            || fs.truncate_file("a.bin", 0).is_ok()
            || fs.set_compressed("a.bin", true).is_ok()
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C18c rejected");
        if fs.write_raw_block(ablk, &a_saved2).is_err() {
            return false;
        }
        if fs.read_file_at(bino, 0, &mut blk) != AFS2_BLOCK_SIZE || &blk[..] != &pd[..] {
            return false;
        }
        let _ = pb;
    }
    crate::drivers::serial::println("PHASE1C18 ok");

    // 19. Copy matrix: representation combos, self-copy, corrupt source
    // preserves destination, destination overwrite.
    crate::drivers::serial::println("PHASE1C19 start");
    {
        let total16_blocks = 1024usize;
        let total16_bytes = total16_blocks * AFS2_BLOCK_SIZE;
        let mut backing16 = match crate::mm::pmm::PageBuffer::new(total16_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing16);
        backing16[24..28].copy_from_slice(&(total16_blocks as u32).to_le_bytes());
        backing16[28..32].copy_from_slice(&(1016u32 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing16[60..64].copy_from_slice(&1016u32.to_le_bytes());
        backing16[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing16[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing16[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4].copy_from_slice(&crc.to_le_bytes());
        let bm16 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing16[bm16 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in 1016..(total16_blocks as u32) {
            backing16[bm16 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }
        let mut dev = FaultRamDisk::new(&mut backing16);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, (total16_bytes / AFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        if fs.upgrade_to_v3().is_err() {
            return false;
        }
        let cp = [0x5Au8; AFS2_BLOCK_SIZE];
        let cq = [0x6Bu8; AFS2_BLOCK_SIZE];
        for i in 0..5usize {
            if fs.write_file_at_owned("src.bin", i * AFS2_BLOCK_SIZE, &cp, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
        }
        for i in 0..4usize {
            if fs.write_file_at_owned("comp.bin", i * AFS2_BLOCK_SIZE, &cq, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
        }
        if fs.set_compressed("comp.bin", true).is_err() {
            return false;
        }
        let mut blk = [0u8; AFS2_BLOCK_SIZE];
        // plain -> plain (new dest)
        if fs.copy_file_owned("src.bin", "dst1.bin", 0, 0) != Ok(5 * AFS2_BLOCK_SIZE) {
            return false;
        }
        // compressed -> plain (new dest, materialized once)
        if fs.copy_file_owned("comp.bin", "dst2.bin", 0, 0) != Ok(4 * AFS2_BLOCK_SIZE) {
            return false;
        }
        let d2 = match fs.lookup("dst2.bin") {
            Some(i) => i,
            None => return false,
        };
        if fs.inode_is_compressed(d2)
            || fs.read_file_at(d2, 3 * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
            || &blk[..] != &cq[..]
        {
            return false;
        }
        // plain -> existing compressed dest (converted, then overwritten)
        if fs.write_file_at_owned("destc.bin", 0, &cq, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.set_compressed("destc.bin", true).is_err()
            || fs.copy_file_owned("src.bin", "destc.bin", 0, 0) != Ok(5 * AFS2_BLOCK_SIZE)
        {
            return false;
        }
        let dc = match fs.lookup("destc.bin") {
            Some(i) => i,
            None => return false,
        };
        if fs.inode_is_compressed(dc)
            || fs.read_file_at(dc, 4 * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
            || &blk[..] != &cp[..]
        {
            return false;
        }
        // compressed -> existing compressed dest
        if fs.write_file_at_owned("destd.bin", 0, &cp, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.set_compressed("destd.bin", true).is_err()
            || fs.copy_file_owned("comp.bin", "destd.bin", 0, 0) != Ok(4 * AFS2_BLOCK_SIZE)
        {
            return false;
        }
        let dd = match fs.lookup("destd.bin") {
            Some(i) => i,
            None => return false,
        };
        if fs.inode_is_compressed(dd)
            || fs.read_file_at(dd, 0, &mut blk) != AFS2_BLOCK_SIZE
            || &blk[..] != &cq[..]
        {
            return false;
        }
        // self-copy (plain and compressed) is a no-op success
        let cino = match fs.lookup("comp.bin") {
            Some(i) => i,
            None => return false,
        };
        if fs.copy_file_owned("comp.bin", "comp.bin", 0, 0) != Ok(4 * AFS2_BLOCK_SIZE)
            || fs.copy_file_owned("src.bin", "src.bin", 0, 0) != Ok(5 * AFS2_BLOCK_SIZE)
            || fs.read_file_at(cino, 0, &mut blk) != AFS2_BLOCK_SIZE
            || &blk[..] != &cq[..]
        {
            return false;
        }
        // corrupt compressed source: copy fails, existing dest preserved,
        // absent dest stays absent.
        if fs.write_file_at_owned("dst4.bin", 0, &cp, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
            return false;
        }
        let cblk_idx = fs.inode_start + (cino / 32) as u64 as u64;
        let coff = ((cino % 32) * 128) as usize;
        let mut cib = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_fs_block(cblk_idx, &mut cib).is_err() {
            return false;
        }
        let c_first = u32::from_le_bytes(cib[coff + 0x2C..coff + 0x30].try_into().unwrap()) as u64;
        let mut raw = [0u8; AFS2_BLOCK_SIZE];
        if c_first == 0 || fs.read_fs_block(c_first, &mut raw).is_err() {
            return false;
        }
        let saved_raw = raw;
        raw[20] ^= 0xFF;
        let _ = fs.write_raw_block(c_first, &raw);
        if fs.copy_file_owned("comp.bin", "dst4.bin", 0, 0).is_ok()
            || fs.copy_file_owned("comp.bin", "dst5.bin", 0, 0).is_ok()
            || fs.lookup("dst5.bin").is_some()
        {
            return false;
        }
        let d4 = match fs.lookup("dst4.bin") {
            Some(i) => i,
            None => return false,
        };
        if fs.read_file_at(d4, 0, &mut blk) != AFS2_BLOCK_SIZE || &blk[..] != &cp[..] {
            return false;
        }
        let _ = fs.write_raw_block(c_first, &saved_raw);
        if fs.copy_file_owned("comp.bin", "dst4.bin", 0, 0) != Ok(4 * AFS2_BLOCK_SIZE) {
            return false;
        }
        if !fs.check_integrity().ok {
            return false;
        }
    }
    crate::drivers::serial::println("PHASE1C19 ok");

    // 20. Compression edges: empty, incompressible, maximum-size logical.
    crate::drivers::serial::println("PHASE1C20 start");
    {
        let total17_blocks = 1024usize;
        let total17_bytes = total17_blocks * AFS2_BLOCK_SIZE;
        let mut backing17 = match crate::mm::pmm::PageBuffer::new(total17_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing17);
        backing17[24..28].copy_from_slice(&(total17_blocks as u32).to_le_bytes());
        backing17[28..32].copy_from_slice(&(1016u32 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing17[60..64].copy_from_slice(&1016u32.to_le_bytes());
        backing17[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing17[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing17[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4].copy_from_slice(&crc.to_le_bytes());
        let bm17 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing17[bm17 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in 1016..(total17_blocks as u32) {
            backing17[bm17 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }
        let mut dev = FaultRamDisk::new(&mut backing17);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, (total17_bytes / AFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        if fs.upgrade_to_v3().is_err() {
            return false;
        }
        // empty file: enable/read/disable round-trip
        if fs.write_file_at_owned("empty.bin", 0, &[], 0, 0) != Ok(0) {
            return false;
        }
        let eino = match fs.lookup("empty.bin") {
            Some(i) => i,
            None => return false,
        };
        let mut one = [0u8; 1];
        if fs.set_compressed("empty.bin", true).is_err()
            || fs.get_file_size(eino) != Some(0)
            || fs.read_file_at(eino, 0, &mut one) != 0
            || fs.set_compressed("empty.bin", false).is_err()
        {
            return false;
        }
        // incompressible pseudo-random 16 blocks round-trip
        let mut rnd_state: u32 = 0x1234_5678;
        let mut chunk = [0u8; AFS2_BLOCK_SIZE];
        let mut rnd_blocks: alloc::vec::Vec<[u8; AFS2_BLOCK_SIZE]> = alloc::vec::Vec::new();
        for _ in 0..16 {
            for byte in chunk.iter_mut() {
                rnd_state ^= rnd_state << 13;
                rnd_state ^= rnd_state >> 17;
                rnd_state ^= rnd_state << 5;
                *byte = (rnd_state >> 24) as u8;
            }
            rnd_blocks.push(chunk);
        }
        for (i, rb) in rnd_blocks.iter().enumerate() {
            if fs.write_file_at_owned("rand.bin", i * AFS2_BLOCK_SIZE, rb, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
        }
        if fs.set_compressed("rand.bin", true).is_err() {
            return false;
        }
        let rino = match fs.lookup("rand.bin") {
            Some(i) => i,
            None => return false,
        };
        let mut blk = [0u8; AFS2_BLOCK_SIZE];
        for (i, rb) in rnd_blocks.iter().enumerate() {
            if fs.read_file_at(rino, i * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE || &blk[..] != &rb[..] {
                return false;
            }
        }
        // maximum-size logical file (1 MiB of zeros), then truncate
        let zeros = [0u8; AFS2_BLOCK_SIZE];
        for i in 0..256usize {
            if fs.write_file_at_owned("zeros.bin", i * AFS2_BLOCK_SIZE, &zeros, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
        }
        if fs.set_compressed("zeros.bin", true).is_err() {
            return false;
        }
        let zino = match fs.lookup("zeros.bin") {
            Some(i) => i,
            None => return false,
        };
        if fs.get_file_size(zino) != Some(AFS_COMP_MAX_LOGICAL)
            || fs.read_file_at(zino, 255 * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
            || blk.iter().any(|&b| b != 0)
        {
            return false;
        }
        if fs.truncate_file("zeros.bin", 12345).is_err()
            || fs.get_file_size(zino) != Some(12345)
            || fs.read_file_at(zino, 12345, &mut one) != 0
            || fs.read_file_at(zino, 3 * AFS2_BLOCK_SIZE, &mut blk[..57]) != 57
            || blk[..57].iter().any(|&b| b != 0)
        {
            return false;
        }
        if !fs.check_integrity().ok {
            return false;
        }
    }
    crate::drivers::serial::println("PHASE1C20 ok");

    // 21. V4 capacity boundaries on a sparse mock device: exactly
    // 64 TiB mounts and checks clean; beyond-max geometry and
    // beyond-8 TiB file offsets are rejected; the last legal block
    // of an 8 TiB file round-trips through a sparse hole.
    crate::drivers::serial::println("PHASE1C21 start");
    {
        let total21 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors21 = total21 * 8;
        let mut dev = SparseRamDisk::new(sectors21);
        format_sparse_v4(&mut dev, total21);
        {
            let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors21) {
                Ok(f) => f,
                Err(_) => return false,
            };
            if fs.version != 4 || fs.total_blocks != total21 {
                return false;
            }
            crate::drivers::serial::println("PHASE1C21 mounted");
            if !fs.check_integrity().ok {
                return false;
            }
            crate::drivers::serial::println("PHASE1C21 checked");
            fs.read_only = false;
            let last_off = ((PFS4_MAX_FILE_BLOCKS - 1) * AFS2_BLOCK_SIZE as u64) as usize;
            let ab = [0xABu8; AFS2_BLOCK_SIZE];
            if fs.write_file_at_owned("big.bin", last_off, &ab, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
            crate::drivers::serial::println("PHASE1C21 written");
            let ino = match fs.lookup("big.bin") {
                Some(i) => i,
                None => return false,
            };
            let mut blk = [0u8; AFS2_BLOCK_SIZE];
            if fs.get_file_size(ino) != Some((PFS4_MAX_FILE_BLOCKS * AFS2_BLOCK_SIZE as u64) as usize)
                || fs.read_file_at(ino, last_off, &mut blk) != AFS2_BLOCK_SIZE
                || &blk[..] != &ab[..]
            {
                return false;
            }
            let mut one = [0u8; 1];
            if fs.read_file_at(ino, last_off - AFS2_BLOCK_SIZE, &mut one) != 1 || one[0] != 0 {
                return false;
            }
            if fs.write_file_at_owned(
                "big.bin",
                (PFS4_MAX_FILE_BLOCKS * AFS2_BLOCK_SIZE as u64) as usize,
                &[1u8],
                0,
                0,
            )
            .is_ok()
            {
                return false;
            }
            if !fs.check_integrity().ok {
                return false;
            }
            crate::drivers::serial::println("PHASE1C21 rechecked");
        }
        // Beyond-max total_blocks in ext4 must be rejected at mount.
        let mut sb = [0u8; AFS2_BLOCK_SIZE];
        if dev.read_blocks(0, 8, &mut sb) != 0 {
            return false;
        }
        let good_sb = sb;
        let e4 = PFS4_EXT_OFFSET;
        sb[e4 + 8..e4 + 16].copy_from_slice(&(total21 + 4096).to_le_bytes());
        let crc = crc32(&sb[e4..e4 + 120]);
        sb[e4 + 120..e4 + 124].copy_from_slice(&crc.to_le_bytes());
        dev.write_block(0, &sb);
        if AegisFsV4::mount(&mut dev, 0, sectors21 + 4096 * 8).is_ok() {
            return false;
        }
        crate::drivers::serial::println("PHASE1C21 beyond-rejected");
        dev.write_block(0, &good_sb);
        if AegisFsV4::mount(&mut dev, 0, sectors21).is_err() {
            return false;
        }
    }
    crate::drivers::serial::println("PHASE1C21 ok");

    // 22. V4 tree sparse semantics: holes read as zeros, mid-file
    // overwrite, truncate across holes, sparse copy stays sparse-sized.
    crate::drivers::serial::println("PHASE1C22 start");
    {
        let total22 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors22 = total22 * 8;
        let mut dev = SparseRamDisk::new(sectors22);
        format_sparse_v4(&mut dev, total22);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors22) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        let pa = [0xA1u8; AFS2_BLOCK_SIZE];
        let pb = [0xB2u8; AFS2_BLOCK_SIZE];
        let pc = [0xC3u8; AFS2_BLOCK_SIZE];
        let pd = [0xD4u8; AFS2_BLOCK_SIZE];
        let blk_ref = |fs: &mut AegisFsV4, ino: u32, logical: u64, expect: &[u8; AFS2_BLOCK_SIZE]| -> bool {
            let mut blk = [0u8; AFS2_BLOCK_SIZE];
            fs.read_file_at(ino, (logical * AFS2_BLOCK_SIZE as u64) as usize, &mut blk) == AFS2_BLOCK_SIZE
                && &blk[..] == &expect[..]
        };
        if fs.write_file_at_owned("big.bin", 0, &pa, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("big.bin", AFS2_BLOCK_SIZE, &pb, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("big.bin", 100000 * AFS2_BLOCK_SIZE, &pc, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned(
                "big.bin",
                ((PFS4_MAX_FILE_BLOCKS - 1) * AFS2_BLOCK_SIZE as u64) as usize,
                &pd,
                0,
                0,
            ) != Ok(AFS2_BLOCK_SIZE)
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C22 written");
        let ino = match fs.lookup("big.bin") {
            Some(i) => i,
            None => return false,
        };
        let mut one = [0u8; 1];
        if !blk_ref(&mut fs, ino, 0, &pa)
            || !blk_ref(&mut fs, ino, 1, &pb)
            || !blk_ref(&mut fs, ino, 100000, &pc)
            || fs.read_file_at(ino, 50000 * AFS2_BLOCK_SIZE, &mut one) != 1
            || one[0] != 0
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C22 readback");
        if fs.truncate_file("big.bin", 50 * AFS2_BLOCK_SIZE).is_err()
            || fs.get_file_size(ino) != Some(50 * AFS2_BLOCK_SIZE)
            || fs.read_file_at(ino, 100000 * AFS2_BLOCK_SIZE, &mut one) != 0
            || !blk_ref(&mut fs, ino, 1, &pb)
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C22 truncated");
        if fs.write_file_at_owned("sparse.bin", 0, &pa, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("sparse.bin", 100000 * AFS2_BLOCK_SIZE, &pc, 0, 0) != Ok(AFS2_BLOCK_SIZE)
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C22 sparse-written");
        if fs.copy_file_owned("sparse.bin", "sparse_copy.bin", 0, 0) != Ok(100001 * AFS2_BLOCK_SIZE) {
            return false;
        }
        crate::drivers::serial::println("PHASE1C22 copied");
        let cino = match fs.lookup("sparse_copy.bin") {
            Some(i) => i,
            None => return false,
        };
        if fs.get_file_size(cino) != Some(100001 * AFS2_BLOCK_SIZE) {
            return false;
        }
        crate::drivers::serial::println("PHASE1C22v size");
        if !blk_ref(&mut fs, cino, 0, &pa) {
            return false;
        }
        crate::drivers::serial::println("PHASE1C22v blk0");
        if !blk_ref(&mut fs, cino, 100000, &pc) {
            return false;
        }
        crate::drivers::serial::println("PHASE1C22v blk100000");
        if fs.read_file_at(cino, 50000 * AFS2_BLOCK_SIZE, &mut one) != 1 || one[0] != 0 {
            return false;
        }
        crate::drivers::serial::println("PHASE1C22v hole");
        if !fs.check_integrity().ok {
            return false;
        }
        crate::drivers::serial::println("PHASE1C22v checker");
    }
    crate::drivers::serial::println("PHASE1C22 ok");

    // 23. V4 snapshot + compression lifecycle: compressed tree file,
    // snapshot, splice overwrite, restore twice (incl. after remount),
    // delete+reclaim leaves live tree intact.
    crate::drivers::serial::println("PHASE1C23 start");
    {
        let total23 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors23 = total23 * 8;
        let mut dev = SparseRamDisk::new(sectors23);
        format_sparse_v4(&mut dev, total23);
        let pa = [0xA1u8; AFS2_BLOCK_SIZE];
        let pb = [0xB2u8; AFS2_BLOCK_SIZE];
        let pc = [0xC3u8; AFS2_BLOCK_SIZE];
        let pz = [0x5Au8; AFS2_BLOCK_SIZE];
        let snap23: u64;
        {
            let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors23) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            for (i, p) in [&pa, &pb, &pc].iter().enumerate() {
                if fs.write_file_at_owned("f.bin", i * AFS2_BLOCK_SIZE, &p[..], 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                    return false;
                }
            }
            let fino = match fs.lookup("f.bin") {
                Some(i) => i,
                None => return false,
            };
            if fs.inode_flag(fino) != 2 {
                return false;
            }
            crate::drivers::serial::println("PHASE1C23 plain-ok");
            if fs.set_compressed("f.bin", true).is_err() || fs.inode_flag(fino) != 3 {
                return false;
            }
            crate::drivers::serial::println("PHASE1C23 compressed");
            snap23 = match fs.create_snapshot("s1") {
                Ok(id) => id,
                Err(_) => return false,
            };
            crate::drivers::serial::println("PHASE1C23 created");
            if fs.write_file_at_owned("f.bin", 0, &pz, 0, 0) != Ok(AFS2_BLOCK_SIZE)
                || fs.write_file_at_owned("g.bin", 0, &pz, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            {
                return false;
            }
            crate::drivers::serial::println("PHASE1C23 modified");
            if fs.restore_snapshot(snap23).is_err() {
                return false;
            }
            crate::drivers::serial::println("PHASE1C23 restored1");
            let mut blk = [0u8; AFS2_BLOCK_SIZE];
            if fs.lookup("g.bin").is_some()
                || fs.read_file_at(fino, 0, &mut blk) != AFS2_BLOCK_SIZE
                || &blk[..] != &pa[..]
            {
                return false;
            }
            // Mutate live tree after restore, then restore again.
            if fs.write_file_at_owned("f.bin", AFS2_BLOCK_SIZE, &pz, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
            crate::drivers::serial::println("PHASE1C23 mutated2");
            if fs.restore_snapshot(snap23).is_err() {
                return false;
            }
            crate::drivers::serial::println("PHASE1C23 restored2");
            if fs.read_file_at(fino, AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE
                || &blk[..] != &pb[..]
            {
                return false;
            }
        }
        {
            // Remount: snapshot still listed and restorable identically.
            let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors23) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            if fs.list_snapshots().len() != 1 || fs.restore_snapshot(snap23).is_err() {
                return false;
            }
            let fino = match fs.lookup("f.bin") {
                Some(i) => i,
                None => return false,
            };
            let mut blk = [0u8; AFS2_BLOCK_SIZE];
            for (i, p) in [&pa, &pb, &pc].iter().enumerate() {
                if fs.read_file_at(fino, i * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE || &blk[..] != &p[..] {
                    return false;
                }
            }
            if !fs.check_integrity().ok
                || fs.delete_snapshot(snap23).is_err()
                || fs.reclaim_orphan_blocks().is_err()
                || fs.restore_snapshot(snap23).is_ok()
                || fs.read_file_at(fino, 0, &mut blk) != AFS2_BLOCK_SIZE
                || &blk[..] != &pa[..]
                || !fs.check_integrity().ok
            {
                return false;
            }
        }
    }
    crate::drivers::serial::println("PHASE1C23 ok");

    // 24. V4 malformed metadata: ext4 CRC corruption rejects mount;
    // bogus tree root is reported by the checker and rejects truncate.
    crate::drivers::serial::println("PHASE1C24 start");
    {
        let total24 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors24 = total24 * 8;
        let mut dev = SparseRamDisk::new(sectors24);
        format_sparse_v4(&mut dev, total24);
        let pa = [0xA1u8; AFS2_BLOCK_SIZE];
        let mut saved_ib = [0u8; AFS2_BLOCK_SIZE];
        let mut saved_sb = [0u8; AFS2_BLOCK_SIZE];
        {
            let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors24) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            if fs.write_file_at_owned("a.bin", 0, &pa, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
            let aino = match fs.lookup("a.bin") {
                Some(i) => i,
                None => return false,
            };
            let ablk = fs.inode_start + (aino / 32) as u64;
            let aoff = ((aino % 32) * 128) as usize;
            if fs.read_fs_block(ablk, &mut saved_ib).is_err() || fs.read_fs_block(0, &mut saved_sb).is_err() {
                return false;
            }
            // Bogus tree root -> journal_start: checker must fail and
            // truncate must refuse without freeing anything.
            saved_ib[aoff + 0x70..aoff + 0x78].copy_from_slice(&fs.journal_start.to_le_bytes());
            AegisFsV4::stamp_inode_crc(&mut saved_ib, aoff);
            if fs.write_raw_block(ablk, &saved_ib).is_err() {
                return false;
            }
            if fs.check_integrity().ok || fs.truncate_file("a.bin", 0).is_ok() {
                return false;
            }
        }
        // Ext4 corruption rejects mount.
        let mut sb = saved_sb;
        sb[PFS4_EXT_OFFSET] ^= 0xFF;
        dev.write_block(0, &sb);
        if AegisFsV4::mount(&mut dev, 0, sectors24).is_ok() {
            return false;
        }
        dev.write_block(0, &saved_sb);
        if AegisFsV4::mount(&mut dev, 0, sectors24).is_err() {
            return false;
        }
    }
    crate::drivers::serial::println("PHASE1C24 ok");

    // 25. F-01 regression: allocate -> snapshot -> free -> restore must
    // keep ext4 free-space accounting consistent with the bitmap
    // (checker recomputes free from bits and compares).
    crate::drivers::serial::println("PHASE1C25 start");
    {
        let total25 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors25 = total25 * 8;
        let mut dev = SparseRamDisk::new(sectors25);
        format_sparse_v4(&mut dev, total25);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors25) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        let pa = [0xA1u8; AFS2_BLOCK_SIZE];
        if fs.write_file_at_owned("a.bin", 0, &pa, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
            return false;
        }
        let snap25 = match fs.create_snapshot("s1") {
            Ok(id) => id,
            Err(_) => return false,
        };
        if fs.truncate_file("a.bin", 0).is_err() || fs.restore_snapshot(snap25).is_err() {
            return false;
        }
        let aino = match fs.lookup("a.bin") {
            Some(i) => i,
            None => return false,
        };
        let mut blk = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_file_at(aino, 0, &mut blk) != AFS2_BLOCK_SIZE || &blk[..] != &pa[..] {
            return false;
        }
        crate::drivers::serial::println("PHASE1C25 restored");
        if !fs.check_integrity().ok {
            return false;
        }
        // Restore again + allocate immediately after restore.
        if fs.restore_snapshot(snap25).is_err() {
            return false;
        }
        crate::drivers::serial::println("PHASE1C25 restored2");
        if fs.write_file_at_owned("new.bin", 0, &pa, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
            return false;
        }
        crate::drivers::serial::println("PHASE1C25 allocated");
        if !fs.check_integrity().ok {
            return false;
        }
        crate::drivers::serial::println("PHASE1C25 checked2");
        drop(fs);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors25) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        if fs.restore_snapshot(snap25).is_err() {
            return false;
        }
        crate::drivers::serial::println("PHASE1C25 remount-restored");
        if !fs.check_integrity().ok {
            return false;
        }
        crate::drivers::serial::println("PHASE1C25 remount-checked");
        if fs.delete_snapshot(snap25).is_err() || fs.reclaim_orphan_blocks().is_err() || !fs.check_integrity().ok {
            return false;
        }
        crate::drivers::serial::println("PHASE1C25 deleted");
    }
    crate::drivers::serial::println("PHASE1C25 ok");

    // 26. F-02 regression: clearing a bit in an absent segment must
    // still mark the new segment container block allocated, so the
    // allocator can never hand the container out as file data.
    crate::drivers::serial::println("PHASE1C26 start");
    {
        let total26 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors26 = total26 * 8;
        let mut dev = SparseRamDisk::new(sectors26);
        format_sparse_v4(&mut dev, total26);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors26) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        let target26 = 5000 * PFS4_SEG_BLOCKS + 12345;
        let mut txn = fs.bitmap_begin();
        if fs.txn_clear_bit(&mut txn, target26).is_err() {
            return false;
        }
        let container = match fs.txn_segment_ptr(&mut txn, 5000) {
            Ok(b) => b,
            Err(_) => return false,
        };
        if container == 0 || !fs.txn_get_bit(&mut txn, container).unwrap_or(false) {
            return false;
        }
        fs.txn_finalize(&mut txn);
        let free26 = fs.txn_free_count(&txn);
        let sb = match fs.build_updated_superblock_v4(free26) {
            Ok(b) => b,
            Err(_) => return false,
        };
        let mut entries: alloc::vec::Vec<(u64, &[u8; AFS2_BLOCK_SIZE])> = alloc::vec::Vec::new();
        AegisFsV4::txn_append_entries(&txn, &mut entries);
        entries.push((0, &sb));
        if fs.commit_metadata_tx(&entries).is_err() {
            return false;
        }
        drop(txn);
        drop(fs);
        // After remount the container is still not allocatable.
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors26) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        let mut txn2 = fs.bitmap_begin();
        for _ in 0..64 {
            let b = match fs.txn_alloc(&mut txn2) {
                Ok(b) => b,
                Err(_) => return false,
            };
            if b == container {
                return false;
            }
        }
        if fs.txn_segment_ptr(&mut txn2, 5000) != Ok(container) {
            return false;
        }
    }
    crate::drivers::serial::println("PHASE1C26 ok");

    // 27. Dense sequential scale: a 1024-block contiguous file validates,
    // truncates, copies, and checks clean (validator memory is
    // O(runs + pointer blocks), here 1 run + ~3 pointer blocks).
    crate::drivers::serial::println("PHASE1C27 start");
    {
        let total27 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors27 = total27 * 8;
        let mut dev = SparseRamDisk::new(sectors27);
        format_sparse_v4(&mut dev, total27);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors27) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        let mut chunk = [0u8; AFS2_BLOCK_SIZE];
        for i in 0..1024usize {
            chunk.fill((i % 251) as u8);
            if fs.write_file_at_owned("dense.bin", i * AFS2_BLOCK_SIZE, &chunk, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
        }
        let dino = match fs.lookup("dense.bin") {
            Some(i) => i,
            None => return false,
        };
        let mut blk = [0u8; AFS2_BLOCK_SIZE];
        for spot in [0usize, 1, 511, 512, 1023] {
            chunk.fill((spot % 251) as u8);
            if fs.read_file_at(dino, spot * AFS2_BLOCK_SIZE, &mut blk) != AFS2_BLOCK_SIZE || &blk[..] != &chunk[..] {
                return false;
            }
        }
        if !fs.check_integrity().ok {
            return false;
        }
        crate::drivers::serial::println("PHASE1C27 dense-checked");
        if fs.truncate_file("dense.bin", 512 * AFS2_BLOCK_SIZE).is_err()
            || fs.copy_file_owned("dense.bin", "dense_copy.bin", 0, 0) != Ok(512 * AFS2_BLOCK_SIZE)
            || !fs.check_integrity().ok
        {
            return false;
        }
    }
    crate::drivers::serial::println("PHASE1C27 ok");

    // 28. F-04 regression: two descriptors sharing inode blocks must be
    // rejected by the checker after remount.
    crate::drivers::serial::println("PHASE1C28 start");
    {
        let total28 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors28 = total28 * 8;
        let mut dev = SparseRamDisk::new(sectors28);
        format_sparse_v4(&mut dev, total28);
        let pa = [0xA1u8; AFS2_BLOCK_SIZE];
        let (snap28a, snap28b) = {
            let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors28) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            if fs.write_file_at_owned("a.bin", 0, &pa, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
            let s1 = match fs.create_snapshot("s1") {
                Ok(id) => id,
                Err(_) => return false,
            };
            crate::drivers::serial::println("PHASE1C28 s1-ok");
            let s2 = match fs.create_snapshot("s2") {
                Ok(id) => id,
                Err(_) => return false,
            };
            crate::drivers::serial::println("PHASE1C28 s2-ok");
            // Tamper s2's descriptor to share s1's inode blocks.
            let d1 = fs.snap_descs.iter().find(|d| d.id == s1).copied();
            let mut table = [0u8; AFS2_BLOCK_SIZE];
            if d1.is_none()
                || fs.read_fs_block(fs.snap_table_block, &mut table).is_err()
            {
                return false;
            }
            let d1 = d1.unwrap();
            let mut tampered = false;
            for slot in 0..32usize {
                let base = slot * 128;
                if table[base + 16] == 1
                    && u64::from_le_bytes(table[base..base + 8].try_into().unwrap()) == s2
                {
                    table[base + 32..base + 40].copy_from_slice(&d1.inode_start.to_le_bytes());
                    tampered = true;
                }
            }
            if !tampered || fs.write_raw_block(fs.snap_table_block, &table).is_err() {
                return false;
            }
            (s1, s2)
        };
        let _ = (snap28a, snap28b);
        crate::drivers::serial::println("PHASE1C28 tampered");
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors28) {
            Ok(f) => f,
            Err(_) => return false,
        };
        crate::drivers::serial::println("PHASE1C28 remounted");
        if fs.check_integrity().ok {
            return false;
        }
        crate::drivers::serial::println("PHASE1C28 checked-rejected");
    }
    crate::drivers::serial::println("PHASE1C28 ok");

    // 29. v4 delete_file (tree path) + sparse copy onto existing dst:
    // dst holes must read as zeros (not stale bytes), delete must
    // free tree blocks and pass the checker, copy+delete must work.
    crate::drivers::serial::println("PHASE1C29 start");
    {
        let total29 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors29 = total29 * 8;
        let mut dev = SparseRamDisk::new(sectors29);
        format_sparse_v4(&mut dev, total29);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors29) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        let stale = [0xEEu8; AFS2_BLOCK_SIZE];
        let pa29 = [0xAAu8; AFS2_BLOCK_SIZE];
        let pb29 = [0xBBu8; AFS2_BLOCK_SIZE];
        if fs.write_file_at_owned("dst.bin", 0, &stale, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("dst.bin", 5 * AFS2_BLOCK_SIZE, &stale, 0, 0)
                != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("src.bin", 0, &pa29, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("src.bin", 10 * AFS2_BLOCK_SIZE, &pb29, 0, 0)
                != Ok(AFS2_BLOCK_SIZE)
        {
            return false;
        }
        if fs.copy_file_owned("src.bin", "dst.bin", 0, 0) != Ok(11 * AFS2_BLOCK_SIZE) {
            return false;
        }
        let dino29 = match fs.lookup("dst.bin") {
            Some(i) => i,
            None => return false,
        };
        let mut blk29 = [0u8; AFS2_BLOCK_SIZE];
        if fs.get_file_size(dino29) != Some(11 * AFS2_BLOCK_SIZE)
            || fs.read_file_at(dino29, 0, &mut blk29) != AFS2_BLOCK_SIZE
            || &blk29[..] != &pa29[..]
            || fs.read_file_at(dino29, 5 * AFS2_BLOCK_SIZE, &mut blk29) != AFS2_BLOCK_SIZE
            || blk29.iter().any(|&b| b != 0)
            || fs.read_file_at(dino29, 10 * AFS2_BLOCK_SIZE, &mut blk29) != AFS2_BLOCK_SIZE
            || &blk29[..] != &pb29[..]
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C29 sparse-copy-ok");
        if fs.delete_file("src.bin").is_err() || fs.lookup("src.bin").is_some() {
            return false;
        }
        if !fs.check_integrity().ok {
            return false;
        }
        // Rename-fallback pattern: copy then delete source.
        if fs.write_file_at_owned("r.bin", 0, &pa29, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.copy_file_owned("r.bin", "r2.bin", 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.delete_file("r.bin").is_err()
        {
            return false;
        }
        let rino29 = match fs.lookup("r2.bin") {
            Some(i) => i,
            None => return false,
        };
        if fs.read_file_at(rino29, 0, &mut blk29) != AFS2_BLOCK_SIZE
            || &blk29[..] != &pa29[..]
            || fs.delete_file("dst.bin").is_err()
            || fs.delete_file("r2.bin").is_err()
            || !fs.check_integrity().ok
        {
            return false;
        }
    }
    crate::drivers::serial::println("PHASE1C29 ok");

    // 30. Multi-segment snapshot COW: data in seg1 shared live<->frozen;
    // truncate validates in the same txn it later clears bits in.
    // The frozen segment must be COW-copied, never mutated in place.
    crate::drivers::serial::println("PHASE1C30 start");
    {
        let total30 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors30 = total30 * 8;
        let mut dev = SparseRamDisk::new(sectors30);
        format_sparse_v4(&mut dev, total30);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors30) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        let pat30 = [0x5Cu8; AFS2_BLOCK_SIZE];
        let off30 = (PFS4_SEG_BLOCKS as usize) * AFS2_BLOCK_SIZE;
        if fs.write_file_at_owned("segfile.bin", off30, &pat30, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
            return false;
        }
        let snap30 = match fs.create_snapshot("s30") {
            Ok(id) => id,
            Err(_) => return false,
        };
        if fs.truncate_file("segfile.bin", 0).is_err() || !fs.check_integrity().ok {
            return false;
        }
        crate::drivers::serial::println("PHASE1C30 truncated");
        if fs.restore_snapshot(snap30).is_err() {
            return false;
        }
        let sino30 = match fs.lookup("segfile.bin") {
            Some(i) => i,
            None => return false,
        };
        let mut blk30 = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_file_at(sino30, off30, &mut blk30) != AFS2_BLOCK_SIZE
            || &blk30[..] != &pat30[..]
            || !fs.check_integrity().ok
        {
            return false;
        }
        if fs.delete_snapshot(snap30).is_err()
            || fs.reclaim_orphan_blocks().is_err()
            || !fs.check_integrity().ok
        {
            return false;
        }
    }
    crate::drivers::serial::println("PHASE1C30 ok");

    // 31. Absent-seg0 container self-mark (clearing a bit when seg0's
    // segment entry is zeroed in the txn's L3 must still mark the new
    // container block allocated in its own home segment) + checker
    // rejection of a snapshot directory aliasing the live root block.
    crate::drivers::serial::println("PHASE1C31 start");
    {
        let total31 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors31 = total31 * 8;
        let mut dev = SparseRamDisk::new(sectors31);
        format_sparse_v4(&mut dev, total31);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors31) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        // Locate L3 block for seg0: L1[root] -> L2 -> L3.
        let mut l1_31 = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_fs_block(fs.bitmap_dir_root, &mut l1_31).is_err() {
            return false;
        }
        let l2_31 = u64::from_le_bytes(l1_31[0..8].try_into().unwrap());
        let mut l2p_31 = [0u8; AFS2_BLOCK_SIZE];
        if l2_31 == 0 || fs.read_fs_block(l2_31, &mut l2p_31).is_err() {
            return false;
        }
        let l3_31 = u64::from_le_bytes(l2p_31[0..8].try_into().unwrap());
        let mut l3p_31 = [0u8; AFS2_BLOCK_SIZE];
        if l3_31 == 0 || fs.read_fs_block(l3_31, &mut l3p_31).is_err() {
            return false;
        }
        let orig_seg0 = u64::from_le_bytes(l3p_31[0..8].try_into().unwrap());
        if orig_seg0 == 0 {
            return false;
        }
        // Zero seg0's L3 entry on disk (test-only tamper), then clear a
        // seg0 bit in a fresh txn: the absent-segment creation path
        // must self-mark its container (allocated from seg0 itself).
        l3p_31[0..8].copy_from_slice(&0u64.to_le_bytes());
        if fs.write_raw_block(l3_31, &l3p_31).is_err() {
            return false;
        }
        let mut txn31 = fs.bitmap_begin();
        let clear31 = fs.txn_clear_bit(&mut txn31, 12345);
        let container31 = fs.txn_segment_ptr(&mut txn31, 0);
        let marked31 = match container31 {
            Ok(b) if b != 0 => fs.txn_get_bit(&mut txn31, b).unwrap_or(false),
            _ => false,
        };
        drop(txn31);
        // Restore the on-disk L3 entry; nothing was committed.
        l3p_31[0..8].copy_from_slice(&orig_seg0.to_le_bytes());
        if fs.write_raw_block(l3_31, &l3p_31).is_err() {
            return false;
        }
        if clear31.is_err() || !marked31 || !fs.check_integrity().ok {
            return false;
        }
        crate::drivers::serial::println("PHASE1C31 selfmark-ok");
        // Snapshot L1 entry0 := live root block must fail the checker.
        let snap31 = match fs.create_snapshot("s31") {
            Ok(id) => id,
            Err(_) => return false,
        };
        let _ = snap31;
        let droot31 = fs
            .snap_descs
            .iter()
            .find(|d| d.id == snap31)
            .map(|d| d.bitmap_blk);
        let droot31 = match droot31 {
            Some(b) => b,
            None => return false,
        };
        let mut dl1_31 = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_fs_block(droot31, &mut dl1_31).is_err() {
            return false;
        }
        dl1_31[0..8].copy_from_slice(&fs.root_block.to_le_bytes());
        if fs.write_raw_block(droot31, &dl1_31).is_err() {
            return false;
        }
        drop(fs);
        match AegisFsV4::mount(&mut dev, 0, sectors31) {
            Ok(mut fs2) => {
                if fs2.check_integrity().ok {
                    return false;
                }
            }
            Err(_) => {
                // Mount-time rejection is also a correct fail-closed.
            }
        }
    }
    crate::drivers::serial::println("PHASE1C31 ok");

    // 32. PF-01: malformed tree leaf pointers must not be exposed as
    // file data (journal/reserved, metadata alias, unallocated);
    // legitimate sparse holes still read as zeros.
    crate::drivers::serial::println("PHASE1C32 start");
    {
        let total32 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors32 = total32 * 8;
        let mut dev = SparseRamDisk::new(sectors32);
        format_sparse_v4(&mut dev, total32);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors32) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        let pat32 = [0xA5u8; AFS2_BLOCK_SIZE];
        if fs.write_file_at_owned("leaf.bin", 0, &pat32, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("leaf.bin", 100 * AFS2_BLOCK_SIZE, &pat32, 0, 0)
                != Ok(AFS2_BLOCK_SIZE)
        {
            return false;
        }
        let lino32 = match fs.lookup("leaf.bin") {
            Some(i) => i,
            None => return false,
        };
        let mut blk32 = [0u8; AFS2_BLOCK_SIZE];
        // Legitimate sparse read: hole at block 50 reads zero.
        if fs.read_file_at(lino32, 50 * AFS2_BLOCK_SIZE, &mut blk32) != AFS2_BLOCK_SIZE
            || blk32.iter().any(|&b| b != 0)
            || fs.read_file_at(lino32, 0, &mut blk32) != AFS2_BLOCK_SIZE
            || &blk32[..] != &pat32[..]
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C32 sparse-ok");
        // Locate the leaf page/entry for logical block 0.
        let blk_idx32 = fs.inode_start + (lino32 / 32) as u64;
        let ino_off32 = ((lino32 % 32) * 128) as usize;
        let mut ipage32 = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_fs_block(blk_idx32, &mut ipage32).is_err() {
            return false;
        }
        let mut cur32 = AegisFsV4::tree_root_of(&ipage32, ino_off32);
        let mut leaf_blk32 = 0u64;
        let mut leaf_page32 = [0u8; AFS2_BLOCK_SIZE];
        let mut walk_ok32 = cur32 != 0;
        for level32 in [4u32, 3, 2, 1] {
            if !walk_ok32 || fs.read_fs_block(cur32, &mut leaf_page32).is_err() {
                walk_ok32 = false;
                break;
            }
            if level32 == 1 {
                leaf_blk32 = cur32;
                break;
            }
            let idx32 = ((0u64 >> (9 * (level32 - 1))) & 511) as usize;
            cur32 = u64::from_le_bytes(leaf_page32[idx32 * 8..idx32 * 8 + 8].try_into().unwrap());
            if cur32 == 0 {
                walk_ok32 = false;
                break;
            }
        }
        if !walk_ok32 || leaf_blk32 == 0 {
            return false;
        }
        let orig_leaf_entry32 = u64::from_le_bytes(leaf_page32[0..8].try_into().unwrap());
        if orig_leaf_entry32 == 0 {
            return false;
        }
        let mut tamper_read32 = |fs: &mut AegisFsV4, bad: u64| -> usize {
            let mut page = leaf_page32;
            page[0..8].copy_from_slice(&bad.to_le_bytes());
            if fs.write_raw_block(leaf_blk32, &page).is_err() {
                return usize::MAX;
            }
            fs.read_file_at(lino32, 0, &mut blk32)
        };
        // Journal/reserved block, metadata alias (root dir), and an
        // in-range but unallocated block must all fail closed.
        let jstart32 = fs.journal_start;
        let root32 = fs.root_block;
        if tamper_read32(&mut fs, jstart32) >= AFS2_BLOCK_SIZE {
            return false;
        }
        if tamper_read32(&mut fs, root32) >= AFS2_BLOCK_SIZE {
            return false;
        }
        if tamper_read32(&mut fs, 400_000) >= AFS2_BLOCK_SIZE {
            return false;
        }
        // Restore the leaf entry; legitimate read works again.
        if fs.write_raw_block(leaf_blk32, &leaf_page32).is_err()
            || fs.read_file_at(lino32, 0, &mut blk32) != AFS2_BLOCK_SIZE
            || &blk32[..] != &pat32[..]
        {
            return false;
        }
    }
    crate::drivers::serial::println("PHASE1C32 ok");

    // 33. PF-02: journal recovery fails safely on corrupt magic and
    // inconsistent idle state; all-zero (uninitialized) and valid
    // idle headers still mount.
    crate::drivers::serial::println("PHASE1C33 start");
    {
        let total33 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors33 = total33 * 8;
        let mut dev = SparseRamDisk::new(sectors33);
        format_sparse_v4(&mut dev, total33);
        let (jstart33, jseq33) = {
            let fs = match AegisFsV4::mount(&mut dev, 0, sectors33) {
                Ok(f) => f,
                Err(_) => return false,
            };
            (fs.journal_start, fs.journal_seq)
        };
        let jlba33 = jstart33 * AFS2_SECTORS_PER_BLOCK;
        let mut hdr33 = [0u8; AFS2_BLOCK_SIZE];
        if dev.read_blocks(jlba33, 8, &mut hdr33) != 0 {
            return false;
        }
        let orig33 = hdr33;
        // Corrupt (nonzero) magic -> mount must refuse recovery.
        hdr33[0..8].copy_from_slice(b"BADMAGIC");
        if dev.write_blocks(jlba33, 8, &hdr33) != 0 {
            return false;
        }
        if AegisFsV4::mount(&mut dev, 0, sectors33).is_ok() {
            return false;
        }
        crate::drivers::serial::println("PHASE1C33 badmagic-rejected");
        // Restore valid idle header -> mount ok again.
        if dev.write_blocks(jlba33, 8, &orig33) != 0
            || AegisFsV4::mount(&mut dev, 0, sectors33).is_err()
        {
            return false;
        }
        // Idle header with a nonzero entry count -> refuse.
        {
            let fs = match AegisFsV4::mount(&mut dev, 0, sectors33) {
                Ok(f) => f,
                Err(_) => return false,
            };
            let bad_idle = fs.encode_journal_header_any(
                jseq33,
                AFS2_JRNL_IDLE,
                &[1, 2, 3],
                0,
            );
            drop(fs);
            if dev.write_blocks(jlba33, 8, &bad_idle) != 0 {
                return false;
            }
        }
        if AegisFsV4::mount(&mut dev, 0, sectors33).is_ok() {
            return false;
        }
        crate::drivers::serial::println("PHASE1C33 badidle-rejected");
        // All-zero header (never-written journal) -> clean mount.
        let zeros33 = [0u8; AFS2_BLOCK_SIZE];
        if dev.write_blocks(jlba33, 8, &zeros33) != 0
            || AegisFsV4::mount(&mut dev, 0, sectors33).is_err()
        {
            return false;
        }
        // Valid idle header again -> mount ok.
        if dev.write_blocks(jlba33, 8, &orig33) != 0
            || AegisFsV4::mount(&mut dev, 0, sectors33).is_err()
        {
            return false;
        }
        // Legacy builder v2/v3 idle header pattern -> mount ok
        // (compatibility: builder writes u32 magic + CRC@68).
        {
            let mut legacy33 = [0u8; AFS2_BLOCK_SIZE];
            legacy33[0..4].copy_from_slice(&0x5046_534Au32.to_le_bytes());
            legacy33[8..16].copy_from_slice(&1u64.to_le_bytes());
            let lcrc33 = crc32(&legacy33[..68]);
            legacy33[68..72].copy_from_slice(&lcrc33.to_le_bytes());
            if dev.write_blocks(jlba33, 8, &legacy33) != 0
                || AegisFsV4::mount(&mut dev, 0, sectors33).is_err()
            {
                return false;
            }
        }
        crate::drivers::serial::println("PHASE1C33 legacy-ok");
        // Restore the valid idle header for cleanliness.
        if dev.write_blocks(jlba33, 8, &orig33) != 0 {
            return false;
        }
    }
    crate::drivers::serial::println("PHASE1C33 ok");

    // 34. PF-03: snapshot table semantic validation — duplicate IDs
    // and names, wrapping inode ranges, and create-time duplicate
    // names are rejected; valid tables mount normally.
    crate::drivers::serial::println("PHASE1C34 start");
    {
        let total34 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors34 = total34 * 8;
        let mut dev = SparseRamDisk::new(sectors34);
        format_sparse_v4(&mut dev, total34);
        let pa34 = [0xA1u8; AFS2_BLOCK_SIZE];
        let (tid34, orig_table34, table_blk34, slot_a34, slot_b34) = {
            let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors34) {
                Ok(f) => f,
                Err(_) => return false,
            };
            fs.read_only = false;
            if fs.write_file_at_owned("a.bin", 0, &pa34, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
                return false;
            }
            let sa = match fs.create_snapshot("alpha") {
                Ok(id) => id,
                Err(_) => return false,
            };
            // Create-time duplicate name must be rejected.
            if fs.create_snapshot("alpha").is_ok() {
                return false;
            }
            let sb34 = match fs.create_snapshot("beta") {
                Ok(id) => id,
                Err(_) => return false,
            };
            let mut table = [0u8; AFS2_BLOCK_SIZE];
            if fs.read_fs_block(fs.snap_table_block, &mut table).is_err() {
                return false;
            }
            let (mut sla, mut slb) = (usize::MAX, usize::MAX);
            for slot in 0..32usize {
                let base = slot * 128;
                if table[base + 16] == 1 {
                    let id = u64::from_le_bytes(table[base..base + 8].try_into().unwrap());
                    if id == sa {
                        sla = slot;
                    } else if id == sb34 {
                        slb = slot;
                    }
                }
            }
            if sla == usize::MAX || slb == usize::MAX {
                return false;
            }
            (fs.snap_table_block, table, fs.snap_table_block, sla, slb)
        };
        let _ = tid34;
        let blk34 = table_blk34;
        // (a) Duplicate ID: set beta's id := alpha's id -> mount refuses.
        {
            let mut t = orig_table34;
            let ba = slot_a34 * 128;
            let bb = slot_b34 * 128;
            t[bb..bb + 8].copy_from_slice(&orig_table34[ba..ba + 8]);
            if dev.write_blocks(blk34 * 8, 8, &t) != 0
                || AegisFsV4::mount(&mut dev, 0, sectors34).is_ok()
            {
                return false;
            }
        }
        crate::drivers::serial::println("PHASE1C34 dupid-rejected");
        // (b) Duplicate name: set beta's name := alpha's name -> refuse.
        {
            let mut t = orig_table34;
            let ba = slot_a34 * 128;
            let bb = slot_b34 * 128;
            t[bb + 48..bb + 72].copy_from_slice(&orig_table34[ba + 48..ba + 72]);
            t[bb + 17] = orig_table34[ba + 17];
            t[bb..bb + 8].copy_from_slice(&orig_table34[bb..bb + 8]);
            if dev.write_blocks(blk34 * 8, 8, &t) != 0
                || AegisFsV4::mount(&mut dev, 0, sectors34).is_ok()
            {
                return false;
            }
        }
        crate::drivers::serial::println("PHASE1C34 dupname-rejected");
        // (c) Wrapping inode range: inode_start near u64::MAX -> refuse.
        {
            let mut t = orig_table34;
            let bb = slot_b34 * 128;
            t[bb + 32..bb + 40].copy_from_slice(&(u64::MAX - 2).to_le_bytes());
            if dev.write_blocks(blk34 * 8, 8, &t) != 0
                || AegisFsV4::mount(&mut dev, 0, sectors34).is_ok()
            {
                return false;
            }
        }
        crate::drivers::serial::println("PHASE1C34 wrap-rejected");
        // (d) Valid table restored -> mount ok, both snapshots listed.
        if dev.write_blocks(blk34 * 8, 8, &orig_table34) != 0 {
            return false;
        }
        let fs = match AegisFsV4::mount(&mut dev, 0, sectors34) {
            Ok(f) => f,
            Err(_) => return false,
        };
        if fs.list_snapshots().len() != 2 {
            return false;
        }
    }
    crate::drivers::serial::println("PHASE1C34 ok");

    // 35. Cross-inode read alias: a leaf pointing at another file's
    // allocated data block must fail closed, never expose that
    // file's contents. Legitimate, sparse, and snapshot/COW reads
    // remain intact.
    crate::drivers::serial::println("PHASE1C35 start");
    {
        let total35 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors35 = total35 * 8;
        let mut dev = SparseRamDisk::new(sectors35);
        format_sparse_v4(&mut dev, total35);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors35) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        let pa35 = [0xA0u8; AFS2_BLOCK_SIZE];
        let pb35 = [0xB0u8; AFS2_BLOCK_SIZE];
        let pc35 = [0xC0u8; AFS2_BLOCK_SIZE];
        if fs.write_file_at_owned("a.bin", 0, &pa35, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("a.bin", 100 * AFS2_BLOCK_SIZE, &pa35, 0, 0)
                != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("b.bin", 0, &pb35, 0, 0) != Ok(AFS2_BLOCK_SIZE)
        {
            return false;
        }
        let aino35 = match fs.lookup("a.bin") {
            Some(i) => i,
            None => return false,
        };
        let bino35 = match fs.lookup("b.bin") {
            Some(i) => i,
            None => return false,
        };
        let mut blk35 = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_file_at(aino35, 0, &mut blk35) != AFS2_BLOCK_SIZE
            || &blk35[..] != &pa35[..]
            || fs.read_file_at(bino35, 0, &mut blk35) != AFS2_BLOCK_SIZE
            || &blk35[..] != &pb35[..]
            || fs.read_file_at(aino35, 50 * AFS2_BLOCK_SIZE, &mut blk35) != AFS2_BLOCK_SIZE
            || blk35.iter().any(|&b| b != 0)
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C35 legit-ok");
        // Walk logical block 0 to (leaf block, leaf page) for an inode.
        let leaf_of35 = |fs: &mut AegisFsV4, ino: u32| -> Option<(u64, [u8; AFS2_BLOCK_SIZE])> {
            let blk_idx = fs.inode_start + (ino / 32) as u64;
            let ino_off = ((ino % 32) * 128) as usize;
            let mut ipage = [0u8; AFS2_BLOCK_SIZE];
            fs.read_fs_block(blk_idx, &mut ipage).ok()?;
            let mut cur = AegisFsV4::tree_root_of(&ipage, ino_off);
            if cur == 0 {
                return None;
            }
            let mut page = [0u8; AFS2_BLOCK_SIZE];
            for level in [4u32, 3, 2, 1] {
                fs.read_fs_block(cur, &mut page).ok()?;
                if level == 1 {
                    return Some((cur, page));
                }
                cur = u64::from_le_bytes(page[0..8].try_into().unwrap());
                if cur == 0 {
                    return None;
                }
            }
            None
        };
        let (leaf_a35, page_a35) = match leaf_of35(&mut fs, aino35) {
            Some(v) => v,
            None => return false,
        };
        let (_leaf_b35, page_b35) = match leaf_of35(&mut fs, bino35) {
            Some(v) => v,
            None => return false,
        };
        let b_phys35 = u64::from_le_bytes(page_b35[0..8].try_into().unwrap());
        if b_phys35 == 0 {
            return false;
        }
        // Aliased read must fail closed (short read), exposing nothing.
        {
            let mut page = page_a35;
            page[0..8].copy_from_slice(&b_phys35.to_le_bytes());
            if fs.write_raw_block(leaf_a35, &page).is_err() {
                return false;
            }
        }
        if fs.read_file_at(aino35, 0, &mut blk35) >= AFS2_BLOCK_SIZE {
            return false;
        }
        crate::drivers::serial::println("PHASE1C35 alias-rejected");
        // Restore; legitimate reads and snapshot/COW still work.
        if fs.write_raw_block(leaf_a35, &page_a35).is_err()
            || fs.read_file_at(aino35, 0, &mut blk35) != AFS2_BLOCK_SIZE
            || &blk35[..] != &pa35[..]
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C35 restored-ok");
        let snap35 = match fs.create_snapshot("s35") {
            Ok(id) => id,
            Err(_) => return false,
        };
        // Mutate in place (plain tree overwrite): pointer pages shared
        // with the snapshot must be COW-cloned, not modified.
        if fs.write_file_at_owned("a.bin", 0, &pc35, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.read_file_at(aino35, 0, &mut blk35) != AFS2_BLOCK_SIZE
            || &blk35[..] != &pc35[..]
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C35 writeC-ok");
        if fs.restore_snapshot(snap35).is_err()
            || fs.read_file_at(aino35, 0, &mut blk35) != AFS2_BLOCK_SIZE
            || &blk35[..] != &pa35[..]
            || fs.read_file_at(aino35, 100 * AFS2_BLOCK_SIZE, &mut blk35) != AFS2_BLOCK_SIZE
            || &blk35[..] != &pa35[..]
            || !fs.check_integrity().ok
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C35 cow-ok");
    }
    crate::drivers::serial::println("PHASE1C35 ok");

    // 36. Intermediate pointer metadata aliases: L4 and L3 entries
    // pointing at metadata blocks must fail closed on read.
    crate::drivers::serial::println("PHASE1C36 start");
    {
        let total36 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors36 = total36 * 8;
        let mut dev = SparseRamDisk::new(sectors36);
        format_sparse_v4(&mut dev, total36);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors36) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        let pat36 = [0xD0u8; AFS2_BLOCK_SIZE];
        if fs.write_file_at_owned("c.bin", 0, &pat36, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
            return false;
        }
        let cino36 = match fs.lookup("c.bin") {
            Some(i) => i,
            None => return false,
        };
        let blk_idx36 = fs.inode_start + (cino36 / 32) as u64;
        let ino_off36 = ((cino36 % 32) * 128) as usize;
        let mut ipage36 = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_fs_block(blk_idx36, &mut ipage36).is_err() {
            return false;
        }
        let root36 = AegisFsV4::tree_root_of(&ipage36, ino_off36);
        let mut root_page36 = [0u8; AFS2_BLOCK_SIZE];
        if root36 == 0 || fs.read_fs_block(root36, &mut root_page36).is_err() {
            return false;
        }
        let l3_blk36 = u64::from_le_bytes(root_page36[0..8].try_into().unwrap());
        let mut l3_page36 = [0u8; AFS2_BLOCK_SIZE];
        if l3_blk36 == 0 || fs.read_fs_block(l3_blk36, &mut l3_page36).is_err() {
            return false;
        }
        let mut blk36 = [0u8; AFS2_BLOCK_SIZE];
        let root_blk36 = fs.root_block;
        let inode_blk36 = fs.inode_start;
        // L4 entry0 := root directory block (metadata alias).
        {
            let mut page = root_page36;
            page[0..8].copy_from_slice(&root_blk36.to_le_bytes());
            if fs.write_raw_block(root36, &page).is_err()
                || fs.read_file_at(cino36, 0, &mut blk36) >= AFS2_BLOCK_SIZE
            {
                return false;
            }
        }
        if fs.write_raw_block(root36, &root_page36).is_err() {
            return false;
        }
        crate::drivers::serial::println("PHASE1C36 l4-alias-rejected");
        // L3 entry0 := inode table block (metadata alias).
        {
            let mut page = l3_page36;
            page[0..8].copy_from_slice(&inode_blk36.to_le_bytes());
            if fs.write_raw_block(l3_blk36, &page).is_err()
                || fs.read_file_at(cino36, 0, &mut blk36) >= AFS2_BLOCK_SIZE
            {
                return false;
            }
        }
        if fs.write_raw_block(l3_blk36, &l3_page36).is_err()
            || fs.read_file_at(cino36, 0, &mut blk36) != AFS2_BLOCK_SIZE
            || &blk36[..] != &pat36[..]
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C36 ok");
    }

    // 37. Generation exhaustion: at u64::MAX snapshot creation fails
    // safely, leaving existing snapshots intact and restorable.
    crate::drivers::serial::println("PHASE1C37 start");
    {
        let total37 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors37 = total37 * 8;
        let mut dev = SparseRamDisk::new(sectors37);
        format_sparse_v4(&mut dev, total37);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors37) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        let pat37 = [0xE0u8; AFS2_BLOCK_SIZE];
        if fs.write_file_at_owned("g.bin", 0, &pat37, 0, 0) != Ok(AFS2_BLOCK_SIZE) {
            return false;
        }
        let keep37 = match fs.create_snapshot("keep") {
            Ok(id) => id,
            Err(_) => return false,
        };
        fs.generation = u64::MAX;
        if fs.create_snapshot("another").is_ok() {
            return false;
        }
        crate::drivers::serial::println("PHASE1C37 exhausted-rejected");
        // Existing snapshot intact: still listed, restorable, checker ok.
        let gino37 = match fs.lookup("g.bin") {
            Some(i) => i,
            None => return false,
        };
        let mut blk37 = [0u8; AFS2_BLOCK_SIZE];
        if fs.list_snapshots().len() != 1
            || fs.restore_snapshot(keep37).is_err()
            || fs.read_file_at(gino37, 0, &mut blk37) != AFS2_BLOCK_SIZE
            || &blk37[..] != &pat37[..]
            || !fs.check_integrity().ok
        {
            return false;
        }
    }
    crate::drivers::serial::println("PHASE1C37 ok");

    // 38. Snapshot COW lifecycle: two snapshots at different
    // generations, in-place overwrites (plain tree writes), append,
    // deep sparse write, truncate; every generation restores its
    // exact contents independently and repeatedly.
    crate::drivers::serial::println("PHASE1C38 start");
    {
        let total38 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors38 = total38 * 8;
        let mut dev = SparseRamDisk::new(sectors38);
        format_sparse_v4(&mut dev, total38);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors38) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        let (pa38, pb38, pc38, pd38) = (
            [0xA1u8; AFS2_BLOCK_SIZE],
            [0xB2u8; AFS2_BLOCK_SIZE],
            [0xC3u8; AFS2_BLOCK_SIZE],
            [0xD4u8; AFS2_BLOCK_SIZE],
        );
        let (pa2_38, pb2_38, pa3_38, pa9_38) = (
            [0xA2u8; AFS2_BLOCK_SIZE],
            [0xB3u8; AFS2_BLOCK_SIZE],
            [0xA3u8; AFS2_BLOCK_SIZE],
            [0xA9u8; AFS2_BLOCK_SIZE],
        );
        let ps38 = [0x51u8; AFS2_BLOCK_SIZE];
        let ph38 = [0x48u8; AFS2_BLOCK_SIZE];
        let huge38 = 200_000_000usize;
        if fs.write_file_at_owned("m.bin", 0, &pa38, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("m.bin", AFS2_BLOCK_SIZE, &pb38, 0, 0)
                != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("m.bin", 2 * AFS2_BLOCK_SIZE, &pc38, 0, 0)
                != Ok(AFS2_BLOCK_SIZE)
        {
            return false;
        }
        let snap38a = match fs.create_snapshot("gena") {
            Ok(id) => id,
            Err(_) => return false,
        };
        // In-place overwrites + append + sparse writes (shallow + deep).
        if fs.write_file_at_owned("m.bin", 0, &pa2_38, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("m.bin", AFS2_BLOCK_SIZE, &pb2_38, 0, 0)
                != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("m.bin", 3 * AFS2_BLOCK_SIZE, &pd38, 0, 0)
                != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("m.bin", 100 * AFS2_BLOCK_SIZE, &ps38, 0, 0)
                != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("m.bin", huge38 * AFS2_BLOCK_SIZE, &ph38, 0, 0)
                != Ok(AFS2_BLOCK_SIZE)
        {
            return false;
        }
        let snap38b = match fs.create_snapshot("genb") {
            Ok(id) => id,
            Err(_) => return false,
        };
        crate::drivers::serial::println("PHASE1C38 snaps-ok");
        // Live mutations after genb: in-place overwrite + truncate.
        if fs.write_file_at_owned("m.bin", 0, &pa3_38, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.truncate_file("m.bin", 2 * AFS2_BLOCK_SIZE).is_err()
        {
            return false;
        }
        let mino38 = match fs.lookup("m.bin") {
            Some(i) => i,
            None => return false,
        };
        let mut blk38 = [0u8; AFS2_BLOCK_SIZE];
        let rd38 = |fs: &mut AegisFsV4, ino: u32, logical: usize, expect: &[u8; AFS2_BLOCK_SIZE]| -> bool {
            let mut b = [0u8; AFS2_BLOCK_SIZE];
            fs.read_file_at(ino, logical * AFS2_BLOCK_SIZE, &mut b) == AFS2_BLOCK_SIZE
                && &b[..] == &expect[..]
        };
        if !rd38(&mut fs, mino38, 0, &pa3_38) || !rd38(&mut fs, mino38, 1, &pb2_38) {
            return false;
        }
        crate::drivers::serial::println("PHASE1C38 live-ok");
        // Restore genb: its exact contents, incl. deep sparse block.
        if fs.restore_snapshot(snap38b).is_err()
            || !rd38(&mut fs, mino38, 0, &pa2_38)
            || !rd38(&mut fs, mino38, 1, &pb2_38)
            || !rd38(&mut fs, mino38, 2, &pc38)
            || !rd38(&mut fs, mino38, 3, &pd38)
            || !rd38(&mut fs, mino38, 100, &ps38)
            || !rd38(&mut fs, mino38, huge38, &ph38)
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C38 genb-ok");
        // Restore gena independently; block 3 is a hole there.
        if fs.restore_snapshot(snap38a).is_err()
            || !rd38(&mut fs, mino38, 0, &pa38)
            || !rd38(&mut fs, mino38, 1, &pb38)
            || !rd38(&mut fs, mino38, 2, &pc38)
            || fs.get_file_size(mino38) != Some(3 * AFS2_BLOCK_SIZE)
            || fs.read_file_at(mino38, 3 * AFS2_BLOCK_SIZE, &mut blk38) != 0
            || !fs.check_integrity().ok
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C38 gena-ok");
        // Mutate again in place; gena still restores identically.
        if fs.write_file_at_owned("m.bin", 0, &pa9_38, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.restore_snapshot(snap38a).is_err()
            || !rd38(&mut fs, mino38, 0, &pa38)
            || fs.delete_snapshot(snap38b).is_err()
            || fs.reclaim_orphan_blocks().is_err()
            || fs.restore_snapshot(snap38a).is_err()
            || !rd38(&mut fs, mino38, 0, &pa38)
            || !rd38(&mut fs, mino38, 1, &pb38)
            || !fs.check_integrity().ok
        {
            return false;
        }
        // Delete the last snapshot; live contents survive reclaim.
        if fs.delete_snapshot(snap38a).is_err()
            || fs.reclaim_orphan_blocks().is_err()
            || !rd38(&mut fs, mino38, 0, &pa38)
            || !fs.check_integrity().ok
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C38 lifecycle-ok");
    }
    crate::drivers::serial::println("PHASE1C38 ok");

    // 39. Prune COW: truncating a snapshotted tree file to a partial
    // boundary must not mutate shared pointer pages; restoring the
    // snapshot recovers the full original contents.
    crate::drivers::serial::println("PHASE1C39 start");
    {
        let total39 = PFS4_MAX_VOLUME_BLOCKS;
        let sectors39 = total39 * 8;
        let mut dev = SparseRamDisk::new(sectors39);
        format_sparse_v4(&mut dev, total39);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, sectors39) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        let pats39: [[u8; AFS2_BLOCK_SIZE]; 6] = [
            [0x10u8; AFS2_BLOCK_SIZE],
            [0x11u8; AFS2_BLOCK_SIZE],
            [0x12u8; AFS2_BLOCK_SIZE],
            [0x13u8; AFS2_BLOCK_SIZE],
            [0x14u8; AFS2_BLOCK_SIZE],
            [0x15u8; AFS2_BLOCK_SIZE],
        ];
        for (i, p) in pats39.iter().enumerate() {
            if fs.write_file_at_owned("p.bin", i * AFS2_BLOCK_SIZE, p, 0, 0)
                != Ok(AFS2_BLOCK_SIZE)
            {
                return false;
            }
        }
        let snap39 = match fs.create_snapshot("keep39") {
            Ok(id) => id,
            Err(_) => return false,
        };
        let pino39 = match fs.lookup("p.bin") {
            Some(i) => i,
            None => return false,
        };
        // Truncate into the middle of block 2 (partial-boundary prune).
        let new_size39 = 2 * AFS2_BLOCK_SIZE + 10;
        if fs.truncate_file("p.bin", new_size39).is_err()
            || fs.get_file_size(pino39) != Some(new_size39)
        {
            return false;
        }
        let mut blk39 = [0u8; AFS2_BLOCK_SIZE];
        if fs.read_file_at(pino39, 0, &mut blk39) != AFS2_BLOCK_SIZE
            || &blk39[..] != &pats39[0][..]
            || fs.read_file_at(pino39, AFS2_BLOCK_SIZE, &mut blk39) != AFS2_BLOCK_SIZE
            || &blk39[..] != &pats39[1][..]
            || fs.read_file_at(pino39, 2 * AFS2_BLOCK_SIZE, &mut blk39[..10]) != 10
            || &blk39[..10] != &pats39[2][..10]
            || fs.read_file_at(pino39, new_size39, &mut blk39[..1]) != 0
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C39 truncated-ok");
        // Restore: full original contents recovered despite prune.
        if fs.restore_snapshot(snap39).is_err()
            || fs.get_file_size(pino39) != Some(6 * AFS2_BLOCK_SIZE)
        {
            return false;
        }
        for (i, p) in pats39.iter().enumerate() {
            if fs.read_file_at(pino39, i * AFS2_BLOCK_SIZE, &mut blk39) != AFS2_BLOCK_SIZE
                || &blk39[..] != &p[..]
            {
                return false;
            }
        }
        if !fs.check_integrity().ok
            || fs.delete_snapshot(snap39).is_err()
            || fs.reclaim_orphan_blocks().is_err()
            || !fs.check_integrity().ok
        {
            return false;
        }
        for (i, p) in pats39.iter().enumerate() {
            if fs.read_file_at(pino39, i * AFS2_BLOCK_SIZE, &mut blk39) != AFS2_BLOCK_SIZE
                || &blk39[..] != &p[..]
            {
                return false;
            }
        }
    }
    crate::drivers::serial::println("PHASE1C39 ok");

    // 40. Legacy table COW (v3): overwriting blocks reached through the
    // single/double-indirect tables of a snapshotted legacy file must
    // not mutate the shared table blocks; restoring the snapshot
    // recovers the original contents at direct, indirect and
    // double-indirect positions alike.
    crate::drivers::serial::println("PHASE1C40 start");
    {
        let total40_blocks = 8192usize;
        let total40_bytes = total40_blocks * AFS2_BLOCK_SIZE;
        let mut backing40 = match crate::mm::pmm::PageBuffer::new(total40_bytes) {
            Some(b) => b,
            None => return false,
        };
        format_test_volume(&mut backing40);
        let journal40 = (total40_blocks - 8) as u32;
        backing40[24..28].copy_from_slice(&(total40_blocks as u32).to_le_bytes());
        backing40[28..32].copy_from_slice(&(journal40 - AFS2_FIRST_DATA_BLOCK).to_le_bytes());
        backing40[60..64].copy_from_slice(&journal40.to_le_bytes());
        backing40[64..68].copy_from_slice(&8u32.to_le_bytes());
        let crc = crc32(&backing40[..AFS2_SUPERBLOCK_CRC_OFFSET]);
        backing40[AFS2_SUPERBLOCK_CRC_OFFSET..AFS2_SUPERBLOCK_CRC_OFFSET + 4]
            .copy_from_slice(&crc.to_le_bytes());
        let bm40 = AFS2_BLOCK_SIZE;
        for b in 24..32u32 {
            backing40[bm40 + (b / 8) as usize] &= !(1 << ((b % 8) as u8));
        }
        for b in journal40..(total40_blocks as u32) {
            backing40[bm40 + (b / 8) as usize] |= 1 << ((b % 8) as u8);
        }
        let mut dev = FaultRamDisk::new(&mut backing40);
        let mut fs = match AegisFsV4::mount(&mut dev, 0, (total40_bytes / AFS2_SECTOR_SIZE) as u64) {
            Ok(f) => f,
            Err(_) => return false,
        };
        fs.read_only = false;
        if fs.version != 2 || fs.upgrade_to_v3().is_err() || fs.version != 3 {
            return false;
        }
        let (pdir, pind, pdbl) = (
            [0xD0u8; AFS2_BLOCK_SIZE],
            [0xD1u8; AFS2_BLOCK_SIZE],
            [0xD2u8; AFS2_BLOCK_SIZE],
        );
        let (ndir, nind, ndbl) = (
            [0xE0u8; AFS2_BLOCK_SIZE],
            [0xE1u8; AFS2_BLOCK_SIZE],
            [0xE2u8; AFS2_BLOCK_SIZE],
        );
        let single_logical = AFS2_DIRECT_BLOCKS;
        let double_logical = AFS2_SINGLE_END;
        if fs.write_file_at_owned("big.bin", 0, &pdir, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("big.bin", single_logical * AFS2_BLOCK_SIZE, &pind, 0, 0)
                != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("big.bin", double_logical * AFS2_BLOCK_SIZE, &pdbl, 0, 0)
                != Ok(AFS2_BLOCK_SIZE)
        {
            return false;
        }
        let snap40 = match fs.create_snapshot("base40") {
            Ok(id) => id,
            Err(_) => return false,
        };
        let ino40 = match fs.lookup("big.bin") {
            Some(i) => i,
            None => return false,
        };
        let rd40 = |fs: &mut AegisFsV4, ino: u32, logical: usize, expect: &[u8; AFS2_BLOCK_SIZE]| -> bool {
            let mut b = [0u8; AFS2_BLOCK_SIZE];
            fs.read_file_at(ino, logical * AFS2_BLOCK_SIZE, &mut b) == AFS2_BLOCK_SIZE
                && &b[..] == &expect[..]
        };
        // Live overwrites at direct, indirect and double-indirect positions.
        if fs.write_file_at_owned("big.bin", 0, &ndir, 0, 0) != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("big.bin", single_logical * AFS2_BLOCK_SIZE, &nind, 0, 0)
                != Ok(AFS2_BLOCK_SIZE)
            || fs.write_file_at_owned("big.bin", double_logical * AFS2_BLOCK_SIZE, &ndbl, 0, 0)
                != Ok(AFS2_BLOCK_SIZE)
            || !rd40(&mut fs, ino40, 0, &ndir)
            || !rd40(&mut fs, ino40, single_logical, &nind)
            || !rd40(&mut fs, ino40, double_logical, &ndbl)
        {
            return false;
        }
        crate::drivers::serial::println("PHASE1C40 live-ok");
        // Restore: original contents at all three positions.
        if fs.restore_snapshot(snap40).is_err()
            || !rd40(&mut fs, ino40, 0, &pdir)
            || !rd40(&mut fs, ino40, single_logical, &pind)
            || !rd40(&mut fs, ino40, double_logical, &pdbl)
            || !fs.check_integrity().ok
        {
            crate::drivers::serial::println("PHASE1C40 restore-bad");
            return false;
        }
        crate::drivers::serial::println("PHASE1C40 restored-ok");
    }
    crate::drivers::serial::println("PHASE1C40 ok");
    true
}
        

}

#[cfg(feature = "fs-selftest")]
pub use journal_fault_tests::run_journal_fault_tests;
