//! Intel PIIX4 / ICH SMBus host controller driver for Aegis64.
//!
//! The SMBus host block is the same on the PIIX4 ACPI function (PCI
//! 8086:7113) and on ICH9 (PCI 8086:2930). Register offsets follow the
//! Intel 82371AB PIIX4 datasheet (section 7.3) and Linux `i2c-i801.c`:
//!
//! | Offset | Register      | Purpose                             |
//! |--------|---------------|-------------------------------------|
//! | 0x00   | HST_STS       | Host status (completion/error bits)  |
//! | 0x02   | HST_CNT       | Protocol select, START and KILL     |
//! | 0x03   | HST_CMD       | SMBus command byte                  |
//! | 0x04   | XMIT_SLVA     | Target address + read/write bit      |
//! | 0x05   | HST_D0        | Data 0                              |
//! | 0x06   | HST_D1        | Data 1                              |
//! | 0x07   | HST_BLOCK_DAT | 32-byte block data window           |
//! | 0x08   | HST_PEC       | Packet error checking byte          |
//!
//! The host configuration register (HOSTC with the HST_EN/I2C_EN bits) is
//! not in that I/O window: it lives in PCI configuration space at 0x40 on
//! ICH9 and at 0xD2 on the PIIX4. ICH9 exposes the I/O window through BAR4,
//! while the PIIX4 reports its base address in PCI config 0x90.
//!
//! Transactions are polled (interrupts stay disabled in HST_CNT) and every
//! wait is bounded. A failed or timed-out transfer is stopped with KILL and
//! its status bits are cleared before returning, so the controller is never
//! left busy.

use crate::arch::x86_64::io::{inb, outb};
use crate::drivers::pci::{self, PciDevice};
use crate::drivers::purple_detect::{self, DeviceCategory, DeviceState};
use crate::drivers::serial;
use crate::sync::Spinlock;

// Host controller I/O register offsets from the I/O base.
const HST_STS: u16 = 0x00;
const HST_CNT: u16 = 0x02;
const HST_CMD: u16 = 0x03;
const XMIT_SLVA: u16 = 0x04;
const HST_D0: u16 = 0x05;
const HST_D1: u16 = 0x06;

// HST_STS bits. Bits 7:1 are write-one-to-clear.
const STS_HOST_BUSY: u8 = 1 << 0;
const STS_INTR: u8 = 1 << 1;
const STS_DEV_ERR: u8 = 1 << 2;
const STS_BUS_ERR: u8 = 1 << 3;
const STS_FAILED: u8 = 1 << 4;
const STS_SMB_ALERT: u8 = 1 << 5;
const STS_INUSE: u8 = 1 << 6;
const STS_BYTE_DONE: u8 = 1 << 7;
const STS_ERROR: u8 = STS_DEV_ERR | STS_BUS_ERR | STS_FAILED;
const STS_CLEARABLE: u8 =
    STS_INTR | STS_DEV_ERR | STS_BUS_ERR | STS_FAILED | STS_SMB_ALERT | STS_INUSE | STS_BYTE_DONE;

// HST_CNT bits. Interrupts stay disabled: completion is polled in HST_STS.
const CNT_KILL: u8 = 1 << 1;
const CNT_START: u8 = 1 << 6;

// Protocol field (HST_CNT bits 4:2). Direction is XMIT_SLVA bit 0.
const PROTO_QUICK: u8 = 0x00;
const PROTO_BYTE_DATA: u8 = 0x08;
const PROTO_WORD_DATA: u8 = 0x0C;

// PCI configuration registers and bits.
const PCI_COMMAND: u8 = 0x04;
const PCI_COMMAND_IO: u32 = 0x0001;
const HOSTC_HST_EN: u8 = 1 << 0;
const HOSTC_I2C_EN: u8 = 1 << 2;
const ICH9_HOSTC: u8 = 0x40;
const PIIX4_SMBUS_BASE: u8 = 0x90;
const PIIX4_HOSTC: u8 = 0xD2;

const INTEL_VENDOR: u16 = 0x8086;
const PIIX4_DEVICE: u16 = 0x7113;
const ICH9_DEVICE: u16 = 0x2930;

/// Poll iterations for one transaction. Each iteration performs one port
/// read, so this is a few hundred milliseconds at ISA port speed and well
/// beyond any 100 kHz SMBus word transfer.
const TRANSACTION_TIMEOUT: u32 = 200_000;
/// Poll iterations allowed while stopping a stuck transaction.
const RECOVERY_TIMEOUT: u32 = 20_000;

struct SmBusState {
    base: u16,
    present: bool,
}

static SMBUS: Spinlock<SmBusState> = Spinlock::new(SmBusState {
    base: 0,
    present: false,
});

struct Controller {
    base: u16,
    hostc: u8,
    /// ICH9 has an I2C_EN bit in HOSTC; on the PIIX4 that bit is part of
    /// the interrupt select field and must be preserved.
    clear_i2c_en: bool,
    name: &'static str,
}

fn reg_read(base: u16, reg: u16) -> u8 {
    unsafe { inb(base.wrapping_add(reg)) }
}

fn reg_write(base: u16, reg: u16, value: u8) {
    unsafe { outb(base.wrapping_add(reg), value) }
}

fn valid_io_base(base: u32) -> Option<u16> {
    // The host-controller window is 64 bytes; keep all of it inside the
    // 16-bit x86 I/O space.
    if base == 0 || base > u32::from(u16::MAX) - 0x3F {
        return None;
    }
    Some(base as u16)
}

fn ich9_controller(dev: &PciDevice) -> Option<Controller> {
    if dev.bar4 & 0x1 == 0 {
        return None; // BAR4 is not an I/O window.
    }
    let base = valid_io_base(dev.bar4 & !0x3)?;
    Some(Controller {
        base,
        hostc: ICH9_HOSTC,
        clear_i2c_en: true,
        name: "ICH9 SMBus Controller",
    })
}

fn piix4_controller(dev: &PciDevice) -> Option<Controller> {
    // The PIIX4 has no SMBus BAR: the base address is SMBBA in config space.
    let smbba = pci::read_config_u32(dev.bus, dev.slot, dev.func, PIIX4_SMBUS_BASE);
    if smbba & 0x1 == 0 {
        return None;
    }
    let base = valid_io_base(smbba & !0x0F)?;
    Some(Controller {
        base,
        hostc: PIIX4_HOSTC,
        clear_i2c_en: false,
        name: "PIIX4 SMBus Controller",
    })
}

fn locate() -> Option<(PciDevice, Controller)> {
    if let Some(dev) = pci::find_device(INTEL_VENDOR, ICH9_DEVICE) {
        if let Some(controller) = ich9_controller(&dev) {
            return Some((dev, controller));
        }
    }
    let dev = pci::find_device(INTEL_VENDOR, PIIX4_DEVICE)?;
    let controller = piix4_controller(&dev)?;
    Some((dev, controller))
}

fn enable_host(dev: &PciDevice, hostc_offset: u8, clear_i2c_en: bool) -> bool {
    let command = pci::read_config_u32(dev.bus, dev.slot, dev.func, PCI_COMMAND);
    if command & 0xFFFF == 0xFFFF {
        return false; // Device vanished from the bus.
    }
    // Preserve the status half: writing ones there would acknowledge flags.
    pci::write_config_u32(
        dev.bus,
        dev.slot,
        dev.func,
        PCI_COMMAND,
        (command & 0xFFFF) | PCI_COMMAND_IO,
    );

    // HOSTC is a byte inside a 32-bit config dword. The PCI layer only
    // exposes dword access, so do a read-modify-write of the whole dword.
    let shift = u32::from(hostc_offset & 0x03) * 8;
    let mut reg = pci::read_config_u32(dev.bus, dev.slot, dev.func, hostc_offset);
    let mut hostc = ((reg >> shift) & 0xFF) as u8;
    hostc |= HOSTC_HST_EN;
    if clear_i2c_en {
        hostc &= !HOSTC_I2C_EN; // SMBus timing, not I2C timing.
    }
    reg = (reg & !(0xFF << shift)) | (u32::from(hostc) << shift);
    pci::write_config_u32(dev.bus, dev.slot, dev.func, hostc_offset, reg);

    let readback =
        ((pci::read_config_u32(dev.bus, dev.slot, dev.func, hostc_offset) >> shift) & 0xFF) as u8;
    readback & HOSTC_HST_EN != 0
}

/// Stops a running transaction (KILL), waits for HOST_BUSY to drop and
/// clears every latched status bit.
fn abort_transaction(base: u16) {
    reg_write(base, HST_CNT, CNT_KILL);
    let mut spins = 0;
    while spins < RECOVERY_TIMEOUT {
        if reg_read(base, HST_STS) & STS_HOST_BUSY == 0 {
            break;
        }
        spins += 1;
        core::hint::spin_loop();
    }
    reg_write(base, HST_CNT, 0);
    reg_write(base, HST_STS, STS_CLEARABLE);
}

fn probe_port(base: u16) -> bool {
    if reg_read(base, HST_STS) == 0xFF {
        return false; // Floating I/O bus: no controller behind the base.
    }
    if reg_read(base, HST_STS) & STS_HOST_BUSY != 0 {
        abort_transaction(base);
    } else {
        reg_write(base, HST_STS, STS_CLEARABLE);
    }
    reg_read(base, HST_STS) & STS_HOST_BUSY == 0
}

/// Makes sure the controller is idle and has no stale completion bits.
/// The PIIX4 refuses to start a command while any status bit is latched.
fn prepare(base: u16) -> bool {
    if reg_read(base, HST_STS) & STS_HOST_BUSY != 0 {
        abort_transaction(base);
        if reg_read(base, HST_STS) & STS_HOST_BUSY != 0 {
            return false;
        }
    }
    reg_write(base, HST_STS, STS_CLEARABLE);
    true
}

/// Runs one SMBus host command to completion. Returns true only when the
/// controller signalled success (INTR without an error bit).
fn execute(
    base: u16,
    slave: u8,
    protocol: u8,
    read: bool,
    cmd: Option<u8>,
    data0: Option<u8>,
) -> bool {
    if slave > 0x7F || !prepare(base) {
        return false;
    }

    reg_write(base, XMIT_SLVA, (slave << 1) | u8::from(read));
    if let Some(cmd) = cmd {
        reg_write(base, HST_CMD, cmd);
    }
    if let Some(value) = data0 {
        reg_write(base, HST_D0, value);
    }
    reg_write(base, HST_CNT, protocol | CNT_START);

    let mut spins = 0;
    loop {
        let status = reg_read(base, HST_STS);
        if status & STS_ERROR != 0 {
            // Write-one-to-clear the error bits, then retire the command.
            reg_write(base, HST_STS, status & STS_CLEARABLE);
            reg_write(base, HST_CNT, 0);
            if reg_read(base, HST_STS) & STS_HOST_BUSY != 0 {
                abort_transaction(base);
            }
            return false;
        }
        if status & STS_INTR != 0 {
            reg_write(base, HST_STS, STS_INTR);
            reg_write(base, HST_CNT, 0);
            return true;
        }
        if spins >= TRANSACTION_TIMEOUT {
            abort_transaction(base);
            return false;
        }
        spins += 1;
        core::hint::spin_loop();
    }
}

fn ready_base(state: &SmBusState) -> Option<u16> {
    if state.present {
        Some(state.base)
    } else {
        None
    }
}

/// Probes the SMBus host controller, enables it and registers it with
/// PurpleDetect. Returns false when no supported controller is present.
pub fn init() -> bool {
    let already_ready = SMBUS.lock().present;
    if already_ready {
        return true;
    }

    let Some((dev, controller)) = locate() else {
        serial::println("SMBus: no usable Intel PIIX4/ICH host controller found");
        return false;
    };
    if !enable_host(&dev, controller.hostc, controller.clear_i2c_en) {
        serial::println("SMBus: failed to enable the host controller");
        return false;
    }
    if !probe_port(controller.base) {
        serial::println("SMBus: host controller not responding");
        return false;
    }

    {
        let mut state = SMBUS.lock();
        state.base = controller.base;
        state.present = true;
    }

    let _ = purple_detect::register(
        DeviceCategory::Bus,
        "SMBUS",
        "Intel",
        controller.name,
        "PCI",
        u64::from(controller.base),
        dev.irq_line,
        DeviceState::Active,
    );
    serial::print("SMBus: ");
    serial::print(controller.name);
    serial::print(" at I/O 0x");
    serial::print_hex(u64::from(controller.base));
    serial::println(" ready");
    true
}

/// SMBus quick command: address-only transaction.
pub fn quick(slave: u8) -> bool {
    let state = SMBUS.lock();
    let Some(base) = ready_base(&state) else {
        return false;
    };
    execute(base, slave, PROTO_QUICK, false, None, None)
}

/// SMBus read byte: reads one data byte from `cmd` of `slave`.
pub fn read_byte(slave: u8, cmd: u8) -> Option<u8> {
    let state = SMBUS.lock();
    let base = ready_base(&state)?;
    if !execute(base, slave, PROTO_BYTE_DATA, true, Some(cmd), None) {
        return None;
    }
    Some(reg_read(base, HST_D0))
}

/// SMBus write byte: writes one data byte to `cmd` of `slave`.
pub fn write_byte(slave: u8, cmd: u8, val: u8) -> bool {
    let state = SMBUS.lock();
    let Some(base) = ready_base(&state) else {
        return false;
    };
    execute(base, slave, PROTO_BYTE_DATA, false, Some(cmd), Some(val))
}

/// SMBus read word: reads a little-endian 16-bit value from `cmd`.
pub fn read_word(slave: u8, cmd: u8) -> Option<u16> {
    let state = SMBUS.lock();
    let base = ready_base(&state)?;
    if !execute(base, slave, PROTO_WORD_DATA, true, Some(cmd), None) {
        return None;
    }
    let low = u16::from(reg_read(base, HST_D0));
    let high = u16::from(reg_read(base, HST_D1));
    Some(low | (high << 8))
}
