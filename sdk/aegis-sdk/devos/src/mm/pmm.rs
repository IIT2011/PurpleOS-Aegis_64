use crate::arch::x86_64::boot::{
    memory_map_entries, MultibootInfo, MULTIBOOT_INFO_FRAMEBUFFER, MULTIBOOT_INFO_MEM_MAP,
    MULTIBOOT_MEMORY_AVAILABLE,
};
use crate::sync::Spinlock;

pub const PAGE_SIZE: usize = 4096;
pub const MAX_PHYS_ADDR: usize = 0x30_0000_0000; // 192 GiB
const BOOT_IDENTITY_LIMIT: usize = 0x1_0000_0000; // 4 GiB early identity map
const LOW_RESERVE_END: usize = 0x100_0000; // 16 MiB kept reserved for kernel/DMA
pub const TOTAL_FRAMES: usize = MAX_PHYS_ADDR / PAGE_SIZE; // 50,331,648 frames max

struct PmmState {
    alloc_bitmap: *mut u8,
    reserved_bitmap: *mut u8,
    bitmap_bytes: usize,
    managed_frames: usize,
    managed_limit: usize,
    total_frames: usize,
    free_frames: usize,
    allocated_frames: usize,
    reserved_frames: usize,
    last_alloc_frame: usize,
}

// SAFETY: Access to the raw bitmap pointers is exclusively serialized by `PMM`.
unsafe impl Send for PmmState {}

static PMM: Spinlock<PmmState> = Spinlock::new(PmmState {
    alloc_bitmap: core::ptr::null_mut(),
    reserved_bitmap: core::ptr::null_mut(),
    bitmap_bytes: 0,
    managed_frames: 0,
    managed_limit: 0,
    total_frames: 0,
    free_frames: 0,
    allocated_frames: 0,
    reserved_frames: 0,
    last_alloc_frame: 0,
});

#[inline]
fn bitmap_set(bm: *mut u8, frame: usize) {
    unsafe {
        let p = bm.add(frame / 8);
        *p |= 1 << (frame % 8);
    }
}

#[inline]
fn bitmap_clear(bm: *mut u8, frame: usize) {
    unsafe {
        let p = bm.add(frame / 8);
        *p &= !(1 << (frame % 8));
    }
}

#[inline]
fn bitmap_test(bm: *const u8, frame: usize) -> bool {
    unsafe { (*bm.add(frame / 8) & (1 << (frame % 8))) != 0 }
}

#[inline]
fn ranges_overlap(a_start: usize, a_end: usize, b_start: usize, b_end: usize) -> bool {
    a_start < b_end && b_start < a_end
}

fn find_bitmap_region(
    map: &[u8],
    needed_bytes: usize,
    exclusions: &[(usize, usize)],
) -> Result<usize, &'static str> {
    for record in memory_map_entries(map) {
        let entry = record?;
        if entry.entry_type != MULTIBOOT_MEMORY_AVAILABLE || entry.len == 0 {
            continue;
        }
        let raw_start = entry.addr as usize;
        let raw_end = entry
            .addr
            .saturating_add(entry.len)
            .min(BOOT_IDENTITY_LIMIT as u64) as usize;
        let mut cursor = raw_start.max(LOW_RESERVE_END).next_multiple_of(PAGE_SIZE);
        let limit = raw_end & !(PAGE_SIZE - 1);
        while cursor.checked_add(needed_bytes).is_some_and(|e| e <= limit) {
            let cand_end = cursor + needed_bytes;
            let mut bump = None;
            for &(es, ee) in exclusions {
                if ranges_overlap(cursor, cand_end, es, ee) {
                    bump = Some(ee.next_multiple_of(PAGE_SIZE));
                    break;
                }
            }
            if let Some(next) = bump {
                if next <= cursor {
                    break;
                }
                cursor = next;
                continue;
            }
            // Verify against every non-available descriptor in the map as well.
            let mut blocked = None;
            for r2 in memory_map_entries(map) {
                let e2 = r2?;
                if e2.entry_type == MULTIBOOT_MEMORY_AVAILABLE || e2.len == 0 {
                    continue;
                }
                let rs = e2.addr as usize;
                let re = e2.addr.saturating_add(e2.len).min(MAX_PHYS_ADDR as u64) as usize;
                if ranges_overlap(cursor, cand_end, rs, re) {
                    blocked = Some(re.next_multiple_of(PAGE_SIZE));
                    break;
                }
            }
            if let Some(next) = blocked {
                if next <= cursor {
                    break;
                }
                cursor = next;
                continue;
            }
            return Ok(cursor);
        }
    }
    Err("no contiguous low-memory region for PMM bitmaps")
}

fn mark_region_reserved(state: &mut PmmState, start_addr: usize, end_addr: usize) {
    if state.managed_frames == 0 || start_addr >= state.managed_limit {
        return;
    }
    let end = end_addr.min(state.managed_limit);
    let start_frame = start_addr / PAGE_SIZE;
    let end_frame = (end + PAGE_SIZE - 1) / PAGE_SIZE;

    for f in start_frame..end_frame.min(state.managed_frames) {
        if !bitmap_test(state.reserved_bitmap, f) {
            bitmap_set(state.reserved_bitmap, f);
            if !bitmap_test(state.alloc_bitmap, f) {
                bitmap_set(state.alloc_bitmap, f);
                if state.free_frames > 0 {
                    state.free_frames -= 1;
                }
            }
            state.reserved_frames += 1;
        }
    }
}

pub fn init(info: &MultibootInfo, kernel_start: usize, kernel_end: usize) -> Result<(), &'static str> {
    if info.flags & MULTIBOOT_INFO_MEM_MAP == 0 || info.mmap_length == 0 {
        return Err("boot memory map unavailable");
    }
    let map_start = info.mmap_addr as usize;
    let map_length = info.mmap_length as usize;
    let map_end = map_start.checked_add(map_length).ok_or("boot memory map overflows")?;
    if map_start < PAGE_SIZE || map_end > BOOT_IDENTITY_LIMIT {
        return Err("boot memory map outside the early identity mapping");
    }

    // The boot ABI supplies this physical range within the early identity map.
    let map = unsafe { core::slice::from_raw_parts(map_start as *const u8, map_length) };

    // Pass 1: size the bitmaps dynamically to the highest usable RAM address
    // reported by firmware, capped at 192 GiB (MAX_PHYS_ADDR).
    let mut highest_avail_end = 0usize;
    for record in memory_map_entries(map) {
        let entry = record?;
        if entry.entry_type != MULTIBOOT_MEMORY_AVAILABLE || entry.len == 0 {
            continue;
        }
        let end = entry.addr.saturating_add(entry.len).min(MAX_PHYS_ADDR as u64) as usize;
        highest_avail_end = highest_avail_end.max(end);
    }
    if highest_avail_end == 0 {
        return Err("boot memory map contains no usable frames");
    }

    let managed_frames = highest_avail_end / PAGE_SIZE;
    let managed_limit = managed_frames * PAGE_SIZE;
    let bitmap_bytes = managed_frames.div_ceil(8);
    let total_bitmap_bytes = bitmap_bytes
        .checked_mul(2)
        .ok_or("PMM bitmap size overflow")?
        .next_multiple_of(PAGE_SIZE);

    let info_start = info as *const MultibootInfo as usize;
    let info_end = info_start + core::mem::size_of::<MultibootInfo>();
    let (fb_start, fb_end) = if info.flags & MULTIBOOT_INFO_FRAMEBUFFER != 0 {
        let base = info.framebuffer_addr;
        let bytes = u64::from(info.framebuffer_pitch) * u64::from(info.framebuffer_height);
        if let Some(end) = base.checked_add(bytes).filter(|&end| end > base) {
            (base as usize, end as usize)
        } else {
            (0, 0)
        }
    } else {
        (0, 0)
    };

    let exclusions = [
        (0, LOW_RESERVE_END),
        (kernel_start, kernel_end),
        (map_start, map_end),
        (info_start, info_end),
        (fb_start, fb_end),
    ];
    let bitmap_base = find_bitmap_region(map, total_bitmap_bytes, &exclusions)?;
    let alloc_bitmap = bitmap_base as *mut u8;
    let reserved_bitmap = (bitmap_base + bitmap_bytes) as *mut u8;

    let mut state = PMM.lock();
    unsafe {
        core::ptr::write_bytes(alloc_bitmap, 0xFF, total_bitmap_bytes);
    }
    state.alloc_bitmap = alloc_bitmap;
    state.reserved_bitmap = reserved_bitmap;
    state.bitmap_bytes = bitmap_bytes;
    state.managed_frames = managed_frames;
    state.managed_limit = managed_limit;
    state.total_frames = 0;
    state.free_frames = 0;
    state.allocated_frames = 0;
    state.reserved_frames = 0;
    state.last_alloc_frame = 0;

    for record in memory_map_entries(map) {
        let entry = record?;
        if entry.entry_type != MULTIBOOT_MEMORY_AVAILABLE || entry.len == 0 {
            continue;
        }
        let base = entry.addr as usize;
        let limit = entry.addr.saturating_add(entry.len).min(managed_limit as u64) as usize;
        if base >= limit {
            continue;
        }
        let first = base.div_ceil(PAGE_SIZE);
        let end = limit / PAGE_SIZE;
        for frame in first..end {
            if bitmap_test(state.reserved_bitmap, frame) {
                bitmap_clear(state.reserved_bitmap, frame);
                bitmap_clear(state.alloc_bitmap, frame);
                state.free_frames += 1;
                state.total_frames += 1;
            }
        }
    }

    // A reserved descriptor wins even when firmware also reports overlapping RAM.
    for record in memory_map_entries(map) {
        let entry = record?;
        if entry.entry_type != MULTIBOOT_MEMORY_AVAILABLE && entry.len != 0 {
            let end = entry.addr.saturating_add(entry.len).min(MAX_PHYS_ADDR as u64) as usize;
            mark_region_reserved(&mut state, entry.addr as usize, end);
        }
    }

    // Keep the firmware handoff, PMM bitmaps, and live framebuffer outside allocator ownership.
    mark_region_reserved(&mut state, 0, LOW_RESERVE_END);
    mark_region_reserved(&mut state, kernel_start, kernel_end);
    mark_region_reserved(&mut state, map_start, map_end);
    mark_region_reserved(&mut state, info_start, info_end);
    mark_region_reserved(&mut state, bitmap_base, bitmap_base + total_bitmap_bytes);
    if fb_end > fb_start {
        mark_region_reserved(&mut state, fb_start, fb_end);
    }

    if state.free_frames == 0 {
        return Err("boot memory map contains no usable frames");
    }
    state.reserved_frames = state.total_frames.saturating_sub(state.free_frames);
    crate::drivers::serial::print("PMM Initialized: Managed Frames=");
    crate::drivers::serial::print_u64(state.total_frames as u64);
    crate::drivers::serial::print(", Free=");
    crate::drivers::serial::print_u64(state.free_frames as u64);
    crate::drivers::serial::print(" frames (bitmap ");
    crate::drivers::serial::print_u64((total_bitmap_bytes / 1024) as u64);
    crate::drivers::serial::print(" KiB, limit 0x");
    crate::drivers::serial::print_hex(state.managed_limit as u64);
    crate::drivers::serial::println(")");
    Ok(())
}

pub fn alloc_frame() -> Option<usize> {
    let mut state = PMM.lock();
    let total = state.managed_frames;
    if total == 0 || state.free_frames == 0 {
        return None;
    }

    let start = state.last_alloc_frame % total;
    let mut step = 0;
    while step < total {
        let i = (start + step) % total;

        // Fast skip fully-allocated bytes.
        if i % 8 == 0 && unsafe { *state.alloc_bitmap.add(i / 8) } == 0xFF {
            step += 8;
            continue;
        }

        if !bitmap_test(state.alloc_bitmap, i) && !bitmap_test(state.reserved_bitmap, i) {
            bitmap_set(state.alloc_bitmap, i);
            state.free_frames -= 1;
            state.allocated_frames += 1;
            state.last_alloc_frame = (i + 1) % total;
            return Some(i * PAGE_SIZE);
        }

        step += 1;
    }
    None
}

fn alloc_frames_in_range(state: &mut PmmState, count: usize, start_hint: usize, limit_frames: usize) -> Option<usize> {
    if limit_frames == 0 || state.free_frames < count {
        return None;
    }
    let start = start_hint % limit_frames;
    let mut run_start = 0;
    let mut run_len = 0;

    let mut i = start;
    while i < limit_frames {
        if run_len == 0 && i % 8 == 0 && unsafe { *state.alloc_bitmap.add(i / 8) } == 0xFF {
            i += 8;
            continue;
        }
        if !bitmap_test(state.alloc_bitmap, i) && !bitmap_test(state.reserved_bitmap, i) {
            if run_len == 0 {
                run_start = i;
            }
            run_len += 1;
            if run_len == count {
                for j in run_start..(run_start + count) {
                    bitmap_set(state.alloc_bitmap, j);
                }
                state.free_frames -= count;
                state.allocated_frames += count;
                if state.managed_frames > 0 {
                    state.last_alloc_frame = (run_start + count) % state.managed_frames;
                }
                return Some(run_start * PAGE_SIZE);
            }
        } else {
            run_len = 0;
        }
        i += 1;
    }
    run_len = 0;
    let mut i = 0;
    while i < start {
        if run_len == 0 && i % 8 == 0 && unsafe { *state.alloc_bitmap.add(i / 8) } == 0xFF {
            i += 8;
            continue;
        }
        if !bitmap_test(state.alloc_bitmap, i) && !bitmap_test(state.reserved_bitmap, i) {
            if run_len == 0 {
                run_start = i;
            }
            run_len += 1;
            if run_len == count {
                for j in run_start..(run_start + count) {
                    bitmap_set(state.alloc_bitmap, j);
                }
                state.free_frames -= count;
                state.allocated_frames += count;
                if state.managed_frames > 0 {
                    state.last_alloc_frame = (run_start + count) % state.managed_frames;
                }
                return Some(run_start * PAGE_SIZE);
            }
        } else {
            run_len = 0;
        }
        i += 1;
    }
    None
}

pub fn alloc_frames(count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    if count == 1 {
        return alloc_frame();
    }
    let mut state = PMM.lock();
    let total = state.managed_frames;
    let hint = state.last_alloc_frame;
    alloc_frames_in_range(&mut state, count, hint, total)
}

/// Allocate `count` contiguous frames strictly below `max_addr` (for 32-bit
/// DMA buffers or page tables referenced from 32-bit boot code).
pub fn alloc_frames_below(count: usize, max_addr: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let mut state = PMM.lock();
    let limit_frames = state.managed_frames.min(max_addr / PAGE_SIZE);
    let hint = if limit_frames > 0 {
        state.last_alloc_frame % limit_frames
    } else {
        0
    };
    alloc_frames_in_range(&mut state, count, hint, limit_frames)
}

pub fn free_frame(paddr: usize) -> Result<(), &'static str> {
    if paddr % PAGE_SIZE != 0 {
        return Err("Unaligned physical address");
    }

    let mut state = PMM.lock();
    if paddr >= state.managed_limit {
        return Err("Out of bounds physical address");
    }
    let frame = paddr / PAGE_SIZE;

    if bitmap_test(state.reserved_bitmap, frame) {
        return Err("Cannot free reserved frame");
    }
    if !bitmap_test(state.alloc_bitmap, frame) {
        return Err("Double free on frame");
    }

    bitmap_clear(state.alloc_bitmap, frame);
    state.free_frames += 1;
    state.allocated_frames -= 1;
    Ok(())
}

pub fn free_frames(paddr: usize, count: usize) -> Result<(), &'static str> {
    if paddr % PAGE_SIZE != 0 {
        return Err("Unaligned physical address");
    }
    if count == 0 {
        return Ok(());
    }
    let byte_len = count
        .checked_mul(PAGE_SIZE)
        .ok_or("Physical address range overflow")?;
    let end_addr = paddr
        .checked_add(byte_len)
        .ok_or("Physical address range overflow")?;

    let mut state = PMM.lock();
    if end_addr > state.managed_limit {
        return Err("Out of bounds physical address");
    }

    let start_frame = paddr / PAGE_SIZE;
    let end_frame = start_frame + count;

    // Validate the entire range before mutating allocator state.
    for frame in start_frame..end_frame {
        if bitmap_test(state.reserved_bitmap, frame) {
            return Err("Cannot free reserved frame");
        }
        if !bitmap_test(state.alloc_bitmap, frame) {
            return Err("Double free on frame");
        }
    }

    for frame in start_frame..end_frame {
        bitmap_clear(state.alloc_bitmap, frame);
    }
    state.free_frames += count;
    state.allocated_frames -= count;
    Ok(())
}

/// A temporary, identity-mapped buffer that bypasses the small kernel heap.
pub(crate) struct PageBuffer {
    address: usize,
    length: usize,
}

impl PageBuffer {
    pub fn new(length: usize) -> Option<Self> {
        if length == 0 {
            return None;
        }
        let address = alloc_frames(length.div_ceil(PAGE_SIZE))?;
        unsafe { (address as *mut u8).write_bytes(0, length) };
        Some(Self { address, length })
    }
}

impl core::ops::Deref for PageBuffer {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.address as *const u8, self.length) }
    }
}

impl core::ops::DerefMut for PageBuffer {
    fn deref_mut(&mut self) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.address as *mut u8, self.length) }
    }
}

impl Drop for PageBuffer {
    fn drop(&mut self) {
        let _ = free_frames(self.address, self.length.div_ceil(PAGE_SIZE));
    }
}

pub fn managed_limit() -> usize {
    PMM.lock().managed_limit
}

pub fn free_frames_count() -> usize {
    PMM.lock().free_frames
}

pub fn total_frames_count() -> usize {
    PMM.lock().total_frames
}

pub fn allocated_frames_count() -> usize {
    PMM.lock().allocated_frames
}

pub fn reserved_frames_count() -> usize {
    PMM.lock().reserved_frames
}


// ============================================================================
// Physical Frame Reference Counting (for Copy-on-Write / Shared Mappings)
// ============================================================================

const REFCOUNT_MAX_FRAMES: usize = 131_072; // Covers first 512 MiB of physical RAM
static FRAME_REFS: crate::sync::Spinlock<[u16; REFCOUNT_MAX_FRAMES]> =
    crate::sync::Spinlock::new([0u16; REFCOUNT_MAX_FRAMES]);

pub fn inc_frame_ref(paddr: usize) -> u16 {
    let idx = paddr >> 12;
    if idx >= REFCOUNT_MAX_FRAMES {
        return 1;
    }
    let mut refs = FRAME_REFS.lock();
    refs[idx] = refs[idx].saturating_add(1);
    refs[idx]
}

pub fn dec_frame_ref(paddr: usize) -> u16 {
    let idx = paddr >> 12;
    if idx >= REFCOUNT_MAX_FRAMES {
        return 0;
    }
    let mut refs = FRAME_REFS.lock();
    refs[idx] = refs[idx].saturating_sub(1);
    refs[idx]
}

pub fn frame_ref_count(paddr: usize) -> u16 {
    let idx = paddr >> 12;
    if idx >= REFCOUNT_MAX_FRAMES {
        return 0;
    }
    FRAME_REFS.lock()[idx]
}
