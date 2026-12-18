//! Asynchronous Zero-Copy I/O Ring (`io_uring`-style SQ/CQ over shared DMA/pinned pages)

use crate::sync::Spinlock;
use core::sync::atomic::{AtomicU32, Ordering};

pub const MAX_IO_RINGS: usize = 8;
pub const IO_RING_DEPTH: usize = 32;
pub const MAX_DMA_BUFS: usize = 16;

#[repr(u8)]
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum IoOpcode {
    Nop = 0,
    ReadVfs = 1,
    WriteVfs = 2,
    NetSend = 3,
    NetRecv = 4,
    Fsync = 5,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct IoSqe {
    pub opcode: u8,
    pub flags: u8,
    pub fd: i32,
    pub offset: u64,
    pub addr: u64,
    pub len: u32,
    pub user_data: u64,
}

impl IoSqe {
    pub const EMPTY: Self = Self {
        opcode: 0,
        flags: 0,
        fd: -1,
        offset: 0,
        addr: 0,
        len: 0,
        user_data: 0,
    };
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct IoCqe {
    pub user_data: u64,
    pub res: i64,
    pub flags: u32,
}

impl IoCqe {
    pub const EMPTY: Self = Self {
        user_data: 0,
        res: 0,
        flags: 0,
    };
}

#[derive(Copy, Clone)]
struct RegisteredDmaBuf {
    in_use: bool,
    phys_addr: usize,
    pages: usize,
    owner_pid: u32,
    /// Non-zero while a submission is doing I/O into/out of this
    /// buffer. The buffer cannot be unregistered or reused meanwhile.
    in_flight: u32,
}

impl RegisteredDmaBuf {
    const EMPTY: Self = Self {
        in_use: false,
        phys_addr: 0,
        pages: 0,
        owner_pid: 0,
        in_flight: 0,
    };
}

pub struct IoRing {
    pub active: bool,
    pub owner_pid: u32,
    pub sq: [IoSqe; IO_RING_DEPTH],
    pub sq_head: AtomicU32,
    pub sq_tail: AtomicU32,
    pub cq: [IoCqe; IO_RING_DEPTH],
    pub cq_head: AtomicU32,
    pub cq_tail: AtomicU32,
    pub total_submitted: u64,
    pub total_completed: u64,
}

impl IoRing {
    const EMPTY: Self = Self {
        active: false,
        owner_pid: 0,
        sq: [IoSqe::EMPTY; IO_RING_DEPTH],
        sq_head: AtomicU32::new(0),
        sq_tail: AtomicU32::new(0),
        cq: [IoCqe::EMPTY; IO_RING_DEPTH],
        cq_head: AtomicU32::new(0),
        cq_tail: AtomicU32::new(0),
        total_submitted: 0,
        total_completed: 0,
    };
}

static IO_RINGS: Spinlock<[IoRing; MAX_IO_RINGS]> = Spinlock::new([IoRing::EMPTY; MAX_IO_RINGS]);
static DMA_BUFS: Spinlock<[RegisteredDmaBuf; MAX_DMA_BUFS]> =
    Spinlock::new([RegisteredDmaBuf::EMPTY; MAX_DMA_BUFS]);

/// Caller identity for ring operations. Kernel (ring-0) code is
/// trusted; user tasks may only operate rings they own.
fn caller_pid() -> u32 {
    crate::kernel::posix::posix_getpid() as u32
}

fn ring_call_allowed(ring: &IoRing) -> bool {
    !crate::kernel::posix::current_task_is_user() || ring.owner_pid == caller_pid()
}

pub fn setup(owner_pid: u32) -> Result<usize, &'static str> {
    let mut rings = IO_RINGS.lock();
    let idx = rings
        .iter()
        .position(|r| !r.active)
        .ok_or("No free io_ring slots")?;
    rings[idx] = IoRing::EMPTY;
    rings[idx].active = true;
    rings[idx].owner_pid = owner_pid;
    Ok(idx)
}

pub fn register_dma_buf(pages: usize, owner_pid: u32) -> Result<(usize, usize), &'static str> {
    if pages == 0 || pages > 64 {
        return Err("Invalid DMA buffer page count");
    }
    let mut bufs = DMA_BUFS.lock();
    let idx = bufs
        .iter()
        .position(|b| !b.in_use)
        .ok_or("DMA buffer table full")?;
    let phys = crate::mm::pmm::alloc_frames(pages).ok_or("Out of memory for DMA buffer")?;
    unsafe {
        core::ptr::write_bytes(phys as *mut u8, 0, pages * crate::mm::pmm::PAGE_SIZE);
    }
    bufs[idx] = RegisteredDmaBuf {
        in_use: true,
        phys_addr: phys,
        pages,
        owner_pid,
        in_flight: 0,
    };
    Ok((idx, phys))
}

pub fn unregister_dma_buf(buf_idx: usize, owner_pid: u32) -> Result<(), &'static str> {
    let mut bufs = DMA_BUFS.lock();
    if buf_idx >= MAX_DMA_BUFS || !bufs[buf_idx].in_use {
        return Err("Invalid DMA buffer index");
    }
    if bufs[buf_idx].owner_pid != owner_pid {
        return Err("DMA buffer ownership mismatch");
    }
    if bufs[buf_idx].in_flight != 0 {
        return Err("DMA buffer has in-flight I/O");
    }
    let phys = bufs[buf_idx].phys_addr;
    let pages = bufs[buf_idx].pages;
    bufs[buf_idx] = RegisteredDmaBuf::EMPTY;
    drop(bufs);
    if phys != 0 && pages > 0 {
        let _ = crate::mm::pmm::free_frames(phys, pages);
    }
    Ok(())
}

pub fn destroy_ring(ring_id: usize, owner_pid: u32) -> Result<(), &'static str> {
    let mut rings = IO_RINGS.lock();
    if ring_id >= MAX_IO_RINGS || !rings[ring_id].active {
        return Err("Invalid io_ring ID");
    }
    if rings[ring_id].owner_pid != owner_pid {
        return Err("io_ring ownership mismatch");
    }
    rings[ring_id] = IoRing::EMPTY;
    Ok(())
}

pub fn push_sqe(ring_id: usize, sqe: IoSqe) -> Result<(), &'static str> {
    let mut rings = IO_RINGS.lock();
    if ring_id >= MAX_IO_RINGS || !rings[ring_id].active {
        return Err("Invalid io_ring ID");
    }
    let ring = &mut rings[ring_id];
    if !ring_call_allowed(ring) {
        return Err("io_ring ownership mismatch");
    }
    let tail = ring.sq_tail.load(Ordering::Relaxed);
    let head = ring.sq_head.load(Ordering::Acquire);
    if tail.wrapping_sub(head) as usize >= IO_RING_DEPTH {
        return Err("Submission queue full");
    }
    let slot = (tail as usize) % IO_RING_DEPTH;
    ring.sq[slot] = sqe;
    ring.sq_tail.store(tail.wrapping_add(1), Ordering::Release);
    Ok(())
}

pub fn submit_and_process(ring_id: usize, max_batch: usize) -> Result<usize, &'static str> {
    let mut processed = 0usize;
    let limit = max_batch.min(IO_RING_DEPTH);

    while processed < limit {
        let (ring_owner_pid, sqe) = {
            let mut rings = IO_RINGS.lock();
            if ring_id >= MAX_IO_RINGS || !rings[ring_id].active {
                return Err("Invalid io_ring ID");
            }
            if !ring_call_allowed(&rings[ring_id]) {
                return Err("io_ring ownership mismatch");
            }
            let ring = &mut rings[ring_id];
            let head = ring.sq_head.load(Ordering::Relaxed);
            let tail = ring.sq_tail.load(Ordering::Acquire);
            if head == tail {
                break;
            }
            let item = ring.sq[(head as usize) % IO_RING_DEPTH];
            ring.sq_head.store(head.wrapping_add(1), Ordering::Release);
            ring.total_submitted = ring.total_submitted.saturating_add(1);
            (ring.owner_pid, item)
        };

        let res: i64 = match sqe.opcode {
            0 => 0, // Nop
            1 => {
                // ReadVfs using registered DMA buffer index in sqe.addr
                let buf_idx = sqe.addr as usize;
                if sqe.fd < 0 {
                    -9 // -EBADF
                } else {
                    // Pin the buffer under DMA_BUFS, then run the blocking
                    // VFS I/O after dropping the lock. The pin keeps a
                    // concurrent unregister from freeing the pages, and a
                    // second submission using the same buffer is rejected
                    // instead of aliasing it.
                    let (pinned, busy) = {
                        let mut bufs = DMA_BUFS.lock();
                        if buf_idx < MAX_DMA_BUFS
                            && bufs[buf_idx].in_use
                            && bufs[buf_idx].owner_pid == ring_owner_pid
                        {
                            let cap = bufs[buf_idx].pages * 4096;
                            let len = sqe.len as usize;
                            if len > cap {
                                (None, false)
                            } else if bufs[buf_idx].in_flight != 0 {
                                (None, true)
                            } else {
                                bufs[buf_idx].in_flight = 1;
                                (Some((bufs[buf_idx].phys_addr, len)), false)
                            }
                        } else {
                            (None, false)
                        }
                    };
                    match pinned {
                        Some((phys, len)) => {
                            let dst = unsafe {
                                core::slice::from_raw_parts_mut(phys as *mut u8, len)
                            };
                            let res = crate::kernel::posix::posix_pread64(
                                sqe.fd as usize,
                                dst,
                                sqe.offset as i64,
                            )
                            .map(|n| n as i64)
                            .unwrap_or_else(|e| e);
                            let mut bufs = DMA_BUFS.lock();
                            if buf_idx < MAX_DMA_BUFS {
                                bufs[buf_idx].in_flight = 0;
                            }
                            res
                        }
                        None if busy => -16, // -EBUSY
                        None => -14,         // -EFAULT
                    }
                }
            }
            2 => {
                // WriteVfs from registered DMA buffer index
                let buf_idx = sqe.addr as usize;
                if sqe.fd < 0 {
                    -9 // -EBADF
                } else {
                    let (pinned, busy) = {
                        let mut bufs = DMA_BUFS.lock();
                        if buf_idx < MAX_DMA_BUFS
                            && bufs[buf_idx].in_use
                            && bufs[buf_idx].owner_pid == ring_owner_pid
                        {
                            let cap = bufs[buf_idx].pages * 4096;
                            let len = sqe.len as usize;
                            if len > cap {
                                (None, false)
                            } else if bufs[buf_idx].in_flight != 0 {
                                (None, true)
                            } else {
                                bufs[buf_idx].in_flight = 1;
                                (Some((bufs[buf_idx].phys_addr, len)), false)
                            }
                        } else {
                            (None, false)
                        }
                    };
                    match pinned {
                        Some((phys, len)) => {
                            let src = unsafe {
                                core::slice::from_raw_parts(phys as *const u8, len)
                            };
                            let res = crate::kernel::posix::posix_write(sqe.fd as usize, src)
                                .map(|n| n as i64)
                                .unwrap_or_else(|e| e);
                            let mut bufs = DMA_BUFS.lock();
                            if buf_idx < MAX_DMA_BUFS {
                                bufs[buf_idx].in_flight = 0;
                            }
                            res
                        }
                        None if busy => -16, // -EBUSY
                        None => -14,
                    }
                }
            }
            5 => crate::kernel::storage::with_fs_writable(|fs| fs.sync())
                .and_then(|r| r.ok())
                .map(|_| 0)
                .unwrap_or(-5),
            _ => -38, // -ENOSYS
        };

        let mut rings = IO_RINGS.lock();
        // Only post the completion into the same ring instance that
        // submitted it; a destroy/re-setup while I/O was in flight must
        // not leak results into another task's ring.
        if ring_id < MAX_IO_RINGS
            && rings[ring_id].active
            && rings[ring_id].owner_pid == ring_owner_pid
        {
            let ring = &mut rings[ring_id];
            let cq_tail = ring.cq_tail.load(Ordering::Relaxed);
            let cq_head = ring.cq_head.load(Ordering::Acquire);
            if (cq_tail.wrapping_sub(cq_head) as usize) < IO_RING_DEPTH {
                ring.cq[(cq_tail as usize) % IO_RING_DEPTH] = IoCqe {
                    user_data: sqe.user_data,
                    res,
                    flags: 0,
                };
                ring.cq_tail.store(cq_tail.wrapping_add(1), Ordering::Release);
                ring.total_completed = ring.total_completed.saturating_add(1);
            }
        }
        processed += 1;
    }

    Ok(processed)
}

pub fn pop_cqe(ring_id: usize) -> Option<IoCqe> {
    let mut rings = IO_RINGS.lock();
    if ring_id >= MAX_IO_RINGS || !rings[ring_id].active {
        return None;
    }
    let ring = &mut rings[ring_id];
    if !ring_call_allowed(ring) {
        return None;
    }
    let head = ring.cq_head.load(Ordering::Relaxed);
    let tail = ring.cq_tail.load(Ordering::Acquire);
    if head == tail {
        return None;
    }
    let cqe = ring.cq[(head as usize) % IO_RING_DEPTH];
    ring.cq_head.store(head.wrapping_add(1), Ordering::Release);
    Some(cqe)
}
