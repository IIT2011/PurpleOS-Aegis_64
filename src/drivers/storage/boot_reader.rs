//! Boot-core read path: the bounded, polled, read-only I/O the kernel keeps
//! after the full storage drivers move to APDRV modules.
//!
//! This is not a driver. It issues exactly one block request at a time
//! through an already-registered [`BlockDevice`], enforces byte and sector
//! ceilings, never writes, never registers an interrupt and never
//! re-enumerates hardware. When the signed driver module takes the
//! controller over, the boot path is retired and every later read fails
//! closed.
//!
//! The underlying controller code is used as-is: every wait it performs is
//! already bounded and polled (AHCI `wait_for` on the port registers, NVMe
//! completion-phase polling, ATA PIO status polling, SDHCI present-state
//! polling). This module only adds the boot-phase policy on top:
//!
//! - one logical request per [`BootReader::read`] call, no queue;
//! - a hard ceiling on the request size and on the total bytes read;
//! - a fixed device slot, snapshotted once, with no hotplug or rescan;
//! - no write, flush, erase or trim entry point;
//! - no interrupt registration and no DMA allocation of its own.
//!
//! See `docs/BOOT_CORE_DESIGN.md` for the per-controller split and the
//! handoff contract.

use crate::drivers::block_dev;

/// Largest logical sector accepted from a boot device.
pub const MAX_BOOT_SECTOR_BYTES: u32 = 4096;
/// Largest single boot request: one 4 KiB page.
pub const MAX_BOOT_REQUEST_BYTES: usize = 4096;
/// Largest total amount the boot path may read from one volume before
/// handoff: mount metadata plus the signed module bundles.
pub const MAX_BOOT_TOTAL_BYTES: u64 = 16 * 1024 * 1024;

/// Why a boot read did not happen or did not complete.
///
/// All variants except [`BootReadError::Inert`] and
/// [`BootReadError::Poisoned`] are returned once: a failed reader is
/// poisoned and refuses every later request.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BootReadError {
    /// The registry slot does not exist or holds no device.
    NoDevice,
    /// Sector size or capacity is unusable for the boot path.
    UnsupportedGeometry,
    /// The requested caps exceed the hard boot ceilings.
    InvalidCaps,
    /// The buffer length is not a whole number of blocks.
    UnalignedRequest,
    /// The request exceeds `max_request_bytes` or the device block count.
    RequestTooLarge,
    /// The request lies outside the device.
    OutOfRange,
    /// The request would exceed the total boot read budget.
    BudgetExhausted,
    /// The controller reported an I/O error.
    Io,
    /// An earlier request failed; the reader is fail-closed.
    Poisoned,
    /// The boot path was retired after handoff.
    Inert,
}

/// Read-only view of a block device: geometry plus one bounded read call.
///
/// Implemented for any [`block_dev::BlockDevice`] so the boot mount path can
/// hand a device reference to a [`BootReader`] without re-entering the block
/// registry lock (see [`BootReader::open`]).
pub trait BootRead {
    fn block_size(&self) -> u32;
    fn total_blocks(&self) -> u64;
    /// Read `count` blocks at `lba` into `buf`. The caller guarantees
    /// `buf.len() == count * block_size()`.
    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32;
}

impl BootRead for &mut dyn block_dev::BlockDevice {
    fn block_size(&self) -> u32 {
        (**self).block_size()
    }

    fn total_blocks(&self) -> u64 {
        (**self).total_blocks()
    }

    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        (**self).read_blocks(lba, count, buf)
    }
}

/// Boot-phase limits. A caller may lower them but never raise them above
/// the hard ceilings in this module.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BootCaps {
    pub max_request_bytes: usize,
    pub max_total_bytes: u64,
}

impl BootCaps {
    pub const DEFAULT: Self = Self {
        max_request_bytes: MAX_BOOT_REQUEST_BYTES,
        max_total_bytes: MAX_BOOT_TOTAL_BYTES,
    };

    pub const fn new(max_request_bytes: usize, max_total_bytes: u64) -> Self {
        Self {
            max_request_bytes,
            max_total_bytes,
        }
    }

    fn validate(&self) -> Result<(), BootReadError> {
        if self.max_request_bytes == 0
            || self.max_request_bytes > MAX_BOOT_REQUEST_BYTES
            || self.max_total_bytes == 0
            || self.max_total_bytes > MAX_BOOT_TOTAL_BYTES
        {
            return Err(BootReadError::InvalidCaps);
        }
        Ok(())
    }
}

/// A bounded, fail-closed, read-only cursor over one boot device.
///
/// `read` performs exactly one `read_blocks` call. There is no queue, no
/// retry and no recovery: the first error poisons the reader, and
/// [`BootReader::retire`] makes it inert after handoff.
pub struct BootReader<S: BootRead> {
    source: S,
    caps: BootCaps,
    consumed: u64,
    failed: bool,
    inert: bool,
}

impl<S: BootRead> BootReader<S> {
    /// Validate geometry and caps once. The device is not re-probed later.
    pub fn open(source: S, caps: BootCaps) -> Result<Self, BootReadError> {
        caps.validate()?;
        let sector = source.block_size();
        if sector == 0 || !sector.is_power_of_two() || sector > MAX_BOOT_SECTOR_BYTES {
            return Err(BootReadError::UnsupportedGeometry);
        }
        if source.total_blocks() == 0 || (caps.max_request_bytes as u64) < u64::from(sector) {
            return Err(BootReadError::UnsupportedGeometry);
        }
        Ok(Self {
            source,
            caps,
            consumed: 0,
            failed: false,
            inert: false,
        })
    }

    pub fn block_size(&self) -> u32 {
        self.source.block_size()
    }

    pub fn total_blocks(&self) -> u64 {
        self.source.total_blocks()
    }

    pub fn caps(&self) -> BootCaps {
        self.caps
    }

    pub fn consumed_bytes(&self) -> u64 {
        self.consumed
    }

    pub fn remaining_bytes(&self) -> u64 {
        self.caps.max_total_bytes.saturating_sub(self.consumed)
    }

    /// How many bytes can still be read: device capacity clamped by the
    /// remaining boot budget. Zero once failed or retired.
    pub fn readable_bytes(&self) -> u64 {
        if self.failed || self.inert {
            return 0;
        }
        let device_bytes = self
            .source
            .total_blocks()
            .saturating_mul(u64::from(self.source.block_size()));
        device_bytes.min(self.remaining_bytes())
    }

    /// Whole blocks still readable (always rounded down).
    pub fn readable_blocks(&self) -> u64 {
        self.readable_bytes() / u64::from(self.source.block_size())
    }

    pub fn is_failed(&self) -> bool {
        self.failed
    }

    pub fn is_inert(&self) -> bool {
        self.inert
    }

    /// Permanently stop serving reads. Called by the boot path once the
    /// full module owns the controller (handoff complete).
    pub fn retire(&mut self) {
        self.inert = true;
    }

    /// Issue one bounded read. Returns the number of bytes read (equal to
    /// `buf.len()` on success) or an error, after which the reader is
    /// poisoned.
    pub fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<usize, BootReadError> {
        if self.inert {
            return Err(BootReadError::Inert);
        }
        if self.failed {
            return Err(BootReadError::Poisoned);
        }
        match self.read_once(lba, buf) {
            Ok(len) => Ok(len),
            Err(err) => {
                self.failed = true;
                Err(err)
            }
        }
    }

    fn read_once(&mut self, lba: u64, buf: &mut [u8]) -> Result<usize, BootReadError> {
        if buf.is_empty() {
            return Ok(0);
        }
        let sector = u64::from(self.source.block_size());
        let len = buf.len() as u64;
        if len % sector != 0 {
            return Err(BootReadError::UnalignedRequest);
        }
        if buf.len() > self.caps.max_request_bytes {
            return Err(BootReadError::RequestTooLarge);
        }
        let blocks = len / sector;
        if blocks > u64::from(u32::MAX) {
            return Err(BootReadError::RequestTooLarge);
        }
        let end = lba.checked_add(blocks).ok_or(BootReadError::OutOfRange)?;
        if end > self.source.total_blocks() {
            return Err(BootReadError::OutOfRange);
        }
        if len > self.remaining_bytes() {
            return Err(BootReadError::BudgetExhausted);
        }
        // Exactly one polled controller request; the controller owns the
        // completion wait and its timeout.
        let status = self.source.read_blocks(lba, blocks as u32, buf);
        if status != block_dev::BLOCK_DEV_OK {
            return Err(BootReadError::Io);
        }
        self.consumed += len;
        Ok(buf.len())
    }
}

/// A fixed block-registry slot, snapshotted at open and never rescanned.
#[derive(Copy, Clone)]
pub struct RegistrySource {
    slot: usize,
    block_size: u32,
    total_blocks: u64,
}

impl RegistrySource {
    pub fn slot(&self) -> usize {
        self.slot
    }
}

impl BootRead for RegistrySource {
    fn block_size(&self) -> u32 {
        self.block_size
    }

    fn total_blocks(&self) -> u64 {
        self.total_blocks
    }

    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        // One registry lookup per request; the lock is released when the
        // controller call returns.
        block_dev::with_dev(self.slot, |dev| dev.read_blocks(lba, count, buf))
            .unwrap_or(block_dev::BLOCK_DEV_ERR_IO)
    }
}

/// Number of block devices currently registered (boot candidate scan).
pub fn registered_devices() -> usize {
    block_dev::count()
}

/// Open a boot reader over a block-registry slot.
///
/// The geometry is snapshotted here; a device that disappears later makes the
/// next read fail and poison the reader. Do not call this while already
/// holding the block registry lock (`block_dev::with_dev`): use
/// [`BootReader::open`] with the `&mut dyn BlockDevice` reference instead.
pub fn open_registry(
    slot: usize,
    caps: BootCaps,
) -> Result<BootReader<RegistrySource>, BootReadError> {
    let geometry = block_dev::with_dev(slot, |dev| (dev.block_size(), dev.total_blocks()))
        .ok_or(BootReadError::NoDevice)?;
    BootReader::open(
        RegistrySource {
            slot,
            block_size: geometry.0,
            total_blocks: geometry.1,
        },
        caps,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockDevice {
        block_size: u32,
        blocks: u64,
        calls: u32,
        fail: bool,
    }

    impl MockDevice {
        const fn new() -> Self {
            Self {
                block_size: 512,
                blocks: 64,
                calls: 0,
                fail: false,
            }
        }
    }

    impl BootRead for MockDevice {
        fn block_size(&self) -> u32 {
            self.block_size
        }

        fn total_blocks(&self) -> u64 {
            self.blocks
        }

        fn read_blocks(&mut self, _lba: u64, _count: u32, buf: &mut [u8]) -> i32 {
            self.calls += 1;
            if self.fail {
                return block_dev::BLOCK_DEV_ERR_IO;
            }
            buf.fill(0xA5);
            block_dev::BLOCK_DEV_OK
        }
    }

    #[test]
    fn open_rejects_unusable_geometry() {
        let caps = BootCaps::DEFAULT;
        let mut mock = MockDevice::new();
        mock.blocks = 0;
        assert_eq!(
            BootReader::open(mock, caps).err(),
            Some(BootReadError::UnsupportedGeometry)
        );

        let mut mock = MockDevice::new();
        mock.block_size = 8192;
        assert_eq!(
            BootReader::open(mock, caps).err(),
            Some(BootReadError::UnsupportedGeometry)
        );
    }

    #[test]
    fn caps_are_ceilings_not_defaults() {
        assert_eq!(
            BootReader::open(MockDevice::new(), BootCaps::new(MAX_BOOT_REQUEST_BYTES + 1, 1)).err(),
            Some(BootReadError::InvalidCaps)
        );
        assert_eq!(
            BootReader::open(MockDevice::new(), BootCaps::new(512, MAX_BOOT_TOTAL_BYTES + 1)).err(),
            Some(BootReadError::InvalidCaps)
        );
    }

    #[test]
    fn read_is_single_request_and_budgeted() {
        let caps = BootCaps::new(1024, 1024);
        let mut reader = BootReader::open(MockDevice::new(), caps).unwrap();
        let mut buf = [0u8; 1024];
        assert_eq!(reader.read(0, &mut buf), Ok(1024));
        assert_eq!(reader.consumed_bytes(), 1024);
        assert_eq!(reader.readable_bytes(), 0);
        // The next request is over budget and poisons the reader.
        assert_eq!(reader.read(2, &mut buf), Err(BootReadError::BudgetExhausted));
        assert!(reader.is_failed());
        assert_eq!(reader.read(0, &mut buf), Err(BootReadError::Poisoned));
    }

    #[test]
    fn bounds_and_alignment_fail_closed() {
        let mut reader = BootReader::open(MockDevice::new(), BootCaps::DEFAULT).unwrap();
        let mut odd = [0u8; 3];
        assert_eq!(reader.read(0, &mut odd), Err(BootReadError::UnalignedRequest));
        assert!(reader.is_failed());

        let mut reader = BootReader::open(MockDevice::new(), BootCaps::DEFAULT).unwrap();
        let mut buf = [0u8; 512];
        assert_eq!(reader.read(64, &mut buf), Err(BootReadError::OutOfRange));
    }

    #[test]
    fn io_error_poisons_and_retire_goes_inert() {
        let mut mock = MockDevice::new();
        mock.fail = true;
        let mut reader = BootReader::open(mock, BootCaps::DEFAULT).unwrap();
        let mut buf = [0u8; 512];
        assert_eq!(reader.read(0, &mut buf), Err(BootReadError::Io));
        assert_eq!(reader.read(0, &mut buf), Err(BootReadError::Poisoned));

        let mut reader = BootReader::open(MockDevice::new(), BootCaps::DEFAULT).unwrap();
        reader.retire();
        assert!(reader.is_inert());
        assert_eq!(reader.readable_bytes(), 0);
        assert_eq!(reader.read(0, &mut buf), Err(BootReadError::Inert));
    }
}
