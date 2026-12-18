//! SD Host Controller Interface (SDHCI) driver for SD/SDHC/SDXC cards.
//!
//! Register layouts follow the SD Host Controller Simplified Specification
//! 2.0/3.0. Transfers are polled PIO: no DMA engine and no interrupt handler
//! are used, and data moves through the buffer data port one 512-byte block
//! at a time so controllers with a single-block FIFO are sufficient.

use super::{map_bar, transfer_len, wait_for, wait_for_ms};
use crate::drivers::{
    block_dev::{self, BlockDevice, StorageCategory, BLOCK_DEV_ERR_IO, BLOCK_DEV_OK},
    pci, purple_detect, serial,
};
use alloc::{boxed::Box, format, string::String};
use core::sync::atomic::{fence, Ordering};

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
/// Error bits of the R1 card status (SD Physical Layer Simplified Spec):
/// AKE, WP erase skip, CSD overwrite, ERROR, CC/ECC/illegal/CRC/lock errors
/// and the block-length/address/out-of-range bits.
const CARD_STATUS_ERROR_MASK: u32 = 0xfdf9_8008;
/// Auto CMD12 Error Status bits 0-4 and 7.
const AUTO_CMD12_ERROR_MASK: u16 = 0x009f;

fn read8(base: usize, offset: usize) -> u8 {
    unsafe { core::ptr::read_volatile((base + offset) as *const u8) }
}

fn read16(base: usize, offset: usize) -> u16 {
    unsafe { core::ptr::read_volatile((base + offset) as *const u16) }
}

fn read32(base: usize, offset: usize) -> u32 {
    unsafe { core::ptr::read_volatile((base + offset) as *const u32) }
}

fn write8(base: usize, offset: usize, value: u8) {
    unsafe { core::ptr::write_volatile((base + offset) as *mut u8, value) }
}

fn write16(base: usize, offset: usize, value: u16) {
    unsafe { core::ptr::write_volatile((base + offset) as *mut u16, value) }
}

fn write32(base: usize, offset: usize, value: u32) {
    unsafe { core::ptr::write_volatile((base + offset) as *mut u32, value) }
}

struct Response {
    words: [u32; 4],
}

impl Response {
    fn word0(&self) -> u32 {
        self.words[0]
    }
}

pub struct SdhciController {
    name: String,
    regs: usize,
    base_clock: u32,
    spec_version: u8,
    blocks: u64,
    rca: u16,
    high_capacity: bool,
    sdxc: bool,
    healthy: bool,
}

/// Scan the PCI bus and bring up every SDHCI host that has a card.
pub fn init() {
    pci::for_each_device(|device| {
        if !is_sdhci(device) {
            return;
        }
        if let Err(error) = probe(device) {
            serial::println(error);
        }
    });
}

fn is_sdhci(device: &pci::PciDevice) -> bool {
    // QEMU's sdhci-pci is 1b36:0007; other hosts use the SDHCI class code.
    (device.vendor_id == 0x1b36 && device.device_id == 0x0007)
        || (device.class_id == 0x08 && device.subclass_id == 0x05)
}

pub fn probe(device: &pci::PciDevice) -> Result<(), &'static str> {
    if !block_dev::has_capacity() {
        return Err("SDHCI: no block-device registry slots available");
    }
    let regs = map_bar(device.bar0, device.bar1, REG_SPACE)?;
    pci::enable_bus_mastering(device.bus, device.slot, device.func);
    let capabilities = read32(regs, CAPABILITIES);
    let version = read8(regs, VERSION);
    let mut controller = SdhciController {
        name: format!(
            "sdhci-{:02x}:{:02x}.{}",
            device.bus, device.slot, device.func
        ),
        regs,
        base_clock: base_clock_hz(capabilities, version),
        spec_version: version,
        blocks: 0,
        rca: 0,
        high_capacity: false,
        sdxc: false,
        healthy: true,
    };
    controller.reset_controller()?;
    controller.init_card()?;
    serial::print("SDHCI: SD card ready, 512-byte blocks: ");
    serial::print_u64(controller.blocks);
    serial::println("");
    let _ = purple_detect::register(
        purple_detect::DeviceCategory::Storage,
        "SDHCI",
        device.vendor_name(),
        "SD Host Controller",
        "PCI",
        device.bar_addr_64(0),
        device.irq_line,
        purple_detect::DeviceState::Active,
    );
    block_dev::register(Box::leak(Box::new(controller)));
    Ok(())
}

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

fn check_status(status: u32) -> Result<(), &'static str> {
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
    fn reset_controller(&mut self) -> Result<(), &'static str> {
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
        let _ = wait_for_ms(1, || false);
        Ok(())
    }

    fn set_clock(&mut self, target: u32) -> Result<(), &'static str> {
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

    fn wait_idle(&mut self, data: bool) -> Result<(), &'static str> {
        let regs = self.regs;
        let inhibit = PS_CMD_INHIBIT | if data { PS_DAT_INHIBIT } else { 0 };
        if !wait_for(|| read32(regs, PRESENT_STATE) & inhibit == 0) {
            self.healthy = false;
            return Err("SDHCI: controller stayed busy");
        }
        Ok(())
    }

    fn wait_dat_idle(&mut self) -> Result<(), &'static str> {
        let regs = self.regs;
        if !wait_for(|| read32(regs, PRESENT_STATE) & (PS_DAT_INHIBIT | PS_DAT_ACTIVE) == 0) {
            self.healthy = false;
            return Err("SDHCI: DAT line stayed busy");
        }
        Ok(())
    }

    fn command(&mut self, index: u8, argument: u32, flags: u16) -> Result<Response, &'static str> {
        let result = self.try_command(index, argument, flags);
        if result.is_err() {
            self.healthy = false;
        }
        result
    }

    fn try_command(
        &mut self,
        index: u8,
        argument: u32,
        flags: u16,
    ) -> Result<Response, &'static str> {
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

    fn init_card(&mut self) -> Result<(), &'static str> {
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
            let _ = wait_for_ms(1, || false);
        }
        if !ready {
            return Err("SDHCI: card did not leave the idle state");
        }
        if ocr & OCR_VOLTAGE_MASK == 0 {
            return Err("SDHCI: card rejected the 3.3V supply");
        }
        let high_capacity = ocr & OCR_HIGH_CAPACITY != 0;

        let _ = self.command(CMD2, 0, RESP_136 | CMD_CRC)?;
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

    fn wait_ready(&mut self) -> Result<(), &'static str> {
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
            let _ = wait_for_ms(1, || false);
        }
        Err("SDHCI: card stayed busy")
    }

    fn card_address(&self, lba: u64) -> Result<u32, &'static str> {
        if self.high_capacity {
            u32::try_from(lba).map_err(|_| "SDHCI: LBA out of range")
        } else {
            let bytes = lba
                .checked_mul(BLOCK_BYTES as u64)
                .ok_or("SDHCI: LBA out of range")?;
            u32::try_from(bytes).map_err(|_| "SDHCI: LBA out of range")
        }
    }

    fn prepare_data(&self, count: u32) -> Result<(), &'static str> {
        if count == 0 || count > u32::from(u16::MAX) {
            return Err("SDHCI: invalid block count");
        }
        write16(self.regs, BLOCK_SIZE, BLOCK_BYTES as u16);
        write16(self.regs, BLOCK_COUNT, count as u16);
        Ok(())
    }

    fn wait_buffer(&mut self, read: bool) -> Result<(), &'static str> {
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

    fn finish_transfer(&mut self, multi: bool) -> Result<(), &'static str> {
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

    fn read_transfer(
        &mut self,
        lba: u64,
        count: u32,
        buffer: &mut [u8],
    ) -> Result<(), &'static str> {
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

    fn write_transfer(&mut self, lba: u64, count: u32, buffer: &[u8]) -> Result<(), &'static str> {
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
}

impl BlockDevice for SdhciController {
    fn name(&self) -> &str {
        &self.name
    }

    fn block_size(&self) -> u32 {
        BLOCK_BYTES as u32
    }

    fn total_blocks(&self) -> u64 {
        self.blocks
    }

    fn category(&self) -> StorageCategory {
        if self.sdxc {
            StorageCategory::Sdxc
        } else {
            StorageCategory::Sdhc
        }
    }

    fn read_blocks(&mut self, lba: u64, count: u32, buffer: &mut [u8]) -> i32 {
        let length = match transfer_len(lba, count, self.blocks, BLOCK_BYTES, buffer.len()) {
            Ok(length) => length,
            Err(error) => return error,
        };
        let mut offset = 0;
        let mut current = lba;
        while offset < length {
            let blocks = (((length - offset) / BLOCK_BYTES) as u32).min(MAX_BLOCKS_PER_TRANSFER);
            let end = offset + blocks as usize * BLOCK_BYTES;
            let chunk = match buffer.get_mut(offset..end) {
                Some(chunk) => chunk,
                None => return BLOCK_DEV_ERR_IO,
            };
            if self.read_transfer(current, blocks, chunk).is_err() {
                return BLOCK_DEV_ERR_IO;
            }
            offset = end;
            current += u64::from(blocks);
        }
        BLOCK_DEV_OK
    }

    fn write_blocks(&mut self, lba: u64, count: u32, buffer: &[u8]) -> i32 {
        let length = match transfer_len(lba, count, self.blocks, BLOCK_BYTES, buffer.len()) {
            Ok(length) => length,
            Err(error) => return error,
        };
        let mut offset = 0;
        let mut current = lba;
        while offset < length {
            let blocks = (((length - offset) / BLOCK_BYTES) as u32).min(MAX_BLOCKS_PER_TRANSFER);
            let end = offset + blocks as usize * BLOCK_BYTES;
            let chunk = match buffer.get(offset..end) {
                Some(chunk) => chunk,
                None => return BLOCK_DEV_ERR_IO,
            };
            if self.write_transfer(current, blocks, chunk).is_err() {
                return BLOCK_DEV_ERR_IO;
            }
            offset = end;
            current += u64::from(blocks);
        }
        BLOCK_DEV_OK
    }

    fn flush(&mut self) -> i32 {
        if self.wait_ready().is_ok() {
            BLOCK_DEV_OK
        } else {
            BLOCK_DEV_ERR_IO
        }
    }

    fn flush_is_durable(&self) -> bool {
        // flush() polls CMD13 until the card reports READY_FOR_DATA, which
        // means the last programmed blocks finished writing to the media.
        true
    }
}
