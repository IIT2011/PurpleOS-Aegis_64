//! Native floppy disk controller driver for 82077AA-compatible hardware.
//!
//! The controller sits at the primary ISA window 0x3F0-0x3F7, raises IRQ 6
//! and moves data through 8237 DMA channel 2. Drive types come from CMOS
//! register 0x10; the controller is reset and each detected drive is
//! recalibrated to track 0 before it is registered with PurpleDetect and
//! `block_dev`.
//!
//! All transfers are polled: this kernel has no IRQ 6 handler, so completion
//! is observed through the main status register and the result phase. Every
//! wait goes through the bounded storage timeout helpers, the ISA DMA bounce
//! page is checked against the 16 MiB address limit, and one sector is
//! transferred per command so a bad sector cannot overrun the buffer.

use super::{transfer_len, wait_for, wait_for_ms, DMA_PAGE};
use crate::arch::x86_64::io::{inb, io_wait, outb};
use crate::drivers::{
    block_dev::{
        self, BlockDevice, StorageCategory, BLOCK_DEV_ERR_BOUNDS, BLOCK_DEV_ERR_IO, BLOCK_DEV_OK,
    },
    dma, purple_detect, serial,
};
use crate::sync::Spinlock;
use alloc::boxed::Box;
use core::sync::atomic::{fence, Ordering};

// ---- Controller ports (primary FDC) ----

const FDC_BASE: u16 = 0x3F0;
const FDC_IRQ: u8 = 6;
/// The FDC is hardwired to 8237 channel 2 on PC-compatible hardware.
const FDC_DMA: u8 = 2;

const REG_DOR: u16 = FDC_BASE + 2;
const REG_MSR: u16 = FDC_BASE + 4;
const REG_FIFO: u16 = FDC_BASE + 5;
/// Write-only configuration control register (the same port reads DIR).
const REG_CCR: u16 = FDC_BASE + 7;

/// CMOS floppy drive type byte: high nibble drive A, low nibble drive B.
const CMOS_FLOPPY_TYPE: u8 = 0x10;
const CMOS_ADDRESS: u16 = 0x70;
const CMOS_DATA: u16 = 0x71;

// ---- Main status register bits ----

const MSR_RQM: u8 = 0x80;
const MSR_DIO: u8 = 0x40;
const MSR_CB: u8 = 0x10;

// ---- Digital output register bits ----

const DOR_DMA_IRQ: u8 = 0x08;
const DOR_RESET: u8 = 0x04;
const DOR_MOTOR_A: u8 = 0x10;

// ---- FDC commands ----

const CMD_SPECIFY: u8 = 0x03;
const CMD_WRITE_DATA: u8 = 0x45; // MFM, single track
const CMD_READ_DATA: u8 = 0x46; // MFM, single track
const CMD_RECALIBRATE: u8 = 0x07;
const CMD_SENSE_INTERRUPT: u8 = 0x08;
const CMD_SEEK: u8 = 0x0F;
const CMD_VERSION: u8 = 0x10;
const CMD_CONFIGURE: u8 = 0x13;

// ---- Geometry and transfer sizes ----

const MAX_DRIVES: usize = 2;
const SECTOR_SIZE: usize = 512;
/// Sector size code N: 128 << 2 == 512 bytes.
const SECTOR_CODE: u8 = 2;
const RESULT_BYTES: usize = 7;
const MAX_RETRIES: u32 = 3;
/// SPECIFY parameters: 3 ms step / 240 ms head unload, 2 ms load, DMA mode.
const SPECIFY_SRT_HUT: u8 = 0xDF;
const SPECIFY_HLT_ND: u8 = 0x02;

// ---- 8237 DMA controller (8-bit half, channel 2) ----

const DMA_MASK: u16 = 0x0A;
const DMA_MODE: u16 = 0x0B;
const DMA_CLEAR_FF: u16 = 0x0C;
const DMA_ADDR_CH2: u16 = 0x04;
const DMA_COUNT_CH2: u16 = 0x05;
const DMA_PAGE_CH2: u16 = 0x81;
const DMA_CH2_MASK: u8 = 0x06;
const DMA_CH2_UNMASK: u8 = 0x02;
/// Single transfer, address increment, memory write (disk -> memory).
const DMA_MODE_READ: u8 = 0x46;
/// Single transfer, address increment, memory read (memory -> disk).
const DMA_MODE_WRITE: u8 = 0x4A;
/// The 8237 can only address the first 16 MiB of physical memory.
const ISA_DMA_LIMIT: u64 = 0x0100_0000;
const DMA_WINDOW: u64 = 0x1_0000;

/// One floppy geometry. `rate` is the CCR data-rate field, `gap` is GAP3.
#[derive(Copy, Clone)]
struct Geometry {
    cylinders: u16,
    heads: u8,
    sectors: u8,
    rate: u8,
    gap: u8,
}

impl Geometry {
    const EMPTY: Self = Self {
        cylinders: 0,
        heads: 0,
        sectors: 0,
        rate: 0,
        gap: 0,
    };

    fn total_blocks(self) -> u64 {
        u64::from(self.cylinders) * u64::from(self.heads) * u64::from(self.sectors)
    }
}

/// Per-drive controller state.
#[derive(Copy, Clone)]
struct Drive {
    present: bool,
    geometry: Geometry,
    /// Cylinder the controller believes the head is on.
    cylinder: u16,
    motor_on: bool,
}

impl Drive {
    const EMPTY: Self = Self {
        present: false,
        geometry: Geometry::EMPTY,
        cylinder: 0,
        motor_on: false,
    };
}

/// Controller and bounce-buffer state, serialized by one spinlock.
struct FloppyState {
    drives: [Drive; MAX_DRIVES],
    dma: *mut u8,
    dma_phys: u64,
    dma_bytes: usize,
    ready: bool,
}

// The DMA page is a fixed kernel allocation and every access goes through
// the FLOPPY spinlock.
unsafe impl Send for FloppyState {}

impl FloppyState {
    const fn new() -> Self {
        Self {
            drives: [Drive::EMPTY; MAX_DRIVES],
            dma: core::ptr::null_mut(),
            dma_phys: 0,
            dma_bytes: 0,
            ready: false,
        }
    }
}

static FLOPPY: Spinlock<FloppyState> = Spinlock::new(FloppyState::new());

// ---- Port helpers ----

fn msr() -> u8 {
    // SAFETY: the main status register is a fixed ISA port.
    unsafe { inb(REG_MSR) }
}

fn fifo_read() -> u8 {
    // SAFETY: the data register is a fixed ISA port.
    unsafe { inb(REG_FIFO) }
}

fn fifo_write(value: u8) {
    // SAFETY: the data register is a fixed ISA port.
    unsafe { outb(REG_FIFO, value) }
}

fn dor_write(value: u8) {
    // SAFETY: the digital output register is a fixed ISA port.
    unsafe { outb(REG_DOR, value) }
}

fn ccr_write(value: u8) {
    // SAFETY: the configuration control register is a fixed ISA port.
    unsafe { outb(REG_CCR, value) }
}

fn read_cmos(register: u8) -> u8 {
    // SAFETY: CMOS index/data are fixed ISA ports. Bit 7 of the index is
    // kept clear so NMIs stay enabled, matching drivers/rtc.rs.
    unsafe {
        outb(CMOS_ADDRESS, register & 0x7F);
        io_wait();
        inb(CMOS_DATA)
    }
}

// ---- Controller command protocol ----

/// Wait until the controller can accept a command or parameter byte.
fn wait_cpu_ready() -> bool {
    wait_for(|| {
        let status = msr();
        status & MSR_RQM != 0 && status & MSR_DIO == 0
    })
}

/// Wait until the controller has a result byte to hand back.
fn wait_result_ready() -> bool {
    wait_for(|| {
        let status = msr();
        status & (MSR_RQM | MSR_DIO) == MSR_RQM | MSR_DIO
    })
}

fn send_command(bytes: &[u8]) -> bool {
    for &byte in bytes {
        if !wait_cpu_ready() {
            return false;
        }
        fifo_write(byte);
    }
    true
}

fn read_result(out: &mut [u8]) -> bool {
    for slot in out.iter_mut() {
        if !wait_result_ready() {
            return false;
        }
        *slot = fifo_read();
    }
    true
}

/// Consume the pending interrupt and return (ST0, present cylinder).
fn sense_interrupt() -> Option<(u8, u8)> {
    if !send_command(&[CMD_SENSE_INTERRUPT]) {
        return None;
    }
    let mut result = [0u8; 2];
    if !read_result(&mut result) {
        return None;
    }
    Some((result[0], result[1]))
}

fn specify() -> bool {
    send_command(&[CMD_SPECIFY, SPECIFY_SRT_HUT, SPECIFY_HLT_ND])
}

fn controller_version() -> Option<u8> {
    if !send_command(&[CMD_VERSION]) {
        return None;
    }
    let mut result = [0u8; 1];
    if !read_result(&mut result) {
        return None;
    }
    Some(result[0])
}

/// ST0/ST1/ST2 error check for READ_DATA/WRITE_DATA result phases.
fn transfer_ok(result: &[u8; RESULT_BYTES]) -> bool {
    let st0 = result[0];
    let st1 = result[1];
    let st2 = result[2];
    // ST0: IC != 0 (abnormal/invalid), unit check or drive not ready.
    // ST1: missing address mark, not writable, no data, overrun, data error.
    // ST2: missing data address mark, bad/wrong cylinder, CRC in data field.
    st0 & 0xD8 == 0 && st1 & 0x37 == 0 && st2 & 0x33 == 0
}

fn report_result(operation: &str, result: &[u8; RESULT_BYTES]) {
    serial::print("Floppy: ");
    serial::print(operation);
    serial::print(" failed, ST0=0x");
    serial::print_hex(u64::from(result[0]));
    serial::print(" ST1=0x");
    serial::print_hex(u64::from(result[1]));
    serial::print(" ST2=0x");
    serial::print_hex(u64::from(result[2]));
    serial::println("");
}

// ---- 8237 DMA programming ----

fn dma_mask_channel() {
    // SAFETY: the 8237 mask register is a fixed ISA port.
    unsafe { outb(DMA_MASK, DMA_CH2_MASK) }
}

/// Program channel 2 for one transfer. `to_memory` selects the DMA direction
/// (true for disk reads). The buffer must sit below 16 MiB and must not
/// cross a 64 KiB page boundary.
fn dma_program(phys: u64, bytes: usize, to_memory: bool) -> bool {
    if bytes == 0 || bytes > DMA_WINDOW as usize {
        return false;
    }
    let end = match phys.checked_add(bytes as u64) {
        Some(end) => end,
        None => return false,
    };
    if end > ISA_DMA_LIMIT {
        return false;
    }
    if (phys ^ (end - 1)) & !(DMA_WINDOW - 1) != 0 {
        return false;
    }
    let mode = if to_memory {
        DMA_MODE_READ
    } else {
        DMA_MODE_WRITE
    };
    let count = (bytes - 1) as u16;
    // SAFETY: all ports belong to the 8237 and the channel is masked for
    // the duration of the reprogramming.
    unsafe {
        outb(DMA_MASK, DMA_CH2_MASK);
        outb(DMA_CLEAR_FF, 0xFF);
        outb(DMA_MODE, mode);
        outb(DMA_PAGE_CH2, ((phys >> 16) & 0xFF) as u8);
        outb(DMA_ADDR_CH2, (phys & 0xFF) as u8);
        outb(DMA_ADDR_CH2, ((phys >> 8) & 0xFF) as u8);
        outb(DMA_COUNT_CH2, (count & 0xFF) as u8);
        outb(DMA_COUNT_CH2, (count >> 8) as u8);
        outb(DMA_MASK, DMA_CH2_UNMASK);
    }
    true
}

/// Remaining channel 2 count. 0xFFFF means the programmed transfer ran to
/// terminal count.
fn dma_remaining() -> u16 {
    // SAFETY: the 8237 address/count registers are fixed ISA ports.
    unsafe {
        outb(DMA_CLEAR_FF, 0xFF);
        let low = u16::from(inb(DMA_COUNT_CH2));
        let high = u16::from(inb(DMA_COUNT_CH2));
        (high << 8) | low
    }
}

// ---- Geometry discovery ----

/// Decode one CMOS drive type into geometry, data rate, GAP3 and a label.
fn cmos_geometry(code: u8) -> Option<(Geometry, &'static str)> {
    let (geometry, label) = match code {
        1 => (
            Geometry {
                cylinders: 40,
                heads: 2,
                sectors: 9,
                rate: 1, // 300 kbit/s
                gap: 0x2A,
            },
            "360K 5.25\"",
        ),
        2 => (
            Geometry {
                cylinders: 80,
                heads: 2,
                sectors: 15,
                rate: 0, // 500 kbit/s
                gap: 0x2A,
            },
            "1.2M 5.25\"",
        ),
        3 => (
            Geometry {
                cylinders: 80,
                heads: 2,
                sectors: 9,
                rate: 2, // 250 kbit/s
                gap: 0x1B,
            },
            "720K 3.5\"",
        ),
        4 => (
            Geometry {
                cylinders: 80,
                heads: 2,
                sectors: 18,
                rate: 0, // 500 kbit/s
                gap: 0x1B,
            },
            "1.44M 3.5\"",
        ),
        // Type 5 is 2.88M; some BIOSes report type 6 for the same drive.
        5 | 6 => (
            Geometry {
                cylinders: 80,
                heads: 2,
                sectors: 36,
                rate: 3, // 1 Mbit/s
                gap: 0x1B,
            },
            "2.88M 3.5\"",
        ),
        _ => return None,
    };
    Some((geometry, label))
}

/// Translate a linear block address into (cylinder, head, sector).
fn chs(lba: u64, geometry: Geometry) -> Option<(u16, u8, u8)> {
    let per_cylinder = u64::from(geometry.heads).checked_mul(u64::from(geometry.sectors))?;
    if per_cylinder == 0 {
        return None;
    }
    let cylinder = lba / per_cylinder;
    if cylinder >= u64::from(geometry.cylinders) {
        return None;
    }
    let remainder = lba % per_cylinder;
    let head = remainder / u64::from(geometry.sectors);
    let sector = remainder % u64::from(geometry.sectors) + 1;
    Some((cylinder as u16, head as u8, sector as u8))
}

/// Allocate one page of coherent memory reachable by the 8237.
fn allocate_isa_dma() -> Option<(*mut u8, u64)> {
    for _ in 0..8 {
        // SAFETY: alloc_coherent returns a zeroed kernel-owned page.
        let (pointer, address) = unsafe { dma::alloc_coherent(DMA_PAGE) }?;
        if address < ISA_DMA_LIMIT {
            return Some((pointer, address));
        }
        // SAFETY: the page was just allocated and is not referenced.
        unsafe { dma::free_coherent(pointer, DMA_PAGE) };
    }
    None
}

// ---- Controller operations ----

impl FloppyState {
    /// Reset the controller, drain the reset interrupts and program the
    /// drive parameters.
    fn reset(&mut self) -> bool {
        let drive = match self.drives.iter().position(|drive| drive.present) {
            Some(index) => index,
            None => return false,
        };
        ccr_write(self.drives[drive].geometry.rate);
        dor_write(0);
        for _ in 0..16 {
            // SAFETY: port 0x80 is the standard x86 I/O delay port.
            unsafe { io_wait() };
        }
        let motor = DOR_MOTOR_A << drive;
        dor_write(DOR_DMA_IRQ | DOR_RESET | motor | drive as u8);
        if !wait_for_ms(5_000, || msr() & MSR_RQM != 0) || msr() == 0xFF {
            return false;
        }
        // A reset queues one interrupt per logical drive; consume all four
        // before issuing any other command.
        for _ in 0..4 {
            let _ = sense_interrupt();
        }
        if !specify() {
            return false;
        }
        // CONFIGURE exists on the 82077AA; plain 765-class controllers
        // answer VERSION with an invalid-command status (0x80).
        if let Some(version) = controller_version() {
            if version != 0x80 {
                let rate = self.drives[drive].geometry.rate;
                let _ = send_command(&[CMD_CONFIGURE, 0x00, 0x00, 0x00, rate]);
            }
        }
        true
    }

    /// Select a drive, enable its motor and apply the media data rate.
    fn select_drive(&mut self, index: usize) -> bool {
        if index >= MAX_DRIVES || !self.drives[index].present {
            return false;
        }
        for other in 0..MAX_DRIVES {
            if other != index {
                // DOR only holds one motor bit, so the other motor stops.
                self.drives[other].motor_on = false;
            }
        }
        ccr_write(self.drives[index].geometry.rate);
        let motor = DOR_MOTOR_A << index;
        dor_write(DOR_DMA_IRQ | DOR_RESET | motor | index as u8);
        if !self.drives[index].motor_on {
            // 3.5" drives need a few hundred ms to reach operating speed.
            // PIT channel 2 busy-waits, so this is safe with interrupts
            // disabled under the spinlock.
            crate::drivers::pit::delay_ms(500);
            self.drives[index].motor_on = true;
        }
        true
    }

    /// Move the head to `cylinder`, waiting for the step operation and
    /// consuming its interrupt.
    fn seek(&mut self, index: usize, cylinder: u16) -> bool {
        if !self.select_drive(index) || cylinder > u16::from(u8::MAX) {
            return false;
        }
        if self.drives[index].cylinder == cylinder {
            return true;
        }
        if !send_command(&[CMD_SEEK, index as u8, cylinder as u8]) {
            return false;
        }
        // SEEK has no result phase. Let the step engine start before
        // polling so the busy bits cannot be missed, then wait (bounded)
        // for it to finish.
        crate::drivers::pit::delay_ms(10);
        let _ = wait_for_ms(3_000, || msr() & (MSR_CB | (1u8 << index)) == 0);
        match sense_interrupt() {
            // Ignore the not-ready bit: seeking works without media, and a
            // drive must stay registered so a disk can be inserted later.
            Some((st0, pcn)) if st0 & 0xD0 == 0 => {
                self.drives[index].cylinder = u16::from(pcn);
                self.drives[index].cylinder == cylinder
            }
            _ => false,
        }
    }

    /// Recalibrate the head to track 0, retrying a bounded number of times.
    fn recalibrate(&mut self, index: usize) -> bool {
        if !self.select_drive(index) {
            return false;
        }
        for _ in 0..MAX_RETRIES {
            if !send_command(&[CMD_RECALIBRATE, index as u8]) {
                return false;
            }
            // The datasheet allows up to three seconds for a full stroke.
            crate::drivers::pit::delay_ms(10);
            let _ = wait_for_ms(3_000, || msr() & (MSR_CB | (1u8 << index)) == 0);
            if let Some((st0, pcn)) = sense_interrupt() {
                if st0 & 0xD0 == 0 && pcn == 0 {
                    self.drives[index].cylinder = 0;
                    return true;
                }
            }
        }
        false
    }

    /// Read one 512-byte sector into `out` using DMA channel 2.
    fn read_sector(
        &mut self,
        index: usize,
        cylinder: u16,
        head: u8,
        sector: u8,
        out: &mut [u8],
    ) -> bool {
        if out.len() < SECTOR_SIZE || self.dma_bytes < SECTOR_SIZE {
            return false;
        }
        let gap = match self.drives.get(index) {
            Some(drive) if drive.present => drive.geometry.gap,
            _ => return false,
        };
        if !self.seek(index, cylinder) {
            return false;
        }
        if !dma_program(self.dma_phys, SECTOR_SIZE, true) {
            return false;
        }
        let command = [
            CMD_READ_DATA,
            index as u8 | (head << 2),
            cylinder as u8,
            head,
            sector,
            SECTOR_CODE,
            sector, // EOT: stop after this sector
            gap,
            0xFF,
        ];
        if !send_command(&command) {
            dma_mask_channel();
            return false;
        }
        let mut result = [0u8; RESULT_BYTES];
        let received = read_result(&mut result);
        dma_mask_channel();
        if !received || !transfer_ok(&result) {
            report_result("read", &result);
            return false;
        }
        if dma_remaining() != 0xFFFF {
            return false;
        }
        // Order the CPU reads after the DMA writes to the bounce page.
        fence(Ordering::SeqCst);
        // SAFETY: the bounce page holds at least SECTOR_SIZE bytes and
        // `out` was checked to hold SECTOR_SIZE bytes.
        unsafe { core::ptr::copy_nonoverlapping(self.dma, out.as_mut_ptr(), SECTOR_SIZE) };
        true
    }

    /// Write one 512-byte sector from `data` using DMA channel 2.
    fn write_sector(
        &mut self,
        index: usize,
        cylinder: u16,
        head: u8,
        sector: u8,
        data: &[u8],
    ) -> bool {
        if data.len() < SECTOR_SIZE || self.dma_bytes < SECTOR_SIZE {
            return false;
        }
        let gap = match self.drives.get(index) {
            Some(drive) if drive.present => drive.geometry.gap,
            _ => return false,
        };
        if !self.seek(index, cylinder) {
            return false;
        }
        // SAFETY: the bounce page holds at least SECTOR_SIZE bytes and
        // `data` was checked to hold SECTOR_SIZE bytes.
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), self.dma, SECTOR_SIZE) };
        fence(Ordering::SeqCst);
        if !dma_program(self.dma_phys, SECTOR_SIZE, false) {
            return false;
        }
        let command = [
            CMD_WRITE_DATA,
            index as u8 | (head << 2),
            cylinder as u8,
            head,
            sector,
            SECTOR_CODE,
            sector, // EOT: stop after this sector
            gap,
            0xFF,
        ];
        if !send_command(&command) {
            dma_mask_channel();
            return false;
        }
        let mut result = [0u8; RESULT_BYTES];
        let received = read_result(&mut result);
        dma_mask_channel();
        if !received || !transfer_ok(&result) {
            report_result("write", &result);
            return false;
        }
        dma_remaining() == 0xFFFF
    }

    fn read_sectors(&mut self, index: usize, lba: u64, length: usize, buffer: &mut [u8]) -> i32 {
        if !self.ready || index >= MAX_DRIVES || !self.drives[index].present {
            return BLOCK_DEV_ERR_IO;
        }
        let geometry = self.drives[index].geometry;
        for offset in (0..length).step_by(SECTOR_SIZE) {
            let Some((cylinder, head, sector)) = chs(lba + (offset / SECTOR_SIZE) as u64, geometry)
            else {
                return BLOCK_DEV_ERR_BOUNDS;
            };
            let Some(slice) = buffer.get_mut(offset..offset + SECTOR_SIZE) else {
                return BLOCK_DEV_ERR_BOUNDS;
            };
            let mut transferred = false;
            for _ in 0..MAX_RETRIES {
                if self.read_sector(index, cylinder, head, sector, slice) {
                    transferred = true;
                    break;
                }
                let _ = self.recalibrate(index);
            }
            if !transferred {
                return BLOCK_DEV_ERR_IO;
            }
        }
        BLOCK_DEV_OK
    }

    fn write_sectors(&mut self, index: usize, lba: u64, length: usize, buffer: &[u8]) -> i32 {
        if !self.ready || index >= MAX_DRIVES || !self.drives[index].present {
            return BLOCK_DEV_ERR_IO;
        }
        let geometry = self.drives[index].geometry;
        for offset in (0..length).step_by(SECTOR_SIZE) {
            let Some((cylinder, head, sector)) = chs(lba + (offset / SECTOR_SIZE) as u64, geometry)
            else {
                return BLOCK_DEV_ERR_BOUNDS;
            };
            let Some(slice) = buffer.get(offset..offset + SECTOR_SIZE) else {
                return BLOCK_DEV_ERR_BOUNDS;
            };
            let mut transferred = false;
            for _ in 0..MAX_RETRIES {
                if self.write_sector(index, cylinder, head, sector, slice) {
                    transferred = true;
                    break;
                }
                let _ = self.recalibrate(index);
            }
            if !transferred {
                return BLOCK_DEV_ERR_IO;
            }
        }
        BLOCK_DEV_OK
    }
}

// ---- Block device front end ----

struct FloppyDisk {
    index: usize,
    name: &'static str,
    geometry: Geometry,
}

impl BlockDevice for FloppyDisk {
    fn name(&self) -> &str {
        self.name
    }

    fn block_size(&self) -> u32 {
        SECTOR_SIZE as u32
    }

    fn total_blocks(&self) -> u64 {
        self.geometry.total_blocks()
    }

    fn category(&self) -> StorageCategory {
        // Floppies are removable magnetic media; HDD is the closest
        // category the block layer defines.
        StorageCategory::Hdd
    }

    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        let length = match transfer_len(
            lba,
            count,
            self.geometry.total_blocks(),
            SECTOR_SIZE,
            buf.len(),
        ) {
            Ok(length) => length,
            Err(error) => return error,
        };
        let mut state = FLOPPY.lock();
        state.read_sectors(self.index, lba, length, buf)
    }

    fn write_blocks(&mut self, lba: u64, count: u32, buf: &[u8]) -> i32 {
        let length = match transfer_len(
            lba,
            count,
            self.geometry.total_blocks(),
            SECTOR_SIZE,
            buf.len(),
        ) {
            Ok(length) => length,
            Err(error) => return error,
        };
        let mut state = FLOPPY.lock();
        state.write_sectors(self.index, lba, length, buf)
    }

    fn flush(&mut self) -> i32 {
        BLOCK_DEV_OK
    }
}

/// True once at least one floppy drive is usable.
pub fn is_ready() -> bool {
    FLOPPY.lock().ready
}

/// Number of drives the controller calibrated successfully.
pub fn drive_count() -> usize {
    let state = FLOPPY.lock();
    state.drives.iter().filter(|drive| drive.present).count()
}

// ---- Initialization ----

/// Detect drives from CMOS, bring the controller up and register each
/// usable drive with PurpleDetect and the block layer.
pub fn init() {
    if FLOPPY.lock().ready {
        return;
    }

    let types = read_cmos(CMOS_FLOPPY_TYPE);
    let codes = [types >> 4, types & 0x0F];
    let mut geometries = [Geometry::EMPTY; MAX_DRIVES];
    let mut labels = [""; MAX_DRIVES];
    let mut present = false;
    for index in 0..MAX_DRIVES {
        if let Some((geometry, label)) = cmos_geometry(codes[index]) {
            geometries[index] = geometry;
            labels[index] = label;
            present = true;
        }
    }
    if !present {
        serial::println("Floppy: no drives reported by CMOS");
        return;
    }

    // Nothing services IRQ 6; the driver polls instead. Keep the line
    // masked so an asserted controller interrupt cannot storm the PIC.
    crate::arch::x86_64::pic::set_mask(FDC_IRQ);

    let Some((dma_pointer, dma_address)) = allocate_isa_dma() else {
        serial::println("Floppy: no ISA DMA buffer below 16 MiB available");
        return;
    };

    let mut initialized = [false; MAX_DRIVES];
    let ready;
    {
        let mut state = FLOPPY.lock();
        state.dma = dma_pointer;
        state.dma_phys = dma_address;
        state.dma_bytes = DMA_PAGE;
        for index in 0..MAX_DRIVES {
            if geometries[index].cylinders != 0 {
                state.drives[index] = Drive {
                    present: true,
                    geometry: geometries[index],
                    cylinder: 0,
                    motor_on: false,
                };
            }
        }
        if state.reset() {
            for index in 0..MAX_DRIVES {
                if !state.drives[index].present {
                    continue;
                }
                if state.recalibrate(index) {
                    initialized[index] = true;
                } else {
                    state.drives[index].present = false;
                }
            }
        }
        ready = initialized.iter().any(|value| *value);
        state.ready = ready;
        if !ready {
            state.dma = core::ptr::null_mut();
            state.dma_phys = 0;
            state.dma_bytes = 0;
        }
    }

    if !ready {
        // Quiesce the controller before returning its DMA page: no block
        // device was registered, so nothing else references the buffer.
        dma_mask_channel();
        dor_write(0);
        // SAFETY: the page was allocated above and is no longer in use.
        unsafe { dma::free_coherent(dma_pointer, DMA_PAGE) };
        serial::println("Floppy: controller unusable, driver not registered");
        return;
    }

    purple_detect::register(
        purple_detect::DeviceCategory::Storage,
        "FDC",
        "Intel",
        "82077AA Floppy Controller",
        "ISA",
        u64::from(FDC_BASE),
        FDC_IRQ,
        purple_detect::DeviceState::Active,
    );

    for index in 0..MAX_DRIVES {
        if !initialized[index] {
            continue;
        }
        let geometry = geometries[index];
        let name = if index == 0 { "fdd0" } else { "fdd1" };
        purple_detect::register(
            purple_detect::DeviceCategory::Storage,
            if index == 0 { "FDD0" } else { "FDD1" },
            "Standard",
            labels[index],
            "ISA",
            u64::from(FDC_BASE),
            FDC_IRQ,
            purple_detect::DeviceState::Active,
        );
        serial::print("Floppy: registered ");
        serial::print(name);
        serial::print(" (");
        serial::print(labels[index]);
        serial::print("), ");
        serial::print_u64(geometry.total_blocks());
        serial::print(" blocks on DMA ");
        serial::print_u64(u64::from(FDC_DMA));
        serial::println("");
        block_dev::register(Box::leak(Box::new(FloppyDisk {
            index,
            name,
            geometry,
        })));
    }
}
