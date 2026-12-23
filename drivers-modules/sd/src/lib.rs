//! SDHCI SD/SDHC/SDXC host-controller driver (APDRV ABI v3).
//!
//! Ported from the compiled-in kernel driver `src/drivers/storage/sdhci.rs`
//! together with the card descriptor from `src/drivers/storage/sd.rs`.
//! Host register programming, card initialization (CMD0/8/55/41/2/3/9/7/16/13),
//! CSD parsing and the polled PIO block transfers are preserved. The kernel
//! `BlockDevice` trait becomes a `BlockOpsV1` table registered through
//! `blk_register`, and kernel LAPIC-timer waits become bounded spin budgets
//! because the module ABI exposes no timer.

#![no_std]
#![no_main]

use aegis_driver_sdk::*;
use core::ffi::c_void;
use core::sync::atomic::{fence, AtomicBool, Ordering};

// ---- Kernel block-device return codes (src/drivers/block_dev.rs) ----
const BLOCK_DEV_OK: i32 = 0;
const BLOCK_DEV_ERR_IO: i32 = -1;
const BLOCK_DEV_ERR_BOUNDS: i32 = -2;

// ---- Controller identity (from the kernel driver's is_sdhci) ----
/// QEMU `sdhci-pci` PCI ID.
const QEMU_SDHCI_VENDOR: u16 = 0x1B36;
const QEMU_SDHCI_DEVICE: u16 = 0x0007;
/// PCI class "SD Host controller" (08/05).
const SDHCI_PCI_CLASS: u8 = 0x08;
const SDHCI_PCI_SUBCLASS: u8 = 0x05;

/// MMIO register window of an SDHCI controller.
const REG_SPACE: usize = 0x100;
/// SD memory cards expose 512-byte logical blocks to this driver.
const BLOCK_BYTES: usize = 512;
/// Bound a single PIO command so one transfer never runs unbounded.
const MAX_BLOCKS_PER_TRANSFER: u32 = 128;
/// SDHC tops out at 32 GiB; larger cards are SDXC.
const SDHC_MAX_BLOCKS: u64 = 32 * 1024 * 1024 * 1024 / BLOCK_BYTES as u64;
const CLOCK_INIT_HZ: u32 = 400_000;
const CLOCK_TRANSFER_HZ: u32 = 25_000_000;

// ---- Polling budgets ----
// The driver ABI has no timer import, so where the kernel driver polled the
// LAPIC timer these waits use bounded spin budgets. A timeout only bounds a
// stuck controller; the normal path exits on the status bit.
const POLL_SPINS: u32 = 100_000_000;
/// Rough spin budget for the kernel's `wait_for_ms(1, || false)` delays.
const DELAY_1MS_SPINS: u32 = 100_000;

fn wait_for(mut ready: impl FnMut() -> bool) -> bool {
    let mut spins = 0u32;
    while spins < POLL_SPINS {
        if ready() {
            return true;
        }
        spins += 1;
        core::hint::spin_loop();
    }
    ready()
}

fn delay_ms(ms: u32) {
    let mut spins = ms.saturating_mul(DELAY_1MS_SPINS);
    while spins > 0 {
        core::hint::spin_loop();
        spins -= 1;
    }
}

// Register offsets (SD Host Controller Simplified Specification).
const BLOCK_SIZE: usize = 0x04;
const BLOCK_COUNT: usize = 0x06;
const ARGUMENT: usize = 0x08;
const TRANSFER_MODE: usize = 0x0c;
const COMMAND: usize = 0x0e;
const RESPONSE: usize = 0x10;
const BUFFER_DATA: usize = 0x20;
const PRESENT_STATE: usize = 0x24;
const POWER_CONTROL: usize = 0x29;
const CLOCK_CONTROL: usize = 0x2c;
const TIMEOUT_CONTROL: usize = 0x2e;
const SOFTWARE_RESET: usize = 0x2f;
const NORMAL_INT_STATUS: usize = 0x30;
const ERROR_INT_STATUS: usize = 0x32;
const NORMAL_INT_ENABLE: usize = 0x34;
const ERROR_INT_ENABLE: usize = 0x36;
const NORMAL_INT_SIGNAL: usize = 0x38;
const ERROR_INT_SIGNAL: usize = 0x3a;
const AUTO_CMD12_ERROR: usize = 0x3c;
const CAPABILITIES: usize = 0x40;
const VERSION: usize = 0xfe;

// Present State.
const PS_CMD_INHIBIT: u32 = 1 << 0;
const PS_DAT_INHIBIT: u32 = 1 << 1;
const PS_DAT_ACTIVE: u32 = 1 << 2;
const PS_BUFFER_WRITE: u32 = 1 << 10;
const PS_BUFFER_READ: u32 = 1 << 11;
const PS_CARD_INSERTED: u32 = 1 << 16;

// Normal Interrupt Status.
const INT_CMD_COMPLETE: u16 = 1 << 0;
const INT_TRANSFER_COMPLETE: u16 = 1 << 1;

// Clock Control.
const CLOCK_INT_EN: u16 = 1 << 0;
const CLOCK_INT_STABLE: u16 = 1 << 1;
const CLOCK_CARD_EN: u16 = 1 << 2;

// Software Reset.
const RESET_ALL: u8 = 1 << 0;
const RESET_CMD: u8 = 1 << 1;
const RESET_DAT: u8 = 1 << 2;

// Power Control and Timeout Control.
const POWER_3V3: u8 = 0x0f;
const TIMEOUT_MAX: u8 = 0x0e;

// Capabilities.
const CAP_BASE_CLOCK_V2: u32 = 0x0000_3f00;
const CAP_BASE_CLOCK_V3: u32 = 0x0000_ff00;

// Command register flags.
const RESP_NONE: u16 = 0x00;
const RESP_136: u16 = 0x01;
const RESP_48: u16 = 0x02;
const RESP_48_BUSY: u16 = 0x03;
const CMD_CRC: u16 = 1 << 3;
const CMD_INDEX: u16 = 1 << 4;
const CMD_DATA: u16 = 1 << 5;

// Transfer Mode.
const TM_BLOCK_COUNT: u16 = 1 << 1;
const TM_AUTO_CMD12: u16 = 1 << 2;
const TM_READ: u16 = 1 << 4;
const TM_MULTI: u16 = 1 << 5;

// SD command indices.
const CMD0: u8 = 0;
const CMD2: u8 = 2;
const CMD3: u8 = 3;
const CMD7: u8 = 7;
const CMD8: u8 = 8;
const CMD9: u8 = 9;
const CMD13: u8 = 13;
const CMD16: u8 = 16;
const CMD17: u8 = 17;
const CMD18: u8 = 18;
const CMD24: u8 = 24;
const CMD25: u8 = 25;
const CMD41: u8 = 41;
const CMD55: u8 = 55;

// Command arguments, OCR and card status.
const CMD8_CHECK_PATTERN: u32 = 0x1aa;
const OCR_VOLTAGE_MASK: u32 = 0x00ff_8000;
const OCR_BUSY: u32 = 1 << 31;
const OCR_HIGH_CAPACITY: u32 = 1 << 30;
const CARD_STATUS_READY_FOR_DATA: u32 = 1 << 8;
/// Error bits of the R1 card status (SD Physical Layer Simplified Spec).
const CARD_STATUS_ERROR_MASK: u32 = 0xfdf9_8008;
/// Auto CMD12 Error Status bits 0-4 and 7.
const AUTO_CMD12_ERROR_MASK: u16 = 0x009f;

// ---- Register helpers (kernel storage::sdhci equivalents) ----

fn read8(regs: Mmio, offset: usize) -> u8 {
    unsafe { regs.read_u8(offset) }
}

fn read16(regs: Mmio, offset: usize) -> u16 {
    unsafe { regs.read_u16(offset) }
}

fn read32(regs: Mmio, offset: usize) -> u32 {
    unsafe { regs.read_u32(offset) }
}

fn write8(regs: Mmio, offset: usize, value: u8) {
    unsafe { regs.write_u8(offset, value) }
}

fn write16(regs: Mmio, offset: usize, value: u16) {
    unsafe { regs.write_u16(offset, value) }
}

fn write32(regs: Mmio, offset: usize, value: u32) {
    unsafe { regs.write_u32(offset, value) }
}

type SdResult<T> = Result<T, &'static str>;

struct Response {
    words: [u32; 4],
}

impl Response {
    fn word0(&self) -> u32 {
        self.words[0]
    }
}

/// One SDHCI host + card instance. Replaces the kernel
/// `SdhciController` (which owned an allocated `String` name and was
/// registered as a `BlockDevice` trait object).
#[derive(Copy, Clone)]
struct SdhciController {
    handle: u32,
    regs: Mmio,
    base_clock: u32,
    spec_version: u8,
    blocks: u64,
    rca: u16,
    high_capacity: bool,
    sdxc: bool,
    healthy: bool,
    ready: bool,
    blk_slot: u32,
}

impl SdhciController {
    const EMPTY: Self = Self {
        handle: 0,
        regs: Mmio::new(0, 0),
        base_clock: 0,
        spec_version: 0,
        blocks: 0,
        rca: 0,
        high_capacity: false,
        sdxc: false,
        healthy: false,
        ready: false,
        blk_slot: u32::MAX,
    };
}

const MAX_CARDS: usize = 4;

static mut CARDS: [SdhciController; MAX_CARDS] = [SdhciController::EMPTY; MAX_CARDS];

fn card_ptr(idx: usize) -> *mut SdhciController {
    unsafe { &raw mut CARDS[idx] }
}

/// Serializes request submission/completion across the module's cards:
/// controller registers, the data port and the card state are shared
/// single-instance state per host.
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

// ---- Block device registration tables ----

const NAMES: [&[u8]; MAX_CARDS] = [b"sd0", b"sd1", b"sd2", b"sd3"];

const fn make_ops(idx: usize, category: u32) -> BlockOpsV1 {
    BlockOpsV1 {
        size: BLOCK_OPS_SIZE,
        version: 1,
        read: Some(blk_read),
        write: Some(blk_write),
        flush: Some(blk_flush),
        block_size: Some(blk_block_size),
        total_blocks: Some(blk_total_blocks),
        quiesce: Some(blk_quiesce),
        release: Some(blk_release),
        name: NAMES[idx].as_ptr(),
        name_len: NAMES[idx].len() as u32,
        category,
        reserved: 0,
    }
}

/// SDHC cards (category 4 = `/sdhc/cardN`).
static OPS_SDHC: [BlockOpsV1; MAX_CARDS] = [
    make_ops(0, 4),
    make_ops(1, 4),
    make_ops(2, 4),
    make_ops(3, 4),
];

/// SDXC cards (category 3 = `/sdxc/cardN`).
static OPS_SDXC: [BlockOpsV1; MAX_CARDS] = [
    make_ops(0, 3),
    make_ops(1, 3),
    make_ops(2, 3),
    make_ops(3, 3),
];

fn base_clock_hz(capabilities: u32, version: u8) -> u32 {
    // Version 0 is SDHCI 1.0, 1 is 2.0 and 2 is 3.0; the base clock field
    // grew from 6 to 8 bits in 3.0.
    let mask = if version >= 2 {
        CAP_BASE_CLOCK_V3
    } else {
        CAP_BASE_CLOCK_V2
    };
    let mhz = (capabilities & mask) >> 8;
    if mhz == 0 {
        50_000_000
    } else {
        mhz * 1_000_000
    }
}

fn check_status(status: u32) -> SdResult<()> {
    if status & CARD_STATUS_ERROR_MASK != 0 {
        Err("SDHCI: card reported a status error")
    } else {
        Ok(())
    }
}

fn parse_csd(raw: &[u32; 4]) -> Option<u64> {
    // The SDHCI registers hold the 128-bit R2 payload shifted right by eight
    // bits (the CRC/end bits are stripped): Response 3 carries bits 127:96 in
    // its low 24 bits and each register's top byte belongs to the word above.
    let words = [
        (raw[3] << 8) | (raw[2] >> 24),
        (raw[2] << 8) | (raw[1] >> 24),
        (raw[1] << 8) | (raw[0] >> 24),
        raw[0] << 8,
    ];
    match words[0] >> 30 {
        0 => {
            // Standard capacity: CSD 1.0/1.01/2.0.
            let read_bl_len = (words[1] >> 16) & 0xf;
            if read_bl_len < 9 {
                return None;
            }
            let c_size = u64::from(((words[1] & 0x3ff) << 2) | (words[2] >> 30));
            let c_size_mult = u64::from((words[2] >> 15) & 0x7);
            let capacity = (c_size + 1)
                .checked_mul(1u64 << (c_size_mult + 2))?
                .checked_mul(1u64 << read_bl_len)?;
            Some(capacity / BLOCK_BYTES as u64)
        }
        1 => {
            // High capacity (SDHC/SDXC): C_SIZE is in 512 KiB units.
            let c_size = (u64::from(words[1] & 0x3f) << 16) | u64::from(words[2] >> 16);
            Some((c_size + 1) * 1024)
        }
        _ => None,
    }
}

impl SdhciController {
    fn reset_controller(&mut self) -> SdResult<()> {
        let regs = self.regs;
        write8(regs, SOFTWARE_RESET, RESET_ALL);
        if !wait_for(|| read8(regs, SOFTWARE_RESET) & RESET_ALL == 0) {
            return Err("SDHCI: controller reset timed out");
        }
        write8(regs, TIMEOUT_CONTROL, TIMEOUT_MAX);
        // Status is polled: enable status generation but keep IRQs masked.
        write16(regs, NORMAL_INT_SIGNAL, 0);
        write16(regs, ERROR_INT_SIGNAL, 0);
        write16(
            regs,
            NORMAL_INT_ENABLE,
            INT_CMD_COMPLETE | INT_TRANSFER_COMPLETE,
        );
        write16(regs, ERROR_INT_ENABLE, 0xffff);
        self.clear_status();
        if read32(regs, PRESENT_STATE) & PS_CARD_INSERTED == 0 {
            return Err("SDHCI: no SD card inserted");
        }
        write8(regs, POWER_CONTROL, POWER_3V3);
        self.set_clock(CLOCK_INIT_HZ)?;
        // At least 74 clocks must elapse before the first command.
        delay_ms(1);
        Ok(())
    }

    fn set_clock(&mut self, target: u32) -> SdResult<()> {
        let regs = self.regs;
        let base = self.base_clock;
        if target == 0 || base == 0 {
            return Err("SDHCI: invalid SD clock");
        }
        // SDCLK = base / (2 * divider); round up so the card is never
        // clocked above the requested frequency.
        let mut divider = (u64::from(base).div_ceil(2 * u64::from(target))).clamp(1, 1023) as u16;
        if self.spec_version < 2 {
            // SDHCI 2.0 requires the divider field to be a power of two.
            let mut power = 1u16;
            while power < divider && power < 0x80 {
                power <<= 1;
            }
            divider = power;
        }
        let mut value = (divider & 0xff) << 8;
        value |= ((divider >> 8) & 0x3) << 6;
        write16(regs, CLOCK_CONTROL, 0);
        write16(regs, CLOCK_CONTROL, value | CLOCK_INT_EN);
        if !wait_for(|| read16(regs, CLOCK_CONTROL) & CLOCK_INT_STABLE != 0) {
            return Err("SDHCI: SD clock did not stabilize");
        }
        write16(regs, CLOCK_CONTROL, value | CLOCK_INT_EN | CLOCK_CARD_EN);
        Ok(())
    }

    fn clear_status(&self) {
        write16(self.regs, NORMAL_INT_STATUS, 0xffff);
        write16(self.regs, ERROR_INT_STATUS, 0xffff);
    }

    fn reset_lines(&self, cmd: bool, data: bool) {
        let mut mask = 0;
        if cmd {
            mask |= RESET_CMD;
        }
        if data {
            mask |= RESET_DAT;
        }
        if mask == 0 {
            return;
        }
        let regs = self.regs;
        write8(regs, SOFTWARE_RESET, mask);
        let _ = wait_for(|| read8(regs, SOFTWARE_RESET) & mask == 0);
    }

    fn wait_idle(&mut self, data: bool) -> SdResult<()> {
        let regs = self.regs;
        let inhibit = PS_CMD_INHIBIT | if data { PS_DAT_INHIBIT } else { 0 };
        if !wait_for(|| read32(regs, PRESENT_STATE) & inhibit == 0) {
            self.healthy = false;
            return Err("SDHCI: controller stayed busy");
        }
        Ok(())
    }

    fn wait_dat_idle(&mut self) -> SdResult<()> {
        let regs = self.regs;
        if !wait_for(|| read32(regs, PRESENT_STATE) & (PS_DAT_INHIBIT | PS_DAT_ACTIVE) == 0) {
            self.healthy = false;
            return Err("SDHCI: DAT line stayed busy");
        }
        Ok(())
    }

    fn command(&mut self, index: u8, argument: u32, flags: u16) -> SdResult<Response> {
        let result = self.try_command(index, argument, flags);
        if result.is_err() {
            self.healthy = false;
        }
        result
    }

    fn try_command(&mut self, index: u8, argument: u32, flags: u16) -> SdResult<Response> {
        if !self.healthy {
            return Err("SDHCI: controller is offline");
        }
        // R1b responses drive DAT0 busy, so they need the DAT line idle too.
        let data = flags & CMD_DATA != 0 || (flags & 0x3) == RESP_48_BUSY;
        self.wait_idle(data)?;
        let regs = self.regs;
        self.clear_status();
        write32(regs, ARGUMENT, argument);
        fence(Ordering::SeqCst);
        write16(regs, COMMAND, (u16::from(index) << 8) | flags);
        if !wait_for(|| {
            read16(regs, NORMAL_INT_STATUS) & INT_CMD_COMPLETE != 0
                || read16(regs, ERROR_INT_STATUS) != 0
        }) {
            self.reset_lines(true, data);
            return Err("SDHCI: command timed out");
        }
        if read16(regs, ERROR_INT_STATUS) != 0 {
            self.clear_status();
            self.reset_lines(true, data);
            return Err("SDHCI: command failed");
        }
        fence(Ordering::Acquire);
        let mut words = [0u32; 4];
        for (slot, word) in words.iter_mut().enumerate() {
            *word = read32(regs, RESPONSE + slot * 4);
        }
        Ok(Response { words })
    }

    fn init_card(&mut self) -> SdResult<()> {
        self.command(CMD0, 0, RESP_NONE)?;

        // CMD8 distinguishes SD 2.0+ cards from the original SD 1.x ones.
        let v2 = match self.try_command(CMD8, CMD8_CHECK_PATTERN, RESP_48 | CMD_CRC | CMD_INDEX) {
            Ok(response) => response.word0() & 0xfff == CMD8_CHECK_PATTERN,
            Err(_) => false,
        };
        let hcs = if v2 { OCR_HIGH_CAPACITY } else { 0 };
        let mut ocr = 0;
        let mut ready = false;
        for _ in 0..1024 {
            self.command(CMD55, 0, RESP_48 | CMD_CRC | CMD_INDEX)?;
            let response = self.command(CMD41, hcs | OCR_VOLTAGE_MASK, RESP_48)?;
            ocr = response.word0();
            if ocr & OCR_BUSY != 0 {
                ready = true;
                break;
            }
            delay_ms(1);
        }
        if !ready {
            return Err("SDHCI: card did not leave the idle state");
        }
        if ocr & OCR_VOLTAGE_MASK == 0 {
            return Err("SDHCI: card rejected the 3.3V supply");
        }
        let high_capacity = ocr & OCR_HIGH_CAPACITY != 0;

        let _ = self.command(CMD2, 0, RESP_136 | CMD_CRC);
        let mut rca = 0;
        for _ in 0..3 {
            let response = self.command(CMD3, 0, RESP_48 | CMD_CRC | CMD_INDEX)?;
            rca = (response.word0() >> 16) as u16;
            if rca != 0 {
                break;
            }
        }
        if rca == 0 {
            return Err("SDHCI: card returned RCA 0");
        }
        self.rca = rca;

        let csd = self.command(CMD9, u32::from(rca) << 16, RESP_136 | CMD_CRC)?;
        let blocks = parse_csd(&csd.words).ok_or("SDHCI: unsupported card CSD")?;
        if blocks == 0 {
            return Err("SDHCI: card reported zero capacity");
        }
        if high_capacity {
            // The last block index must fit in the 32-bit CMD argument.
            if blocks > 1u64 << 32 {
                return Err("SDHCI: card capacity exceeds block addressing");
            }
        } else if blocks
            .checked_mul(BLOCK_BYTES as u64)
            .is_none_or(|bytes| bytes > u64::from(u32::MAX))
        {
            return Err("SDHCI: card capacity exceeds byte addressing");
        }
        self.blocks = blocks;
        self.high_capacity = high_capacity;
        self.sdxc = blocks > SDHC_MAX_BLOCKS;

        let status = self.command(
            CMD7,
            u32::from(rca) << 16,
            RESP_48_BUSY | CMD_CRC | CMD_INDEX,
        )?;
        check_status(status.word0())?;
        if (status.word0() >> 9) & 0xf != 4 {
            return Err("SDHCI: card did not enter the transfer state");
        }
        self.wait_dat_idle()?;

        let status = self.command(CMD16, BLOCK_BYTES as u32, RESP_48 | CMD_CRC | CMD_INDEX)?;
        check_status(status.word0())?;
        self.wait_ready()?;
        self.set_clock(CLOCK_TRANSFER_HZ)?;
        Ok(())
    }

    fn wait_ready(&mut self) -> SdResult<()> {
        for _ in 0..1000 {
            let response = self.command(
                CMD13,
                u32::from(self.rca) << 16,
                RESP_48 | CMD_CRC | CMD_INDEX,
            )?;
            let status = response.word0();
            check_status(status)?;
            if status & CARD_STATUS_READY_FOR_DATA != 0 {
                return Ok(());
            }
            delay_ms(1);
        }
        Err("SDHCI: card stayed busy")
    }

    fn card_address(&self, lba: u64) -> SdResult<u32> {
        if self.high_capacity {
            u32::try_from(lba).map_err(|_| "SDHCI: LBA out of range")
        } else {
            let bytes = lba
                .checked_mul(BLOCK_BYTES as u64)
                .ok_or("SDHCI: LBA out of range")?;
            u32::try_from(bytes).map_err(|_| "SDHCI: LBA out of range")
        }
    }

    fn prepare_data(&self, count: u32) -> SdResult<()> {
        if count == 0 || count > u32::from(u16::MAX) {
            return Err("SDHCI: invalid block count");
        }
        write16(self.regs, BLOCK_SIZE, BLOCK_BYTES as u16);
        write16(self.regs, BLOCK_COUNT, count as u16);
        Ok(())
    }

    fn wait_buffer(&mut self, read: bool) -> SdResult<()> {
        let regs = self.regs;
        let bit = if read {
            PS_BUFFER_READ
        } else {
            PS_BUFFER_WRITE
        };
        if !wait_for(|| {
            read32(regs, PRESENT_STATE) & bit != 0 || read16(regs, ERROR_INT_STATUS) != 0
        }) {
            self.healthy = false;
            return Err("SDHCI: data buffer timed out");
        }
        if read16(regs, ERROR_INT_STATUS) != 0 {
            self.healthy = false;
            return Err("SDHCI: data transfer error");
        }
        Ok(())
    }

    fn finish_transfer(&mut self, multi: bool) -> SdResult<()> {
        let regs = self.regs;
        if !wait_for(|| {
            read16(regs, NORMAL_INT_STATUS) & INT_TRANSFER_COMPLETE != 0
                || read16(regs, ERROR_INT_STATUS) != 0
        }) {
            self.healthy = false;
            return Err("SDHCI: data transfer did not complete");
        }
        if read16(regs, ERROR_INT_STATUS) != 0 {
            self.clear_status();
            self.healthy = false;
            return Err("SDHCI: data transfer failed");
        }
        // Auto CMD12 runs after the data phase; let it finish before
        // sampling its error status.
        if !wait_for(|| {
            read32(regs, PRESENT_STATE) & (PS_CMD_INHIBIT | PS_DAT_INHIBIT | PS_DAT_ACTIVE) == 0
        }) {
            self.healthy = false;
            return Err("SDHCI: bus stayed busy");
        }
        let auto_error = if multi {
            read16(regs, AUTO_CMD12_ERROR)
        } else {
            0
        };
        self.clear_status();
        if auto_error & AUTO_CMD12_ERROR_MASK != 0 {
            self.healthy = false;
            return Err("SDHCI: stop command failed");
        }
        Ok(())
    }

    fn read_transfer(&mut self, lba: u64, count: u32, buffer: &mut [u8]) -> SdResult<()> {
        if buffer.len() != count as usize * BLOCK_BYTES {
            return Err("SDHCI: read buffer length mismatch");
        }
        let address = self.card_address(lba)?;
        let multi = count > 1;
        self.wait_idle(true)?;
        self.prepare_data(count)?;
        let mode = TM_READ
            | if multi {
                TM_MULTI | TM_BLOCK_COUNT | TM_AUTO_CMD12
            } else {
                0
            };
        write16(self.regs, TRANSFER_MODE, mode);
        self.command(
            if multi { CMD18 } else { CMD17 },
            address,
            RESP_48 | CMD_CRC | CMD_INDEX | CMD_DATA,
        )?;
        for block in buffer.chunks_exact_mut(BLOCK_BYTES) {
            self.wait_buffer(true)?;
            for word in block.chunks_exact_mut(4) {
                let value = read32(self.regs, BUFFER_DATA);
                for (slot, byte) in word.iter_mut().zip(value.to_le_bytes()) {
                    *slot = byte;
                }
            }
        }
        self.finish_transfer(multi)
    }

    fn write_transfer(&mut self, lba: u64, count: u32, buffer: &[u8]) -> SdResult<()> {
        if buffer.len() != count as usize * BLOCK_BYTES {
            return Err("SDHCI: write buffer length mismatch");
        }
        let address = self.card_address(lba)?;
        let multi = count > 1;
        self.wait_idle(true)?;
        self.prepare_data(count)?;
        let mode = if multi {
            TM_MULTI | TM_BLOCK_COUNT | TM_AUTO_CMD12
        } else {
            0
        };
        write16(self.regs, TRANSFER_MODE, mode);
        self.command(
            if multi { CMD25 } else { CMD24 },
            address,
            RESP_48 | CMD_CRC | CMD_INDEX | CMD_DATA,
        )?;
        for block in buffer.chunks_exact(BLOCK_BYTES) {
            self.wait_buffer(false)?;
            for word in block.chunks_exact(4) {
                let mut value = 0u32;
                for (index, byte) in word.iter().enumerate() {
                    value |= u32::from(*byte) << (index * 8);
                }
                write32(self.regs, BUFFER_DATA, value);
            }
        }
        self.finish_transfer(multi)?;
        self.wait_ready()
    }

    /// Release the card: power the slot down and reset the host.
    fn power_off(&mut self) {
        if self.regs.valid() {
            let regs = self.regs;
            write8(regs, POWER_CONTROL, 0);
            write8(regs, SOFTWARE_RESET, RESET_ALL);
            let _ = wait_for(|| read8(regs, SOFTWARE_RESET) & RESET_ALL == 0);
        }
        self.healthy = false;
    }
}

// ---- BlockOpsV1 callbacks (kernel BlockDevice methods) ----

extern "C" fn blk_read(
    ctx: *mut c_void,
    lba: u64,
    count: u32,
    buf: *mut u8,
    len: usize,
) -> i32 {
    if count == 0 {
        return BLOCK_DEV_OK;
    }
    if ctx.is_null() || buf.is_null() {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let bytes = match (count as usize).checked_mul(BLOCK_BYTES) {
        Some(bytes) if bytes <= len => bytes,
        _ => return BLOCK_DEV_ERR_BOUNDS,
    };
    // Take the module lock before forming the &mut: another callback (or
    // unregister's release) must never alias this controller reference.
    let _guard = lock_dev();
    let card = unsafe { &mut *(ctx as *mut SdhciController) };
    if !card.ready {
        return BLOCK_DEV_ERR_IO;
    }
    if lba
        .checked_add(u64::from(count))
        .is_none_or(|end| end > card.blocks)
    {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let mut offset = 0usize;
    let mut current = lba;
    while offset < bytes {
        let blocks = (((bytes - offset) / BLOCK_BYTES) as u32).min(MAX_BLOCKS_PER_TRANSFER);
        if blocks == 0 {
            return BLOCK_DEV_ERR_IO;
        }
        let end = offset + blocks as usize * BLOCK_BYTES;
        let chunk = unsafe { core::slice::from_raw_parts_mut(buf.add(offset), end - offset) };
        if card.read_transfer(current, blocks, chunk).is_err() {
            return BLOCK_DEV_ERR_IO;
        }
        offset = end;
        current += u64::from(blocks);
    }
    BLOCK_DEV_OK
}

extern "C" fn blk_write(
    ctx: *mut c_void,
    lba: u64,
    count: u32,
    buf: *const u8,
    len: usize,
) -> i32 {
    if count == 0 {
        return BLOCK_DEV_OK;
    }
    if ctx.is_null() || buf.is_null() {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let bytes = match (count as usize).checked_mul(BLOCK_BYTES) {
        Some(bytes) if bytes <= len => bytes,
        _ => return BLOCK_DEV_ERR_BOUNDS,
    };
    // Take the module lock before forming the &mut (see blk_read).
    let _guard = lock_dev();
    let card = unsafe { &mut *(ctx as *mut SdhciController) };
    if !card.ready {
        return BLOCK_DEV_ERR_IO;
    }
    if lba
        .checked_add(u64::from(count))
        .is_none_or(|end| end > card.blocks)
    {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let mut offset = 0usize;
    let mut current = lba;
    while offset < bytes {
        let blocks = (((bytes - offset) / BLOCK_BYTES) as u32).min(MAX_BLOCKS_PER_TRANSFER);
        if blocks == 0 {
            return BLOCK_DEV_ERR_IO;
        }
        let end = offset + blocks as usize * BLOCK_BYTES;
        let chunk = unsafe { core::slice::from_raw_parts(buf.add(offset), end - offset) };
        if card.write_transfer(current, blocks, chunk).is_err() {
            return BLOCK_DEV_ERR_IO;
        }
        offset = end;
        current += u64::from(blocks);
    }
    BLOCK_DEV_OK
}

extern "C" fn blk_flush(ctx: *mut c_void) -> i32 {
    if ctx.is_null() {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let _guard = lock_dev();
    let card = unsafe { &mut *(ctx as *mut SdhciController) };
    if !card.ready {
        return BLOCK_DEV_ERR_IO;
    }
    if card.wait_ready().is_ok() {
        BLOCK_DEV_OK
    } else {
        BLOCK_DEV_ERR_IO
    }
}

extern "C" fn blk_block_size(_ctx: *mut c_void) -> u32 {
    BLOCK_BYTES as u32
}

extern "C" fn blk_total_blocks(ctx: *mut c_void) -> u64 {
    if ctx.is_null() {
        return 0;
    }
    // Called by blk_register while probe runs, so it must not create a
    // reference that could alias the probe's borrow; the lock also keeps
    // the capacity read consistent with release().
    let _guard = lock_dev();
    unsafe { (*(ctx as *mut SdhciController)).blocks }
}

extern "C" fn blk_quiesce(_ctx: *mut c_void) -> i32 {
    // Wait for any in-flight transfer to finish; the guard is dropped
    // before returning so release can run.
    let _guard = lock_dev();
    BLOCK_DEV_OK
}

extern "C" fn blk_release(ctx: *mut c_void) -> i32 {
    if ctx.is_null() {
        return BLOCK_DEV_ERR_BOUNDS;
    }
    let _guard = lock_dev();
    let card = unsafe { &mut *(ctx as *mut SdhciController) };
    card.power_off();
    // Fully retire the slot: the kernel may unregister by name without a
    // following apdrv_remove/driver_fini clear.
    *card = SdhciController::EMPTY;
    BLOCK_DEV_OK
}

// ---- APDRV entry points ----

#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let ids = dev_id(handle);
    let vendor = (ids[0] & 0xFFFF) as u16;
    let device = (ids[0] >> 16) as u16;
    let class = ((ids[1] >> 16) & 0xFF) as u8;
    let subclass = ((ids[1] >> 8) & 0xFF) as u8;
    // QEMU's sdhci-pci is 1b36:0007; other hosts use the SDHCI class code.
    if !((vendor == QEMU_SDHCI_VENDOR && device == QEMU_SDHCI_DEVICE)
        || (class == SDHCI_PCI_CLASS && subclass == SDHCI_PCI_SUBCLASS))
    {
        return PROBE_NOMATCH;
    }
    let loc = dev_loc(handle);
    if loc == 0 {
        return -19;
    }
    let (kind, bar) = dev_bar(handle, 0);
    if kind != 0 || bar == 0 {
        log("SD: BAR0 is not an MMIO window\n");
        return -19;
    }
    // Map the page(s) covering the 256-byte register window.
    let page_off = bar & 0xFFF;
    let map_start = bar & !0xFFF;
    let map_len = (page_off + REG_SPACE as u64 + 0xFFF) & !0xFFF;
    if mmio_map(map_start, map_len) == 0 {
        log("SD: MMIO map failed\n");
        return -12;
    }
    enable_bus_mastering(loc);
    let regs = Mmio::new(bar, REG_SPACE);

    // Claim a free controller slot.
    let mut idx = usize::MAX;
    for i in 0..MAX_CARDS {
        let used = unsafe { (*card_ptr(i)).regs.valid() || (*card_ptr(i)).ready };
        if !used {
            idx = i;
            break;
        }
    }
    if idx == usize::MAX {
        log("SD: no free driver slots\n");
        return -12;
    }
    // Scope the &mut: blk_register synchronously calls the ops table
    // (total_blocks), so no controller reference may be live across it.
    let (sdxc, blocks) = unsafe {
        let card = &mut *card_ptr(idx);
        *card = SdhciController::EMPTY;
        card.handle = handle;
        card.regs = regs;
        card.base_clock = base_clock_hz(read32(regs, CAPABILITIES), read8(regs, VERSION));
        card.spec_version = read8(regs, VERSION);
        card.healthy = true;

        if let Err(error) = card.reset_controller().and_then(|_| card.init_card()) {
            log(error);
            log("\n");
            card.power_off();
            *card = SdhciController::EMPTY;
            return -5;
        }
        (card.sdxc, card.blocks)
    };
    log_u64("SDHCI: SD card ready, 512-byte blocks=", blocks);

    let ops: &'static BlockOpsV1 = if sdxc {
        &OPS_SDXC[idx]
    } else {
        &OPS_SDHC[idx]
    };
    match block_register(ops, card_ptr(idx) as *mut c_void) {
        Some(slot) => {
            let card = unsafe { &mut *card_ptr(idx) };
            card.blk_slot = slot;
            card.ready = true;
            PROBE_OK
        }
        None => {
            log("SD: blk_register failed\n");
            let card = unsafe { &mut *card_ptr(idx) };
            card.power_off();
            *card = SdhciController::EMPTY;
            -5
        }
    }
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    for i in 0..MAX_CARDS {
        let ptr = card_ptr(i);
        let slot = unsafe { (*ptr).blk_slot };
        if slot != u32::MAX {
            // Clear first: block_unregister runs release() which touches the
            // same controller, so no reference may be held across the call.
            unsafe { (*ptr).blk_slot = u32::MAX };
            let _ = block_unregister(slot);
        }
        let _guard = lock_dev();
        let card = unsafe { &mut *ptr };
        card.power_off();
        *card = SdhciController::EMPTY;
    }
    0
}

#[no_mangle]
pub extern "C" fn apdrv_remove(handle: u32) -> i32 {
    for i in 0..MAX_CARDS {
        let ptr = card_ptr(i);
        let (card_handle, slot) = unsafe { ((*ptr).handle, (*ptr).blk_slot) };
        if card_handle != handle || !unsafe { (*ptr).regs.valid() } {
            continue;
        }
        if slot != u32::MAX {
            unsafe { (*ptr).blk_slot = u32::MAX };
            let _ = block_unregister(slot);
        }
        let _guard = lock_dev();
        let card = unsafe { &mut *ptr };
        card.power_off();
        *card = SdhciController::EMPTY;
        return 0;
    }
    -19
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
    caps: CAP_PCI | CAP_MMIO | CAP_BLOCK,
    flags: 0,
    matches: [
        (match_vendor_device(0x1B36, 0x0007)),
        (match_pci(0, 0, 0x08, 0x05, 0, MATCH_CLASS | MATCH_SUBCLASS)),
    ],
}
