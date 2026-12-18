//! ATAPI CD-ROM driver over the legacy ATA PIO channel.
//!
//! Packet devices are detected with the ATA signature that `IDENTIFY DEVICE`
//! leaves in the Byte Count (LBA Mid/High) registers (`14h`/`EBh`), identified
//! with `IDENTIFY PACKET DEVICE` (`A1h`) and driven with the `PACKET` command
//! (`A0h`) carrying a 12-byte SCSI CDB (ATA/ATAPI-6 sections 8.16, 8.21 and
//! 9.10).  Data phases are polled PIO: the interrupt reason register selects
//! the direction and the Byte Count registers give the exact transfer length
//! of each DRQ block.  Every wait is bounded and every buffer access is
//! length-checked.

use super::ata_pio::{ATA_PRIMARY_CTRL, ATA_PRIMARY_IO, ATA_SECONDARY_CTRL, ATA_SECONDARY_IO};
use crate::arch::x86_64::io::{inb, inw, outb, outw};
use crate::drivers::{
    block_dev::{
        self, BlockDevice, StorageCategory, BLOCK_DEV_ERR_BOUNDS, BLOCK_DEV_ERR_IO, BLOCK_DEV_OK,
    },
    purple_detect::{self, DeviceCategory, DeviceState},
    serial,
};
use crate::sync::Spinlock;
use alloc::boxed::Box;

// ---- ATA/ATAPI register block (offsets from the command block base) ----

const REG_DATA: u16 = 0;
const REG_FEATURES: u16 = 1;
/// "Sector Count" during a packet command: the ATAPI interrupt reason.
const REG_INTERRUPT_REASON: u16 = 2;
/// "LBA Low": unused by PACKET.
const REG_LBA_LOW: u16 = 3;
/// "LBA Mid": ATAPI Byte Count low, also the signature register.
const REG_BYTE_COUNT_LOW: u16 = 4;
/// "LBA High": ATAPI Byte Count high, also the signature register.
const REG_BYTE_COUNT_HIGH: u16 = 5;
const REG_DRIVE: u16 = 6;
const REG_STATUS: u16 = 7;
const REG_COMMAND: u16 = 7;

// Status register bits (ATA-4 9.9).
const ST_ERR: u8 = 0x01;
const ST_DRQ: u8 = 0x08;
const ST_BSY: u8 = 0x80;

// Interrupt reason register bits (ATAPI).
const IR_CD: u8 = 0x01;
const IR_IO: u8 = 0x02;

// ATA commands.
const CMD_IDENTIFY: u8 = 0xEC;
const CMD_IDENTIFY_PACKET: u8 = 0xA1;
const CMD_PACKET: u8 = 0xA0;

// Signature left by a packet device in LBA Mid/High after IDENTIFY DEVICE.
const ATAPI_SIGNATURE_MID: u8 = 0x14;
const ATAPI_SIGNATURE_HIGH: u8 = 0xEB;

// SCSI opcodes used by this driver (SPC/SBC/MMC).
const SCSI_TEST_UNIT_READY: u8 = 0x00;
const SCSI_REQUEST_SENSE: u8 = 0x03;
const SCSI_INQUIRY: u8 = 0x12;
const SCSI_START_STOP_UNIT: u8 = 0x1B;
const SCSI_READ_CAPACITY10: u8 = 0x25;
const SCSI_READ10: u8 = 0x28;

const SENSE_UNIT_ATTENTION: u8 = 0x06;

/// ATAPI device type reported in IDENTIFY PACKET DEVICE word 0 bits 12:8.
const ATAPI_TYPE_CDROM: u8 = 5;

/// CD-ROM logical block size (2048 bytes, MMC-3).
const CD_BLOCK_SIZE: u32 = 2048;
const SECTOR_BYTES: usize = 2048;

// Bounded waits: a short spin followed by a millisecond-granular deadline.
const FAST_POLLS: usize = 100_000;
const SLOW_POLL_MS: u64 = 5_000;
/// Bound on DRQ/completion phases per packet command.
const MAX_PHASES: usize = 2_000;
/// Bound on device response during channel probing.
const PROBE_POLL_MS: u64 = 250;

const CD_NAMES: [&str; 4] = ["cd0", "cd1", "cd2", "cd3"];

#[derive(Copy, Clone)]
struct AtapiChannel {
    io_base: u16,
    ctrl_base: u16,
    is_slave: bool,
}

impl AtapiChannel {
    const fn new(io_base: u16, ctrl_base: u16, is_slave: bool) -> Self {
        Self {
            io_base,
            ctrl_base,
            is_slave,
        }
    }

    fn describe(&self) -> &'static str {
        match (self.io_base == ATA_PRIMARY_IO, self.is_slave) {
            (true, false) => "primary master",
            (true, true) => "primary slave",
            (false, false) => "secondary master",
            (false, true) => "secondary slave",
        }
    }

    fn irq(&self) -> u8 {
        if self.io_base == ATA_PRIMARY_IO {
            14
        } else {
            15
        }
    }
}

#[derive(Copy, Clone)]
struct AtapiCd {
    channel: AtapiChannel,
    model: [u8; 40],
    vendor: [u8; 8],
    product: [u8; 16],
    total_blocks: u64,
    block_size: u32,
    media_ready: bool,
}

struct AtapiState {
    devices: [Option<AtapiCd>; 4],
}

impl AtapiState {
    const fn new() -> Self {
        Self { devices: [None; 4] }
    }
}

static ATAPI: Spinlock<AtapiState> = Spinlock::new(AtapiState::new());

#[derive(Copy, Clone, PartialEq, Eq)]
enum PacketResult {
    Ok,
    /// The device reported CHECK CONDITION; REQUEST SENSE is meaningful.
    CheckCondition,
    /// Timeout or protocol violation.
    Failed,
}

// ---- Low-level channel helpers ----

/// Four reads of the alternate status register satisfy the 400 ns command
/// delay required by ATA-4 without needing a timer.
unsafe fn delay_400ns(channel: &AtapiChannel) {
    for _ in 0..4 {
        let _ = inb(channel.ctrl_base);
    }
}

unsafe fn select_device(channel: &AtapiChannel) {
    let drive = 0xA0 | if channel.is_slave { 0x10 } else { 0 };
    outb(channel.io_base + REG_DRIVE, drive);
    delay_400ns(channel);
}

unsafe fn wait_bsy_clear(channel: &AtapiChannel) -> bool {
    for _ in 0..FAST_POLLS {
        let status = inb(channel.ctrl_base);
        if status == 0xFF {
            return false;
        }
        if status & ST_BSY == 0 {
            return true;
        }
    }
    for _ in 0..SLOW_POLL_MS {
        crate::drivers::pit::delay_ms(1);
        let status = inb(channel.ctrl_base);
        if status == 0xFF {
            return false;
        }
        if status & ST_BSY == 0 {
            return true;
        }
    }
    false
}

/// Wait until BSY is clear and either DRQ or ERR is asserted.  Returns the
/// alternate status snapshot, or `None` on timeout / floating bus.
unsafe fn wait_drq(channel: &AtapiChannel) -> Option<u8> {
    for _ in 0..FAST_POLLS {
        let status = inb(channel.ctrl_base);
        if status == 0xFF {
            return None;
        }
        if status & ST_BSY == 0 && status & (ST_DRQ | ST_ERR) != 0 {
            return Some(status);
        }
    }
    for _ in 0..SLOW_POLL_MS {
        crate::drivers::pit::delay_ms(1);
        let status = inb(channel.ctrl_base);
        if status == 0xFF {
            return None;
        }
        if status & ST_BSY == 0 && status & (ST_DRQ | ST_ERR) != 0 {
            return Some(status);
        }
    }
    None
}

/// Short bounded wait used while probing a channel for a device response.
unsafe fn wait_probe_result(channel: &AtapiChannel) -> Option<u8> {
    for _ in 0..FAST_POLLS {
        let status = inb(channel.ctrl_base);
        if status == 0xFF {
            return None;
        }
        if status & ST_BSY == 0 && status & (ST_DRQ | ST_ERR) != 0 {
            return Some(status);
        }
    }
    for _ in 0..PROBE_POLL_MS {
        crate::drivers::pit::delay_ms(1);
        let status = inb(channel.ctrl_base);
        if status == 0xFF {
            return None;
        }
        if status & ST_BSY == 0 && status & (ST_DRQ | ST_ERR) != 0 {
            return Some(status);
        }
    }
    None
}

// ---- Packet protocol ----

/// Move exactly `byte_count` bytes from the data port to `buf` (or discard
/// them when `buf` is too small / absent).  ATAPI PIO is word oriented, so an
/// odd trailing byte travels in the low half of a final word.
unsafe fn transfer_in(channel: &AtapiChannel, byte_count: usize, mut buf: Option<&mut [u8]>) {
    let words = byte_count / 2;
    let odd = byte_count % 2;
    let mut written = 0usize;
    for _ in 0..words {
        let word = inw(channel.io_base + REG_DATA);
        if let Some(out) = buf.as_deref_mut() {
            if written + 2 <= out.len() {
                out[written] = (word & 0xFF) as u8;
                out[written + 1] = (word >> 8) as u8;
            } else if written < out.len() {
                out[written] = (word & 0xFF) as u8;
            }
        }
        written = written.saturating_add(2);
    }
    if odd != 0 {
        let word = inw(channel.io_base + REG_DATA);
        if let Some(out) = buf.as_deref_mut() {
            if written < out.len() {
                out[written] = (word & 0xFF) as u8;
            }
        }
    }
}

/// Issue one `PACKET` command carrying `cdb` and receive its data-in payload.
unsafe fn packet_in(
    channel: &AtapiChannel,
    cdb: &[u8; 12],
    mut buf: Option<&mut [u8]>,
    byte_limit: u16,
) -> PacketResult {
    if !wait_bsy_clear(channel) {
        return PacketResult::Failed;
    }
    select_device(channel);

    // PIO (DMA bit clear), per-DRQ byte count limit in the Byte Count regs.
    outb(channel.io_base + REG_INTERRUPT_REASON, 0);
    outb(channel.io_base + REG_LBA_LOW, 0);
    outb(channel.io_base + REG_FEATURES, 0);
    outb(
        channel.io_base + REG_BYTE_COUNT_LOW,
        (byte_limit & 0xFF) as u8,
    );
    outb(
        channel.io_base + REG_BYTE_COUNT_HIGH,
        (byte_limit >> 8) as u8,
    );
    outb(channel.io_base + REG_COMMAND, CMD_PACKET);
    delay_400ns(channel);

    // The device asks for the command packet: C/D = 1, I/O = 0, DRQ set.
    let status = match wait_drq(channel) {
        Some(status) => status,
        None => return PacketResult::Failed,
    };
    if status & ST_ERR != 0 {
        return PacketResult::CheckCondition;
    }
    let reason = inb(channel.io_base + REG_INTERRUPT_REASON);
    if reason & IR_CD == 0 || reason & IR_IO != 0 {
        return PacketResult::Failed;
    }
    for index in 0..6 {
        let low = cdb[index * 2] as u16;
        let high = cdb[index * 2 + 1] as u16;
        outw(channel.io_base + REG_DATA, low | (high << 8));
    }
    delay_400ns(channel);

    for _ in 0..MAX_PHASES {
        if !wait_bsy_clear(channel) {
            return PacketResult::Failed;
        }
        let status = inb(channel.io_base + REG_STATUS);
        let reason = inb(channel.io_base + REG_INTERRUPT_REASON);

        if status & ST_DRQ == 0 {
            if status & ST_ERR != 0 {
                return PacketResult::CheckCondition;
            }
            if reason & (IR_CD | IR_IO) == (IR_CD | IR_IO) {
                return PacketResult::Ok;
            }
            // Not a data phase and not completion yet; give the device time.
            crate::drivers::pit::delay_ms(1);
            continue;
        }

        if reason & IR_CD != 0 && reason & IR_IO == 0 {
            // Still the command phase: the CDB has not been consumed yet.
            crate::drivers::pit::delay_ms(1);
            continue;
        }
        if reason & IR_IO == 0 {
            // Data-out phase; this driver only issues data-in commands.
            return PacketResult::Failed;
        }

        let byte_count = inb(channel.io_base + REG_BYTE_COUNT_LOW) as usize
            | ((inb(channel.io_base + REG_BYTE_COUNT_HIGH) as usize) << 8);
        if byte_count == 0 {
            return PacketResult::Failed;
        }
        transfer_in(channel, byte_count, buf.as_deref_mut());

        if status & ST_ERR != 0 {
            return PacketResult::CheckCondition;
        }
    }
    PacketResult::Failed
}

unsafe fn request_sense(channel: &AtapiChannel) -> Option<u8> {
    let mut sense = [0u8; 18];
    let cdb = [SCSI_REQUEST_SENSE, 0, 0, 0, 18, 0, 0, 0, 0, 0, 0, 0];
    if packet_in(channel, &cdb, Some(&mut sense[..]), 18) == PacketResult::Ok {
        Some(sense[2] & 0x0F)
    } else {
        None
    }
}

/// Execute a data-in (or no-data) command, retrying once after UNIT ATTENTION.
unsafe fn exec_in(
    channel: &AtapiChannel,
    cdb: &[u8; 12],
    mut buf: Option<&mut [u8]>,
    byte_limit: u16,
) -> i32 {
    match packet_in(channel, cdb, buf.as_deref_mut(), byte_limit) {
        PacketResult::Ok => BLOCK_DEV_OK,
        PacketResult::CheckCondition => {
            if request_sense(channel) == Some(SENSE_UNIT_ATTENTION)
                && packet_in(channel, cdb, buf.as_deref_mut(), byte_limit) == PacketResult::Ok
            {
                BLOCK_DEV_OK
            } else {
                BLOCK_DEV_ERR_IO
            }
        }
        PacketResult::Failed => BLOCK_DEV_ERR_IO,
    }
}

unsafe fn exec_none(channel: &AtapiChannel, cdb: &[u8; 12]) -> i32 {
    exec_in(channel, cdb, None, 0)
}

// ---- Device discovery and identification ----

/// Probe one channel/drive.  Returns IDENTIFY PACKET DEVICE data when the
/// device is a packet device.
unsafe fn identify_packet(channel: &AtapiChannel) -> Option<[u16; 256]> {
    select_device(channel);
    if !wait_bsy_clear(channel) {
        return None;
    }

    // IDENTIFY DEVICE: packet devices abort it and publish the signature.
    outb(channel.io_base + REG_INTERRUPT_REASON, 0);
    outb(channel.io_base + REG_LBA_LOW, 0);
    outb(channel.io_base + REG_BYTE_COUNT_LOW, 0);
    outb(channel.io_base + REG_BYTE_COUNT_HIGH, 0);
    outb(channel.io_base + REG_COMMAND, CMD_IDENTIFY);
    delay_400ns(channel);

    let result = wait_probe_result(channel);
    let signature_mid = inb(channel.io_base + REG_BYTE_COUNT_LOW);
    let signature_high = inb(channel.io_base + REG_BYTE_COUNT_HIGH);

    // Any data phase from a non-packet IDENTIFY must be drained so the
    // channel is left idle (an ATA disk transfers 256 words here).
    if let Some(status) = result {
        if status & ST_DRQ != 0 {
            for _ in 0..256 {
                let _ = inw(channel.io_base + REG_DATA);
            }
        }
    }

    if signature_mid != ATAPI_SIGNATURE_MID || signature_high != ATAPI_SIGNATURE_HIGH {
        return None;
    }

    select_device(channel);
    if !wait_bsy_clear(channel) {
        return None;
    }
    outb(channel.io_base + REG_INTERRUPT_REASON, 0);
    outb(channel.io_base + REG_LBA_LOW, 0);
    outb(channel.io_base + REG_BYTE_COUNT_LOW, 0);
    outb(channel.io_base + REG_BYTE_COUNT_HIGH, 0);
    outb(channel.io_base + REG_COMMAND, CMD_IDENTIFY_PACKET);
    delay_400ns(channel);

    let status = wait_drq(channel)?;
    if status & ST_ERR != 0 {
        return None;
    }

    let mut data = [0u16; 256];
    for word in data.iter_mut() {
        *word = inw(channel.io_base + REG_DATA);
    }
    Some(data)
}

unsafe fn inquiry(channel: &AtapiChannel) -> Option<([u8; 8], [u8; 16])> {
    let mut data = [0u8; 36];
    let cdb = [SCSI_INQUIRY, 0, 0, 0, 36, 0, 0, 0, 0, 0, 0, 0];
    if exec_in(channel, &cdb, Some(&mut data[..]), 36) != BLOCK_DEV_OK {
        return None;
    }
    let mut vendor = [0u8; 8];
    let mut product = [0u8; 16];
    if let Some(bytes) = data.get(8..16) {
        vendor.copy_from_slice(bytes);
    }
    if let Some(bytes) = data.get(16..32) {
        product.copy_from_slice(bytes);
    }
    Some((vendor, product))
}

/// READ CAPACITY(10): last LBA and block length.  Returns (blocks, block size).
unsafe fn read_capacity(channel: &AtapiChannel) -> Option<(u64, u32)> {
    let mut data = [0u8; 8];
    let cdb = [SCSI_READ_CAPACITY10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    if exec_in(channel, &cdb, Some(&mut data[..]), 8) != BLOCK_DEV_OK {
        return None;
    }
    let last_lba = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
    let block_size = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    Some((last_lba as u64 + 1, block_size))
}

unsafe fn test_unit_ready(channel: &AtapiChannel) -> i32 {
    let cdb = [SCSI_TEST_UNIT_READY, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    exec_none(channel, &cdb)
}

unsafe fn start_stop(channel: &AtapiChannel, loej: bool, start: bool) -> i32 {
    let mut flags = 0u8;
    if loej {
        flags |= 0x02;
    }
    if start {
        flags |= 0x01;
    }
    let cdb = [SCSI_START_STOP_UNIT, 0, 0, 0, flags, 0, 0, 0, 0, 0, 0, 0];
    exec_none(channel, &cdb)
}

unsafe fn read_one_block(channel: &AtapiChannel, lba: u32, out: &mut [u8; SECTOR_BYTES]) -> i32 {
    let cdb = [
        SCSI_READ10,
        0,
        (lba >> 24) as u8,
        (lba >> 16) as u8,
        (lba >> 8) as u8,
        lba as u8,
        0,
        0,
        1,
        0,
        0,
        0,
    ];
    exec_in(channel, &cdb, Some(&mut out[..]), SECTOR_BYTES as u16)
}

fn trim_ascii(bytes: &[u8]) -> &str {
    core::str::from_utf8(bytes)
        .unwrap_or("")
        .trim_matches(|c| c == ' ' || c == '\0')
}

fn probe(channel: AtapiChannel) -> Option<AtapiCd> {
    // SAFETY: the channel was probed for a device first and all register
    // accesses are fixed offsets in the legacy ATA command block.
    unsafe {
        let identify = identify_packet(&channel)?;
        let device_type = ((identify.first().copied().unwrap_or(0) >> 8) & 0x1F) as u8;
        if device_type != ATAPI_TYPE_CDROM {
            return None;
        }

        let mut cd = AtapiCd {
            channel,
            model: [0u8; 40],
            vendor: [0u8; 8],
            product: [0u8; 16],
            total_blocks: 0,
            block_size: CD_BLOCK_SIZE,
            media_ready: false,
        };

        for (index, pair) in cd.model.chunks_exact_mut(2).enumerate() {
            let word = identify.get(27 + index).copied().unwrap_or(0);
            pair[0] = (word >> 8) as u8;
            pair[1] = (word & 0xFF) as u8;
        }

        if let Some((vendor, product)) = inquiry(&channel) {
            cd.vendor = vendor;
            cd.product = product;
        }

        cd.media_ready = test_unit_ready(&channel) == BLOCK_DEV_OK;
        if let Some((blocks, block_size)) = read_capacity(&channel) {
            cd.total_blocks = blocks;
            cd.block_size = block_size;
            cd.media_ready = true;
        }

        Some(cd)
    }
}

fn register_cd(slot: usize, cd: &AtapiCd) {
    let name = CD_NAMES.get(slot).copied().unwrap_or("cd");
    let _ = purple_detect::register(
        DeviceCategory::Storage,
        name,
        trim_ascii(&cd.vendor),
        trim_ascii(&cd.product),
        "ATA",
        cd.channel.io_base as u64,
        cd.channel.irq(),
        DeviceState::Active,
    );

    serial::print("ATAPI: ");
    serial::print(name);
    serial::print(" on ");
    serial::print(cd.channel.describe());
    serial::print(": ");
    serial::print(trim_ascii(&cd.model));
    serial::println("");

    if cd.total_blocks == 0 {
        serial::print("ATAPI: ");
        if cd.media_ready {
            serial::print("media present but capacity unavailable on ");
        } else {
            serial::print("no media ready on ");
        }
        serial::print(cd.channel.describe());
        serial::println(", block device not registered");
        return;
    }
    if cd.block_size != CD_BLOCK_SIZE {
        serial::print("ATAPI: unsupported block size ");
        serial::print_u64(cd.block_size as u64);
        serial::println(", block device not registered");
        return;
    }
    if block_dev::has_capacity() {
        // The CD is exposed read-only: AtapiBlock rejects every write.
        block_dev::register(Box::leak(Box::new(AtapiBlock::new(slot))));
    } else {
        serial::println("ATAPI: block device registry full");
    }
}

/// Probe both legacy ATA channels (master and slave) for ATAPI devices and
/// register each CD-ROM with PurpleDetect and (when media is present) as a
/// read-only block device.
pub fn init() {
    if ATAPI.lock().devices.iter().any(|device| device.is_some()) {
        return;
    }

    let channels = [
        AtapiChannel::new(ATA_PRIMARY_IO, ATA_PRIMARY_CTRL, false),
        AtapiChannel::new(ATA_PRIMARY_IO, ATA_PRIMARY_CTRL, true),
        AtapiChannel::new(ATA_SECONDARY_IO, ATA_SECONDARY_CTRL, false),
        AtapiChannel::new(ATA_SECONDARY_IO, ATA_SECONDARY_CTRL, true),
    ];

    let mut discovered: [Option<AtapiCd>; 4] = [None; 4];
    {
        // The lock also masks interrupts while the channels are polled.
        let mut state = ATAPI.lock();
        for (slot, channel) in channels.iter().enumerate() {
            let found = probe(*channel);
            if let Some(device) = found {
                if let Some(entry) = state.devices.get_mut(slot) {
                    *entry = Some(device);
                }
                discovered[slot] = Some(device);
            }
        }
    }

    for (slot, device) in discovered.iter().enumerate() {
        if let Some(cd) = device {
            register_cd(slot, cd);
        }
    }
}

fn with_first<R>(f: impl FnOnce(&mut AtapiCd) -> R) -> Option<R> {
    let mut state = ATAPI.lock();
    for device in state.devices.iter_mut() {
        if let Some(cd) = device.as_mut() {
            return Some(f(cd));
        }
    }
    None
}

/// Read one 2048-byte CD sector at `lba` into `buf`.
pub fn read_sector(lba: u32, buf: &mut [u8; SECTOR_BYTES]) -> i32 {
    with_first(|cd| {
        if cd.total_blocks == 0 {
            return BLOCK_DEV_ERR_IO;
        }
        if lba as u64 >= cd.total_blocks {
            return BLOCK_DEV_ERR_BOUNDS;
        }
        // SAFETY: the channel was identified during init and the ATAPI lock
        // serializes all register access for the duration of this call.
        unsafe { read_one_block(&cd.channel, lba, buf) }
    })
    .unwrap_or(BLOCK_DEV_ERR_IO)
}

/// Open the tray of the first CD-ROM.
pub fn eject() -> i32 {
    with_first(|cd| {
        let rc = unsafe { start_stop(&cd.channel, true, false) };
        if rc == BLOCK_DEV_OK {
            cd.total_blocks = 0;
            cd.media_ready = false;
        }
        rc
    })
    .unwrap_or(BLOCK_DEV_ERR_IO)
}

/// Close the tray of the first CD-ROM and refresh its capacity.
pub fn load_tray() -> i32 {
    with_first(|cd| {
        let rc = unsafe { start_stop(&cd.channel, true, true) };
        if rc == BLOCK_DEV_OK {
            if let Some((blocks, block_size)) = unsafe { read_capacity(&cd.channel) } {
                cd.total_blocks = blocks;
                cd.block_size = block_size;
                cd.media_ready = true;
            }
        }
        rc
    })
    .unwrap_or(BLOCK_DEV_ERR_IO)
}

// ---- Block device view ----

struct AtapiBlock {
    slot: usize,
}

impl AtapiBlock {
    fn new(slot: usize) -> Self {
        Self { slot }
    }
}

impl BlockDevice for AtapiBlock {
    fn name(&self) -> &str {
        CD_NAMES.get(self.slot).copied().unwrap_or("cd")
    }

    fn block_size(&self) -> u32 {
        CD_BLOCK_SIZE
    }

    fn total_blocks(&self) -> u64 {
        let state = ATAPI.lock();
        state
            .devices
            .get(self.slot)
            .copied()
            .flatten()
            .map(|cd| cd.total_blocks)
            .unwrap_or(0)
    }

    fn category(&self) -> StorageCategory {
        StorageCategory::Hdd
    }

    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        let blocks = self.total_blocks();
        let length =
            match super::transfer_len(lba, count, blocks, CD_BLOCK_SIZE as usize, buf.len()) {
                Ok(length) => length,
                Err(code) => return code,
            };
        if length == 0 {
            return BLOCK_DEV_OK;
        }

        let state = ATAPI.lock();
        let cd = match state.devices.get(self.slot).copied().flatten() {
            Some(cd) => cd,
            None => return BLOCK_DEV_ERR_IO,
        };

        let mut sector = [0u8; SECTOR_BYTES];
        for index in 0..count as usize {
            let current = lba + index as u64;
            if current >= cd.total_blocks || current > u32::MAX as u64 {
                return BLOCK_DEV_ERR_BOUNDS;
            }
            // SAFETY: the ATAPI lock is held and the block address was
            // validated against the device capacity above.
            let rc = unsafe { read_one_block(&cd.channel, current as u32, &mut sector) };
            if rc != BLOCK_DEV_OK {
                return rc;
            }
            let offset = index * SECTOR_BYTES;
            match buf.get_mut(offset..offset + SECTOR_BYTES) {
                Some(dst) => dst.copy_from_slice(&sector),
                None => return BLOCK_DEV_ERR_BOUNDS,
            }
        }
        BLOCK_DEV_OK
    }

    fn write_blocks(&mut self, _lba: u64, _count: u32, _buf: &[u8]) -> i32 {
        // CD-ROM media is read-only.
        BLOCK_DEV_ERR_IO
    }

    fn flush(&mut self) -> i32 {
        BLOCK_DEV_OK
    }

    fn flush_is_durable(&self) -> bool {
        false
    }
}
