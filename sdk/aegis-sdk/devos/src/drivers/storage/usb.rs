//! USB 3.x Mass Storage Device Driver (Aegis64 / xHCI Subsystem)
//!
//! Clean-room Pure Rust Bulk-Only Transport (BOT) and SCSI transparent command
//! set implementation referenced from USB Mass Storage Class BOT 1.0 specs and
//! Linux `drivers/usb/storage/{transport.h,protocol.h}`.
//!
//! Maps attached USB Mass Storage LUNs to `/usb/usb1`, `/usb/usb2`, ...

use crate::drivers::block_dev::{
    BlockDevice, StorageCategory, BLOCK_DEV_ERR_BOUNDS, BLOCK_DEV_ERR_IO, BLOCK_DEV_OK,
};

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

    pub fn scsi_test_unit_ready(tag: u32, lun: u8) -> Self {
        let mut cb = [0u8; 16];
        cb[0] = SCSI_TEST_UNIT_READY;
        Self {
            signature: USB_BOT_CBW_SIGNATURE.to_le(),
            tag: tag.to_le(),
            data_transfer_length: 0,
            flags: CBW_FLAG_DATA_OUT,
            lun: lun & 0x0F,
            cb_length: 6,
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
    pub const fn empty() -> Self {
        Self::new("usb-msc", 0)
    }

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

    pub fn configure(&mut self, name: &'static str, slot_id: u8, lun: u8, total_sectors: u64, block_size: u32) {
        self.name = name;
        self.slot_id = slot_id;
        self.lun = lun;
        self.total_sectors = total_sectors;
        self.block_size = block_size;
        self.connected = true;
    }

    pub fn set_connected(&mut self, conn: bool) {
        self.connected = conn;
    }

    pub fn transfer_with_bot_transport<T: UsbBulkTransport>(
        transport: &mut T,
        cbw: &CommandBlockWrapper,
        data_in: Option<&mut [u8]>,
        data_out: Option<&[u8]>,
    ) -> Result<(), ()> {
        let tag = u32::from_le(cbw.tag);
        transport.bulk_out(cbw.as_bytes())?;
        let mut in_len = 0usize;
        if let Some(buf) = data_out {
            transport.bulk_out(buf)?;
        } else if let Some(buf) = data_in {
            in_len = transport.bulk_in(buf)?;
        }
        let mut csw_bytes = [0u8; USB_BOT_CSW_LEN];
        if transport.bulk_in(&mut csw_bytes)? < USB_BOT_CSW_LEN {
            return Err(());
        }
        let csw = CommandStatusWrapper::from_bytes(&csw_bytes).ok_or(())?;
        if csw.is_ok(tag) && (in_len == 0 || csw.data_residue == 0) {
            Ok(())
        } else {
            Err(())
        }
    }

    pub fn transfer_with_bot<T: UsbBulkTransport>(
        &mut self,
        transport: &mut T,
        cbw: &CommandBlockWrapper,
        data_in: Option<&mut [u8]>,
        data_out: Option<&[u8]>,
    ) -> Result<(), ()> {
        Self::transfer_with_bot_transport(transport, cbw, data_in, data_out)
    }

    fn alloc_tag(&mut self) -> u32 {
        let tag = self.next_tag;
        self.next_tag = self.next_tag.wrapping_add(1).max(1);
        tag
    }

    fn validate_io(&self, lba: u64, count: u32, buf_len: usize) -> Result<usize, i32> {
        if !self.connected || self.slot_id == 0 || self.block_size == 0 {
            return Err(BLOCK_DEV_ERR_IO);
        }
        let block_size = self.block_size as usize;
        let total_bytes = (count as usize)
            .checked_mul(block_size)
            .ok_or(BLOCK_DEV_ERR_BOUNDS)?;
        let last_lba = lba.checked_add(u64::from(count.saturating_sub(1)));
        if buf_len < total_bytes || last_lba.is_none_or(|end| end > u32::MAX as u64) {
            return Err(BLOCK_DEV_ERR_BOUNDS);
        }
        if self.total_sectors > 0
            && lba
                .checked_add(u64::from(count))
                .is_none_or(|end| end > self.total_sectors)
        {
            return Err(BLOCK_DEV_ERR_BOUNDS);
        }
        Ok(block_size)
    }

    fn transfer_chunks(
        &mut self,
        lba: u64,
        count: u32,
        buf_len: usize,
        mut transfer: impl FnMut(u8, u32, u32, u16, u32, usize, usize) -> Result<(), ()>,
    ) -> i32 {
        if count == 0 {
            return BLOCK_DEV_OK;
        }
        let block_size = match self.validate_io(lba, count, buf_len) {
            Ok(bs) => bs,
            Err(code) => return code,
        };
        let max_blocks = (4096 / block_size).max(1).min(u16::MAX as usize);
        let mut done = 0usize;
        while done < count as usize {
            let chunk = (count as usize - done).min(max_blocks);
            let cur_lba = (lba + done as u64) as u32;
            let tag = self.alloc_tag();
            let byte_off = done * block_size;
            let byte_len = chunk * block_size;
            if transfer(
                self.lun,
                tag,
                cur_lba,
                chunk as u16,
                self.block_size,
                byte_off,
                byte_len,
            )
            .is_err()
            {
                return BLOCK_DEV_ERR_IO;
            }
            done += chunk;
        }
        BLOCK_DEV_OK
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
        let slot_id = self.slot_id;
        self.transfer_chunks(lba, count, buf.len(), |lun, tag, cur_lba, blocks, bs, off, len| {
            let cbw = CommandBlockWrapper::scsi_read10(tag, lun, cur_lba, blocks, bs);
            crate::drivers::usb::msc_bot_transfer(
                slot_id,
                &cbw,
                Some(&mut buf[off..off + len]),
                None,
            )
        })
    }

    fn write_blocks(&mut self, lba: u64, count: u32, buf: &[u8]) -> i32 {
        let slot_id = self.slot_id;
        self.transfer_chunks(lba, count, buf.len(), |lun, tag, cur_lba, blocks, bs, off, len| {
            let cbw = CommandBlockWrapper::scsi_write10(tag, lun, cur_lba, blocks, bs);
            crate::drivers::usb::msc_bot_transfer(
                slot_id,
                &cbw,
                None,
                Some(&buf[off..off + len]),
            )
        })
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
