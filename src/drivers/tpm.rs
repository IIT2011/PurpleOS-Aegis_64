//! Native TPM 1.2/2.0 driver for the TIS (FIFO) and CRB interfaces.
//!
//! A TPM on the PC platform is an ACPI-described device, not a PCI one. The
//! firmware publishes a `TPM2` (or `TCPA`) ACPI table whose control-area
//! address points at either a TPM Interface Specification (TIS/FIFO) register
//! block or a Command/Response Buffer (CRB) register block. This driver
//! locates that table through the RSDP/RSDT/XSDT, maps the register window as
//! cache-disabled MMIO, brings up locality 0 and issues
//! `TPM2_Startup(SU_CLEAR)` (falling back to the TPM 1.2 `TPM_Startup`).
//!
//! QEMU exposes the TPM through `-tpmdev emulator -device tpm-tis|tpm-crb`
//! backed by swtpm; without a backend the register window reads back as all
//! ones and bring-up fails cleanly.
//!
//! Every hardware wait is bounded by the TSC, every firmware-provided address
//! is range checked before it is dereferenced or mapped, and no path can
//! panic: absent hardware only makes [`init`] return `false`.
//!
//! References: TCG PC Client Platform TPM Profile (PTP) Specification, TCG
//! ACPI Specification, TPM 2.0 Library Specification, and the Linux
//! `tpm_tis_core` / `tpm_crb` register maps.

use crate::drivers::{purple_detect, serial};
use crate::mm::vmm;
use crate::sync::Spinlock;
use core::sync::atomic::{fence, Ordering};

// ---------------------------------------------------------------------------
// Limits and timeouts
// ---------------------------------------------------------------------------

/// Any TPM response/command has a 10-byte header (tag, size, code/handle).
const TPM_HEADER_SIZE: usize = 10;
/// Largest command this driver accepts (TPM2 allows up to 1024 in practice,
/// but a FIFO/buffer window is at most a few KiB).
const MAX_COMMAND: usize = 4096;
/// Register window mapped for a TPM: the TIS block reserves five localities.
const TPM_MMIO_SIZE: usize = 0x5000;
/// Standard x86 LPC TIS window used when ACPI gives no usable address.
const TPM_STANDARD_BASE: u64 = 0xFED4_0000;
/// Never touch the first MiB: that is low RAM and legacy firmware space.
const LOWEST_TPM_BASE: u64 = 0x10_0000;
/// The kernel identity map covers the low 4 GiB.
const MMIO_LIMIT: u64 = 0x1_0000_0000;
/// CRB registers live in the first 4 KiB page of the block.
const CRB_BLOCK_SIZE: u64 = 0x1000;
/// CRB command/response data buffer offset inside the register block.
const CRB_DATA_BUFFER: u64 = 0x80;

// The waits below are expressed in TSC cycles, the only monotonic clock that
// runs while interrupts are disabled during driver bring-up. The TSC runs at
// the core clock, so these are generous lower bounds of real time on every
// x86_64 machine this kernel targets, and still strictly bounded on a slow
// one.
const POLL_TIMEOUT_CYCLES: u64 = 1_000_000_000;
const COMMAND_TIMEOUT_CYCLES: u64 = 10_000_000_000;

// ---------------------------------------------------------------------------
// ACPI discovery
// ---------------------------------------------------------------------------

const ACPI_SCAN_START: u64 = 0x400;
const ACPI_SCAN_END: u64 = 0x100000;
const ACPI_TABLE_MIN: u64 = 0x1000;
const ACPI_TABLE_MAX: u64 = 0xFE00_0000;
const ACPI_HEADER_SIZE: usize = 36;
const ACPI_TABLE_SIZE_LIMIT: usize = 0x10000;

/// ACPI start methods that need an AML method call before a command starts.
const ACPI_TPM2_START_METHOD: u32 = 2;
const ACPI_TPM2_COMMAND_BUFFER_WITH_START_METHOD: u32 = 8;

struct AcpiTpm {
    /// TPM control-area address from the TPM2 table (0 when unavailable).
    control_address: u64,
    start_method: u32,
}

fn table_read8(address: u64) -> u8 {
    // SAFETY: callers stay inside the validated ACPI table range.
    unsafe { core::ptr::read_unaligned(address as *const u8) }
}

fn table_read16(address: u64) -> u16 {
    // SAFETY: callers stay inside the validated ACPI table range.
    let value = unsafe { core::ptr::read_unaligned(address as *const u16) };
    u16::from_le(value)
}

fn table_read32(address: u64) -> u32 {
    // SAFETY: callers stay inside the validated ACPI table range.
    let value = unsafe { core::ptr::read_unaligned(address as *const u32) };
    u32::from_le(value)
}

fn table_read64(address: u64) -> u64 {
    // SAFETY: callers stay inside the validated ACPI table range.
    let value = unsafe { core::ptr::read_unaligned(address as *const u64) };
    u64::from_le(value)
}

fn read_signature(address: u64) -> Option<[u8; 4]> {
    if !(ACPI_TABLE_MIN..ACPI_TABLE_MAX).contains(&address) {
        return None;
    }
    // SAFETY: the address is inside the range validated above; ACPI tables
    // live in the identity-mapped low physical address space.
    Some(unsafe { core::ptr::read_unaligned(address as *const [u8; 4]) })
}

fn checksum_ok(address: u64, length: usize) -> bool {
    let mut sum = 0u8;
    for offset in 0..length {
        sum = sum.wrapping_add(table_read8(address + offset as u64));
    }
    sum == 0
}

/// Validate an ACPI table header at `address` and return its total length.
fn validated_table_length(address: u64) -> Option<usize> {
    if address < ACPI_TABLE_MIN || address >= ACPI_TABLE_MAX {
        return None;
    }
    if address.checked_add(ACPI_HEADER_SIZE as u64)? > ACPI_TABLE_MAX {
        return None;
    }
    let length = table_read32(address + 4) as usize;
    if !(ACPI_HEADER_SIZE..=ACPI_TABLE_SIZE_LIMIT).contains(&length) {
        return None;
    }
    if address.checked_add(length as u64)? > ACPI_TABLE_MAX {
        return None;
    }
    if !checksum_ok(address, length) {
        return None;
    }
    Some(length)
}

/// Locate the Root System Description Pointer in the EBDA/BIOS area.
fn find_rsdp() -> Option<u64> {
    let mut address = ACPI_SCAN_START;
    while address + 8 <= ACPI_SCAN_END {
        // SAFETY: address+8 is inside the identity-mapped low memory scan
        // range; the signature is checked before any further dereference.
        let signature = unsafe { core::ptr::read_unaligned(address as *const [u8; 8]) };
        if &signature == b"RSD PTR " && checksum_ok(address, 20) {
            let revision = table_read8(address + 15);
            if revision < 2
                || (address + ACPI_HEADER_SIZE as u64 <= ACPI_SCAN_END
                    && checksum_ok(address, ACPI_HEADER_SIZE))
            {
                return Some(address);
            }
        }
        address += 16;
    }
    None
}

fn scan_acpi_root(root: u64, tpm2: &mut Option<u64>, tcpa: &mut Option<u64>) {
    let Some(length) = validated_table_length(root) else {
        return;
    };
    let Some(signature) = read_signature(root) else {
        return;
    };
    let entry_size = if &signature == b"XSDT" {
        8usize
    } else if &signature == b"RSDT" {
        4usize
    } else {
        return;
    };
    let mut offset = ACPI_HEADER_SIZE;
    while offset + entry_size <= length {
        let entry = root + offset as u64;
        let address = if entry_size == 8 {
            table_read64(entry)
        } else {
            u64::from(table_read32(entry))
        };
        if address != 0 {
            if let Some(candidate) = read_signature(address) {
                if &candidate == b"TPM2"
                    && tpm2.is_none()
                    && validated_table_length(address).is_some()
                {
                    *tpm2 = Some(address);
                } else if &candidate == b"TCPA"
                    && tcpa.is_none()
                    && validated_table_length(address).is_some()
                {
                    *tcpa = Some(address);
                }
            }
        }
        offset += entry_size;
    }
}

/// Find the TPM2 (preferred) or TCPA ACPI table.
fn find_tpm_table() -> Option<u64> {
    let rsdp = find_rsdp()?;
    let revision = table_read8(rsdp + 15);
    let rsdt = u64::from(table_read32(rsdp + 16));
    let xsdt = if revision >= 2 {
        table_read64(rsdp + 24)
    } else {
        0
    };
    let mut tpm2 = None;
    let mut tcpa = None;
    if xsdt != 0 {
        scan_acpi_root(xsdt, &mut tpm2, &mut tcpa);
    }
    if rsdt != 0 && tpm2.is_none() && tcpa.is_none() {
        scan_acpi_root(rsdt, &mut tpm2, &mut tcpa);
    }
    tpm2.or(tcpa)
}

fn acpi_tpm_info() -> Option<AcpiTpm> {
    let table = find_tpm_table()?;
    let signature = read_signature(table)?;
    let length = validated_table_length(table)?;
    if &signature == b"TPM2" {
        // header(36) + platform_class(2) + reserved(2) + control_area(8) +
        // start_method(4)
        if length < 52 {
            return None;
        }
        return Some(AcpiTpm {
            control_address: table_read64(table + 40),
            start_method: table_read32(table + 48),
        });
    }
    if &signature == b"TCPA" {
        // TPM 1.2 client tables carry no MMIO address; the server variant
        // embeds a generic address structure with the TPM register block.
        let platform_class = table_read16(table + 36);
        if platform_class == 1 && length >= 80 {
            let device_flags = table_read8(table + 58);
            let address_space = table_read8(table + 68);
            let address = table_read64(table + 72);
            if device_flags & 0x04 != 0 && address_space == 0 {
                return Some(AcpiTpm {
                    control_address: address,
                    start_method: 0,
                });
            }
        }
        return Some(AcpiTpm {
            control_address: 0,
            start_method: 0,
        });
    }
    None
}

// ---------------------------------------------------------------------------
// MMIO access
// ---------------------------------------------------------------------------

fn mmio_read8(address: u64) -> u8 {
    // SAFETY: callers only pass addresses inside a mapped TPM register window.
    unsafe { core::ptr::read_volatile(address as *const u8) }
}

fn mmio_read32(address: u64) -> u32 {
    // SAFETY: see mmio_read8; register offsets are 4-byte aligned.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn mmio_write8(address: u64, value: u8) {
    // SAFETY: callers only pass addresses inside a mapped TPM register window.
    unsafe { core::ptr::write_volatile(address as *mut u8, value) }
}

fn mmio_write32(address: u64, value: u32) {
    // SAFETY: see mmio_write8; register offsets are 4-byte aligned.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

// ---------------------------------------------------------------------------
// Bounded polling
// ---------------------------------------------------------------------------

fn timestamp() -> u64 {
    // SAFETY: RDTSC is available on every x86_64 CPU this kernel targets.
    unsafe { core::arch::x86_64::_rdtsc() }
}

fn poll<F: FnMut() -> bool>(mut condition: F, budget: u64) -> bool {
    let start = timestamp();
    loop {
        if condition() {
            return true;
        }
        if timestamp().wrapping_sub(start) > budget {
            return false;
        }
        core::hint::spin_loop();
    }
}

// ---------------------------------------------------------------------------
// TIS (FIFO) interface
// ---------------------------------------------------------------------------

const TIS_ACCESS: u64 = 0x0000;
const TIS_INT_ENABLE: u64 = 0x0008;
const TIS_INT_STATUS: u64 = 0x0010;
const TIS_STS: u64 = 0x0018;
const TIS_DATA_FIFO: u64 = 0x0024;
const TIS_DID_VID: u64 = 0x0F00;

const TIS_ACCESS_VALID: u8 = 0x80;
const TIS_ACCESS_ACTIVE_LOCALITY: u8 = 0x20;
const TIS_ACCESS_REQUEST_USE: u8 = 0x02;

const TIS_STS_VALID: u32 = 0x80;
const TIS_STS_COMMAND_READY: u32 = 0x40;
const TIS_STS_GO: u32 = 0x20;
const TIS_STS_DATA_AVAIL: u32 = 0x10;
const TIS_STS_DATA_EXPECT: u32 = 0x08;
const TIS_STS_RESPONSE_RETRY: u32 = 0x02;
/// Bits that must read as zero; all ones (no device) fails this check.
const TIS_STS_READ_ZERO: u32 = 0x23;
const TIS_STS_BURST_SHIFT: u32 = 8;
const TIS_STS_BURST_MASK: u32 = 0xFFFF;

// ---------------------------------------------------------------------------
// CRB interface (register offsets relative to the CRB head area)
// ---------------------------------------------------------------------------

const CRB_LOC_STATE: u64 = 0x00;
const CRB_LOC_CTRL: u64 = 0x08;
const CRB_INTF_ID: u64 = 0x30;
const CRB_CTRL_REQ: u64 = 0x40;
const CRB_CTRL_STS: u64 = 0x44;
const CRB_CTRL_CANCEL: u64 = 0x48;
const CRB_CTRL_START: u64 = 0x4C;
const CRB_CTRL_CMD_SIZE: u64 = 0x58;
const CRB_CTRL_CMD_LADDR: u64 = 0x5C;
const CRB_CTRL_CMD_HADDR: u64 = 0x60;
const CRB_CTRL_RSP_SIZE: u64 = 0x64;
const CRB_CTRL_RSP_ADDR: u64 = 0x68;

const CRB_LOC_STATE_ASSIGNED: u32 = 1 << 1;
const CRB_LOC_STATE_VALID: u32 = 1 << 7;
const CRB_LOC_CTRL_REQUEST: u32 = 1 << 0;
const CRB_CTRL_REQ_CMD_READY: u32 = 1 << 0;
const CRB_CTRL_STS_ERROR: u32 = 1 << 0;
const CRB_CTRL_START_INVOKE: u32 = 1 << 0;
const CRB_CTRL_CANCEL_INVOKE: u32 = 1 << 0;
const CRB_INTF_TYPE_MASK: u32 = 0xF;
const CRB_INTF_TYPE_CRB: u32 = 1;

// ---------------------------------------------------------------------------
// TPM commands
// ---------------------------------------------------------------------------

const TPM2_ST_NO_SESSIONS: u16 = 0x8001;
const TPM2_ST_SESSIONS: u16 = 0x8002;
const TPM2_CC_STARTUP: u32 = 0x0000_0144;
const TPM2_CC_GET_RANDOM: u32 = 0x0000_017B;
const TPM2_CC_PCR_EXTEND: u32 = 0x0000_0182;
const TPM2_SU_CLEAR: u16 = 0x0001;
/// Startup on an already-initialized TPM is a successful no-op for us.
const TPM2_RC_INITIALIZE: u32 = 0x0000_0100;
const TPM2_ALG_SHA256: u16 = 0x000B;
const SHA256_DIGEST_SIZE: usize = 32;
const GET_RANDOM_CHUNK: usize = 64;

const TPM12_TAG_RQU_COMMAND: u16 = 0x00C1;
const TPM12_TAG_RSP_COMMAND: u16 = 0x00C4;
const TPM12_ORD_STARTUP: u32 = 0x0000_0099;
const TPM12_SU_CLEAR: u16 = 0x0001;
/// TPM_Startup on an already-started TPM 1.2 device.
const TPM12_RC_INVALID_POSTINIT: u32 = 0x26;

fn write_command_header(buffer: &mut [u8], tag: u16, code: u32) {
    if buffer.len() < TPM_HEADER_SIZE {
        return;
    }
    let length = buffer.len() as u32;
    buffer[0..2].copy_from_slice(&tag.to_be_bytes());
    buffer[2..6].copy_from_slice(&length.to_be_bytes());
    buffer[6..10].copy_from_slice(&code.to_be_bytes());
}

fn response_tag(response: &[u8]) -> u16 {
    u16::from_be_bytes([response[0], response[1]])
}

fn response_code(response: &[u8]) -> u32 {
    u32::from_be_bytes([response[6], response[7], response[8], response[9]])
}

#[allow(dead_code)]
fn response_length(response: &[u8]) -> Option<usize> {
    if response.len() < TPM_HEADER_SIZE {
        return None;
    }
    let length = u32::from_be_bytes([response[2], response[3], response[4], response[5]]) as usize;
    if !(TPM_HEADER_SIZE..=response.len()).contains(&length) {
        return None;
    }
    Some(length)
}

// ---------------------------------------------------------------------------
// Driver state
// ---------------------------------------------------------------------------

#[derive(Copy, Clone, PartialEq, Eq)]
enum Interface {
    Tis,
    Crb,
}

impl Interface {
    fn name(self) -> &'static str {
        match self {
            Interface::Tis => "TIS",
            Interface::Crb => "CRB",
        }
    }
}

struct Tpm {
    /// Base of the register window (TIS block or CRB head area).
    base: u64,
    interface: Interface,
    /// True once a TPM 2.0 startup handshake succeeded.
    tpm2: bool,
    command_buffer: u64,
    command_size: usize,
    response_buffer: u64,
    response_size: usize,
}

impl Tpm {
    fn bring_up(base: u64) -> Option<Self> {
        if !valid_tpm_base(base) {
            return None;
        }
        vmm::map_mmio_range(base, TPM_MMIO_SIZE).ok()?;
        let interface = detect_interface(base)?;
        let mut tpm = Self {
            base,
            interface,
            tpm2: false,
            command_buffer: 0,
            command_size: 0,
            response_buffer: 0,
            response_size: 0,
        };
        if !tpm.request_locality() {
            return None;
        }
        tpm.prepare()?;
        Some(tpm)
    }

    fn request_locality(&self) -> bool {
        match self.interface {
            Interface::Tis => self.tis_request_locality(),
            Interface::Crb => self.crb_request_locality(),
        }
    }

    fn prepare(&mut self) -> Option<()> {
        match self.interface {
            Interface::Tis => {
                self.tis_quiet();
                if !self.tis_wait_ready() {
                    return None;
                }
                Some(())
            }
            Interface::Crb => {
                if !self.crb_cmd_ready() {
                    return None;
                }
                self.crb_map_buffers()?;
                Some(())
            }
        }
    }

    /// Send one complete TPM command and return the response length.
    fn submit(&mut self, command: &[u8], response: &mut [u8]) -> Option<usize> {
        match self.interface {
            Interface::Tis => self.tis_submit(command, response),
            Interface::Crb => self.crb_submit(command, response),
        }
    }

    /// Issue Startup(SU_CLEAR) and detect whether this is a TPM 2.0.
    fn startup(&mut self) -> bool {
        let mut command = [0u8; 12];
        write_command_header(&mut command, TPM2_ST_NO_SESSIONS, TPM2_CC_STARTUP);
        command[10..12].copy_from_slice(&TPM2_SU_CLEAR.to_be_bytes());
        let mut response = [0u8; 32];
        if let Some(length) = self.submit(&command, &mut response) {
            if length >= TPM_HEADER_SIZE {
                let tag = response_tag(&response);
                let code = response_code(&response);
                if (tag == TPM2_ST_NO_SESSIONS || tag == TPM2_ST_SESSIONS)
                    && (code == 0 || code == TPM2_RC_INITIALIZE)
                {
                    self.tpm2 = true;
                    return true;
                }
            }
        }

        let mut command = [0u8; 12];
        write_command_header(&mut command, TPM12_TAG_RQU_COMMAND, TPM12_ORD_STARTUP);
        command[10..12].copy_from_slice(&TPM12_SU_CLEAR.to_be_bytes());
        let mut response = [0u8; 32];
        if let Some(length) = self.submit(&command, &mut response) {
            if length >= TPM_HEADER_SIZE
                && response_tag(&response) == TPM12_TAG_RSP_COMMAND
                && (response_code(&response) == 0
                    || response_code(&response) == TPM12_RC_INVALID_POSTINIT)
            {
                self.tpm2 = false;
                return true;
            }
        }
        false
    }

    // -- TIS ---------------------------------------------------------------

    fn tis_quiet(&self) {
        mmio_write32(self.base + TIS_INT_ENABLE, 0);
        let status = mmio_read32(self.base + TIS_INT_STATUS);
        if status != 0 && status != u32::MAX {
            mmio_write32(self.base + TIS_INT_STATUS, status);
        }
    }

    fn tis_request_locality(&self) -> bool {
        let acquired = poll(
            || {
                let access = mmio_read8(self.base + TIS_ACCESS);
                access != 0xFF && access & TIS_ACCESS_VALID != 0
            },
            POLL_TIMEOUT_CYCLES,
        );
        if !acquired {
            return false;
        }
        if mmio_read8(self.base + TIS_ACCESS) & TIS_ACCESS_ACTIVE_LOCALITY != 0 {
            return true;
        }
        mmio_write8(self.base + TIS_ACCESS, TIS_ACCESS_REQUEST_USE);
        poll(
            || {
                let access = mmio_read8(self.base + TIS_ACCESS);
                access & (TIS_ACCESS_VALID | TIS_ACCESS_ACTIVE_LOCALITY)
                    == (TIS_ACCESS_VALID | TIS_ACCESS_ACTIVE_LOCALITY)
            },
            POLL_TIMEOUT_CYCLES,
        )
    }

    fn tis_status(&self) -> Option<u32> {
        let status = mmio_read32(self.base + TIS_STS);
        if status & TIS_STS_READ_ZERO != 0 {
            None
        } else {
            Some(status)
        }
    }

    fn tis_wait_status(&self, mask: u32, budget: u64) -> bool {
        poll(
            || {
                self.tis_status()
                    .is_some_and(|status| status & mask == mask)
            },
            budget,
        )
    }

    fn tis_ready(&self) {
        mmio_write8(self.base + TIS_STS, TIS_STS_COMMAND_READY as u8);
    }

    fn tis_wait_ready(&self) -> bool {
        match self.tis_status() {
            Some(status) if status & TIS_STS_COMMAND_READY != 0 => true,
            Some(_) => {
                self.tis_ready();
                self.tis_wait_status(TIS_STS_COMMAND_READY, POLL_TIMEOUT_CYCLES)
            }
            None => false,
        }
    }

    /// How many bytes the FIFO accepts right now; 1 when the device does not
    /// publish a burst count (writing fewer bytes than the burst is legal).
    fn tis_burst_count(&self) -> usize {
        let mut count = 0usize;
        let found = poll(
            || match self.tis_status() {
                Some(status) => {
                    count = ((status >> TIS_STS_BURST_SHIFT) & TIS_STS_BURST_MASK) as usize;
                    count != 0
                }
                None => false,
            },
            POLL_TIMEOUT_CYCLES,
        );
        if found {
            count
        } else {
            1
        }
    }

    fn tis_send(&self, command: &[u8]) -> bool {
        if !self.tis_wait_ready() {
            return false;
        }
        let mut count = 0usize;
        while count + 1 < command.len() {
            let burst = self.tis_burst_count().min(command.len() - 1 - count);
            for &byte in &command[count..count + burst] {
                mmio_write8(self.base + TIS_DATA_FIFO, byte);
            }
            count += burst;
            if !self.tis_wait_status(TIS_STS_VALID, COMMAND_TIMEOUT_CYCLES) {
                return false;
            }
            match self.tis_status() {
                Some(status) if status & TIS_STS_DATA_EXPECT != 0 => {}
                _ => return false,
            }
        }
        mmio_write8(self.base + TIS_DATA_FIFO, command[count]);
        if !self.tis_wait_status(TIS_STS_VALID, COMMAND_TIMEOUT_CYCLES) {
            return false;
        }
        match self.tis_status() {
            Some(status) if status & TIS_STS_DATA_EXPECT == 0 => {}
            _ => return false,
        }
        mmio_write8(self.base + TIS_STS, TIS_STS_GO as u8);
        true
    }

    fn tis_read_into(&self, out: &mut [u8]) -> bool {
        let mut count = 0usize;
        while count < out.len() {
            if !self.tis_wait_status(TIS_STS_DATA_AVAIL | TIS_STS_VALID, COMMAND_TIMEOUT_CYCLES) {
                return false;
            }
            let burst = self.tis_burst_count().min(out.len() - count);
            for byte in &mut out[count..count + burst] {
                *byte = mmio_read8(self.base + TIS_DATA_FIFO);
            }
            count += burst;
        }
        true
    }

    fn tis_recv(&self, response: &mut [u8]) -> Option<usize> {
        if response.len() < TPM_HEADER_SIZE {
            return None;
        }
        let mut header = [0u8; TPM_HEADER_SIZE];
        if !self.tis_read_into(&mut header) {
            return None;
        }
        let length = u32::from_be_bytes([header[2], header[3], header[4], header[5]]) as usize;
        if length < TPM_HEADER_SIZE || length > response.len() {
            return None;
        }
        response[..TPM_HEADER_SIZE].copy_from_slice(&header);
        if length > TPM_HEADER_SIZE && !self.tis_read_into(&mut response[TPM_HEADER_SIZE..length]) {
            return None;
        }
        if !self.tis_wait_status(TIS_STS_VALID, COMMAND_TIMEOUT_CYCLES) {
            return None;
        }
        match self.tis_status() {
            Some(status) if status & TIS_STS_DATA_AVAIL == 0 => Some(length),
            _ => None,
        }
    }

    fn tis_submit(&self, command: &[u8], response: &mut [u8]) -> Option<usize> {
        if !self.tis_send(command) {
            self.tis_ready();
            return None;
        }
        for attempt in 0..2 {
            if let Some(length) = self.tis_recv(response) {
                self.tis_ready();
                return Some(length);
            }
            if attempt == 0 {
                mmio_write8(self.base + TIS_STS, TIS_STS_RESPONSE_RETRY as u8);
            }
        }
        self.tis_ready();
        None
    }

    // -- CRB ---------------------------------------------------------------

    fn crb_request_locality(&self) -> bool {
        if mmio_read32(self.base + CRB_LOC_STATE) == u32::MAX {
            return false;
        }
        mmio_write32(self.base + CRB_LOC_CTRL, CRB_LOC_CTRL_REQUEST);
        poll(
            || {
                let state = mmio_read32(self.base + CRB_LOC_STATE);
                state & (CRB_LOC_STATE_ASSIGNED | CRB_LOC_STATE_VALID)
                    == (CRB_LOC_STATE_ASSIGNED | CRB_LOC_STATE_VALID)
            },
            POLL_TIMEOUT_CYCLES,
        )
    }

    fn crb_cmd_ready(&self) -> bool {
        mmio_write32(self.base + CRB_CTRL_REQ, CRB_CTRL_REQ_CMD_READY);
        poll(
            || mmio_read32(self.base + CRB_CTRL_REQ) & CRB_CTRL_REQ_CMD_READY == 0,
            POLL_TIMEOUT_CYCLES,
        )
    }

    fn validated_region(&self, address: u64, size: usize) -> Option<(u64, usize)> {
        if address == 0 || size < TPM_HEADER_SIZE || address % 4 != 0 {
            return None;
        }
        let end = address.checked_add(size as u64)?;
        let window_end = self.base.checked_add(TPM_MMIO_SIZE as u64)?;
        if address < self.base || end > window_end {
            return None;
        }
        Some((address, size))
    }

    fn crb_map_buffers(&mut self) -> Option<()> {
        let command_size = mmio_read32(self.base + CRB_CTRL_CMD_SIZE) as usize;
        let command_low = u64::from(mmio_read32(self.base + CRB_CTRL_CMD_LADDR));
        let command_high = u64::from(mmio_read32(self.base + CRB_CTRL_CMD_HADDR));
        let command_address = (command_high << 32) | command_low;
        let response_size = mmio_read32(self.base + CRB_CTRL_RSP_SIZE) as usize;
        let response_low = u64::from(mmio_read32(self.base + CRB_CTRL_RSP_ADDR));
        let response_high = u64::from(mmio_read32(self.base + CRB_CTRL_RSP_ADDR + 4));
        let response_address = (response_high << 32) | response_low;

        let default_size = (CRB_BLOCK_SIZE - CRB_DATA_BUFFER) as usize;
        let (command_buffer, command_size) = self
            .validated_region(command_address, command_size)
            .unwrap_or((self.base + CRB_DATA_BUFFER, default_size));
        let (response_buffer, response_size) =
            match self.validated_region(response_address, response_size) {
                // Overlapping buffers must share one size (PTP requirement).
                Some((address, _)) if address == command_buffer => (address, command_size),
                Some(region) => region,
                None => (command_buffer, command_size),
            };
        self.command_buffer = command_buffer;
        self.command_size = command_size;
        self.response_buffer = response_buffer;
        self.response_size = response_size;
        Some(())
    }

    fn crb_submit(&mut self, command: &[u8], response: &mut [u8]) -> Option<usize> {
        if command.len() > self.command_size || response.len() < TPM_HEADER_SIZE {
            return None;
        }
        if !self.crb_cmd_ready() {
            return None;
        }
        mmio_write32(self.base + CRB_CTRL_CANCEL, 0);
        for (index, &byte) in command.iter().enumerate() {
            mmio_write8(self.command_buffer + index as u64, byte);
        }
        fence(Ordering::SeqCst);
        mmio_write32(self.base + CRB_CTRL_START, CRB_CTRL_START_INVOKE);
        let completed = poll(
            || mmio_read32(self.base + CRB_CTRL_START) & CRB_CTRL_START_INVOKE == 0,
            COMMAND_TIMEOUT_CYCLES,
        );
        if !completed {
            mmio_write32(self.base + CRB_CTRL_CANCEL, CRB_CTRL_CANCEL_INVOKE);
            return None;
        }
        if mmio_read32(self.base + CRB_CTRL_STS) & CRB_CTRL_STS_ERROR != 0 {
            return None;
        }
        let mut header = [0u8; TPM_HEADER_SIZE];
        for (index, byte) in header.iter_mut().enumerate() {
            *byte = mmio_read8(self.response_buffer + index as u64);
        }
        let length = u32::from_be_bytes([header[2], header[3], header[4], header[5]]) as usize;
        if length < TPM_HEADER_SIZE || length > response.len() || length > self.response_size {
            return None;
        }
        response[..TPM_HEADER_SIZE].copy_from_slice(&header);
        for index in TPM_HEADER_SIZE..length {
            response[index] = mmio_read8(self.response_buffer + index as u64);
        }
        Some(length)
    }
}

struct TpmState {
    device: Option<Tpm>,
    started: bool,
}

impl TpmState {
    const fn empty() -> Self {
        Self {
            device: None,
            started: false,
        }
    }
}

static TPM: Spinlock<TpmState> = Spinlock::new(TpmState::empty());

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

fn valid_tpm_base(base: u64) -> bool {
    base >= LOWEST_TPM_BASE
        && base % 4 == 0
        && base
            .checked_add(TPM_MMIO_SIZE as u64)
            .is_some_and(|end| end <= MMIO_LIMIT)
}

/// Identify the interface implemented at `base` without writing anything.
fn detect_interface(base: u64) -> Option<Interface> {
    let interface_id = mmio_read32(base + CRB_INTF_ID);
    if interface_id & CRB_INTF_TYPE_MASK == CRB_INTF_TYPE_CRB {
        if mmio_read32(base + CRB_LOC_STATE) != u32::MAX {
            return Some(Interface::Crb);
        }
    }

    let access = mmio_read8(base + TIS_ACCESS);
    let status = mmio_read32(base + TIS_STS);
    let did_vid = mmio_read32(base + TIS_DID_VID);
    if access != 0xFF
        && access & TIS_ACCESS_VALID != 0
        && status != u32::MAX
        && status & TIS_STS_READ_ZERO == 0
        && did_vid != u32::MAX
    {
        return Some(Interface::Tis);
    }
    None
}

fn add_candidate(bases: &mut [u64; 4], count: &mut usize, base: u64) {
    if base == 0 || *count >= bases.len() || bases[..*count].contains(&base) {
        return;
    }
    bases[*count] = base;
    *count += 1;
}

/// Candidate register-window bases plus the firmware start method.
///
/// The TPM2 table control area points at the CRB tail registers (base+0x40)
/// on some firmware and at the head/TIS base on others, so both are tried.
fn tpm_candidates() -> ([u64; 4], u32) {
    let mut bases = [0u64; 4];
    let mut count = 0usize;
    let mut start_method = 0u32;
    if let Some(info) = acpi_tpm_info() {
        start_method = info.start_method;
        add_candidate(&mut bases, &mut count, info.control_address);
        if info.control_address >= 0x40 {
            add_candidate(&mut bases, &mut count, info.control_address - 0x40);
        }
    }
    add_candidate(&mut bases, &mut count, TPM_STANDARD_BASE);
    (bases, start_method)
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Probe and initialize the TPM. Idempotent; returns whether a TPM is ready.
pub fn init() -> bool {
    let mut state = TPM.lock();
    if state.started {
        return true;
    }

    let (candidates, start_method) = tpm_candidates();
    if start_method == ACPI_TPM2_START_METHOD
        || start_method == ACPI_TPM2_COMMAND_BUFFER_WITH_START_METHOD
    {
        serial::println("TPM: firmware requests an ACPI start; trying direct MMIO");
    }

    let mut device = None;
    for &base in candidates.iter() {
        if base == 0 {
            continue;
        }
        if let Some(mut tpm) = Tpm::bring_up(base) {
            if tpm.startup() {
                device = Some(tpm);
                break;
            }
        }
    }

    let Some(tpm) = device else {
        serial::println("TPM: no usable TPM found (TPM device/swtpm not attached)");
        return false;
    };

    let base = tpm.base;
    let interface = tpm.interface;
    let is_tpm2 = tpm.tpm2;
    let _ = purple_detect::register(
        purple_detect::DeviceCategory::Unknown,
        "TPM",
        "TCG",
        if is_tpm2 { "TPM 2.0" } else { "TPM 1.2" },
        "ACPI",
        base,
        0,
        purple_detect::DeviceState::Active,
    );
    state.device = Some(tpm);
    state.started = true;

    serial::print("TPM: ");
    serial::print(if is_tpm2 { "TPM 2.0 " } else { "TPM 1.2 " });
    serial::print(interface.name());
    serial::print(" interface online at 0x");
    serial::print_hex(base);
    serial::println("");
    true
}

/// Whether a TPM has been initialized and can accept commands.
pub fn is_available() -> bool {
    TPM.lock().started
}

/// Send a raw TPM command and return the response length written to
/// `response`, or `None` on a malformed command or a failed transfer.
pub fn submit(command: &[u8], response: &mut [u8]) -> Option<usize> {
    if command.len() < TPM_HEADER_SIZE
        || command.len() > MAX_COMMAND
        || response.len() < TPM_HEADER_SIZE
    {
        return None;
    }
    let declared = u32::from_be_bytes([command[2], command[3], command[4], command[5]]) as usize;
    if declared != command.len() {
        return None;
    }
    let mut state = TPM.lock();
    if !state.started {
        return None;
    }
    state.device.as_mut()?.submit(command, response)
}

/// Extend a PCR with a 32-byte SHA-256 digest (TPM2_PCR_Extend).
pub fn pcr_extend(pcr: u8, digest: &[u8]) -> bool {
    if digest.len() != SHA256_DIGEST_SIZE {
        return false;
    }
    let mut command = [0u8; 56];
    write_command_header(&mut command, TPM2_ST_NO_SESSIONS, TPM2_CC_PCR_EXTEND);
    command[10..14].copy_from_slice(&u32::from(pcr).to_be_bytes());
    // authorizationSize = 0 (offset 14..18) for a PCR with no auth value.
    command[18..22].copy_from_slice(&1u32.to_be_bytes());
    command[22..24].copy_from_slice(&TPM2_ALG_SHA256.to_be_bytes());
    command[24..56].copy_from_slice(digest);

    let mut response = [0u8; TPM_HEADER_SIZE];
    match submit(&command, &mut response) {
        Some(length) => {
            length >= TPM_HEADER_SIZE
                && response_tag(&response) == TPM2_ST_NO_SESSIONS
                && response_code(&response) == 0
        }
        None => false,
    }
}

/// Fill the first `len` bytes of `out` from TPM2_GetRandom.
pub fn get_random(len: usize, out: &mut [u8]) -> bool {
    if len == 0 {
        return true;
    }
    if out.len() < len {
        return false;
    }
    let mut filled = 0usize;
    while filled < len {
        let wanted = (len - filled).min(GET_RANDOM_CHUNK);
        let mut command = [0u8; 12];
        write_command_header(&mut command, TPM2_ST_NO_SESSIONS, TPM2_CC_GET_RANDOM);
        command[10..12].copy_from_slice(&(wanted as u16).to_be_bytes());

        let mut response = [0u8; TPM_HEADER_SIZE + 2 + GET_RANDOM_CHUNK];
        let Some(length) = submit(&command, &mut response) else {
            return false;
        };
        if length < TPM_HEADER_SIZE + 2
            || response_tag(&response) != TPM2_ST_NO_SESSIONS
            || response_code(&response) != 0
        {
            return false;
        }
        let returned = u16::from_be_bytes([response[10], response[11]]) as usize;
        if returned == 0 || returned > wanted || returned > length - (TPM_HEADER_SIZE + 2) {
            return false;
        }
        out[filled..filled + returned]
            .copy_from_slice(&response[TPM_HEADER_SIZE + 2..TPM_HEADER_SIZE + 2 + returned]);
        filled += returned;
    }
    true
}
