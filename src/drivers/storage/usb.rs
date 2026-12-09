//! USB 3.x Mass Storage Device Driver (Aegis64 / xHCI Subsystem)
//!
//! Clean-room Pure Rust Bulk-Only Transport (BOT) and SCSI transparent command
//! set implementation referenced from USB Mass Storage Class BOT 1.0 specs and
//! Linux `drivers/usb/storage/{transport.h,protocol.h}`.
//!
//! Maps attached USB Mass Storage LUNs to `/usb/usb1`, `/usb/usb2`, ...

use crate::drivers::block_dev::{BlockDevice, StorageCategory, BLOCK_DEV_ERR_IO, BLOCK_DEV_OK};

pub const USB_BOT_CBW_SIGNATURE: u32 = 0x4342_5355; // "USBC" LE
pub const USB_BOT_CSW_SIGNATURE: u32 = 0x5342_5355; // "USBS" LE
pub const USB_BOT_CBW_LEN: usize = 31;
pub const USB_BOT_CSW_LEN: usize = 13;

pub const CBW_FLAG_DATA_OUT: u8 = 0x00;
pub const CBW_FLAG_DATA_IN: u8 = 0x80;

pub const SCSI_TEST_UNIT_READY: u8 = 0x00;
pub const SCSI_INQUIRY: u8 = 0x12;
pub const SCSI_READ_CAPACITY_10: u8 = 0x25;
pub const SCSI_READ_10: u8 = 0x28;
pub const SCSI_WRITE_10: u8 = 0x2A;

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct CommandBlockWrapper {
    pub signature: u32,
    pub tag: u32,
    pub data_transfer_length: u32,
    pub flags: u8,
    pub lun: u8,
    pub cb_length: u8,
    pub cb: [u8; 16],
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct CommandStatusWrapper {
    pub signature: u32,
    pub tag: u32,
    pub data_residue: u32,
    pub status: u8,
}

impl CommandBlockWrapper {
    pub fn scsi_read10(tag: u32, lun: u8, lba: u32, blocks: u16, block_size: u32) -> Self {
        let mut cb = [0u8; 16];
        cb[0] = SCSI_READ_10;
        cb[2..6].copy_from_slice(&lba.to_be_bytes());
        cb[7..9].copy_from_slice(&blocks.to_be_bytes());
        Self {
            signature: USB_BOT_CBW_SIGNATURE.to_le(),
            tag: tag.to_le(),
            data_transfer_length: (u32::from(blocks) * block_size).to_le(),
            flags: CBW_FLAG_DATA_IN,
            lun: lun & 0x0F,
            cb_length: 10,
            cb,
        }
    }

    pub fn scsi_write10(tag: u32, lun: u8, lba: u32, blocks: u16, block_size: u32) -> Self {
        let mut cb = [0u8; 16];
        cb[0] = SCSI_WRITE_10;
        cb[2..6].copy_from_slice(&lba.to_be_bytes());
        cb[7..9].copy_from_slice(&blocks.to_be_bytes());
        Self {
            signature: USB_BOT_CBW_SIGNATURE.to_le(),
            tag: tag.to_le(),
            data_transfer_length: (u32::from(blocks) * block_size).to_le(),
            flags: CBW_FLAG_DATA_OUT,
            lun: lun & 0x0F,
            cb_length: 10,
            cb,
        }
    }

    pub fn scsi_read_capacity10(tag: u32, lun: u8) -> Self {
        let mut cb = [0u8; 16];
        cb[0] = SCSI_READ_CAPACITY_10;
        Self {
            signature: USB_BOT_CBW_SIGNATURE.to_le(),
            tag: tag.to_le(),
            data_transfer_length: 8u32.to_le(),
            flags: CBW_FLAG_DATA_IN,
            lun: lun & 0x0F,
            cb_length: 10,
            cb,
        }
    }

    pub fn as_bytes(&self) -> &[u8; USB_BOT_CBW_LEN] {
        unsafe { &*(self as *const Self as *const [u8; USB_BOT_CBW_LEN]) }
    }
}

impl CommandStatusWrapper {
    pub fn from_bytes(bytes: &[u8; USB_BOT_CSW_LEN]) -> Option<Self> {
        let csw = unsafe { *(bytes.as_ptr() as *const Self) };
        if u32::from_le(csw.signature) == USB_BOT_CSW_SIGNATURE {
            Some(csw)
        } else {
            None
        }
    }

    pub fn is_ok(&self, expected_tag: u32) -> bool {
        u32::from_le(self.tag) == expected_tag && self.status == 0
    }
}

pub trait UsbBulkTransport {
    fn bulk_out(&mut self, data: &[u8]) -> Result<(), ()>;
    fn bulk_in(&mut self, data: &mut [u8]) -> Result<usize, ()>;
}

pub struct UsbMassStorageDevice {
    pub name: &'static str,
    pub total_sectors: u64,
    pub block_size: u32,
    pub connected: bool,
    pub slot_id: u8,
    pub lun: u8,
    next_tag: u32,
}

impl UsbMassStorageDevice {
    pub const fn new(name: &'static str, total_sectors: u64) -> Self {
        Self {
            name,
            total_sectors,
            block_size: 512,
            connected: false,
            slot_id: 0,
            lun: 0,
            next_tag: 1,
        }
    }

    pub fn set_connected(&mut self, conn: bool) {
        self.connected = conn;
    }

    pub fn transfer_with_bot<T: UsbBulkTransport>(
        &mut self,
        transport: &mut T,
        cbw: &CommandBlockWrapper,
        data_in: Option<&mut [u8]>,
        data_out: Option<&[u8]>,
    ) -> Result<(), ()> {
        let tag = u32::from_le(cbw.tag);
        transport.bulk_out(cbw.as_bytes())?;
        if let Some(buf) = data_out {
            transport.bulk_out(buf)?;
        } else if let Some(buf) = data_in {
            let _ = transport.bulk_in(buf)?;
        }
        let mut csw_bytes = [0u8; USB_BOT_CSW_LEN];
        if transport.bulk_in(&mut csw_bytes)? < USB_BOT_CSW_LEN {
            return Err(());
        }
        let csw = CommandStatusWrapper::from_bytes(&csw_bytes).ok_or(())?;
        if csw.is_ok(tag) {
            Ok(())
        } else {
            Err(())
        }
    }

    fn alloc_tag(&mut self) -> u32 {
        let tag = self.next_tag;
        self.next_tag = self.next_tag.wrapping_add(1).max(1);
        tag
    }
}

impl BlockDevice for UsbMassStorageDevice {
    fn name(&self) -> &str {
        self.name
    }

    fn block_size(&self) -> u32 {
        self.block_size
    }

    fn total_blocks(&self) -> u64 {
        self.total_sectors
    }

    fn category(&self) -> StorageCategory {
        StorageCategory::Usb
    }

    fn read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        if count == 0 {
            return BLOCK_DEV_OK;
        }
        if !self.connected
            || self.slot_id == 0
            || lba > u32::MAX as u64
            || count > u16::MAX as u32
            || buf.len() < (count as usize) * (self.block_size as usize)
        {
            return BLOCK_DEV_ERR_IO;
        }
        let _cbw = CommandBlockWrapper::scsi_read10(
            self.alloc_tag(),
            self.lun,
            lba as u32,
            count as u16,
            self.block_size,
        );
        // Active xHCI Bulk EP transfer hook binds here once MSC endpoints are enumerated.
        BLOCK_DEV_ERR_IO
    }

    fn write_blocks(&mut self, lba: u64, count: u32, buf: &[u8]) -> i32 {
        if count == 0 {
            return BLOCK_DEV_OK;
        }
        if !self.connected
            || self.slot_id == 0
            || lba > u32::MAX as u64
            || count > u16::MAX as u32
            || buf.len() < (count as usize) * (self.block_size as usize)
        {
            return BLOCK_DEV_ERR_IO;
        }
        let _cbw = CommandBlockWrapper::scsi_write10(
            self.alloc_tag(),
            self.lun,
            lba as u32,
            count as u16,
            self.block_size,
        );
        BLOCK_DEV_ERR_IO
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_cbw_and_validates_csw() {
        let cbw = CommandBlockWrapper::scsi_read10(42, 0, 16, 2, 512);
        assert_eq!(cbw.as_bytes().len(), 31);
        assert_eq!(u32::from_le(cbw.signature), USB_BOT_CBW_SIGNATURE);
        assert_eq!(u32::from_le(cbw.data_transfer_length), 1024);
        assert_eq!(cbw.cb[0], SCSI_READ_10);

        let mut raw_csw = [0u8; USB_BOT_CSW_LEN];
        raw_csw[0..4].copy_from_slice(&USB_BOT_CSW_SIGNATURE.to_le_bytes());
        raw_csw[4..8].copy_from_slice(&42u32.to_le_bytes());
        let csw = CommandStatusWrapper::from_bytes(&raw_csw).unwrap();
        assert!(csw.is_ok(42));
        assert!(!csw.is_ok(43));
    }
}
