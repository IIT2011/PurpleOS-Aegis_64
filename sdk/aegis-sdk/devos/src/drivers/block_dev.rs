use crate::sync::Spinlock;

pub const BLOCK_DEV_OK: i32 = 0;
pub const BLOCK_DEV_ERR_IO: i32 = -1;
pub const BLOCK_DEV_ERR_BOUNDS: i32 = -2;

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum StorageCategory {
    Ssd,  // /ssd/ssd1, /ssd/ssd2... (NVMe, SATA SSD)
    Hdd,  // /hdd/hdd1, /hdd/hdd2... (ATA/IDE, SATA HDD)
    Usb,  // /usb/usb1, /usb/usb2... (USB 3.x flash drives)
    Sdxc, // /sdxc/card1... (SDXC high-capacity cards)
    Sdhc, // /sdhc/card1... (SDHC standard cards)
}

pub trait BlockDevice: Send + Sync {
    fn name(&self) -> &str;
    fn block_size(&self) -> u32;
    fn total_blocks(&self) -> u64;
    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32;
    fn write_blocks(&mut self, lba: u64, count: u32, buf: &[u8]) -> i32;
    fn flush(&mut self) -> i32 {
        BLOCK_DEV_OK
    }
    /// True only if `flush()` is a real whole-device durability barrier.
    /// Defaults to false (fail-closed): devices that inherit the no-op
    /// flush above must not be trusted with durable commits.
    fn flush_is_durable(&self) -> bool {
        false
    }
    fn category(&self) -> StorageCategory {
        StorageCategory::Hdd
    }
}

/// Ownership record for a module-provided block device.
#[derive(Copy, Clone)]
struct ModuleOwner {
    ops: *const BlockOpsV1,
    ctx: *mut core::ffi::c_void,
}

// Access is serialized by the registry lock; the module owns the context.
unsafe impl Send for ModuleOwner {}

pub struct BlockDevRegistry {
    devices: [Option<&'static mut dyn BlockDevice>; 16],
    canonical_paths: [[u8; 32]; 16],
    canonical_lens: [usize; 16],
    /// For slots owned by an ABI v3 module: its ops table and context,
    /// so unregister can run quiesce/release exactly once.
    module_ops: [Option<ModuleOwner>; 16],
    count: usize,
    ssd_count: usize,
    hdd_count: usize,
    usb_count: usize,
    sdxc_count: usize,
    sdhc_count: usize,
}

pub static REGISTRY: Spinlock<BlockDevRegistry> = Spinlock::new(BlockDevRegistry {
    devices: [
        None, None, None, None, None, None, None, None, None, None, None, None, None, None, None,
        None,
    ],
    canonical_paths: [[0; 32]; 16],
    canonical_lens: [0; 16],
    module_ops: [None; 16],
    count: 0,
    ssd_count: 0,
    hdd_count: 0,
    usb_count: 0,
    sdxc_count: 0,
    sdhc_count: 0,
});

fn format_canon_path(prefix: &[u8], num: usize, out: &mut [u8]) -> usize {
    let mut pos = 0;
    for &b in prefix {
        if pos < out.len() {
            out[pos] = b;
            pos += 1;
        }
    }
    let mut temp = [0u8; 10];
    let mut t_idx = 0;
    let mut n = num;
    if n == 0 {
        if pos < out.len() {
            out[pos] = b'0';
            pos += 1;
        }
    } else {
        while n > 0 && t_idx < temp.len() {
            temp[t_idx] = b'0' + (n % 10) as u8;
            n /= 10;
            t_idx += 1;
        }
        while t_idx > 0 && pos < out.len() {
            t_idx -= 1;
            out[pos] = temp[t_idx];
            pos += 1;
        }
    }
    pos
}

fn register_locked(
    reg: &mut BlockDevRegistry,
    dev: &'static mut dyn BlockDevice,
    module: Option<ModuleOwner>,
) -> Option<usize> {
    if reg.count >= reg.devices.len() {
        return None;
    }
    let idx = reg.count;
    let dname = dev.name().trim_matches(char::from(0)).trim();
    crate::drivers::serial::print("BlockDev: Registered '");
    crate::drivers::serial::print(dname);
    crate::drivers::serial::print("', Blocks=");
    crate::drivers::serial::print_u64(dev.total_blocks());
    crate::drivers::serial::println("");

    // Assign dedicated storage hierarchy path (/ssd/ssd1, /hdd/hdd1, /usb/usb1, ...)
    let (prefix, num) = match dev.category() {
        StorageCategory::Ssd => {
            reg.ssd_count += 1;
            (b"/ssd/ssd" as &[u8], reg.ssd_count)
        }
        StorageCategory::Hdd => {
            reg.hdd_count += 1;
            (b"/hdd/hdd" as &[u8], reg.hdd_count)
        }
        StorageCategory::Usb => {
            reg.usb_count += 1;
            (b"/usb/usb" as &[u8], reg.usb_count)
        }
        StorageCategory::Sdxc => {
            reg.sdxc_count += 1;
            (b"/sdxc/card" as &[u8], reg.sdxc_count)
        }
        StorageCategory::Sdhc => {
            reg.sdhc_count += 1;
            (b"/sdhc/card" as &[u8], reg.sdhc_count)
        }
    };

    let canon_len = format_canon_path(prefix, num, &mut reg.canonical_paths[idx]);
    reg.canonical_lens[idx] = canon_len;

    if let Ok(canon_str) = core::str::from_utf8(&reg.canonical_paths[idx][..canon_len]) {
        crate::drivers::serial::print("  -> Assigned canonical path: ");
        crate::drivers::serial::println(canon_str);
    }

    reg.devices[idx] = Some(dev);
    reg.module_ops[idx] = module;
    reg.count += 1;
    Some(idx)
}

pub fn register(dev: &'static mut dyn BlockDevice) {
    let mut reg = REGISTRY.lock();
    let _ = register_locked(&mut reg, dev, None);
}

/// Register a module-owned device and return its exact slot while the
/// registry lock is still held, so no other registration can race it.
fn register_module(
    dev: &'static mut dyn BlockDevice,
    ops: *const BlockOpsV1,
    ctx: *mut core::ffi::c_void,
) -> Option<usize> {
    let mut reg = REGISTRY.lock();
    register_locked(&mut reg, dev, Some(ModuleOwner { ops, ctx }))
}

pub(crate) fn has_capacity() -> bool {
    let reg = REGISTRY.lock();
    reg.count < reg.devices.len()
}

pub fn count() -> usize {
    REGISTRY.lock().count
}

pub fn with_canonical_path<F, R>(idx: usize, f: F) -> Option<R>
where
    F: FnOnce(&str) -> R,
{
    let reg = REGISTRY.lock();
    if idx < reg.count {
        let len = reg.canonical_lens[idx];
        let slice = &reg.canonical_paths[idx][..len];
        core::str::from_utf8(slice).ok().map(f)
    } else {
        None
    }
}

pub fn copy_canonical_path(idx: usize, out: &mut [u8]) -> Option<usize> {
    let reg = REGISTRY.lock();
    if idx < reg.count {
        let len = reg.canonical_lens[idx].min(out.len());
        out[..len].copy_from_slice(&reg.canonical_paths[idx][..len]);
        Some(len)
    } else {
        None
    }
}

pub fn find_by_canonical_path(path: &str) -> Option<usize> {
    let clean = path.trim();
    let norm = if !clean.starts_with('/') {
        clean
    } else {
        &clean[1..]
    };

    let reg = REGISTRY.lock();
    for i in 0..reg.count {
        if reg.devices[i].is_some() {
            let len = reg.canonical_lens[i];
            if let Ok(canon) = core::str::from_utf8(&reg.canonical_paths[i][..len]) {
                let canon_norm = canon.trim_start_matches('/');
                if canon == clean || canon_norm == norm {
                    return Some(i);
                }
            }
            if let Some(ref d) = reg.devices[i] {
                if d.name() == clean || d.name() == norm {
                    return Some(i);
                }
            }
        }
    }
    None
}

pub const BLOCK_CACHE_SLOTS: usize = 256;

#[derive(Copy, Clone)]
struct CacheSlot {
    valid: bool,
    dev_idx: usize,
    lba: u64,
    last_used: u64,
    data: [u8; 512],
}

impl CacheSlot {
    const EMPTY: Self = Self {
        valid: false,
        dev_idx: 0,
        lba: 0,
        last_used: 0,
        data: [0; 512],
    };
}

struct BlockCache {
    slots: [CacheSlot; BLOCK_CACHE_SLOTS],
    clock: u64,
    hits: u64,
    misses: u64,
}

impl BlockCache {
    const fn new() -> Self {
        Self {
            slots: [CacheSlot::EMPTY; BLOCK_CACHE_SLOTS],
            clock: 0,
            hits: 0,
            misses: 0,
        }
    }

    fn lookup(&mut self, dev_idx: usize, lba: u64, dst: &mut [u8]) -> bool {
        self.clock = self.clock.wrapping_add(1);
        for slot in self.slots.iter_mut() {
            if slot.valid && slot.dev_idx == dev_idx && slot.lba == lba {
                slot.last_used = self.clock;
                dst.copy_from_slice(&slot.data);
                self.hits = self.hits.saturating_add(1);
                return true;
            }
        }
        self.misses = self.misses.saturating_add(1);
        false
    }

    fn insert(&mut self, dev_idx: usize, lba: u64, src: &[u8]) {
        self.clock = self.clock.wrapping_add(1);
        let mut target_idx = 0usize;
        let mut oldest = u64::MAX;
        for (i, slot) in self.slots.iter().enumerate() {
            if slot.valid && slot.dev_idx == dev_idx && slot.lba == lba {
                target_idx = i;
                break;
            }
            if !slot.valid {
                target_idx = i;
                break;
            }
            if slot.last_used < oldest {
                oldest = slot.last_used;
                target_idx = i;
            }
        }
        let slot = &mut self.slots[target_idx];
        slot.valid = true;
        slot.dev_idx = dev_idx;
        slot.lba = lba;
        slot.last_used = self.clock;
        slot.data.copy_from_slice(src);
    }

    fn invalidate_range(&mut self, dev_idx: usize, start_lba: u64, count: u32) {
        let end_lba = start_lba.saturating_add(count as u64);
        for slot in self.slots.iter_mut() {
            if slot.valid && slot.dev_idx == dev_idx && slot.lba >= start_lba && slot.lba < end_lba {
                slot.valid = false;
            }
        }
    }
}

static BLOCK_CACHE: Spinlock<BlockCache> = Spinlock::new(BlockCache::new());

pub fn cache_stats() -> (u64, u64, usize, usize) {
    let cache = BLOCK_CACHE.lock();
    let used = cache.slots.iter().filter(|s| s.valid).count();
    (cache.hits, cache.misses, used, BLOCK_CACHE_SLOTS)
}

pub fn invalidate_device_cache(dev_idx: usize) {
    let mut cache = BLOCK_CACHE.lock();
    for slot in cache.slots.iter_mut() {
        if slot.valid && slot.dev_idx == dev_idx {
            slot.valid = false;
        }
    }
}

struct CachedBlockDevice<'a> {
    dev_idx: usize,
    inner: &'a mut dyn BlockDevice,
}

impl<'a> BlockDevice for CachedBlockDevice<'a> {
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn block_size(&self) -> u32 {
        self.inner.block_size()
    }
    fn total_blocks(&self) -> u64 {
        self.inner.total_blocks()
    }
    fn category(&self) -> StorageCategory {
        self.inner.category()
    }
    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        if self.inner.block_size() != 512 || count == 0 || count > 16 || buf.len() < (count as usize) * 512 {
            return self.inner.read_blocks(lba, count, buf);
        }
        let mut all_hit = true;
        {
            let mut cache = BLOCK_CACHE.lock();
            for i in 0..(count as usize) {
                let off = i * 512;
                if !cache.lookup(self.dev_idx, lba + i as u64, &mut buf[off..off + 512]) {
                    all_hit = false;
                    break;
                }
            }
        }
        if all_hit {
            return BLOCK_DEV_OK;
        }
        let rc = self.inner.read_blocks(lba, count, buf);
        if rc == BLOCK_DEV_OK {
            let mut cache = BLOCK_CACHE.lock();
            for i in 0..(count as usize) {
                let off = i * 512;
                cache.insert(self.dev_idx, lba + i as u64, &buf[off..off + 512]);
            }
        }
        rc
    }
    fn write_blocks(&mut self, lba: u64, count: u32, buf: &[u8]) -> i32 {
        let rc = self.inner.write_blocks(lba, count, buf);
        if self.inner.block_size() == 512 {
            let mut cache = BLOCK_CACHE.lock();
            if rc == BLOCK_DEV_OK && count <= 16 && buf.len() >= (count as usize) * 512 {
                for i in 0..(count as usize) {
                    let off = i * 512;
                    cache.insert(self.dev_idx, lba + i as u64, &buf[off..off + 512]);
                }
            } else {
                cache.invalidate_range(self.dev_idx, lba, count);
            }
        }
        rc
    }
    fn flush(&mut self) -> i32 {
        self.inner.flush()
    }
    fn flush_is_durable(&self) -> bool {
        self.inner.flush_is_durable()
    }
}

pub fn with_dev<F, R>(idx: usize, f: F) -> Option<R>
where
    F: FnOnce(&mut dyn BlockDevice) -> R,
{
    let mut reg = REGISTRY.lock();
    if idx < reg.count {
        if let Some(ref mut d) = reg.devices[idx] {
            let mut cached = CachedBlockDevice {
                dev_idx: idx,
                inner: *d,
            };
            return Some(f(&mut cached));
        }
    }
    None
}

pub fn for_each_dev<F: FnMut(usize, &'static str, &dyn BlockDevice)>(mut f: F) {
    let reg = REGISTRY.lock();
    for i in 0..reg.count {
        if let Some(ref d) = reg.devices[i] {
            let len = reg.canonical_lens[i];
            let canon = unsafe {
                let slice = core::slice::from_raw_parts(reg.canonical_paths[i].as_ptr(), len);
                core::str::from_utf8(slice).unwrap_or("/unknown")
            };
            f(i, canon, *d);
        }
    }
}

/// Hot-unplug cleanup: detaches a block device by name or canonical path and
/// invalidates all cached sectors associated with its slot.
pub fn unregister_by_name(name: &str) -> bool {
    let clean = name.trim();
    if clean.is_empty() {
        return false;
    }
    let norm = clean.trim_start_matches('/');
    let mut removed_idx = None;
    let mut module: Option<ModuleOwner> = None;
    {
        let mut reg = REGISTRY.lock();
        for i in 0..reg.count {
            let matches_canon = {
                let len = reg.canonical_lens[i];
                core::str::from_utf8(&reg.canonical_paths[i][..len])
                    .map(|c| c == clean || c.trim_start_matches('/') == norm)
                    .unwrap_or(false)
            };
            let matches_name = reg.devices[i]
                .as_ref()
                .is_some_and(|d| d.name() == clean || d.name() == norm);
            if reg.devices[i].is_some() && (matches_canon || matches_name) {
                module = reg.module_ops[i].take();
                reg.devices[i] = None;
                reg.canonical_lens[i] = 0;
                reg.canonical_paths[i].fill(0);
                removed_idx = Some(i);
                break;
            }
        }
    }
    if let Some(owner) = module {
        if let Some(quiesce) = unsafe { (*owner.ops).quiesce } {
            let _ = quiesce(owner.ctx);
        }
        if let Some(release) = unsafe { (*owner.ops).release } {
            let _ = release(owner.ctx);
        }
    }
    if let Some(dev_idx) = removed_idx {
        let mut cache = BLOCK_CACHE.lock();
        for slot in cache.slots.iter_mut() {
            if slot.valid && slot.dev_idx == dev_idx {
                slot.valid = false;
            }
        }
        true
    } else {
        false
    }
}

// ---- ABI v3 module block devices ---------------------------------------

/// C-compatible block-device operations table exported by driver modules
/// (ABI v3, `CAP_BLOCK`). The kernel wraps this in a `BlockDevice` and
/// registers it in the normal registry, so filesystems see no difference.
#[repr(C)]
pub struct BlockOpsV1 {
    /// Set to `size_of::<BlockOpsV1>()` (88) to pin the layout.
    pub size: u32,
    pub version: u32,
    pub read: Option<extern "C" fn(*mut core::ffi::c_void, u64, u32, *mut u8, usize) -> i32>,
    pub write: Option<extern "C" fn(*mut core::ffi::c_void, u64, u32, *const u8, usize) -> i32>,
    pub flush: Option<extern "C" fn(*mut core::ffi::c_void) -> i32>,
    pub block_size: Option<extern "C" fn(*mut core::ffi::c_void) -> u32>,
    pub total_blocks: Option<extern "C" fn(*mut core::ffi::c_void) -> u64>,
    pub quiesce: Option<extern "C" fn(*mut core::ffi::c_void) -> i32>,
    pub release: Option<extern "C" fn(*mut core::ffi::c_void) -> i32>,
    pub name: *const u8,
    pub name_len: u32,
    /// 0=Ssd 1=Hdd 2=Usb 3=Sdxc 4=Sdhc.
    pub category: u32,
    pub reserved: u32,
}

struct ModuleBlock {
    ops: *const BlockOpsV1,
    ctx: *mut core::ffi::c_void,
    name: [u8; 32],
    name_len: usize,
    category: StorageCategory,
}

// Modules are trusted Ring-0 kernel code (see SECURITY_MODEL); the
// kernel serializes calls through the block registry lock and the
// module's own internal locking.
unsafe impl Send for ModuleBlock {}
unsafe impl Sync for ModuleBlock {}

impl ModuleBlock {
    fn ops(&self) -> &BlockOpsV1 {
        unsafe { &*self.ops }
    }
}

impl BlockDevice for ModuleBlock {
    fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("moduleblk")
    }
    fn block_size(&self) -> u32 {
        match self.ops().block_size {
            Some(f) => f(self.ctx),
            None => 0,
        }
    }
    fn total_blocks(&self) -> u64 {
        match self.ops().total_blocks {
            Some(f) => f(self.ctx),
            None => 0,
        }
    }
    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        match self.ops().read {
            Some(f) => {
                let rc = f(self.ctx, lba, count, buf.as_mut_ptr(), buf.len());
                if rc == 0 { BLOCK_DEV_OK } else { rc }
            }
            None => BLOCK_DEV_ERR_IO,
        }
    }
    fn write_blocks(&mut self, lba: u64, count: u32, buf: &[u8]) -> i32 {
        match self.ops().write {
            Some(f) => {
                let rc = f(self.ctx, lba, count, buf.as_ptr(), buf.len());
                if rc == 0 { BLOCK_DEV_OK } else { rc }
            }
            None => BLOCK_DEV_ERR_IO,
        }
    }
    fn flush(&mut self) -> i32 {
        match self.ops().flush {
            Some(f) => {
                let rc = f(self.ctx);
                if rc == 0 { BLOCK_DEV_OK } else { rc }
            }
            None => BLOCK_DEV_OK,
        }
    }
    fn flush_is_durable(&self) -> bool {
        self.ops().flush.is_some()
    }
    fn category(&self) -> StorageCategory {
        self.category
    }
}

/// `blk_register(ops, ctx, out_slot: *mut u32) -> i32` (ABI v3, CAP_BLOCK).
pub extern "C" fn driver_blk_register(
    ops: *const BlockOpsV1,
    ctx: *mut core::ffi::c_void,
    out_slot: *mut u32,
) -> i32 {
    if ops.is_null() || out_slot.is_null() {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let table = unsafe { &*ops };
    if table.version != 1 || table.size as usize != core::mem::size_of::<BlockOpsV1>() {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    if table.read.is_none()
        || table.block_size.is_none()
        || table.total_blocks.is_none()
        || table.name.is_null()
        || table.name_len == 0
        || table.name_len > 31
    {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let mut name = [0u8; 32];
    unsafe {
        core::ptr::copy_nonoverlapping(table.name, name.as_mut_ptr(), table.name_len as usize);
    }
    let dev = ModuleBlock {
        ops,
        ctx,
        name,
        name_len: table.name_len as usize,
        category: match table.category {
            0 => StorageCategory::Ssd,
            2 => StorageCategory::Usb,
            3 => StorageCategory::Sdxc,
            4 => StorageCategory::Sdhc,
            _ => StorageCategory::Hdd,
        },
    };
    // Insert and obtain the slot under one registry lock. On failure the
    // boxed device is reclaimed instead of being leaked.
    let raw = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(dev));
    match register_module(unsafe { &mut *raw }, ops, ctx) {
        Some(slot) => {
            unsafe { out_slot.write(slot as u32) };
            BLOCK_DEV_OK
        }
        None => {
            unsafe { drop(alloc::boxed::Box::from_raw(raw)) };
            BLOCK_DEV_ERR_IO
        }
    }
}

/// `blk_unregister(slot: u32) -> i32`: detach a module block device.
/// Only the module that registered the slot may detach it; quiesce and
/// release callbacks are invoked exactly once.
pub extern "C" fn driver_blk_unregister(slot: u32) -> i32 {
    let idx = slot as usize;
    let owner = {
        let mut reg = REGISTRY.lock();
        if idx >= reg.count || reg.devices[idx].is_none() {
            return BLOCK_DEV_ERR_BOUNDS;
        }
        // Claim the module ownership entry; a second unregister finds None.
        match reg.module_ops[idx].take() {
            Some(owner) => owner,
            None => return BLOCK_DEV_ERR_BOUNDS,
        }
    };

    // Quiesce outside the registry lock: the module may take its own locks
    // (or call back into the block layer).
    if let Some(quiesce) = unsafe { (*owner.ops).quiesce } {
        let _ = quiesce(owner.ctx);
    }

    let mut removed = false;
    {
        let mut reg = REGISTRY.lock();
        if idx < reg.count && reg.devices[idx].is_some() {
            reg.devices[idx] = None;
            reg.canonical_lens[idx] = 0;
            reg.canonical_paths[idx].fill(0);
            removed = true;
        }
    }

    if let Some(release) = unsafe { (*owner.ops).release } {
        let _ = release(owner.ctx);
    }

    if removed {
        let mut cache = BLOCK_CACHE.lock();
        for entry in cache.slots.iter_mut() {
            if entry.valid && entry.dev_idx == idx {
                entry.valid = false;
            }
        }
        BLOCK_DEV_OK
    } else {
        BLOCK_DEV_ERR_BOUNDS
    }
}
