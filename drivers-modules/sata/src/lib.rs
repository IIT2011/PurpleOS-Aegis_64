//! AHCI/SATA host controller driver (APDRV ABI v3).
//!
//! Port of the kernel's polled AHCI driver (`src/drivers/storage/ahci.rs`)
//! into a loadable driver module:
//!
//! - the controller arrives as an APDRV device handle; class `01:06:01`
//!   (AHCI) is matched through the ABI v3 match table and re-checked in
//!   `driver_probe`;
//! - BAR5 is identity-mapped with the SDK `mmio_map` import;
//! - the command list, received-FIS area, command table and the per-port
//!   bounce buffer come from one 8 KiB coherent DMA allocation;
//! - each attached SATA disk is exported through `blk_register` as a
//!   `BlockOpsV1` device (read/write/flush/geometry/quiesce/release).
//!
//! Deliberately not ported (see REPORT.md): NCQ, port multipliers,
//! hotplug, interrupt-driven completion and boot-core handoff. Ports whose
//! command engine is already running are left untouched so the module can
//! never double-drive a controller owned by the boot core. Timeouts are
//! bounded spin loops because the module import surface has no timer.

#![no_std]
#![no_main]

use aegis_driver_sdk::*;
use core::ffi::c_void;
use core::ptr;
use core::sync::atomic::{fence, AtomicBool, Ordering};

// ---- HBA (generic host control) register map ----
const HBA_CAP: usize = 0x00;
const HBA_GHC: usize = 0x04;
const HBA_PI: usize = 0x0c;
const HBA_CAP2: usize = 0x24;
const HBA_BOHC: usize = 0x28;
const AHCI_ENABLE: u32 = 1 << 31;
const BIOS_OWNED_OR_BUSY: u32 = 1 | (1 << 4);
const OS_OWNED: u32 = 1 << 1;

// ---- Port register map ----
const PORT_BASE: usize = 0x100;
const PORT_STRIDE: usize = 0x80;

const P_CLB: usize = 0x00;
const P_FB: usize = 0x08;
const P_IS: usize = 0x10;
const P_IE: usize = 0x14;
const P_CMD: usize = 0x18;
const P_TFD: usize = 0x20;
const P_SIG: usize = 0x24;
const P_SSTS: usize = 0x28;
const P_SERR: usize = 0x30;
const P_SACT: usize = 0x34;
const P_CI: usize = 0x38;

const CMD_START: u32 = 1;
const CMD_FIS_ENABLE: u32 = 1 << 4;
const CMD_FIS_RUNNING: u32 = 1 << 14;
const CMD_LIST_RUNNING: u32 = 1 << 15;
const PORT_ERRORS: u32 = 0x7d << 24;
const ATA_BUSY_OR_DRQ: u32 = 0x88;
const ATA_ERROR_OR_FAULT: u32 = 0x21;
const SATA_DISK_SIG: u32 = 0x0000_0101;
const SATA_LINK_ACTIVE: u32 = 0x103;

// ---- DMA layout (mirrors the kernel driver) ----
const DMA_PAGE: usize = 4096;
const DMA_BYTES: usize = 2 * DMA_PAGE;
const FIS_OFFSET: usize = 1024;
const TABLE_OFFSET: usize = 1280;
const PRDT_OFFSET: usize = 128;

// ---- ATA opcodes ----
const IDENTIFY: u8 = 0xec;
const READ_DMA_EXT: u8 = 0x25;
const WRITE_DMA_EXT: u8 = 0x35;
const FLUSH_CACHE_EXT: u8 = 0xea;

// ---- Block device result codes (mirror src/drivers/block_dev.rs) ----
const BLOCK_DEV_OK: i32 = 0;
const BLOCK_DEV_ERR_IO: i32 = -1;
const BLOCK_DEV_ERR_BOUNDS: i32 = -2;

// ---- Polling budgets (spin iterations; modules have no timer import) ----
const ENGINE_SPINS: u32 = 100_000_000;
const CMD_SPINS: u32 = 500_000_000;
const HANDOFF_SPINS: u32 = 100_000_000;

/// One entry per possible block-registry slot (the kernel registry has 16).
const MAX_PORTS: usize = 16;

const EMPTY_MMIO: Mmio = Mmio::new(0, 0);

#[derive(Copy, Clone)]
struct Port {
    used: bool,
    index: u8,
    port_no: u8,
    handle: u32,
    regs: Mmio,
    dma: *mut u8,
    dma_phys: u64,
    blocks: u64,
    sector: usize,
    chunk: usize,
    shift: u32,
    healthy: bool,
    solid_state: bool,
    slot: u32,
}

const EMPTY_PORT: Port = Port {
    used: false,
    index: 0,
    port_no: 0,
    handle: 0,
    regs: EMPTY_MMIO,
    dma: ptr::null_mut(),
    dma_phys: 0,
    blocks: 0,
    sector: 512,
    chunk: DMA_PAGE,
    shift: 9,
    healthy: false,
    solid_state: false,
    slot: u32::MAX,
};

const EMPTY_OPS: BlockOpsV1 = BlockOpsV1 {
    size: BLOCK_OPS_SIZE,
    version: 1,
    read: None,
    write: None,
    flush: None,
    block_size: None,
    total_blocks: None,
    quiesce: None,
    release: None,
    name: ptr::null(),
    name_len: 0,
    category: 0,
    reserved: 0,
};

static mut PORTS: [Port; MAX_PORTS] = [EMPTY_PORT; MAX_PORTS];
static mut PORT_OPS: [BlockOpsV1; MAX_PORTS] = [EMPTY_OPS; MAX_PORTS];
static mut PORT_NAMES: [[u8; 16]; MAX_PORTS] = [[0u8; 16]; MAX_PORTS];

/// Serializes access to all module state (the kernel block registry already
/// serializes I/O calls; this covers probe/fini running beside them).
static LOCK: AtomicBool = AtomicBool::new(false);

struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        LOCK.store(false, Ordering::Release);
    }
}

fn lock() -> Guard {
    while LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    Guard
}

unsafe fn port_ptr(index: usize) -> *mut Port {
    (&raw mut PORTS).cast::<Port>().add(index)
}

unsafe fn ops_ptr(index: usize) -> *mut BlockOpsV1 {
    (&raw mut PORT_OPS).cast::<BlockOpsV1>().add(index)
}

unsafe fn name_ptr(index: usize) -> *mut [u8; 16] {
    (&raw mut PORT_NAMES).cast::<[u8; 16]>().add(index)
}

unsafe fn find_port_locked(regs_base: usize) -> Option<usize> {
    let base = (&raw const PORTS).cast::<Port>();
    for i in 0..MAX_PORTS {
        let p = &*base.add(i);
        if p.used && p.regs.base == regs_base {
            return Some(i);
        }
    }
    None
}

unsafe fn free_port_slot_locked() -> Option<usize> {
    let base = (&raw const PORTS).cast::<Port>();
    for i in 0..MAX_PORTS {
        if !(*base.add(i)).used {
            return Some(i);
        }
    }
    None
}

fn wait_spins(limit: u32, mut ready: impl FnMut() -> bool) -> bool {
    if ready() {
        return true;
    }
    let mut spins = 0u32;
    while spins < limit {
        if ready() {
            return true;
        }
        core::hint::spin_loop();
        spins += 1;
    }
    false
}

unsafe fn write_addr(regs: &Mmio, offset: usize, addr: u64) {
    regs.write_u32(offset, addr as u32);
    regs.write_u32(offset + 4, (addr >> 32) as u32);
}

/// `sata-bb:ss.f-p` into `out`; returns the used length (<= 15).
fn build_name(out: &mut [u8; 16], loc: u32, port: u8) -> u32 {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bus = ((loc >> 16) & 0xFF) as u8;
    let slot = ((loc >> 8) & 0xFF) as u8;
    let func = (loc & 0x07) as u8;
    let mut n = 0usize;
    for &b in b"sata-" {
        out[n] = b;
        n += 1;
    }
    out[n] = HEX[(bus >> 4) as usize];
    out[n + 1] = HEX[(bus & 0xF) as usize];
    out[n + 2] = b':';
    out[n + 3] = HEX[(slot >> 4) as usize];
    out[n + 4] = HEX[(slot & 0xF) as usize];
    out[n + 5] = b'.';
    out[n + 6] = HEX[(func & 0xF) as usize];
    out[n + 7] = b'-';
    n += 8;
    if port >= 10 {
        out[n] = b'0' + port / 10;
        n += 1;
    }
    out[n] = b'0' + port % 10;
    n += 1;
    n as u32
}

/// Port the kernel's `transfer_len` bounds check.
fn transfer_len(
    lba: u64,
    count: u32,
    blocks: u64,
    block_size: usize,
    buffer_len: usize,
) -> Result<usize, i32> {
    if count == 0 {
        return Ok(0);
    }
    let len = (count as usize)
        .checked_mul(block_size)
        .ok_or(BLOCK_DEV_ERR_BOUNDS)?;
    if lba
        .checked_add(u64::from(count))
        .is_none_or(|end| end > blocks)
        || len > buffer_len
    {
        return Err(BLOCK_DEV_ERR_BOUNDS);
    }
    Ok(len)
}

// ---- Port bring-up / teardown ------------------------------------------

/// Stop both engines and release the port's DMA allocation.
unsafe fn port_release(p: &mut Port) {
    if !p.used {
        return;
    }
    port_stop(p);
    if !p.dma.is_null() {
        dma_free(p.dma, DMA_BYTES as u64);
        p.dma = ptr::null_mut();
        p.dma_phys = 0;
    }
    p.blocks = 0;
    p.healthy = false;
    p.used = false;
    p.slot = u32::MAX;
}

/// Stop the command and FIS engines (bounded wait, mirrors the kernel's
/// error-recovery path).
unsafe fn port_stop(p: &mut Port) {
    let regs = p.regs;
    if !regs.valid() {
        return;
    }
    let cmd = regs.read_u32(P_CMD);
    regs.write_u32(P_CMD, cmd & !CMD_START);
    if wait_spins(ENGINE_SPINS, || {
        regs.read_u32(P_CMD) & CMD_LIST_RUNNING == 0
    }) {
        let cmd = regs.read_u32(P_CMD);
        regs.write_u32(P_CMD, cmd & !CMD_FIS_ENABLE);
        let _ = wait_spins(ENGINE_SPINS, || {
            regs.read_u32(P_CMD) & CMD_FIS_RUNNING == 0
        });
    }
    p.healthy = false;
}

unsafe fn port_identify(p: &mut Port) -> bool {
    let data = p.dma.add(DMA_PAGE);
    let word = |index: usize| ptr::read_volatile(data.add(index * 2) as *const u16);

    let capabilities = word(83);
    if capabilities & 0xc400 != 0x4400 || word(49) & (1 << 8) == 0 {
        return false;
    }
    p.blocks = u64::from(word(100))
        | (u64::from(word(101)) << 16)
        | (u64::from(word(102)) << 32)
        | (u64::from(word(103)) << 48);
    let format = word(106);
    if format & 0xd000 == 0x5000 {
        let words = u32::from(word(117)) | (u32::from(word(118)) << 16);
        p.sector = (words as usize) * 2;
    }
    p.solid_state = word(217) == 1;
    if p.blocks == 0
        || p.blocks > (1 << 48)
        || !(512..=DMA_PAGE).contains(&p.sector)
        || !p.sector.is_power_of_two()
    {
        return false;
    }
    p.shift = p.sector.trailing_zeros();
    p.chunk = (DMA_PAGE >> p.shift) << p.shift;
    true
}

/// Issue one ATA command through command slot 0 (port of `AhciPort::command`).
unsafe fn port_command(
    p: &mut Port,
    opcode: u8,
    lba: u64,
    count: u16,
    bytes: usize,
    write: bool,
) -> bool {
    let regs = p.regs;
    if !p.healthy || p.dma.is_null() {
        return false;
    }
    if !wait_spins(CMD_SPINS, || {
        regs.read_u32(P_TFD) & ATA_BUSY_OR_DRQ == 0
    }) || regs.read_u32(P_CI) != 0
        || regs.read_u32(P_SACT) != 0
    {
        p.healthy = false;
        return false;
    }

    let header = p.dma;
    let table = p.dma.add(TABLE_OFFSET);
    let table_phys = p.dma_phys + TABLE_OFFSET as u64;
    let data_phys = p.dma_phys + DMA_PAGE as u64;

    // Command header slot 0: 5-dword H2D FIS, optional write bit and one
    // PRDT entry, command table physical address.
    let flags = 5u32 | if write { 1 << 6 } else { 0 };
    ptr::write_volatile(
        header as *mut u32,
        flags | (u32::from(bytes != 0) << 16),
    );
    ptr::write_volatile(header.add(4) as *mut u32, 0);
    ptr::write_volatile(header.add(8) as *mut u32, table_phys as u32);
    ptr::write_volatile(header.add(12) as *mut u32, (table_phys >> 32) as u32);

    // Register Host-to-Device FIS, ATA command, 48-bit LBA, sector count.
    ptr::write_volatile(table as *mut u32, 0x8027 | (u32::from(opcode) << 16));
    ptr::write_volatile(
        table.add(4) as *mut u32,
        (lba as u32 & 0xff_ffff) | (1 << 30),
    );
    ptr::write_volatile(table.add(8) as *mut u32, (lba >> 24) as u32);
    ptr::write_volatile(table.add(12) as *mut u32, u32::from(count));
    ptr::write_volatile(table.add(16) as *mut u32, 0);
    if bytes != 0 {
        ptr::write_volatile(table.add(PRDT_OFFSET) as *mut u32, data_phys as u32);
        ptr::write_volatile(
            table.add(PRDT_OFFSET + 4) as *mut u32,
            (data_phys >> 32) as u32,
        );
        ptr::write_volatile(table.add(PRDT_OFFSET + 8) as *mut u32, 0);
        ptr::write_volatile(
            table.add(PRDT_OFFSET + 12) as *mut u32,
            bytes as u32 - 1,
        );
    }

    regs.write_u32(P_IS, u32::MAX);
    fence(Ordering::SeqCst);
    regs.write_u32(P_CI, 1);
    let completed = wait_spins(CMD_SPINS, || {
        regs.read_u32(P_CI) & 1 == 0 || regs.read_u32(P_IS) & PORT_ERRORS != 0
    });
    fence(Ordering::Acquire);
    if !completed
        || regs.read_u32(P_CI) & 1 != 0
        || regs.read_u32(P_IS) & PORT_ERRORS != 0
        || regs.read_u32(P_TFD) & ATA_ERROR_OR_FAULT != 0
        || ptr::read_volatile(header.add(4) as *const u32) != bytes as u32
    {
        p.healthy = false;
        return false;
    }
    true
}

/// Port of `AhciPort::init` for one port whose engines are stopped.
unsafe fn port_init(p: &mut Port) -> bool {
    let regs = p.regs;
    regs.write_u32(P_IE, 0);
    let cmd = regs.read_u32(P_CMD);
    regs.write_u32(P_CMD, cmd & !CMD_START);
    if !wait_spins(ENGINE_SPINS, || {
        regs.read_u32(P_CMD) & CMD_LIST_RUNNING == 0
    }) {
        return false;
    }
    let cmd = regs.read_u32(P_CMD);
    regs.write_u32(P_CMD, cmd & !CMD_FIS_ENABLE);
    if !wait_spins(ENGINE_SPINS, || {
        regs.read_u32(P_CMD) & CMD_FIS_RUNNING == 0
    }) || regs.read_u32(P_CI) != 0
        || regs.read_u32(P_SACT) != 0
    {
        return false;
    }

    let mut phys = 0u64;
    let dma = dma_alloc(DMA_BYTES as u64, &mut phys);
    if dma.is_null() {
        return false;
    }
    p.dma = dma;
    p.dma_phys = phys;
    write_addr(&regs, P_CLB, phys);
    write_addr(&regs, P_FB, phys + FIS_OFFSET as u64);
    regs.write_u32(P_SERR, u32::MAX);
    regs.write_u32(P_IS, u32::MAX);
    let cmd = regs.read_u32(P_CMD);
    regs.write_u32(P_CMD, cmd | CMD_FIS_ENABLE);
    let cmd = regs.read_u32(P_CMD);
    regs.write_u32(P_CMD, cmd | CMD_START);

    p.sector = 512;
    p.chunk = DMA_PAGE;
    p.shift = 9;
    p.blocks = 0;
    p.healthy = true;
    p.solid_state = false;

    port_command(p, IDENTIFY, 0, 0, 512, false) && port_identify(p)
}

// ---- Block I/O --------------------------------------------------------

unsafe fn port_read(p: &mut Port, mut lba: u64, count: u32, buf: &mut [u8]) -> i32 {
    let len = match transfer_len(lba, count, p.blocks, p.sector, buf.len()) {
        Ok(len) => len,
        Err(err) => return err,
    };
    if len == 0 {
        return BLOCK_DEV_OK;
    }
    let chunk = p.chunk;
    if chunk == 0 {
        return BLOCK_DEV_ERR_IO;
    }
    let mut off = 0usize;
    while off < len {
        let n = core::cmp::min(chunk, len - off);
        let blocks = n >> p.shift;
        if !port_command(p, READ_DMA_EXT, lba, blocks as u16, n, false) {
            return BLOCK_DEV_ERR_IO;
        }
        ptr::copy_nonoverlapping(
            p.dma.add(DMA_PAGE),
            buf.as_mut_ptr().add(off),
            n,
        );
        lba += blocks as u64;
        off += n;
    }
    BLOCK_DEV_OK
}

unsafe fn port_write(p: &mut Port, mut lba: u64, count: u32, buf: &[u8]) -> i32 {
    let len = match transfer_len(lba, count, p.blocks, p.sector, buf.len()) {
        Ok(len) => len,
        Err(err) => return err,
    };
    if len == 0 {
        return BLOCK_DEV_OK;
    }
    let chunk = p.chunk;
    if chunk == 0 {
        return BLOCK_DEV_ERR_IO;
    }
    let mut off = 0usize;
    while off < len {
        let n = core::cmp::min(chunk, len - off);
        let blocks = n >> p.shift;
        if !p.healthy {
            return BLOCK_DEV_ERR_IO;
        }
        ptr::copy_nonoverlapping(buf.as_ptr().add(off), p.dma.add(DMA_PAGE), n);
        if !port_command(p, WRITE_DMA_EXT, lba, blocks as u16, n, true) {
            return BLOCK_DEV_ERR_IO;
        }
        lba += blocks as u64;
        off += n;
    }
    BLOCK_DEV_OK
}

// ---- BlockOpsV1 callbacks ---------------------------------------------

extern "C" fn blk_read(
    ctx: *mut c_void,
    lba: u64,
    count: u32,
    buf: *mut u8,
    len: usize,
) -> i32 {
    if ctx.is_null() || buf.is_null() {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let _guard = lock();
    unsafe {
        let p = &mut *(ctx as *mut Port);
        let data = core::slice::from_raw_parts_mut(buf, len);
        port_read(p, lba, count, data)
    }
}

extern "C" fn blk_write(
    ctx: *mut c_void,
    lba: u64,
    count: u32,
    buf: *const u8,
    len: usize,
) -> i32 {
    if ctx.is_null() || buf.is_null() {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let _guard = lock();
    unsafe {
        let p = &mut *(ctx as *mut Port);
        let data = core::slice::from_raw_parts(buf, len);
        port_write(p, lba, count, data)
    }
}

extern "C" fn blk_flush(ctx: *mut c_void) -> i32 {
    if ctx.is_null() {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let _guard = lock();
    unsafe {
        let p = &mut *(ctx as *mut Port);
        if port_command(p, FLUSH_CACHE_EXT, 0, 0, 0, false) {
            BLOCK_DEV_OK
        } else {
            BLOCK_DEV_ERR_IO
        }
    }
}

extern "C" fn blk_block_size(ctx: *mut c_void) -> u32 {
    if ctx.is_null() {
        return 0;
    }
    let _guard = lock();
    unsafe { (*(ctx as *mut Port)).sector as u32 }
}

extern "C" fn blk_total_blocks(ctx: *mut c_void) -> u64 {
    if ctx.is_null() {
        return 0;
    }
    let _guard = lock();
    unsafe { (*(ctx as *mut Port)).blocks }
}

extern "C" fn blk_quiesce(ctx: *mut c_void) -> i32 {
    if ctx.is_null() {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let _guard = lock();
    unsafe { port_stop(&mut *(ctx as *mut Port)) };
    BLOCK_DEV_OK
}

extern "C" fn blk_release(ctx: *mut c_void) -> i32 {
    if ctx.is_null() {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let _guard = lock();
    unsafe { port_release(&mut *(ctx as *mut Port)) };
    BLOCK_DEV_OK
}

// ---- Module entry points ----------------------------------------------

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let loc = dev_loc(handle);
    if loc == 0 {
        return -19;
    }
    // Match table is class-based (AHCI 01:06:01); re-check the identity the
    // loader matched so a mis-bound handle can never program the HBA.
    let ids = dev_id(handle);
    let class = (ids[1] & 0xFF) as u8;
    let subclass = ((ids[1] >> 8) & 0xFF) as u8;
    let prog_if = ((ids[1] >> 16) & 0xFF) as u8;
    if class != 0x01 || subclass != 0x06 || prog_if != 0x01 {
        return PROBE_NOMATCH;
    }

    let (kind, bar) = dev_bar(handle, 5);
    if bar == 0 || (kind != 0 && kind != 2) {
        log("SATA: BAR5 is not an MMIO BAR\n");
        return -19;
    }
    enable_bus_mastering(loc);

    let first = mmio_map(bar, PORT_BASE as u64);
    if first == 0 {
        log("SATA: HBA register map failed\n");
        return -12;
    }
    let hba_first = Mmio::new(first, PORT_BASE);
    let cap = unsafe { hba_first.read_u32(HBA_CAP) };
    if cap == u32::MAX {
        log("SATA: HBA registers unreadable\n");
        return -19;
    }
    let port_count = ((cap & 0x1F) as usize + 1).min(32);
    let span = PORT_BASE + port_count * PORT_STRIDE;
    let mut hba_base = first as usize;
    if span > PORT_BASE {
        let mapped = mmio_map(bar, span as u64);
        if mapped != 0 {
            hba_base = mapped as usize;
        }
    }
    let hba = Mmio::new(hba_base as u64, span);

    unsafe {
        if hba.read_u32(HBA_CAP2) & 1 != 0 {
            hba.write_u32(HBA_BOHC, hba.read_u32(HBA_BOHC) | OS_OWNED);
            if !wait_spins(HANDOFF_SPINS, || {
                hba.read_u32(HBA_BOHC) & BIOS_OWNED_OR_BUSY == 0
            }) {
                log("SATA: AHCI BIOS handoff timed out\n");
                return -110;
            }
        }
        hba.write_u32(HBA_GHC, hba.read_u32(HBA_GHC) | AHCI_ENABLE);
    }

    let implemented = unsafe { hba.read_u32(HBA_PI) };
    let mut registered = 0u64;
    let mut skipped_running = false;

    for port in 0..port_count {
        if implemented & (1 << port) == 0 {
            continue;
        }
        let regs_base = hba_base + PORT_BASE + port * PORT_STRIDE;
        let ops: *mut BlockOpsV1;
        let ctx: *mut Port;
        {
            let _guard = lock();
            unsafe {
                if find_port_locked(regs_base).is_some() {
                    continue;
                }
                let regs = Mmio::new(regs_base as u64, PORT_STRIDE);
                if regs.read_u32(P_SSTS) & 0xf0f != SATA_LINK_ACTIVE
                    || regs.read_u32(P_SIG) != SATA_DISK_SIG
                {
                    continue;
                }
                // A running engine belongs to the boot core (or another
                // owner). Without a handoff protocol the module must not
                // reprogram CLB/FB out from under it.
                if regs.read_u32(P_CMD) & CMD_START != 0 {
                    log("SATA: port running, left to boot core\n");
                    skipped_running = true;
                    continue;
                }
                let Some(index) = free_port_slot_locked() else {
                    log("SATA: no free port slot\n");
                    break;
                };
                let p = &mut *port_ptr(index);
                *p = EMPTY_PORT;
                p.used = true;
                p.index = index as u8;
                p.port_no = port as u8;
                p.handle = handle;
                p.regs = regs;
                if !port_init(p) {
                    log_u64("SATA: port init failed, port=", port as u64);
                    port_release(p);
                    continue;
                }
                let name = &mut *name_ptr(index);
                let name_len = build_name(name, loc, port as u8);
                let table = &mut *ops_ptr(index);
                *table = BlockOpsV1 {
                    size: BLOCK_OPS_SIZE,
                    version: 1,
                    read: Some(blk_read),
                    write: Some(blk_write),
                    flush: Some(blk_flush),
                    block_size: Some(blk_block_size),
                    total_blocks: Some(blk_total_blocks),
                    quiesce: Some(blk_quiesce),
                    release: Some(blk_release),
                    name: name.as_ptr(),
                    name_len,
                    category: if p.solid_state { 0 } else { 1 },
                    reserved: 0,
                };
                log_u64("SATA: disk sectors=", p.blocks);
                ops = table;
                ctx = p;
            }
        }
        // Register outside the driver lock: blk_register takes the kernel
        // block-registry lock, which the I/O path takes before ours.
        match block_register(unsafe { &*ops }, ctx as *mut c_void) {
            Some(slot) => {
                let _guard = lock();
                unsafe { (*ctx).slot = slot };
                registered += 1;
                log_u64("SATA: registered block slot=", slot as u64);
            }
            None => {
                let _guard = lock();
                unsafe { port_release(&mut *ctx) };
                log("SATA: blk_register failed\n");
            }
        }
    }
    log_u64("SATA: disks registered=", registered);
    if registered == 0 && skipped_running {
        // Every disk port belongs to the boot core; without a handoff
        // protocol there is nothing for this module to own.
        log("SATA: controller left to boot core\n");
        return PROBE_NOMATCH;
    }
    PROBE_OK
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    unregister_ports(None);
    0
}

/// Detach the block devices owned by this module (optionally only those of
/// one controller handle). `blk_unregister` calls back into quiesce/release,
/// so it runs without the driver lock.
fn unregister_ports(handle: Option<u32>) {
    let mut slots = [u32::MAX; MAX_PORTS];
    {
        let _guard = lock();
        unsafe {
            for i in 0..MAX_PORTS {
                let p = &mut *port_ptr(i);
                if p.used && handle.is_none_or(|h| p.handle == h) {
                    slots[i] = p.slot;
                    p.slot = u32::MAX;
                }
            }
        }
    }
    for slot in slots {
        if slot != u32::MAX {
            let _ = block_unregister(slot);
        }
    }
}

#[no_mangle]
pub extern "C" fn apdrv_remove(handle: u32) -> i32 {
    unregister_ports(Some(handle));
    0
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
    unregister_ports(Some(handle));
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
        // AHCI programming interface (mass storage, SATA, AHCI). No PCI
        // vendor/device ID is claimed.
        (match_pci(0, 0, 0x01, 0x06, 0x01, MATCH_CLASS | MATCH_SUBCLASS | MATCH_PROG_IF)),
    ],
}
