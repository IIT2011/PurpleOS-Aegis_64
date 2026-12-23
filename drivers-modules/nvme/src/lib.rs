//! NVMe block driver (APDRV ABI v3).
//!
//! Port of the kernel's polled NVMe driver (`src/drivers/storage/nvme.rs`)
//! to the APDRV module ABI: NVMe PCI-class binding, BAR mapping through
//! `mmio_map_range`, admin + one I/O queue pair over coherent DMA, first
//! active namespace discovery, and `BlockOpsV1` registration with
//! `blk_register`.
//!
//! Deliberate limits (see REPORT.md):
//! - The driver ABI has no timer import, so the kernel's APIC-timer
//!   deadlines become bounded spin budgets.
//! - A controller already driven by the boot core is declined, not reset:
//!   the kernel-side quiesce + block-registry repoint for storage handoff
//!   does not exist yet.
//! - One controller per module instance, matching the other APDRV modules.

#![no_std]
#![no_main]

use aegis_driver_sdk::*;
use core::ffi::c_void;
use core::ptr;
use core::sync::atomic::{fence, AtomicBool, Ordering};

// ---- PCI identity (class match only; no vendor/device IDs claimed) ----
const NVME_CLASS: u8 = 0x01;
const NVME_SUBCLASS: u8 = 0x08;
const NVME_PROG_IF: u8 = 0x02;

// ---- Controller registers (BAR0, NVMe 1.x) ----
const CAP: usize = 0;
const INTMS: usize = 0x0c;
const CC: usize = 0x14;
const CSTS: usize = 0x1c;
const AQA: usize = 0x24;
const ASQ: usize = 0x28;
const ACQ: usize = 0x30;
const DOORBELLS: usize = 0x1000;

const ENABLE: u32 = 1;
const READY: u32 = 1;
const FATAL: u32 = 2;
const SQ_ENTRY_SHIFT: u32 = 6;
const CQ_ENTRY_SHIFT: u32 = 4;

const DMA_PAGE: usize = 4096;
// admin SQ + admin CQ + I/O SQ + I/O CQ + one 4 KiB data buffer.
const DMA_BYTES: usize = 5 * DMA_PAGE;

// ---- Admin / I/O opcodes ----
const ADMIN_CREATE_SQ: u32 = 1;
const ADMIN_CREATE_CQ: u32 = 5;
const ADMIN_IDENTIFY: u32 = 6;
const ADMIN_SET_FEATURES: u32 = 9;
const NUMBER_OF_QUEUES: u32 = 7;
const IO_FLUSH: u32 = 0;
const IO_WRITE: u32 = 1;
const IO_READ: u32 = 2;

// The APDRV import surface has no timer, so the kernel's APIC-timer
// deadlines become bounded spin budgets. Every waited-on iteration performs
// at least one MMIO read, so these are conservative but not time-calibrated.
const RESET_SPINS: u64 = 2_000_000;
const READY_SPINS: u64 = 20_000_000;
const IO_SPINS: u64 = 20_000_000;

// ---- Register access helpers (same shape as the kernel driver) ----

fn read_reg(base: usize, offset: usize) -> u32 {
    unsafe { ptr::read_volatile((base + offset) as *const u32) }
}

fn write_reg(base: usize, offset: usize, value: u32) {
    unsafe { ptr::write_volatile((base + offset) as *mut u32, value) }
}

fn write_addr(base: usize, offset: usize, addr: usize) {
    write_reg(base, offset, addr as u32);
    write_reg(base, offset + 4, (addr as u64 >> 32) as u32);
}

/// Poll CSTS until `csts & mask == want`, bounded by `spins`.
fn wait_csts(base: usize, mask: u32, want: u32, spins: u64) -> bool {
    for _ in 0..spins {
        if read_reg(base, CSTS) & mask == want {
            return true;
        }
        core::hint::spin_loop();
    }
    read_reg(base, CSTS) & mask == want
}

// ---- Submission/completion queue ----

struct Queue {
    sq: usize,
    cq: usize,
    id: u16,
    depth: u16,
    tail: u16,
    head: u16,
    cid: u16,
    phase: bool,
}

impl Queue {
    const fn empty() -> Self {
        Self {
            sq: 0,
            cq: 0,
            id: 0,
            depth: 0,
            tail: 0,
            head: 0,
            cid: 0,
            phase: true,
        }
    }

    fn new(sq: usize, id: u16, depth: u16) -> Self {
        Self {
            sq,
            cq: sq + DMA_PAGE,
            id,
            depth,
            tail: 0,
            head: 0,
            cid: 0,
            phase: true,
        }
    }

    /// Submit one 64-byte command and poll its completion.
    ///
    /// `Err(true)` means the controller is unusable (fatal status, timeout
    /// or a mismatched completion); `Err(false)` is a command error.
    fn submit(&mut self, regs: usize, stride: usize, mut command: [u32; 16]) -> Result<(), bool> {
        let cid = self.cid;
        self.cid = self.cid.wrapping_add(1);
        command[0] |= u32::from(cid) << 16;
        let entry = self.sq + ((self.tail as usize) << SQ_ENTRY_SHIFT);
        for (index, word) in command.into_iter().enumerate() {
            write_reg(entry, index * 4, word);
        }
        // Ring wrap without `%` (a runtime divisor would pull the core
        // division-by-zero panic path into the module).
        self.tail += 1;
        if self.tail == self.depth {
            self.tail = 0;
        }
        let sq_doorbell = DOORBELLS + 2 * usize::from(self.id) * stride;
        let cq_doorbell = sq_doorbell + stride;
        fence(Ordering::SeqCst);
        write_reg(regs, sq_doorbell, u32::from(self.tail));

        let completion = self.cq + ((self.head as usize) << CQ_ENTRY_SHIFT);
        let mut done = false;
        for _ in 0..IO_SPINS {
            let status = read_reg(completion, 12);
            if ((status >> 16) & 1 != 0) == self.phase || read_reg(regs, CSTS) & FATAL != 0 {
                done = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !done || read_reg(regs, CSTS) & FATAL != 0 {
            return Err(true);
        }
        fence(Ordering::Acquire);
        let status = read_reg(completion, 12);
        let head_and_id = read_reg(completion, 8);
        if status as u16 != cid
            || (head_and_id >> 16) as u16 != self.id
            || head_and_id as u16 != self.tail
        {
            return Err(true);
        }
        self.head += 1;
        if self.head == self.depth {
            self.head = 0;
            self.phase = !self.phase;
        }
        write_reg(regs, cq_doorbell, u32::from(self.head));
        if status & 0xfffe_0000 != 0 {
            Err(false)
        } else {
            Ok(())
        }
    }
}

// ---- Per-controller state ----

struct Dev {
    handle: u32,
    regs: usize,
    stride: usize,
    dma: *mut u8,
    nsid: u32,
    blocks: u64,
    sector: u32,
    sector_shift: u32,
    io: Queue,
    ready: bool,
    healthy: bool,
    slot: u32,
}

const EMPTY_DEV: Dev = Dev {
    handle: 0,
    regs: 0,
    stride: 0,
    dma: ptr::null_mut(),
    nsid: 0,
    blocks: 0,
    sector: 0,
    sector_shift: 0,
    io: Queue::empty(),
    ready: false,
    healthy: false,
    slot: u32::MAX,
};

static mut DEV: Dev = EMPTY_DEV;

fn dev() -> *mut Dev {
    &raw mut DEV
}

impl Dev {
    /// PRP buffer: the fifth DMA page.
    fn buffer(&self) -> usize {
        self.dma as usize + 4 * DMA_PAGE
    }
}

// Serializes request submission/completion: the queue, buffer and doorbell
// state are shared single-instance state.
static LOCK: AtomicBool = AtomicBool::new(false);

struct DevGuard;

impl Drop for DevGuard {
    fn drop(&mut self) {
        LOCK.store(false, Ordering::Release);
    }
}

fn lock_dev() -> DevGuard {
    while LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    DevGuard
}

// ---- Command construction and controller init ----

fn command(
    opcode: u32,
    namespace: u32,
    prp: usize,
    cdw10: u32,
    cdw11: u32,
    cdw12: u32,
) -> [u32; 16] {
    let mut entry = [0u32; 16];
    entry[0] = opcode;
    entry[1] = namespace;
    entry[6] = prp as u32;
    entry[7] = (prp as u64 >> 32) as u32;
    entry[10] = cdw10;
    entry[11] = cdw11;
    entry[12] = cdw12;
    entry
}

/// Bring the controller up: admin queue, identify, one I/O queue pair.
/// The caller owns the DMA pages and has already disabled the controller.
unsafe fn init_controller(d: &mut Dev, depth: u16) -> Result<(), &'static str> {
    let regs = d.regs;
    let stride = d.stride;
    let mut admin = Queue::new(d.dma as usize, 0, depth);
    let queue_size = u32::from(depth - 1);
    write_reg(regs, AQA, queue_size | (queue_size << 16));
    write_addr(regs, ASQ, admin.sq);
    write_addr(regs, ACQ, admin.cq);
    write_reg(
        regs,
        CC,
        (CQ_ENTRY_SHIFT << 20) | (SQ_ENTRY_SHIFT << 16) | ENABLE,
    );
    if !wait_csts(regs, READY | FATAL, READY, READY_SPINS) {
        return Err("NVMe controller failed to become ready");
    }
    let prp = d.buffer();
    let mut submit = |entry| {
        admin
            .submit(regs, stride, entry)
            .map_err(|_| "NVMe admin command failed")
    };
    // Identify the first active namespace, then retrieve its geometry.
    submit(command(ADMIN_IDENTIFY, 0, prp, 2, 0, 0))?;
    d.nsid = read_reg(prp, 0);
    if d.nsid == 0 || d.nsid == u32::MAX {
        return Err("NVMe controller has no active namespace");
    }
    submit(command(ADMIN_IDENTIFY, d.nsid, prp, 0, 0, 0))?;
    d.blocks = u64::from(read_reg(prp, 0)) | (u64::from(read_reg(prp, 4)) << 32);
    let geometry = read_reg(prp, 24);
    let format_count = ((geometry >> 8) & 0xff) as usize; // NLBAF is 0's based
    let flbas = (geometry >> 16) & 0xff;
    // LBAF index is FLBAS[3:0]; bits 6:5 are the metadata setting.
    let format = (flbas & 0xf) as usize;
    // DPS lives in byte 29 (bits 8..10 of the word at offset 28).
    let protection = (read_reg(prp, 28) >> 8) & 7;
    if format > format_count || protection != 0 {
        return Err("NVMe namespace format is unsupported");
    }
    let lbaf = read_reg(prp, 128 + format * 4);
    let sector_shift = (lbaf >> 16) & 0xff;
    if lbaf & 0xffff != 0
        || !(9..=DMA_PAGE.trailing_zeros()).contains(&sector_shift)
        || d.blocks == 0
    {
        return Err("NVMe namespace has unsupported logical blocks");
    }
    d.sector = 1 << sector_shift;
    d.sector_shift = sector_shift;
    submit(command(ADMIN_SET_FEATURES, 0, 0, NUMBER_OF_QUEUES, 0, 0))?;
    let queue = (queue_size << 16) | u32::from(d.io.id);
    submit(command(ADMIN_CREATE_CQ, 0, d.io.cq, queue, 1, 0))?;
    submit(command(
        ADMIN_CREATE_SQ,
        0,
        d.io.sq,
        queue,
        (u32::from(d.io.id) << 16) | 1,
        0,
    ))?;
    Ok(())
}

/// Disable the controller so it stops touching DMA memory. Returns false if
/// it refused to disable within the spin budget.
unsafe fn disable_controller(d: &mut Dev) -> bool {
    if d.regs == 0 {
        return true;
    }
    write_reg(d.regs, CC, read_reg(d.regs, CC) & !ENABLE);
    wait_csts(d.regs, READY, 0, RESET_SPINS)
}

/// Probe-failure teardown: disable, then release the DMA pages.
unsafe fn release_controller(d: &mut Dev) {
    let disabled = disable_controller(d);
    if !disabled {
        // The controller may still DMA into these pages; keep them.
        log("NVME: controller refused to disable; DMA retained\n");
    } else if !d.dma.is_null() {
        dma_free(d.dma, DMA_BYTES as u64);
        d.dma = ptr::null_mut();
    }
    d.ready = false;
    d.healthy = false;
    d.slot = u32::MAX;
}

/// Submit a data-less or PRP-backed I/O command against the I/O queue.
unsafe fn submit_io(d: &mut Dev, opcode: u32, lba: u64, blocks: usize) -> i32 {
    if !d.healthy {
        return -5;
    }
    let prp = if blocks == 0 { 0 } else { d.buffer() };
    let entry = command(
        opcode,
        d.nsid,
        prp,
        lba as u32,
        (lba >> 32) as u32,
        blocks.saturating_sub(1) as u32,
    );
    match d.io.submit(d.regs, d.stride, entry) {
        Ok(()) => 0,
        Err(fatal) => {
            d.healthy = !fatal;
            -5
        }
    }
}

// ---- Block device callbacks (BlockOpsV1) ----

fn transfer_len(
    lba: u64,
    count: u32,
    blocks: u64,
    block_size: usize,
    buffer_len: usize,
) -> Result<usize, ()> {
    if count == 0 {
        return Ok(0);
    }
    let len = (count as usize).checked_mul(block_size).ok_or(())?;
    if lba
        .checked_add(u64::from(count))
        .is_none_or(|end| end > blocks)
        || len > buffer_len
    {
        return Err(());
    }
    Ok(len)
}

extern "C" fn blk_read(
    _ctx: *mut c_void,
    lba: u64,
    count: u32,
    buf: *mut u8,
    len: usize,
) -> i32 {
    if buf.is_null() {
        return -22;
    }
    let _guard = lock_dev();
    let d = unsafe { &mut *dev() };
    if !d.ready {
        return -19;
    }
    let total = match transfer_len(lba, count, d.blocks, d.sector as usize, len) {
        Ok(total) => total,
        Err(()) => return -22,
    };
    let mut done = 0usize;
    let mut current = lba;
    while done < total {
        let chunk = (total - done).min(DMA_PAGE);
        // sector is a power of two, so shift instead of dividing.
        let blocks = chunk >> d.sector_shift;
        if blocks == 0 {
            return -22;
        }
        let rc = unsafe { submit_io(d, IO_READ, current, blocks) };
        if rc != 0 {
            return rc;
        }
        unsafe { ptr::copy_nonoverlapping(d.buffer() as *const u8, buf.add(done), chunk) };
        done += chunk;
        current += blocks as u64;
    }
    0
}

extern "C" fn blk_write(
    _ctx: *mut c_void,
    lba: u64,
    count: u32,
    buf: *const u8,
    len: usize,
) -> i32 {
    if buf.is_null() {
        return -22;
    }
    let _guard = lock_dev();
    let d = unsafe { &mut *dev() };
    if !d.ready {
        return -19;
    }
    let total = match transfer_len(lba, count, d.blocks, d.sector as usize, len) {
        Ok(total) => total,
        Err(()) => return -22,
    };
    let mut done = 0usize;
    let mut current = lba;
    while done < total {
        let chunk = (total - done).min(DMA_PAGE);
        // sector is a power of two, so shift instead of dividing.
        let blocks = chunk >> d.sector_shift;
        if blocks == 0 {
            return -22;
        }
        unsafe {
            ptr::copy_nonoverlapping(buf.add(done), d.buffer() as *mut u8, chunk);
        }
        let rc = unsafe { submit_io(d, IO_WRITE, current, blocks) };
        if rc != 0 {
            return rc;
        }
        done += chunk;
        current += blocks as u64;
    }
    0
}

extern "C" fn blk_flush(_ctx: *mut c_void) -> i32 {
    let _guard = lock_dev();
    let d = unsafe { &mut *dev() };
    if !d.ready {
        return -19;
    }
    unsafe { submit_io(d, IO_FLUSH, 0, 0) }
}

extern "C" fn blk_block_size(_ctx: *mut c_void) -> u32 {
    let _guard = lock_dev();
    unsafe { (*dev()).sector }
}

extern "C" fn blk_total_blocks(_ctx: *mut c_void) -> u64 {
    let _guard = lock_dev();
    unsafe { (*dev()).blocks }
}

/// Stop the controller before the block layer detaches us.
extern "C" fn blk_quiesce(_ctx: *mut c_void) -> i32 {
    let _guard = lock_dev();
    let d = unsafe { &mut *dev() };
    d.ready = false;
    d.healthy = false;
    if unsafe { disable_controller(d) } {
        0
    } else {
        -110
    }
}

/// Final teardown: the controller is quiesced, release the DMA pages.
extern "C" fn blk_release(_ctx: *mut c_void) -> i32 {
    let _guard = lock_dev();
    let d = unsafe { &mut *dev() };
    let disabled = unsafe { disable_controller(d) };
    if disabled && !d.dma.is_null() {
        dma_free(d.dma, DMA_BYTES as u64);
        d.dma = ptr::null_mut();
    }
    d.ready = false;
    d.healthy = false;
    d.slot = u32::MAX;
    if disabled {
        0
    } else {
        -110
    }
}

const BLK_NAME: &[u8] = b"nvme0";

static BLK_OPS: BlockOpsV1 = BlockOpsV1 {
    size: BLOCK_OPS_SIZE,
    version: 1,
    read: Some(blk_read),
    write: Some(blk_write),
    flush: Some(blk_flush),
    block_size: Some(blk_block_size),
    total_blocks: Some(blk_total_blocks),
    quiesce: Some(blk_quiesce),
    release: Some(blk_release),
    name: BLK_NAME.as_ptr(),
    name_len: 5,
    category: 0, // Ssd
    reserved: 0,
};

// ---- APDRV entry points ----

#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let ids = dev_id(handle);
    let class = ((ids[1] >> 16) & 0xFF) as u8;
    let subclass = ((ids[1] >> 8) & 0xFF) as u8;
    let prog_if = (ids[1] & 0xFF) as u8;
    if (class, subclass, prog_if) != (NVME_CLASS, NVME_SUBCLASS, NVME_PROG_IF) {
        return PROBE_NOMATCH;
    }
    let loc = dev_loc(handle);
    if loc == 0 {
        return -19;
    }
    if unsafe { (*dev()).ready || !(*dev()).dma.is_null() } {
        log("NVME: module already owns a controller\n");
        return -16;
    }
    let (kind, bar) = dev_bar(handle, 0);
    if kind != 0 || bar == 0 {
        log("NVME: BAR0 is not an MMIO BAR\n");
        return -19;
    }
    if mmio_map(bar, DOORBELLS as u64) == 0 {
        log("NVME: register map failed\n");
        return -12;
    }
    let regs = bar as usize;
    // Never reset a controller the boot core already drives: there is no
    // kernel-side quiesce + block-registry repoint for storage handoff yet.
    if read_reg(regs, CC) & ENABLE != 0 || read_reg(regs, CSTS) & READY != 0 {
        log("NVME: controller in use by boot core; handoff unsupported\n");
        return PROBE_NOMATCH;
    }
    let cap_low = read_reg(regs, CAP);
    let cap_high = read_reg(regs, CAP + 4);
    if cap_high & (1 << 5) == 0 || (cap_high >> 16) & 0xf != 0 {
        log("NVME: controller lacks NVM I/O or 4 KiB page support\n");
        return -95;
    }
    let stride = 4usize << (cap_high & 0xf);
    if mmio_map(bar, (DOORBELLS + 4 * stride) as u64) == 0 {
        log("NVME: doorbell map failed\n");
        return -12;
    }
    let max_entries = (cap_low & 0xffff) + 1;
    let depth = max_entries.min((DMA_PAGE >> SQ_ENTRY_SHIFT) as u32) as u16;
    if depth < 2 {
        log("NVME: controller queue depth is too small\n");
        return -19;
    }

    enable_bus_mastering(loc);
    write_reg(regs, INTMS, u32::MAX);
    write_reg(regs, CC, read_reg(regs, CC) & !ENABLE);
    if !wait_csts(regs, READY, 0, RESET_SPINS) {
        log("NVME: controller did not disable\n");
        return -110;
    }

    let mut phys = 0u64;
    let dma = dma_alloc(DMA_BYTES as u64, &mut phys);
    if dma.is_null() {
        log("NVME: DMA allocation failed\n");
        return -12;
    }
    log_u64("NVMe: dma phys=", phys);
    let d = unsafe { &mut *dev() };
    *d = EMPTY_DEV;
    d.handle = handle;
    d.regs = regs;
    d.stride = stride;
    d.dma = dma;
    d.io = Queue::new(dma as usize + 2 * DMA_PAGE, 1, depth);
    d.healthy = true;

    if let Err(err) = unsafe { init_controller(d, depth) } {
        log("NVME: ");
        log(err);
        log("\n");
        unsafe { release_controller(d) };
        return -5;
    }
    // Smoke read of LBA 0 before offering the device to the block layer.
    let rc = unsafe { submit_io(d, IO_READ, 0, 1) };
    if rc != 0 {
        log_u64("NVME: LBA0 read rc=", rc as i64 as u64);
        unsafe { release_controller(d) };
        return rc;
    }
    let magic = unsafe { ptr::read_volatile(d.buffer() as *const u32) };
    log_u64("NVMe: nsid=", d.nsid as u64);
    log_u64("NVMe: blocks=", d.blocks);
    log_u64("NVMe: sector=", d.sector as u64);
    log_u64("NVMe: lba0 magic=", magic as u64);
    d.ready = true;

    let slot = match block_register(&BLK_OPS, ptr::null_mut()) {
        Some(slot) => slot,
        None => {
            log("NVME: blk_register failed\n");
            unsafe { release_controller(d) };
            return -5;
        }
    };
    d.slot = slot;
    log("NVME: registered block device nvme0\n");
    PROBE_OK
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    let d = unsafe { &mut *dev() };
    let slot = d.slot;
    if slot == u32::MAX {
        return 0;
    }
    d.slot = u32::MAX;
    // Runs the ops table's quiesce/release callbacks exactly once.
    let _ = block_unregister(slot);
    0
}

#[no_mangle]
pub extern "C" fn apdrv_remove(handle: u32) -> i32 {
    let d = unsafe { &mut *dev() };
    if d.handle != handle || d.slot == u32::MAX {
        return -19;
    }
    let slot = d.slot;
    d.slot = u32::MAX;
    block_unregister(slot)
}

#[no_mangle]
pub extern "C" fn apdrv_suspend(handle: u32, state: u32) -> i32 {
    let _ = (handle, state);
    0
}

#[no_mangle]
pub extern "C" fn apdrv_resume(handle: u32) -> i32 {
    let _ = handle;
    0
}

#[no_mangle]
pub extern "C" fn apdrv_shutdown(handle: u32) -> i32 {
    let _ = handle;
    0
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

aegis_driver_sdk::apdrv_module! {
    caps: CAP_PCI | CAP_MMIO | CAP_DMA_COHERENT | CAP_BLOCK,
    flags: 0,
    matches: [
        (match_pci(0, 0, 0x01, 0x08, 0x02, MATCH_CLASS | MATCH_SUBCLASS | MATCH_PROG_IF)),
    ],
}
