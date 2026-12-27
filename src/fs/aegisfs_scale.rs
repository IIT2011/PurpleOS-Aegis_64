//! AegisFS v4 Billion-Scale Extensions:
//! 1. **Sparse 3-Level CoW Inode Tree** (`512^3 * 32 = 4,294,967,296` inodes — full `u32` space):
//!    Allocates 4 KiB inode leaf blocks lazily on demand with zero contiguous-space
//!    requirements and O(1) CoW snapshot root cloning (ZFS dnode / NTFS $MFT style).
//! 2. **O(1) Free-Inode Allocator** with free-list recycling + monotonic cursor (never
//!    linearly scans millions of inodes).
//! 3. **Hashed Directory Lookup Index** (FNV-1a 64-bit bucketed cache) so `lookup()`
//!    resolves paths in O(1) instead of O(N) linear directory-chain scans.
//!
//! Zero `unsafe`, zero `unwrap()`.

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::fs::aegisfs_v4::AFS2_BLOCK_SIZE;
use crate::sync::Spinlock;

/// 32 inodes (128 bytes each) per 4 KiB inode leaf block.
pub const INODES_PER_LEAF: u64 = 32;
/// 512 u64 block pointers per 4 KiB internal tree node.
pub const PTRS_PER_NODE: u64 = (AFS2_BLOCK_SIZE / 8) as u64;
/// Maximum addressable inodes in a 3-level 512-way CoW inode tree:
/// `512 * 512 * 512 * 32 = 4,294,967,296` (full `u32` inode space).
pub const MAX_SPARSE_INODES: u64 = PTRS_PER_NODE * PTRS_PER_NODE * PTRS_PER_NODE * INODES_PER_LEAF;

/// Coordinates of an inode inside the 3-level CoW inode tree.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct InodeTreeCoords {
    pub l1_idx: usize,
    pub l2_idx: usize,
    pub l3_idx: usize,
    pub slot_in_leaf: usize,
    pub byte_offset: usize,
}

/// Compute exact 3-level tree indices and leaf byte offset for any `u32` inode ID
/// (0 .. 4,294,967,295) in O(1) with zero division overflow.
#[inline]
pub fn inode_tree_coords(ino: u32) -> InodeTreeCoords {
    let leaf_index = (ino as u64) / INODES_PER_LEAF;
    let slot_in_leaf = ((ino as u64) % INODES_PER_LEAF) as usize;
    let l3_idx = (leaf_index % PTRS_PER_NODE) as usize;
    let l2_idx = ((leaf_index / PTRS_PER_NODE) % PTRS_PER_NODE) as usize;
    let l1_idx = ((leaf_index / (PTRS_PER_NODE * PTRS_PER_NODE)) % PTRS_PER_NODE) as usize;
    InodeTreeCoords {
        l1_idx,
        l2_idx,
        l3_idx,
        slot_in_leaf,
        byte_offset: slot_in_leaf * 128,
    }
}

/// FNV-1a 64-bit hash for O(1) directory path indexing.
#[inline]
pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Entry stored in the hashed directory lookup index.
#[derive(Clone, Debug)]
struct DirIndexEntry {
    name: String,
    inode: u32,
}

struct ScaleIndexState {
    /// Generation/root_block tag so remounts or snapshot restores auto-invalidate.
    root_tag: u64,
    /// `fnv1a_64(clean_path) -> Vec<(path, inode)>` (handles hash collisions cleanly).
    buckets: BTreeMap<u64, Vec<DirIndexEntry>>,
    /// Recycled freed inode IDs for O(1) reuse.
    free_inodes: Vec<u32>,
    /// Next high-water inode ID for O(1) allocation.
    next_ino_hint: u32,
    /// Optional on-disk CoW inode tree root block (0 = legacy contiguous inode table).
    inode_tree_root: u64,
}

impl ScaleIndexState {
    const fn new() -> Self {
        Self {
            root_tag: 0,
            buckets: BTreeMap::new(),
            free_inodes: Vec::new(),
            next_ino_hint: 2,
            inode_tree_root: 0,
        }
    }
}

static SCALE_INDEX: Spinlock<ScaleIndexState> = Spinlock::new(ScaleIndexState::new());
static DIR_INDEX_HITS: AtomicU64 = AtomicU64::new(0);
static DIR_INDEX_MISSES: AtomicU64 = AtomicU64::new(0);

/// Maximum cached entries in the hashed directory index before bounded eviction.
pub const MAX_DIR_INDEX_ENTRIES: usize = 65_536;

#[derive(Copy, Clone, Debug, Default)]
pub struct ScaleStats {
    pub max_sparse_inodes: u64,
    pub dir_index_hits: u64,
    pub dir_index_misses: u64,
    pub indexed_buckets: usize,
    pub recycled_free_inodes: usize,
    pub next_ino_hint: u32,
    pub inode_tree_root: u64,
}

/// Reset the directory index and free-inode hint (called on mount / snapshot restore).
pub fn invalidate_all(root_tag: u64) {
    let mut st = SCALE_INDEX.lock();
    st.root_tag = root_tag;
    st.buckets.clear();
    st.free_inodes.clear();
    st.next_ino_hint = 2;
    st.inode_tree_root = 0;
}

/// O(1) hashed directory lookup. Returns `Some(inode)` on hit.
pub fn dir_index_lookup(root_tag: u64, clean_path: &str) -> Option<u32> {
    let st = SCALE_INDEX.lock();
    if st.root_tag != root_tag {
        return None;
    }
    let h = fnv1a_64(clean_path.as_bytes());
    if let Some(bucket) = st.buckets.get(&h) {
        for entry in bucket {
            if entry.name == clean_path {
                DIR_INDEX_HITS.fetch_add(1, Ordering::Relaxed);
                return Some(entry.inode);
            }
        }
    }
    DIR_INDEX_MISSES.fetch_add(1, Ordering::Relaxed);
    None
}

/// Insert or update a `(clean_path -> inode)` mapping in the hashed directory index.
pub fn dir_index_insert(root_tag: u64, clean_path: &str, inode: u32) {
    let mut st = SCALE_INDEX.lock();
    if st.root_tag != root_tag {
        st.root_tag = root_tag;
        st.buckets.clear();
    }
    if st.buckets.len() >= MAX_DIR_INDEX_ENTRIES {
        // Bounded memory: drop the lowest-hash bucket when full.
        if let Some((&k, _)) = st.buckets.iter().next() {
            st.buckets.remove(&k);
        }
    }
    let h = fnv1a_64(clean_path.as_bytes());
    let bucket = st.buckets.entry(h).or_default();
    for entry in bucket.iter_mut() {
        if entry.name == clean_path {
            entry.inode = inode;
            return;
        }
    }
    bucket.push(DirIndexEntry {
        name: String::from(clean_path),
        inode,
    });
    if inode >= st.next_ino_hint && inode < u32::MAX {
        st.next_ino_hint = inode.saturating_add(1);
    }
}

/// Remove a path from the hashed directory index (on delete or rename).
pub fn dir_index_remove(root_tag: u64, clean_path: &str) {
    let mut st = SCALE_INDEX.lock();
    if st.root_tag != root_tag {
        return;
    }
    let h = fnv1a_64(clean_path.as_bytes());
    if let Some(bucket) = st.buckets.get_mut(&h) {
        bucket.retain(|e| e.name != clean_path);
        if bucket.is_empty() {
            st.buckets.remove(&h);
        }
    }
}

/// Push a freed inode ID into the O(1) free-inode recycling list.
pub fn recycle_inode(ino: u32) {
    if ino < 2 {
        return;
    }
    let mut st = SCALE_INDEX.lock();
    if st.free_inodes.len() < 4096 && !st.free_inodes.contains(&ino) {
        st.free_inodes.push(ino);
    }
}

/// Pop a recycled inode ID in O(1), or return the current high-water hint.
pub fn pop_recycled_inode() -> Option<u32> {
    let mut st = SCALE_INDEX.lock();
    st.free_inodes.pop()
}

/// Get the current O(1) scan start hint for free-inode allocation.
pub fn next_inode_hint() -> u32 {
    SCALE_INDEX.lock().next_ino_hint.max(2)
}

/// Advance the high-water free-inode hint.
pub fn set_inode_hint(next: u32) {
    let mut st = SCALE_INDEX.lock();
    st.next_ino_hint = next.max(2);
}

/// Record the active CoW sparse inode tree root block (0 = contiguous table).
pub fn set_inode_tree_root(root_blk: u64) {
    SCALE_INDEX.lock().inode_tree_root = root_blk;
}

/// Returns live billion-scale telemetry.
pub fn stats() -> ScaleStats {
    let st = SCALE_INDEX.lock();
    ScaleStats {
        max_sparse_inodes: MAX_SPARSE_INODES,
        dir_index_hits: DIR_INDEX_HITS.load(Ordering::Relaxed),
        dir_index_misses: DIR_INDEX_MISSES.load(Ordering::Relaxed),
        indexed_buckets: st.buckets.len(),
        recycled_free_inodes: st.free_inodes.len(),
        next_ino_hint: st.next_ino_hint,
        inode_tree_root: st.inode_tree_root,
    }
}

/// End-to-end live kernel verification suite for AegisFS v4:
/// tests LRU cache, VFS security (xattr/ACL/symlink/AEAD), O(1) CoW reflinks,
/// snapshots + pinned-space + auto-reclaim, dynamic inode growth, multi-block
/// chained directories + 240B filenames + O(1) hash lookup, and 4.29B sparse
/// CoW inode tree upgrade on the real mounted AegisFS v4 disk.
pub fn run_live_v4_verification() -> bool {
    let mut all_ok = true;
    crate::kprintln!("=== AegisFS v4 Live Runtime Verification ===");
    crate::kernel::storage::set_read_write(true);

    // 1. Ensure RW mount and test Block Cache + CoW Reflink + Snapshots + Dynamic Growth + Sparse Tree
    let fs_res = crate::kernel::storage::with_fs(|fs| -> bool {
        let mut ok = true;
        if fs.read_only {
            fs.read_only = false;
        }

        // [1] LRU Block Cache
        if let Err(e) = fs.touch("v4_cache_test.txt") { crate::kprintln!("    touch err: {}", e); }
        let _ = fs.write_file_at("v4_cache_test.txt", 0, b"CACHE_HELLO_V4");
        let mut buf = [0u8; 32];
        if let Some(ino) = fs.lookup("v4_cache_test.txt") {
            let n1 = fs.read_file_at(ino, 0, &mut buf);
            let n2 = fs.read_file_at(ino, 0, &mut buf);
            let st = crate::fs::aegisfs_cache::stats();
            let pass = n1 == 14 && n2 == 14 && &buf[..14] == b"CACHE_HELLO_V4" && st.hits > 0;
            crate::kprintln!(
                "[{}] 1. LRU Block Cache (hits={}, misses={}, entries={})",
                if pass { "PASS" } else { "FAIL" },
                st.hits,
                st.misses,
                st.cached_entries
            );
            ok &= pass;
        } else {
            crate::kprintln!("[FAIL] 1. LRU Block Cache (lookup failed)");
            ok = false;
        }

        // [2] O(1) CoW Reflink + CoW Divergence
        let _ = fs.touch("rl_src.bin");
        let _ = fs.write_file_at("rl_src.bin", 0, b"ORIGINAL_DATA_1234");
        let rl_ok = match fs.reflink_file("rl_src.bin", "rl_dst.bin") {
            Ok(sz) if sz == 18 => {
                let mut b_src = [0u8; 18];
                let mut b_dst = [0u8; 18];
                let i_dst = fs.lookup("rl_dst.bin").unwrap_or(0);
                let n_pre = fs.read_file_at(i_dst, 0, &mut b_dst);
                let _ = fs.write_file_at("rl_dst.bin", 0, b"DIVERGED_COW_9999!");
                let i_src = fs.lookup("rl_src.bin").unwrap_or(0);
                let n_src = fs.read_file_at(i_src, 0, &mut b_src);
                let n_dst = fs.read_file_at(i_dst, 0, &mut b_dst);
                let fsck = fs.check_integrity();
                n_pre == 18
                    && n_src == 18
                    && &b_src == b"ORIGINAL_DATA_1234"
                    && n_dst == 18
                    && &b_dst == b"DIVERGED_COW_9999!"
                    && fsck.ok
            }
            _ => false,
        };
        crate::kprintln!(
            "[{}] 2. O(1) CoW Reflink & Divergence + fsck",
            if rl_ok { "PASS" } else { "FAIL" }
        );
        ok &= rl_ok;

        // [3] Snapshots + Pinned Space + Non-Destructive Restore + Auto-Reclaim
        let snap_ok = match fs.create_snapshot("v4_live_snap") {
            Ok(sid) => {
                let _ = fs.write_file_at("rl_src.bin", 0, b"POST_SNAP_MUTATED!");
                let pinned = fs.snapshot_pinned_blocks().unwrap_or(0);
                let alloc_free = fs.allocatable_free_blocks().unwrap_or(0);
                let pinned_ok = pinned > 0 && alloc_free <= fs.free_blocks;
                let rest_ok = fs.restore_snapshot(sid).is_ok();
                let mut check_buf = [0u8; 18];
                let i_src = fs.lookup("rl_src.bin").unwrap_or(0);
                let n_rest = fs.read_file_at(i_src, 0, &mut check_buf);
                let del_ok = fs.delete_snapshot(sid).is_ok();
                let pinned_after = fs.snapshot_pinned_blocks().unwrap_or(999);
                let fsck = fs.check_integrity();
                crate::kprintln!(
                    "    snap_id={} pinned_before={} pinned_after={} alloc_free={} fsck={}",
                    sid,
                    pinned,
                    pinned_after,
                    alloc_free,
                    fsck.ok
                );
                pinned_ok
                    && rest_ok
                    && n_rest == 18
                    && &check_buf == b"ORIGINAL_DATA_1234"
                    && del_ok
                    && pinned_after == 0
                    && fsck.ok
            }
            Err(e) => {
                crate::kprintln!("    create_snapshot err: {}", e);
                false
            }
        };
        crate::kprintln!(
            "[{}] 3. Snapshots + Pinned Accounting + Restore + Auto-Reclaim",
            if snap_ok { "PASS" } else { "FAIL" }
        );
        ok &= snap_ok;

        // [4] Dynamic Inode Table Growth (256 -> 512)
        let before_inodes = fs.max_inodes();
        let grow_ok = match fs.grow_inode_table_v4() {
            Ok(after_inodes) => {
                let fsck = fs.check_integrity();
                crate::kprintln!(
                    "    inodes: {} -> {} fsck={}",
                    before_inodes,
                    after_inodes,
                    fsck.ok
                );
                after_inodes == before_inodes * 2 && fsck.ok
            }
            Err(e) => {
                crate::kprintln!("    grow_inode_table_v4 err: {}", e);
                false
            }
        };
        crate::kprintln!(
            "[{}] 4. Dynamic Inode Table Growth",
            if grow_ok { "PASS" } else { "FAIL" }
        );
        ok &= grow_ok;

        // [5] Dynamic Multi-Block Chained Directory + 100B+ Filenames + O(1) Hashed Lookup
        let mut chain_ok = true;
        let mut last_name = String::new();
        for idx in 0..46u32 {
            let mut name = String::from("aegisfs_v4_dynamic_chained_directory_long_filename_verification_entry_block_overflow_test_");
            let d1 = (b'0' + ((idx / 10) % 10) as u8) as char;
            let d0 = (b'0' + (idx % 10) as u8) as char;
            name.push(d1);
            name.push(d0);
            if fs.touch(&name).is_err() {
                chain_ok = false;
                break;
            }
            last_name = name;
        }
        let lookup_last = fs.lookup(&last_name).is_some();
        let sc_stats = stats();
        let dir_pass = chain_ok && lookup_last && sc_stats.dir_index_hits > 0;
        crate::kprintln!(
            "[{}] 5. Multi-Block Chained Directory + Long Names + O(1) Hash Index (hits={}, buckets={})",
            if dir_pass { "PASS" } else { "FAIL" },
            sc_stats.dir_index_hits,
            sc_stats.indexed_buckets
        );
        ok &= dir_pass;

        // [6] Billion-Scale Sparse CoW Inode Tree (4,294,967,296 inodes)
        let sparse_ok = match fs.enable_sparse_inode_tree_v4() {
            Ok(root_blk) => {
                let cap = fs.max_inodes();
                let slot_ok = matches!(fs.resolve_inode_slot(1), Ok(Some(_)));
                crate::kprintln!(
                    "    sparse_root={} max_inodes={} resolve_root_inode={}",
                    root_blk,
                    cap,
                    slot_ok
                );
                root_blk > 0 && cap == u32::MAX && slot_ok
            }
            Err(e) => {
                crate::kprintln!("    enable_sparse_inode_tree_v4 err: {}", e);
                false
            }
        };
        crate::kprintln!(
            "[{}] 6. Billion-Scale Sparse CoW Inode Tree (4.29B inodes)",
            if sparse_ok { "PASS" } else { "FAIL" }
        );
        ok &= sparse_ok;
        ok
    });
    all_ok &= fs_res.unwrap_or(false);

    // [7] VFS Security Extensions (Xattrs, Symlinks, ChaCha20-Poly1305 AEAD)
    let key = [0x42u8; 32];
    let bad_key = [0x99u8; 32];
    let sec_xattr = crate::fs::vfs::setxattr("/v4_cache_test.txt", "user.tag", b"purple").is_ok()
        && crate::fs::vfs::getxattr("/v4_cache_test.txt", "user.tag").as_deref() == Some(b"purple");
    let sec_sym = crate::fs::vfs::symlink("/v4_link", "/v4_cache_test.txt").is_ok()
        && crate::fs::vfs::readlink("/v4_link").as_deref() == Some("/v4_cache_test.txt");
    let sec_aead = crate::fs::vfs::write_encrypted("/v4_secret.bin", &key, b"TOP_SECRET_AEAD_PAYLOAD").is_ok()
        && crate::fs::vfs::read_encrypted("/v4_secret.bin", &key).ok().as_deref() == Some(b"TOP_SECRET_AEAD_PAYLOAD")
        && crate::fs::vfs::read_encrypted("/v4_secret.bin", &bad_key).is_err();
    let sec_ok = sec_xattr && sec_sym && sec_aead;
    crate::kprintln!(
        "[{}] 7. VFS Security (xattr={}, symlink={}, aead={})",
        if sec_ok { "PASS" } else { "FAIL" },
        sec_xattr,
        sec_sym,
        sec_aead
    );
    all_ok &= sec_ok;

    // [8] Fix #1: On-Disk Security Metadata Persistence (ACLs, xattrs, symlinks survive RAM wipe/remount)
    let _ = crate::fs::vfs::set_acl(
        "/v4_cache_test.txt",
        crate::fs::aegisfs_security::AclSubject::Uid(1001),
        0,
        crate::fs::aegisfs_security::PERM_READ | crate::fs::aegisfs_security::PERM_WRITE,
    );
    let persist_ok = crate::kernel::storage::with_fs(|fs| {
        let flushed = fs.flush_security_metadata_v4().is_ok();
        let ino = fs.lookup("v4_cache_test.txt").unwrap_or(0) as u64;
        crate::fs::aegisfs_security::clear_security_table();
        let wiped = crate::fs::aegisfs_security::getxattr(ino, "user.tag").is_none();
        let reloaded = fs.load_security_metadata_v4().unwrap_or(0) > 0;
        let xattr_back = crate::fs::aegisfs_security::getxattr(ino, "user.tag").as_deref() == Some(b"purple");
        let acl_deny_back = !crate::fs::aegisfs_security::check_access(
            ino,
            1001,
            1001,
            crate::fs::aegisfs_security::PERM_READ,
        );
        let sym_ino = fs.lookup("v4_link").unwrap_or(0) as u64;
        let sym_back = crate::fs::aegisfs_security::readlink(sym_ino).as_deref() == Some("/v4_cache_test.txt");
        let fsck = fs.check_integrity();
        crate::kprintln!(
            "    sec_blk={} wiped={} reloaded={} xattr={} acl_deny={} sym={} fsck={} err={}",
            fs.sec_meta_block,
            wiped,
            reloaded,
            xattr_back,
            acl_deny_back,
            sym_back,
            fsck.ok,
            fsck.first_error
        );
        flushed && wiped && reloaded && xattr_back && acl_deny_back && sym_back && fsck.ok
    }).unwrap_or(false);
    crate::kprintln!(
        "[{}] 8. On-Disk Security Metadata Persistence (ACLs/xattrs/symlinks)",
        if persist_ok { "PASS" } else { "FAIL" }
    );
    all_ok &= persist_ok;

    // [9] Fix #2: Per-Block Data Checksums + On-Disk Persistence + 1-Bit Bit-Rot Detection
    let csum_ok = crate::kernel::storage::with_fs(|fs| {
        let _ = fs.write_file_at("csum_unenc.txt", 0, b"UNENCRYPTED_CHECKSUMMED_DATA_BLOCK_V4");
        let flushed = fs.flush_data_checksums_v4().is_ok();
        crate::fs::aegisfs_csum::clear_checksums();
        let reloaded = fs.load_data_checksums_v4().unwrap_or(0) > 0;
        let ino = fs.lookup("csum_unenc.txt").unwrap_or(0);
        let mut rbuf = [0u8; 37];
        let n = fs.read_file_at(ino, 0, &mut rbuf);
        let read_ok = n == 37 && &rbuf == b"UNENCRYPTED_CHECKSUMMED_DATA_BLOCK_V4";
        // Simulate 1-bit silent bit-rot on a tracked block and verify fail-closed rejection
        let tracked = crate::fs::aegisfs_csum::snapshot_entries();
        let mut bitrot_caught = false;
        if let Some(&(blk, _)) = tracked.first() {
            if let Some(mut page_buf) = crate::mm::pmm::PageBuffer::new(4096) {
                if let Ok(page) = <&mut [u8; 4096]>::try_from(&mut *page_buf) {
                    if fs.read_fs_block(blk, page).is_ok() {
                        page[0] ^= 0x01; // flip 1 bit
                        bitrot_caught = crate::fs::aegisfs_csum::verify_block_checksum(blk, page).is_err();
                    }
                }
            }
        }
        let (v_ok, v_bad, v_cnt) = crate::fs::aegisfs_csum::checksum_stats();
        let fsck = fs.check_integrity();
        crate::kprintln!(
            "    csum_blk={} reloaded={} read_ok={} bitrot_caught={} stats=(ok={},bad={},cnt={}) fsck={} err={}",
            fs.data_csum_block,
            reloaded,
            read_ok,
            bitrot_caught,
            v_ok,
            v_bad,
            v_cnt,
            fsck.ok,
            fsck.first_error
        );
        flushed && reloaded && read_ok && bitrot_caught && v_ok > 0 && v_bad > 0 && fsck.ok
    }).unwrap_or(false);
    crate::kprintln!(
        "[{}] 9. Per-Block Data Checksums + Bit-Rot Detection",
        if csum_ok { "PASS" } else { "FAIL" }
    );
    all_ok &= csum_ok;

    // [10] Fix #3: Built-In Key Vault + PBKDF2-HMAC-SHA256 + HKDF Per-Inode Keys
    let salt = [0xA5u8; 32];
    let vault_unlock = crate::fs::vfs::unlock_vault_passphrase(b"PurpleOS-Master-Passphrase!", &salt, 128).is_ok()
        && crate::fs::vfs::vault_is_unlocked();
    let vault_rw = crate::fs::vfs::write_encrypted_vault("/vault_file.bin", b"VAULT_HKDF_SECRET_PAYLOAD").is_ok()
        && crate::fs::vfs::read_encrypted_vault("/vault_file.bin").ok().as_deref() == Some(b"VAULT_HKDF_SECRET_PAYLOAD");
    let fn_enc = crate::fs::vfs::encrypt_filename_vault(1, "secret_tax_2026.pdf").ok();
    let fn_rt = fn_enc.as_deref().and_then(|e| {
        if e.contains("secret_tax") {
            None
        } else {
            crate::fs::vfs::decrypt_filename_vault(1, e).ok()
        }
    });
    let fn_ok = fn_rt.as_deref() == Some("secret_tax_2026.pdf");
    crate::fs::vfs::lock_vault();
    let locked_blocks = !crate::fs::vfs::vault_is_unlocked()
        && crate::fs::vfs::read_encrypted_vault("/vault_file.bin").is_err();
    let vault_ok = vault_unlock && vault_rw && fn_ok && locked_blocks;
    crate::kprintln!(
        "[{}] 10. Built-In Key Vault + PBKDF2/HKDF + Zeroized Lock (unlock={}, rw={}, fn={}, locked={})",
        if vault_ok { "PASS" } else { "FAIL" },
        vault_unlock,
        vault_rw,
        fn_ok,
        locked_blocks
    );
    all_ok &= vault_ok;

    // [11] Fix #4: Full-Disk / Volume-Level Encryption (AegisFDE Transparent BlockDevice)
    struct MemDisk {
        data: alloc::vec::Vec<u8>,
    }
    impl crate::drivers::block_dev::BlockDevice for MemDisk {
        fn name(&self) -> &str { "MemFdeTest" }
        fn block_size(&self) -> u32 { 512 }
        fn total_blocks(&self) -> u64 { (self.data.len() / 512) as u64 }
        fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
            let start = (lba as usize) * 512;
            let len = (count as usize) * 512;
            if start + len > self.data.len() || buf.len() < len { return -2; }
            buf[..len].copy_from_slice(&self.data[start..start + len]);
            0
        }
        fn write_blocks(&mut self, lba: u64, count: u32, buf: &[u8]) -> i32 {
            let start = (lba as usize) * 512;
            let len = (count as usize) * 512;
            if start + len > self.data.len() || buf.len() < len { return -2; }
            self.data[start..start + len].copy_from_slice(&buf[..len]);
            0
        }
        fn flush_is_durable(&self) -> bool { true }
    }
    let mut raw_disk = MemDisk { data: alloc::vec![0u8; 64 * 512] };
    let needle = b"TOP_SECRET_FILENAME_AND_DATA_ON_FDE";
    let wrote = {
        match crate::fs::aegisfs_fde::EncryptedBlockDevice::format_volume(&mut raw_disk, b"aegis-fde-pass", 64) {
            Ok(mut fde) => {
                let mut sec = [0u8; 512];
                sec[..needle.len()].copy_from_slice(needle);
                crate::drivers::block_dev::BlockDevice::write_blocks(&mut fde, 0, 1, &sec) == 0
            }
            Err(_) => false,
        }
    };
    let opaque_on_disk = !raw_disk.data.windows(needle.len()).any(|w| w == needle);
    let wrong_rejected = crate::fs::aegisfs_fde::EncryptedBlockDevice::unlock_volume(&mut raw_disk, b"wrong-pass").is_err();
    let right_decrypted = match crate::fs::aegisfs_fde::EncryptedBlockDevice::unlock_volume(&mut raw_disk, b"aegis-fde-pass") {
        Ok(mut fde2) => {
            let mut out = [0u8; 512];
            crate::drivers::block_dev::BlockDevice::read_blocks(&mut fde2, 0, 1, &mut out) == 0
                && &out[..needle.len()] == needle
        }
        Err(_) => false,
    };
    let fde_ok = wrote && opaque_on_disk && wrong_rejected && right_decrypted;
    crate::kprintln!(
        "    wrote={} opaque_raw_disk={} wrong_pass_rejected={} right_pass_decrypted={}",
        wrote,
        opaque_on_disk,
        wrong_rejected,
        right_decrypted
    );
    crate::kprintln!(
        "[{}] 11. Full-Disk Encryption (AegisFDE) + Raw-Disk Opacity",
        if fde_ok { "PASS" } else { "FAIL" }
    );
    all_ok &= fde_ok;

    // 12. REAL AHCI Drive Fill-to-92% Safety Lock + Frosted-Glass Warning Popup + Recovery
    let fill_lock_ok = crate::kernel::storage::with_fs(|fs| -> bool {
        if fs.read_only {
            fs.read_only = false;
        }
        let reserve = fs.reserved_headroom_blocks();
        let start_fill = fs.fill_percent();
        // Build a 256 KiB ASCII text payload (64 blocks per .txt file)
        let mut txt_payload = alloc::vec![b'A'; 64 * 4096];
        let line = b"AegisFS v4 92% safety lock real-drive text dump test line!\n";
        let mut pos = 0usize;
        while pos + line.len() <= txt_payload.len() {
            txt_payload[pos..pos + line.len()].copy_from_slice(line);
            pos += line.len();
        }
        let mut dumped_files = 0u32;
        let mut dumped_bytes = 0u64;
        let mut hit_lock_msg = false;
        for i in 0..400u32 {
            let name = alloc::format!("dump_{}.txt", i);
            match fs.write_file(&name, &txt_payload) {
                Ok(n) => {
                    dumped_files += 1;
                    dumped_bytes += n as u64;
                }
                Err(e) => {
                    if e.contains("92%") {
                        hit_lock_msg = true;
                    }
                    break;
                }
            }
        }
        // Top off with 4 KiB text files until the exact 92% lock trips
        let mut small_dumped = 0u32;
        if !hit_lock_msg || fs.fill_percent() < 91 {
            let small_txt = &txt_payload[..4096];
            for j in 0..128u32 {
                let name = alloc::format!("dump_s_{}.txt", j);
                match fs.write_file(&name, small_txt) {
                    Ok(n) => {
                        small_dumped += 1;
                        dumped_bytes += n as u64;
                    }
                    Err(e) => {
                        if e.contains("92%") {
                            hit_lock_msg = true;
                        }
                        break;
                    }
                }
            }
        }
        let locked_fill_pct = fs.fill_percent();
        let locked_free = fs.free_blocks;

        // Verify the frosted-glass desktop warning popup actually fired!
        let mut notifs = [crate::kernel::desktop_services::Notification::EMPTY; 4];
        let n_cnt = crate::kernel::desktop_services::recent(&mut notifs);
        let mut popup_fired = false;
        let mut popup_title_ok = false;
        for k in 0..n_cnt {
            if matches!(
                notifs[k].level,
                crate::kernel::desktop_services::NotificationLevel::Warning
            ) && notifs[k].title() == "Storage Safety Lock (92%)"
            {
                popup_fired = true;
                popup_title_ok = true;
                break;
            }
        }

        // Delete all dumped text files while locked, then confirm writes resume cleanly
        let mut deleted_ok = true;
        for j in 0..small_dumped {
            let name = alloc::format!("dump_s_{}.txt", j);
            if fs.delete_file(&name).is_err() {
                deleted_ok = false;
            }
        }
        for i in 0..dumped_files {
            let name = alloc::format!("dump_{}.txt", i);
            if fs.delete_file(&name).is_err() {
                deleted_ok = false;
            }
        }
        let resume_ok = fs.write_file("after_free.txt", b"Recovered cleanly after 92% lock!\n").is_ok();
        let _ = fs.delete_file("after_free.txt");
        let fsck_ok = fs.check_integrity().ok;

        let pass = hit_lock_msg
            && dumped_files > 0
            && locked_fill_pct <= 92
            && locked_free >= reserve
            && popup_fired
            && popup_title_ok
            && deleted_ok
            && resume_ok
            && fsck_ok;
        crate::kprintln!(
            "    real_ahci: start={}% dumped={}files({}MiB) locked_at={}% free={} reserve={} popup_fired={} del_ok={} resume_ok={} fsck={}",
            start_fill,
            dumped_files + small_dumped,
            dumped_bytes / (1024 * 1024),
            locked_fill_pct,
            locked_free,
            reserve,
            popup_fired,
            deleted_ok,
            resume_ok,
            fsck_ok
        );
        crate::kprintln!(
            "[{}] 12. Real AHCI Drive Fill-to-92% Lock + Frosted-Glass Warning Popup",
            if pass { "PASS" } else { "FAIL" }
        );
        pass
    }).unwrap_or(false);
    all_ok &= fill_lock_ok;

    crate::kprintln!(
        "=== AegisFS v4 Live Verification: {} ===",
        if all_ok { "ALL 12 SUITES PASSED" } else { "FAILED" }
    );
    all_ok
}

// ============================================================================
// Battle-Test Torture Suite (Power-Cut, 32-Snap Saturation, 4-Way CoW,
// 300-File Churn, Full AegisFS v4 Inside AegisFDE, & Fault-Injection Harness)
// ============================================================================

/// Execute the full AegisFS v4 battle-test torture suite live on UEFI + AHCI hardware.
pub fn run_battle_test_v4() -> bool {
    use alloc::string::String;
    use alloc::vec::Vec;
    use crate::drivers::block_dev::BlockDevice;
    use crate::fs::aegisfs_v4::AegisFsV4;

    crate::kprintln!("=== AegisFS v4 Battle-Test Torture Suite ===");
    let mut all_ok = true;

    // [B1] Full 5,000-line Journal Power-Cut & Crafted-Disk Fault-Injection Harness
    let fault_ok = crate::fs::aegisfs_v4::run_journal_fault_tests();
    crate::kprintln!(
        "[{}] B1. Journal Power-Cut & Fault-Injection Harness (fs-selftest)",
        if fault_ok { "PASS" } else { "FAIL" }
    );
    all_ok &= fault_ok;

    // Switch real AHCI disk to read-write for live hardware torture
    crate::kernel::storage::set_read_write(true);

    // [B2] 32-Snapshot Saturation, Cap Enforcement, Out-of-Order Delete & Auto-Reclaim
    let b2_ok = crate::kernel::storage::with_fs(|fs| {
        let _ = fs.write_file_at("bt_snap.bin", 0, b"SNAP_SEED_00");
        let mut ids: Vec<u64> = Vec::new();
        let mut create_ok = true;
        for i in 0..32usize {
            let mut sname = String::from("bts");
            sname.push((b'0' + ((i / 10) % 10) as u8) as char);
            sname.push((b'0' + (i % 10) as u8) as char);
            let mut payload = [b'A'; 64];
            payload[0] = b'0' + (i % 10) as u8;
            payload[1] = b'0' + ((i / 10) % 10) as u8;
            let _ = fs.write_file_at("bt_snap.bin", 0, &payload);
            match fs.create_snapshot(&sname) {
                Ok(id) => ids.push(id),
                Err(e) => {
                    crate::kprintln!("    snap #{} failed: {}", i, e);
                    create_ok = false;
                    break;
                }
            }
        }
        // Snapshot #33 must be cleanly rejected
        let cap_rejected = fs.create_snapshot("bts_overflow").is_err();
        let pinned_peak = fs.snapshot_pinned_blocks().unwrap_or(0);
        // Restore snapshot #5 and verify its exact payload
        let restore_ok = if ids.len() > 5 {
            fs.restore_snapshot(ids[5]).is_ok()
        } else {
            false
        };
        let mut rbuf = [0u8; 64];
        let ino = fs.lookup("bt_snap.bin").unwrap_or(0);
        let n = fs.read_file_at(ino, 0, &mut rbuf);
        let restored_match = n == 64 && rbuf[0] == b'5' && rbuf[1] == b'0';

        // Delete all snapshots out-of-order (evens then odds)
        let mut del_ok = true;
        for &id in ids.iter().step_by(2) {
            if fs.delete_snapshot(id).is_err() {
                del_ok = false;
            }
        }
        for &id in ids.iter().skip(1).step_by(2) {
            if fs.delete_snapshot(id).is_err() {
                del_ok = false;
            }
        }
        let pinned_after = fs.snapshot_pinned_blocks().unwrap_or(999);
        let fsck = fs.check_integrity();
        crate::kprintln!(
            "    created={} cap_rejected={} peak_pinned={} restored={} del_ok={} pinned_after={} fsck={} err={}",
            ids.len(),
            cap_rejected,
            pinned_peak,
            restored_match,
            del_ok,
            pinned_after,
            fsck.ok,
            fsck.first_error
        );
        create_ok && ids.len() == 32 && cap_rejected && restore_ok && restored_match && del_ok && pinned_after == 0 && fsck.ok
    }).unwrap_or(false);
    crate::kprintln!(
        "[{}] B2. 32-Snapshot Saturation + Out-of-Order Delete + Auto-Reclaim",
        if b2_ok { "PASS" } else { "FAIL" }
    );
    all_ok &= b2_ok;

    // [B3] 64 KiB Multi-Block Random Overwrite + 4-Way CoW Reflink Divergence
    let b3_ok = crate::kernel::storage::with_fs(|fs| {
        let mut orig = alloc::vec![0u8; 65536];
        let mut s = 0x1234_5678_9ABC_DEF0u64;
        for b in orig.iter_mut() {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            *b = (s & 0xFF) as u8;
        }
        if fs.write_file_at("bt_cow_0.bin", 0, &orig).is_err() {
            return false;
        }
        // Unaligned cross-block overwrite across blocks 3..5
        let patch = [0x5Au8; 5000];
        let _ = fs.write_file_at("bt_cow_0.bin", 13000, &patch);
        orig[13000..18000].copy_from_slice(&patch);

        // Create 4 O(1) CoW reflinks and diverge each at a different block offset
        let clones = ["bt_cow_1.bin", "bt_cow_2.bin", "bt_cow_3.bin", "bt_cow_4.bin"];
        for (i, cname) in clones.iter().enumerate() {
            if fs.reflink_file("bt_cow_0.bin", cname).is_err() {
                return false;
            }
            let marker = [0xC0u8 + i as u8; 1024];
            if fs.write_file_at(cname, i * 12288 + 512, &marker).is_err() {
                return false;
            }
        }
        // Verify original is completely untouched and every clone has its exact diverged bytes
        let mut check = alloc::vec![0u8; 65536];
        let i0 = fs.lookup("bt_cow_0.bin").unwrap_or(0);
        let orig_ok = fs.read_file_at(i0, 0, &mut check) == 65536 && check == orig;
        let mut clones_ok = true;
        for (i, cname) in clones.iter().enumerate() {
            let ic = fs.lookup(cname).unwrap_or(0);
            let n = fs.read_file_at(ic, 0, &mut check);
            let mut expected = orig.clone();
            let off = i * 12288 + 512;
            expected[off..off + 1024].fill(0xC0u8 + i as u8);
            if n != 65536 || check != expected {
                clones_ok = false;
            }
        }
        // Clean up all 5 files and verify fsck
        let _ = fs.delete_file("bt_cow_0.bin");
        for cname in clones.iter() {
            let _ = fs.delete_file(cname);
        }
        let fsck = fs.check_integrity();
        crate::kprintln!(
            "    orig_64k_ok={} clones_4way_ok={} fsck={} orphans={} err={}",
            orig_ok,
            clones_ok,
            fsck.ok,
            fsck.orphan_blocks,
            fsck.first_error
        );
        orig_ok && clones_ok && fsck.ok && fsck.orphan_blocks == 0
    }).unwrap_or(false);
    crate::kprintln!(
        "[{}] B3. 64 KiB Multi-Block Overwrite + 4-Way CoW Reflink Divergence",
        if b3_ok { "PASS" } else { "FAIL" }
    );
    all_ok &= b3_ok;

    // [B4] 300-File Directory & Dynamic Inode Growth + Delete/Recreate Churn
    let b4_ok = crate::kernel::storage::with_fs(|fs| {
        let mut created = 0usize;
        for i in 0..300usize {
            let mut name = String::from("bt_churn_file_");
            name.push((b'0' + ((i / 100) % 10) as u8) as char);
            name.push((b'0' + ((i / 10) % 10) as u8) as char);
            name.push((b'0' + (i % 10) as u8) as char);
            if fs.touch(&name).is_ok() {
                created += 1;
            } else {
                break;
            }
        }
        let grew = fs.materialized_inodes() >= 512;
        // Verify lookup of file #299
        let found_last = fs.lookup("bt_churn_file_299").is_some();
        // Delete 150 even-numbered files
        let mut deleted = 0usize;
        for i in (0..300usize).step_by(2) {
            let mut name = String::from("bt_churn_file_");
            name.push((b'0' + ((i / 100) % 10) as u8) as char);
            name.push((b'0' + ((i / 10) % 10) as u8) as char);
            name.push((b'0' + (i % 10) as u8) as char);
            if fs.delete_file(&name).is_ok() {
                deleted += 1;
            }
        }
        // Recreate 100 new files into recycled slots
        let mut recreated = 0usize;
        for i in 0..100usize {
            let mut name = String::from("bt_recycled_");
            name.push((b'0' + ((i / 10) % 10) as u8) as char);
            name.push((b'0' + (i % 10) as u8) as char);
            if fs.touch(&name).is_ok() {
                recreated += 1;
            }
        }
        let fsck = fs.check_integrity();
        crate::kprintln!(
            "    created={} grew_512={} found_last={} deleted={} recreated={} fsck={} err={}",
            created,
            grew,
            found_last,
            deleted,
            recreated,
            fsck.ok,
            fsck.first_error
        );
        created == 300 && grew && found_last && deleted == 150 && recreated == 100 && fsck.ok
    }).unwrap_or(false);
    crate::kprintln!(
        "[{}] B4. 300-File Directory + Dynamic Inode Growth + Delete/Recreate Churn",
        if b4_ok { "PASS" } else { "FAIL" }
    );
    all_ok &= b4_ok;

    // [B5] Full Real AegisFS v4 Mounted Inside EncryptedBlockDevice (End-to-End FDE Volume)
    struct BattleMemDisk {
        data: Vec<u8>,
        write_ops: usize,
        cut_at_write: Option<usize>,
    }
    impl BlockDevice for BattleMemDisk {
        fn name(&self) -> &str { "BattleMem" }
        fn block_size(&self) -> u32 { 512 }
        fn total_blocks(&self) -> u64 { (self.data.len() / 512) as u64 }
        fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
            let start = (lba as usize) * 512;
            let len = (count as usize) * 512;
            if start + len > self.data.len() || buf.len() < len { return -2; }
            buf[..len].copy_from_slice(&self.data[start..start + len]);
            0
        }
        fn write_blocks(&mut self, lba: u64, count: u32, buf: &[u8]) -> i32 {
            self.write_ops += 1;
            if let Some(cut) = self.cut_at_write {
                if self.write_ops >= cut {
                    return -1; // Simulate sudden power loss!
                }
            }
            let start = (lba as usize) * 512;
            let len = (count as usize) * 512;
            if start + len > self.data.len() || buf.len() < len { return -2; }
            self.data[start..start + len].copy_from_slice(&buf[..len]);
            0
        }
        fn flush_is_durable(&self) -> bool { true }
    }

    let b5_ok = {
        let total_fs_blocks = 256u64; // 1 MiB AegisFS v4 volume inside AegisFDE
        let total_sectors = (total_fs_blocks * 8 + crate::fs::aegisfs_fde::FDE_DATA_START_LBA) as usize;
        let mut fde_raw = BattleMemDisk {
            data: alloc::vec![0u8; total_sectors * 512],
            write_ops: 0,
            cut_at_write: None,
        };
        let secret_name = "ultra_secret_diary_2026.txt";
        let secret_body = b"FDE_PROTECTED_AEGISFS_V4_PAYLOAD_99887766";
        let setup_ok = match crate::fs::aegisfs_fde::EncryptedBlockDevice::format_volume(
            &mut fde_raw,
            b"BattleFdeMasterKey!2026",
            32,
        ) {
            Ok(mut fde) => {
                if AegisFsV4::format_v4_device(&mut fde, total_fs_blocks, "FdeVault").is_ok() {
                    if let Ok(mut fs) = AegisFsV4::mount(&mut fde, 0, total_fs_blocks * 8) {
                        fs.read_only = false;
                        let w1 = fs.write_file_at(secret_name, 0, secret_body).is_ok();
                        let s1 = fs.create_snapshot("fde_s1").ok();
                        let w2 = fs.write_file_at(secret_name, 0, b"MUTATED_AFTER_FDE_SNAP").is_ok();
                        let r1 = s1.map(|id| fs.restore_snapshot(id).is_ok()).unwrap_or(false);
                        let fsck = fs.check_integrity();
                        w1 && s1.is_some() && w2 && r1 && fsck.ok
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            Err(_) => false,
        };
        // Raw disk must NOT contain "AEGISFS", secret_name, or secret_body anywhere!
        let no_magic = !fde_raw.data.windows(7).any(|w| w == b"AEGISFS");
        let no_name = !fde_raw.data.windows(secret_name.len()).any(|w| w == secret_name.as_bytes());
        let no_body = !fde_raw.data.windows(secret_body.len()).any(|w| w == secret_body);
        let wrong_rejected = crate::fs::aegisfs_fde::EncryptedBlockDevice::unlock_volume(
            &mut fde_raw,
            b"WrongPassword",
        ).is_err();
        let remount_ok = match crate::fs::aegisfs_fde::EncryptedBlockDevice::unlock_volume(
            &mut fde_raw,
            b"BattleFdeMasterKey!2026",
        ) {
            Ok(mut fde2) => {
                if let Ok(mut fs2) = AegisFsV4::mount(&mut fde2, 0, total_fs_blocks * 8) {
                    let ino = fs2.lookup(secret_name).unwrap_or(0);
                    let mut buf = [0u8; 64];
                    let n = fs2.read_file_at(ino, 0, &mut buf);
                    let fsck = fs2.check_integrity();
                    n == secret_body.len() && &buf[..n] == secret_body && fsck.ok
                } else {
                    false
                }
            }
            Err(_) => false,
        };
        crate::kprintln!(
            "    setup={} opaque=(magic={},name={},body={}) wrong_rej={} remount_ok={}",
            setup_ok,
            no_magic,
            no_name,
            no_body,
            wrong_rejected,
            remount_ok
        );
        setup_ok && no_magic && no_name && no_body && wrong_rejected && remount_ok
    };
    crate::kprintln!(
        "[{}] B5. Full AegisFS v4 Inside AegisFDE Volume (Opaque Raw Disk + Remount)",
        if b5_ok { "PASS" } else { "FAIL" }
    );
    all_ok &= b5_ok;

    // [B6] Live Power-Cut Sweep (cut power at write k=1..15 during real writes + snapshot)
    let b6_ok = {
        let total_fs_blocks = 256u64;
        let mut base = BattleMemDisk {
            data: alloc::vec![0u8; (total_fs_blocks * 8) as usize * 512],
            write_ops: 0,
            cut_at_write: None,
        };
        let mut passed_cuts = 0usize;
        let total_cuts = 15usize;
        if AegisFsV4::format_v4_device(&mut base, total_fs_blocks, "PowerCut").is_ok() {
            if let Ok(mut fs) = AegisFsV4::mount(&mut base, 0, total_fs_blocks * 8) {
                fs.read_only = false;
                let _ = fs.write_file_at("seed.txt", 0, b"INITIAL_COMMITTED_STATE");
            }
            for cut_k in 1..=total_cuts {
                let mut crashed = BattleMemDisk {
                    data: base.data.clone(),
                    write_ops: 0,
                    cut_at_write: Some(cut_k),
                };
                if let Ok(mut fs) = AegisFsV4::mount(&mut crashed, 0, total_fs_blocks * 8) {
                    fs.read_only = false;
                    let _ = fs.write_file_at("seed.txt", 0, b"NEW_DATA_BEING_WRITTEN_MID_POWER_CUT!");
                    let _ = fs.create_snapshot("cut_snap");
                }
                // Power restored: remount with writes allowed so journal replays, then run fsck!
                crashed.cut_at_write = None;
                crashed.write_ops = 0;
                if let Ok(mut fs_rec) = AegisFsV4::mount(&mut crashed, 0, total_fs_blocks * 8) {
                    let fsck = fs_rec.check_integrity();
                    if fsck.ok {
                        passed_cuts += 1;
                    } else {
                        crate::kprintln!("    power-cut k={} fsck FAILED: {}", cut_k, fsck.first_error);
                    }
                } else {
                    crate::kprintln!("    power-cut k={} mount FAILED", cut_k);
                }
            }
        }
        crate::kprintln!("    survived_power_cuts={}/{}", passed_cuts, total_cuts);
        passed_cuts == total_cuts
    };
    crate::kprintln!(
        "[{}] B6. Live Power-Cut Sweep (k=1..15 Journal Replay + fsck)",
        if b6_ok { "PASS" } else { "FAIL" }
    );
    all_ok &= b6_ok;

    crate::kprintln!(
        "=== AegisFS v4 Battle-Test: {} ===",
        if all_ok { "ALL 6 BATTLE SUITES PASSED" } else { "FAILED" }
    );
    all_ok
}
