//! Clean-room Intel PCIe DMA TX/RX command ring and TLV firmware loader
//! for `iwlwifi` (APDRV ABI v3).
//!
//! Covers:
//! - Coherent DMA allocation for TX command ring (`TxCmdQueue`, 32 TFDs),
//!   RX notification ring (`RxQueue`, 32 4 KiB buffers + writeback status page).
//! - BAR0 FH (Flow Handler) register programming for ring bases & doorbells.
//! - Bounds-checked Intel TLV `.ucode` parser locating boot/runtime image
//!   sections (`IWL_UCODE_TLV_SEC_RT`, `IWL_UCODE_TLV_SEC_INIT`).
//! - Firmware chunk TX enqueue & bounded-spin `ALIVE` notification wait.

use aegis_driver_sdk::*;
use core::ptr;
use core::sync::atomic::{fence, Ordering};

// ---- Ring sizing ----
pub const TX_QUEUE_SIZE: usize = 32;
pub const RX_QUEUE_SIZE: usize = 32;
pub const RX_BUF_SIZE: usize = 4096;
pub const TX_MAX_TBS: usize = 20;
pub const ALIVE_SPINS: u64 = 1_000_000;

// ---- Intel PCIe FH / HBUS BAR0 register offsets ----
pub const CSR_INT: usize = 0x008;
pub const CSR_INT_BIT_ALIVE: u32 = 1 << 0;
pub const CSR_INT_BIT_FH_RX: u32 = 1 << 16;

pub const HBUS_TARG_WRPTR: usize = 0x460;
pub const FH_RSCSR_CHNL0_RBDCB_BASE_REG: usize = 0x1BC0;
pub const FH_RSCSR_CHNL0_STTS_WPTR_REG: usize = 0x1BC4;
pub const FH_RSCSR_CHNL0_WPTR: usize = 0x1BC8;
pub const FH_MEM_CBBC_QUEUE0: usize = 0x19D0;

// ---- Intel TLV firmware header & section tags ----
pub const IWL_TLV_UCODE_MAGIC: u32 = 0x0A4C_5749;
pub const IWL_UCODE_TLV_HEADER_BYTES: usize = 88;
pub const IWL_UCODE_TLV_IML: u32 = 52;
pub const IWL_UCODE_TLV_SEC_RT: u32 = 19;
pub const IWL_UCODE_TLV_SEC_INIT: u32 = 20;
pub const IWL_UCODE_TLV_SEC_WOWLAN: u32 = 21;

/// Transmit Frame Buffer descriptor (Intel PCIe 64-bit TB entry).
#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct TfdTb {
    pub lo: u32,
    pub hi_n_len: u16,
}

impl TfdTb {
    pub const fn empty() -> Self {
        Self { lo: 0, hi_n_len: 0 }
    }

    pub fn set(&mut self, addr: u64, len: u16) {
        self.lo = addr as u32;
        let hi_nibble = ((addr >> 32) & 0x0F) as u16;
        self.hi_n_len = (len << 4) | hi_nibble;
    }
}

/// Transmit Frame Descriptor (256-byte aligned Intel TFD).
#[repr(C, align(256))]
#[derive(Copy, Clone)]
pub struct Tfd {
    pub reserved0: [u8; 3],
    pub num_tbs: u8,
    pub tbs: [TfdTb; TX_MAX_TBS],
    pub reserved1: [u8; 132],
}

impl Tfd {
    pub const fn empty() -> Self {
        Self {
            reserved0: [0; 3],
            num_tbs: 0,
            tbs: [TfdTb::empty(); TX_MAX_TBS],
            reserved1: [0; 132],
        }
    }
}

/// RX writeback status page written by the NIC after closing RX descriptors.
#[repr(C, align(16))]
pub struct RxStatusPage {
    pub closed_rb_num: u16,
    pub closed_fr_num: u16,
    pub finished_rb_num: u16,
    pub finished_fr_num: u16,
    pub reserved: [u32; 2],
}

/// Parsed TLV firmware image summary.
#[derive(Copy, Clone, Default)]
pub struct FirmwareImageInfo {
    pub tlv_valid: bool,
    pub init_sec_count: u32,
    pub rt_sec_count: u32,
    pub wowlan_sec_count: u32,
    pub iml_sec_count: u32,
    pub fw_version: u32,
    pub fw_build: u32,
    pub total_fw_bytes: u32,
}

/// Parsed contiguous firmware section slice inside the `.ucode` blob.
#[derive(Copy, Clone)]
pub struct FirmwareSection<'a> {
    pub tlv_type: u32,
    pub data: &'a [u8],
}

/// Walk Intel TLV entries in `fw` safely with strict bounds checks.
#[inline(always)]
pub(crate) fn read_le_u32(buf: &[u8], off: usize) -> Option<u32> {
    let s = buf.get(off..off.checked_add(4)?)?;
    if let [a, b, c, d] = *s {
        Some(u32::from_le_bytes([a, b, c, d]))
    } else {
        None
    }
}

pub fn parse_tlv_summary(fw: &[u8]) -> FirmwareImageInfo {
    let mut info = FirmwareImageInfo::default();
    if fw.len() < IWL_UCODE_TLV_HEADER_BYTES {
        return info;
    }
    let (Some(zero_magic), Some(tlv_magic)) = (read_le_u32(fw, 0), read_le_u32(fw, 4)) else {
        return info;
    };
    if zero_magic != 0 || tlv_magic != IWL_TLV_UCODE_MAGIC {
        return info;
    }
    info.tlv_valid = true;
    info.fw_version = read_le_u32(fw, 72).unwrap_or(0);
    info.fw_build = read_le_u32(fw, 76).unwrap_or(0);
    info.total_fw_bytes = fw.len() as u32;

    let mut off = IWL_UCODE_TLV_HEADER_BYTES;
    while let (Some(tlv_type), Some(tlv_len_u32)) =
        (read_le_u32(fw, off), read_le_u32(fw, off + 4))
    {
        let tlv_len = tlv_len_u32 as usize;
        off += 8;
        if tlv_len > fw.len().saturating_sub(off) {
            break;
        }
        match tlv_type {
            IWL_UCODE_TLV_SEC_INIT => info.init_sec_count += 1,
            IWL_UCODE_TLV_SEC_RT => info.rt_sec_count += 1,
            IWL_UCODE_TLV_SEC_WOWLAN => info.wowlan_sec_count += 1,
            IWL_UCODE_TLV_IML => info.iml_sec_count += 1,
            _ => {}
        }
        let aligned = (tlv_len + 3) & !3;
        if aligned > fw.len().saturating_sub(off) {
            break;
        }
        off += aligned;
    }
    info
}

/// Coherent DMA ring handles for Intel PCIe transport.
pub struct DmaTransport {
    pub tx_ring_virt: *mut u8,
    pub tx_ring_phys: u64,
    pub tx_ring_bytes: usize,
    pub tx_write_ptr: u16,

    pub rx_ring_virt: *mut u8,
    pub rx_ring_phys: u64,
    pub rx_ring_bytes: usize,

    pub rx_status_virt: *mut u8,
    pub rx_status_phys: u64,
    pub rx_status_bytes: usize,

    pub rx_buf_virt: *mut u8,
    pub rx_buf_phys: u64,
    pub rx_buf_bytes: usize,

    pub initialized: bool,
    pub alive_received: bool,
    pub queued_chunks: u32,
}

impl DmaTransport {
    pub const fn empty() -> Self {
        Self {
            tx_ring_virt: ptr::null_mut(),
            tx_ring_phys: 0,
            tx_ring_bytes: 0,
            tx_write_ptr: 0,
            rx_ring_virt: ptr::null_mut(),
            rx_ring_phys: 0,
            rx_ring_bytes: 0,
            rx_status_virt: ptr::null_mut(),
            rx_status_phys: 0,
            rx_status_bytes: 0,
            rx_buf_virt: ptr::null_mut(),
            rx_buf_phys: 0,
            rx_buf_bytes: 0,
            initialized: false,
            alive_received: false,
            queued_chunks: 0,
        }
    }

    pub fn allocate_and_program(&mut self, bar0_virt: u64) -> Result<(), i32> {
        let tx_bytes = TX_QUEUE_SIZE * core::mem::size_of::<Tfd>();
        let rx_bd_bytes = RX_QUEUE_SIZE * core::mem::size_of::<u32>();
        let rx_status_bytes = core::mem::size_of::<RxStatusPage>();
        let rx_buf_bytes = RX_QUEUE_SIZE * RX_BUF_SIZE;

        let mut tx_phys = 0u64;
        let tx_virt = dma_alloc(tx_bytes as u64, &mut tx_phys);
        if tx_virt.is_null() || tx_phys == 0 {
            return Err(-12);
        }

        let mut rx_bd_phys = 0u64;
        let rx_bd_virt = dma_alloc(rx_bd_bytes as u64, &mut rx_bd_phys);
        if rx_bd_virt.is_null() || rx_bd_phys == 0 {
            dma_free(tx_virt, tx_bytes as u64);
            return Err(-12);
        }

        let mut rx_st_phys = 0u64;
        let rx_st_virt = dma_alloc(rx_status_bytes as u64, &mut rx_st_phys);
        if rx_st_virt.is_null() || rx_st_phys == 0 {
            dma_free(rx_bd_virt, rx_bd_bytes as u64);
            dma_free(tx_virt, tx_bytes as u64);
            return Err(-12);
        }

        let mut rx_buf_phys = 0u64;
        let rx_buf_virt = dma_alloc(rx_buf_bytes as u64, &mut rx_buf_phys);
        if rx_buf_virt.is_null() || rx_buf_phys == 0 {
            dma_free(rx_st_virt, rx_status_bytes as u64);
            dma_free(rx_bd_virt, rx_bd_bytes as u64);
            dma_free(tx_virt, tx_bytes as u64);
            return Err(-12);
        }

        unsafe {
            ptr::write_bytes(tx_virt, 0, tx_bytes);
            ptr::write_bytes(rx_st_virt, 0, rx_status_bytes);
            // Populate RX buffer descriptor ring (256-byte shifted physical addresses).
            let bd_ptr = rx_bd_virt as *mut u32;
            for i in 0..RX_QUEUE_SIZE {
                let p = rx_buf_phys + (i * RX_BUF_SIZE) as u64;
                ptr::write_volatile(bd_ptr.add(i), (p >> 8) as u32);
            }
        }
        fence(Ordering::SeqCst);

        // Program Intel PCIe FH ring base addresses on BAR0.
        if bar0_virt != 0 {
            unsafe {
                ptr::write_volatile(
                    (bar0_virt as usize + FH_MEM_CBBC_QUEUE0) as *mut u32,
                    (tx_phys >> 8) as u32,
                );
                ptr::write_volatile(
                    (bar0_virt as usize + FH_RSCSR_CHNL0_RBDCB_BASE_REG) as *mut u32,
                    (rx_bd_phys >> 8) as u32,
                );
                ptr::write_volatile(
                    (bar0_virt as usize + FH_RSCSR_CHNL0_STTS_WPTR_REG) as *mut u32,
                    (rx_st_phys >> 4) as u32,
                );
                ptr::write_volatile(
                    (bar0_virt as usize + FH_RSCSR_CHNL0_WPTR) as *mut u32,
                    (RX_QUEUE_SIZE - 8) as u32,
                );
            }
        }

        self.tx_ring_virt = tx_virt;
        self.tx_ring_phys = tx_phys;
        self.tx_ring_bytes = tx_bytes;
        self.tx_write_ptr = 0;

        self.rx_ring_virt = rx_bd_virt;
        self.rx_ring_phys = rx_bd_phys;
        self.rx_ring_bytes = rx_bd_bytes;

        self.rx_status_virt = rx_st_virt;
        self.rx_status_phys = rx_st_phys;
        self.rx_status_bytes = rx_status_bytes;

        self.rx_buf_virt = rx_buf_virt;
        self.rx_buf_phys = rx_buf_phys;
        self.rx_buf_bytes = rx_buf_bytes;

        self.initialized = true;
        Ok(())
    }

    /// Enqueue a single DMA-mapped command/firmware chunk descriptor into TX queue 0
    /// and ring `HBUS_TARG_WRPTR`.
    pub fn enqueue_tx_tb(&mut self, bar0_virt: u64, dma_addr: u64, len: u16) -> Result<(), i32> {
        if !self.initialized || self.tx_ring_virt.is_null() || len == 0 {
            return Err(-22);
        }
        let idx = (self.tx_write_ptr as usize) % TX_QUEUE_SIZE;
        unsafe {
            let tfd = (self.tx_ring_virt as *mut Tfd).add(idx);
            (*tfd).num_tbs = 1;
            (*tfd).tbs[0].set(dma_addr, len);
        }
        fence(Ordering::Release);
        self.tx_write_ptr = ((idx + 1) % TX_QUEUE_SIZE) as u16;
        self.queued_chunks += 1;

        if bar0_virt != 0 {
            unsafe {
                ptr::write_volatile(
                    (bar0_virt as usize + HBUS_TARG_WRPTR) as *mut u32,
                    self.tx_write_ptr as u32,
                );
            }
        }
        Ok(())
    }

    /// Bounded poll waiting for `CSR_INT_BIT_ALIVE` or closed RX buffer progress.
    pub fn wait_alive(&mut self, bar0_virt: u64, spins: u64) -> bool {
        if !self.initialized || bar0_virt == 0 {
            return false;
        }
        for _ in 0..spins {
            let isr = unsafe {
                ptr::read_volatile((bar0_virt as usize + CSR_INT) as *const u32)
            };
            if (isr & CSR_INT_BIT_ALIVE) != 0 {
                // Acknowledge ALIVE interrupt bit (write-1-to-clear).
                unsafe {
                    ptr::write_volatile(
                        (bar0_virt as usize + CSR_INT) as *mut u32,
                        CSR_INT_BIT_ALIVE,
                    );
                }
                self.alive_received = true;
                return true;
            }
            if !self.rx_status_virt.is_null() && (isr & CSR_INT_BIT_FH_RX) != 0 {
                let closed = unsafe {
                    ptr::read_volatile(
                        &(*(self.rx_status_virt as *const RxStatusPage)).closed_rb_num,
                    )
                };
                if closed != 0 {
                    self.alive_received = true;
                    return true;
                }
            }
            core::hint::spin_loop();
        }
        false
    }

    /// Release all coherent DMA allocations cleanly.
    pub fn release(&mut self) {
        if !self.rx_buf_virt.is_null() && self.rx_buf_bytes > 0 {
            dma_free(self.rx_buf_virt, self.rx_buf_bytes as u64);
        }
        if !self.rx_status_virt.is_null() && self.rx_status_bytes > 0 {
            dma_free(self.rx_status_virt, self.rx_status_bytes as u64);
        }
        if !self.rx_ring_virt.is_null() && self.rx_ring_bytes > 0 {
            dma_free(self.rx_ring_virt, self.rx_ring_bytes as u64);
        }
        if !self.tx_ring_virt.is_null() && self.tx_ring_bytes > 0 {
            dma_free(self.tx_ring_virt, self.tx_ring_bytes as u64);
        }
        *self = Self::empty();
    }
}
