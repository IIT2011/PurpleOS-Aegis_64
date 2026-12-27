//! Aegis64 Inter-Process Communication (IPC)
//!
//! Provides fundamental kernel IPC primitives:
//!   - POSIX-Compliant Pipes: Thread-safe ring buffer FIFO with reference-counted
//!     read/write endpoints, EOF detection, and EPIPE / SIGPIPE semantics.
//!   - Shared Memory: Page-level cross-task mappings.

use crate::kernel::posix::EPIPE;
use crate::sync::Spinlock;

pub const PIPE_BUFFER_SIZE: usize = 4096;

pub struct Pipe {
    buffer: [u8; PIPE_BUFFER_SIZE],
    head: usize,
    tail: usize,
    count: usize,
    pub readers_count: usize,
    pub writers_count: usize,
}

impl Pipe {
    pub const fn new() -> Self {
        Self {
            buffer: [0; PIPE_BUFFER_SIZE],
            head: 0,
            tail: 0,
            count: 0,
            readers_count: 1,
            writers_count: 1,
        }
    }

    /// Non-blocking write into the ring buffer. Returns the number of bytes
    /// accepted, `-EPIPE` when no reader remains, or `-EAGAIN` when the
    /// buffer is full and no byte could be written. The registry spinlock
    /// cannot sleep, so a "would block" pipe is reported as EAGAIN and the
    /// caller (poll + retry) is responsible for waiting.
    pub fn write(&mut self, data: &[u8]) -> Result<usize, i64> {
        // POSIX requirement: writing to a pipe with no readers returns -EPIPE and raises SIGPIPE
        if self.readers_count == 0 {
            return Err(-EPIPE);
        }
        let mut written = 0;
        for &byte in data.iter() {
            if self.count >= PIPE_BUFFER_SIZE {
                break;
            }
            self.buffer[self.head] = byte;
            self.head = (self.head + 1) % PIPE_BUFFER_SIZE;
            self.count += 1;
            written += 1;
        }
        // A full pipe must not report Ok(0): a zero-length result for a
        // non-empty request looks like success/EOF to callers. Partial
        // writes are fine (POSIX allows them), a fully blocked one is EAGAIN.
        if written == 0 && !data.is_empty() {
            return Err(-crate::kernel::posix::EAGAIN);
        }
        Ok(written)
    }

    /// Non-blocking read from the ring buffer. Returns `Ok(0)` for EOF (all
    /// writers gone), otherwise `-EAGAIN` when empty but writers remain.
    /// Waiting is the caller's job (poll + retry) because the registry
    /// spinlock cannot sleep.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, i64> {
        if self.count == 0 {
            // If all write ends are closed and buffer is empty, return 0 (EOF)
            if self.writers_count == 0 {
                return Ok(0);
            }
            return Err(-crate::kernel::posix::EAGAIN);
        }

        let mut read_bytes = 0;
        while read_bytes < buf.len() && self.count > 0 {
            buf[read_bytes] = self.buffer[self.tail];
            self.tail = (self.tail + 1) % PIPE_BUFFER_SIZE;
            self.count -= 1;
            read_bytes += 1;
        }
        Ok(read_bytes)
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn len(&self) -> usize {
        self.count
    }
}

pub const MAX_PIPES: usize = 16;
static PIPE_REGISTRY: Spinlock<[Option<Pipe>; MAX_PIPES]> = Spinlock::new([
    None, None, None, None, None, None, None, None, None, None, None, None, None, None, None, None,
]);

pub fn create_pipe() -> Option<usize> {
    let mut reg = PIPE_REGISTRY.lock();
    for (i, slot) in reg.iter_mut().enumerate() {
        if slot.is_none() {
            *slot = Some(Pipe::new());
            return Some(i);
        }
    }
    None
}

pub fn pipe_write(id: usize, data: &[u8]) -> Result<usize, i64> {
    let mut reg = PIPE_REGISTRY.lock();
    if id >= MAX_PIPES {
        return Err(-crate::kernel::posix::EBADF);
    }
    match reg[id].as_mut() {
        Some(pipe) => pipe.write(data),
        None => Err(-crate::kernel::posix::EBADF),
    }
}

pub fn pipe_read(id: usize, buf: &mut [u8]) -> Result<usize, i64> {
    let mut reg = PIPE_REGISTRY.lock();
    if id >= MAX_PIPES {
        return Err(-crate::kernel::posix::EBADF);
    }
    match reg[id].as_mut() {
        Some(pipe) => pipe.read(buf),
        None => Err(-crate::kernel::posix::EBADF),
    }
}

pub fn pipe_add_reader(id: usize) {
    let mut reg = PIPE_REGISTRY.lock();
    if id < MAX_PIPES {
        if let Some(pipe) = reg[id].as_mut() {
            pipe.readers_count = pipe.readers_count.saturating_add(1);
        }
    }
}

pub fn pipe_add_writer(id: usize) {
    let mut reg = PIPE_REGISTRY.lock();
    if id < MAX_PIPES {
        if let Some(pipe) = reg[id].as_mut() {
            pipe.writers_count = pipe.writers_count.saturating_add(1);
        }
    }
}

pub fn pipe_close_reader(id: usize) {
    let mut reg = PIPE_REGISTRY.lock();
    if id < MAX_PIPES {
        if let Some(pipe) = reg[id].as_mut() {
            pipe.readers_count = pipe.readers_count.saturating_sub(1);
            if pipe.readers_count == 0 && pipe.writers_count == 0 {
                reg[id] = None;
            }
        }
    }
}

pub fn pipe_close_writer(id: usize) {
    let mut reg = PIPE_REGISTRY.lock();
    if id < MAX_PIPES {
        if let Some(pipe) = reg[id].as_mut() {
            pipe.writers_count = pipe.writers_count.saturating_sub(1);
            if pipe.readers_count == 0 && pipe.writers_count == 0 {
                reg[id] = None;
            }
        }
    }
}

pub fn pipe_readable_bytes(id: usize) -> usize {
    let reg = PIPE_REGISTRY.lock();
    if id < MAX_PIPES {
        if let Some(pipe) = reg[id].as_ref() {
            return pipe.count;
        }
    }
    0
}

pub fn pipe_poll_state(id: usize) -> (bool, bool, bool, bool) {
    let reg = PIPE_REGISTRY.lock();
    if id >= MAX_PIPES {
        return (false, false, false, true);
    }
    match reg[id].as_ref() {
        Some(pipe) => (
            pipe.count > 0 || pipe.writers_count == 0,
            pipe.readers_count > 0 && pipe.count < PIPE_BUFFER_SIZE,
            pipe.writers_count == 0 || pipe.readers_count == 0,
            false,
        ),
        None => (false, false, false, true),
    }
}

pub fn pipe_close_legacy(id: usize) {
    let mut reg = PIPE_REGISTRY.lock();
    if id < MAX_PIPES {
        reg[id] = None;
    }
}

pub fn pipe_close(id: usize) {
    pipe_close_reader(id);
    pipe_close_writer(id);
}

pub fn destroy_pipe(id: usize) {
    let mut reg = PIPE_REGISTRY.lock();
    if id < MAX_PIPES {
        reg[id] = None;
    }
}

pub fn active_pipe_count() -> usize {
    let reg = PIPE_REGISTRY.lock();
    reg.iter().filter(|p| p.is_some()).count()
}

// ============================================================================
// Shared Memory IPC Regions (Zero-Copy Inter-Process Memory)
// ============================================================================

pub const MAX_SHM_REGIONS: usize = 16;
pub const MAX_SHM_PAGES: usize = 64;

/// One recorded SHM attachment (K-07). Fork-inherited mappings have
/// no record (documented residual): their existence keeps ref_count
/// above the recorded count, so the death sweep never frees frames
/// out from under them (`attach_overflow` also blocks freeing).
#[derive(Copy, Clone)]
pub struct ShmAttach {
    pub pid: u32,
    pub cr3: u64,
    pub vaddr: u64,
    pub valid: bool,
}

impl ShmAttach {
    const EMPTY: Self = Self {
        pid: 0,
        cr3: 0,
        vaddr: 0,
        valid: false,
    };
}

pub const MAX_SHM_ATTACH: usize = 8;
/// K-07 per-owner quota: one pid may own at most this many regions.
pub const MAX_SHM_PER_OWNER: usize = 8;

#[derive(Copy, Clone)]
pub struct ShmRegion {
    pub in_use: bool,
    pub key: u64,
    pub phys_base: usize,
    pub pages: usize,
    pub owner_pid: u32,
    pub owner_uid: u16,
    pub ref_count: u32,
    pub attaches: [ShmAttach; MAX_SHM_ATTACH],
    /// Number of attachments that could not be recorded because the attach
    /// table was full (`ref_count` still counts each one). A count, not a
    /// flag, so unmapping an unrecorded attachment retires exactly one and
    /// the region can eventually reach ref_count == 0 instead of leaking.
    pub attach_overflow: u32,
}

impl ShmRegion {
    const EMPTY: Self = Self {
        in_use: false,
        key: 0,
        phys_base: 0,
        pages: 0,
        owner_pid: 0,
        owner_uid: 0,
        ref_count: 0,
        attaches: [ShmAttach::EMPTY; MAX_SHM_ATTACH],
        attach_overflow: 0,
    };
}

static SHM_REGISTRY: Spinlock<[ShmRegion; MAX_SHM_REGIONS]> =
    Spinlock::new([ShmRegion::EMPTY; MAX_SHM_REGIONS]);

pub fn shm_create(
    key: u64,
    pages: usize,
    owner_pid: u32,
    owner_uid: u16,
) -> Result<usize, &'static str> {
    if pages == 0 || pages > MAX_SHM_PAGES {
        return Err("Invalid shared memory page count");
    }
    let mut reg = SHM_REGISTRY.lock();
    if key != 0 {
        for (idx, r) in reg.iter().enumerate() {
            if r.in_use && r.key == key {
                // K-07: key collision with another user's region is
                // not a success — never hand back a foreign slot id.
                if r.owner_uid != owner_uid {
                    return Err("SHM key in use");
                }
                return Ok(idx);
            }
        }
    }
    // K-07: per-owner quota stops one task exhausting the table.
    let owned = reg
        .iter()
        .filter(|r| r.in_use && r.owner_pid == owner_pid)
        .count();
    if owned >= MAX_SHM_PER_OWNER {
        return Err("SHM owner quota exceeded");
    }
    let slot = reg
        .iter()
        .position(|r| !r.in_use)
        .ok_or("Shared memory table full")?;
    let phys_base = crate::mm::pmm::alloc_frames(pages).ok_or("Out of memory for SHM")?;
    unsafe {
        core::ptr::write_bytes(phys_base as *mut u8, 0, pages * crate::mm::pmm::PAGE_SIZE);
    }
    reg[slot] = ShmRegion {
        in_use: true,
        key,
        phys_base,
        pages,
        owner_pid,
        owner_uid,
        ref_count: 0,
        attaches: [ShmAttach::EMPTY; MAX_SHM_ATTACH],
        attach_overflow: 0,
    };
    Ok(slot)
}

pub fn shm_pages(id: usize) -> Option<usize> {
    let reg = SHM_REGISTRY.lock();
    if id < MAX_SHM_REGIONS && reg[id].in_use {
        Some(reg[id].pages)
    } else {
        None
    }
}

/// Returns `(owner_pid, owner_uid)` for an in-use region.
pub fn shm_owner(id: usize) -> Option<(u32, u16)> {
    let reg = SHM_REGISTRY.lock();
    if id < MAX_SHM_REGIONS && reg[id].in_use {
        Some((reg[id].owner_pid, reg[id].owner_uid))
    } else {
        None
    }
}

pub fn shm_map(
    id: usize,
    pml4: *mut crate::mm::vmm::PageTable,
    vaddr: u64,
    writable: bool,
    pid: u32,
) -> Result<usize, &'static str> {
    if (vaddr & 0xFFF) != 0 {
        return Err("Unaligned SHM virtual address");
    }
    let (phys_base, pages) = {
        let reg = SHM_REGISTRY.lock();
        if id >= MAX_SHM_REGIONS || !reg[id].in_use {
            return Err("Invalid SHM region");
        }
        (reg[id].phys_base, reg[id].pages)
    };
    vaddr
        .checked_add(pages as u64 * 4096)
        .ok_or("SHM address range overflow")?;
    // Refuse to map over an existing mapping: map_page replaces the PTE and
    // the old frame leaks (process teardown only frees PAGE_SW_OWNED frames).
    for i in 0..pages {
        if crate::mm::vmm::get_mapping(pml4, vaddr + (i as u64 * 4096)).is_some() {
            return Err("SHM address range already mapped");
        }
    }
    {
        // Bookkeeping only after the range is known free. Re-check that the
        // region we validated is still the same one.
        let mut reg = SHM_REGISTRY.lock();
        if id >= MAX_SHM_REGIONS
            || !reg[id].in_use
            || reg[id].phys_base != phys_base
            || reg[id].pages != pages
        {
            return Err("Invalid SHM region");
        }
        reg[id].ref_count = reg[id].ref_count.saturating_add(1);
        // K-07: record the attacher so owner death can detach safely.
        match reg[id].attaches.iter_mut().find(|a| !a.valid) {
            Some(slot) => {
                *slot = ShmAttach {
                    pid,
                    cr3: pml4 as u64,
                    vaddr,
                    valid: true,
                }
            }
            None => reg[id].attach_overflow = reg[id].attach_overflow.saturating_add(1),
        }
    }
    // Intentionally omit PAGE_SW_OWNED so process teardown never frees shared backing frames.
    let mut flags = crate::mm::vmm::PAGE_PRESENT
        | crate::mm::vmm::PAGE_USER
        | crate::mm::vmm::PAGE_NO_EXECUTE;
    if writable {
        flags |= crate::mm::vmm::PAGE_WRITABLE;
    }
    for i in 0..pages {
        let page_v = vaddr + (i as u64 * 4096);
        let page_p = (phys_base as u64) + (i as u64 * 4096);
        if let Err(e) = crate::mm::vmm::map_page(pml4, page_v, page_p, flags) {
            for j in 0..i {
                let pv = vaddr + (j as u64 * 4096);
                let expected = phys_base as u64 + (j as u64 * 4096);
                // Only roll back pages that are really ours: a racing
                // shm_map at the same address must not be unmapped by us.
                if let Some((pa, _)) = crate::mm::vmm::get_mapping(pml4, pv) {
                    if (pa & !0xFFF) == expected {
                        let _ = crate::mm::vmm::unmap_page(pml4, pv);
                    }
                }
            }
            let mut reg = SHM_REGISTRY.lock();
            if id < MAX_SHM_REGIONS && reg[id].in_use {
                reg[id].ref_count = reg[id].ref_count.saturating_sub(1);
                if let Some(rec) = reg[id]
                    .attaches
                    .iter_mut()
                    .find(|a| a.valid && a.pid == pid && a.cr3 == pml4 as u64 && a.vaddr == vaddr)
                {
                    *rec = ShmAttach::EMPTY;
                } else {
                    reg[id].attach_overflow = reg[id].attach_overflow.saturating_sub(1);
                }
            }
            return Err(e);
        }
    }
    Ok(pages * 4096)
}

/// Unmaps a previously mapped SHM region from `pml4` at `vaddr` and drops
/// one attachment reference. The backing frames are intentionally left alive
/// for the remaining attachers; use `shm_destroy` once `ref_count` reaches 0.
pub fn shm_unmap(
    id: usize,
    pml4: *mut crate::mm::vmm::PageTable,
    vaddr: u64,
    pid: u32,
) -> Result<(), &'static str> {
    if (vaddr & 0xFFF) != 0 {
        return Err("Unaligned SHM virtual address");
    }
    let pages = {
        let reg = SHM_REGISTRY.lock();
        if id >= MAX_SHM_REGIONS || !reg[id].in_use {
            return Err("Invalid SHM region");
        }
        reg[id].pages
    };
    // Refuse to tear down bookkeeping for an address that was never mapped.
    if crate::mm::vmm::get_mapping(pml4, vaddr).is_none() {
        return Err("SHM mapping not found");
    }
    // Retire exactly one accounted attachment *before* touching the page
    // tables: an unrecorded (fork-inherited) mapping is refused without
    // unmapping, and two concurrent unmaps cannot double-decrement (record
    // removal is serialized by the registry lock).
    #[allow(unused_assignments)]
    let mut destroy_candidate = false;
    {
        let mut reg = SHM_REGISTRY.lock();
        if id >= MAX_SHM_REGIONS || !reg[id].in_use {
            return Err("Invalid SHM region");
        }
        let r = &mut reg[id];
        if let Some(rec) = r.attaches.iter_mut().find(|a| {
            a.valid && a.pid == pid && a.cr3 == pml4 as u64 && a.vaddr == vaddr
        }) {
            *rec = ShmAttach::EMPTY;
            r.ref_count = r.ref_count.saturating_sub(1);
        } else if r.attach_overflow > 0 {
            // One unrecorded attachment (attach table was full).
            r.attach_overflow -= 1;
            r.ref_count = r.ref_count.saturating_sub(1);
        } else {
            return Err("SHM attachment not found");
        }
        // Reaching zero refs with no attachment left is the only proof that
        // the backing frames are unreferenced.
        destroy_candidate = r.ref_count == 0
            && r.attach_overflow == 0
            && !r.attaches.iter().any(|a| a.valid);
    }
    let mut first_error = None;
    for i in 0..pages {
        if let Err(e) = crate::mm::vmm::unmap_page(pml4, vaddr + i as u64 * 4096) {
            if first_error.is_none() {
                first_error = Some(e);
            }
        }
    }
    // No syscall removes SHM regions, so the last detacher frees the
    // backing frames; otherwise every created region would leak pages
    // until reboot (the registry only has MAX_SHM_REGIONS slots). Only do
    // that once the range is really gone from the page tables.
    let still_mapped = (0..pages)
        .any(|i| crate::mm::vmm::get_mapping(pml4, vaddr + i as u64 * 4096).is_some());
    if destroy_candidate && !still_mapped {
        let _ = shm_destroy(id);
    }
    match first_error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// K-07 death sweep: detach every attachment of `tid`; destroy
/// regions it owned once no recorded attacher remains and the
/// refcount reaches 0; otherwise transfer ownership to a surviving
/// attacher. Regions with unrecorded (fork-inherited) attachments
/// are orphaned (owner_pid = 0), never freed under a live mapping.
pub fn release_shm_for_task(tid: u32) {
    if tid == 0 {
        return;
    }
    let mut to_free: [(usize, usize); MAX_SHM_REGIONS] = [(0, 0); MAX_SHM_REGIONS];
    let mut free_count = 0usize;
    {
        let mut reg = SHM_REGISTRY.lock();
        for r in reg.iter_mut() {
            if !r.in_use {
                continue;
            }
            let mut removed = 0u32;
            for a in r.attaches.iter_mut() {
                if a.valid && a.pid == tid {
                    *a = ShmAttach::EMPTY;
                    removed += 1;
                }
            }
            if removed > 0 {
                r.ref_count = r.ref_count.saturating_sub(removed);
            }
            if r.owner_pid == tid {
                match r.attaches.iter().find(|a| a.valid) {
                    Some(survivor) => {
                        r.owner_pid = survivor.pid;
                    }
                    None => {
                        // ref_count == 0 proves nothing is attached; an
                        // outstanding overflow entry keeps us conservative.
                        if r.ref_count == 0 && r.attach_overflow == 0 {
                            to_free[free_count] = (r.phys_base, r.pages);
                            free_count += 1;
                            *r = ShmRegion::EMPTY;
                        } else {
                            r.owner_pid = 0; // orphaned; uid-gated map still applies
                        }
                    }
                }
            }
        }
    }
    for &(phys, pages) in &to_free[..free_count] {
        if phys != 0 && pages > 0 {
            let _ = crate::mm::pmm::free_frames(phys, pages);
        }
    }
}

/// K-07 exec sweep: detach attachments belonging to a destroyed
/// address space (owner unchanged — same pid continues).
pub fn release_shm_for_cr3(cr3: u64) {
    if cr3 == 0 {
        return;
    }
    let mut reg = SHM_REGISTRY.lock();
    for r in reg.iter_mut() {
        if !r.in_use {
            continue;
        }
        let mut removed = 0u32;
        for a in r.attaches.iter_mut() {
            if a.valid && a.cr3 == cr3 {
                *a = ShmAttach::EMPTY;
                removed += 1;
            }
        }
        if removed > 0 {
            r.ref_count = r.ref_count.saturating_sub(removed);
        }
    }
}

/// Finds a free user virtual range of `pages` pages in `pml4`, scanning from
/// a high scratch base that sits clear of the APEXEC image/heap/stack layout.
pub fn find_free_user_range(
    pml4: *mut crate::mm::vmm::PageTable,
    pages: usize,
) -> Option<u64> {
    if pages == 0 || pages > MAX_SHM_PAGES {
        return None;
    }
    let len = pages as u64 * 4096;
    let mut candidate: u64 = 0x0000_2000_0000_0000;
    const LIMIT: u64 = 0x0000_7000_0000_0000;
    while candidate + len <= LIMIT {
        let mut free = true;
        let mut addr = candidate;
        while addr < candidate + len {
            if crate::mm::vmm::get_mapping(pml4, addr).is_some() {
                free = false;
                break;
            }
            addr += 4096;
        }
        if free {
            return Some(candidate);
        }
        candidate += 4096;
    }
    None
}

pub fn shm_destroy(id: usize) -> Result<(), &'static str> {
    let mut reg = SHM_REGISTRY.lock();
    if id >= MAX_SHM_REGIONS || !reg[id].in_use {
        return Err("Invalid SHM region");
    }
    // Destroy only when nothing can still reference the frames.
    if reg[id].ref_count > 0
        || reg[id].attach_overflow > 0
        || reg[id].attaches.iter().any(|a| a.valid)
    {
        return Err("SHM region still attached");
    }
    let phys = reg[id].phys_base;
    let pages = reg[id].pages;
    reg[id] = ShmRegion::EMPTY;
    drop(reg);
    let _ = crate::mm::pmm::free_frames(phys, pages);
    Ok(())
}
