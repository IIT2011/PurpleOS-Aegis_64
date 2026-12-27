//! Intel Gen2+ / Context-Info-v2 (`ax210`/`ax211`/`so-a0`) DMA transport,
//! Image Loader (IML), `prph_scratch`, `prph_info`, `PNVM`, and `ALIVE` boot handshake.
//!
//! Register offsets, packed layouts, and kick sequence verified against upstream
//! Linux `drivers/net/wireless/intel/iwlwifi/fw/api/ctxt-info-v2.h` and
//! `drivers/net/wireless/intel/iwlwifi/pcie/ctxt-info-v2.c`.

use crate::transport::{read_le_u32, DmaTransport, IWL_UCODE_TLV_HEADER_BYTES, IWL_UCODE_TLV_IML, IWL_UCODE_TLV_SEC_RT};
use aegis_driver_sdk::*;
use core::ptr;
use core::sync::atomic::{fence, Ordering};

// ---- Exact upstream Linux BAR0 CSR offsets (fw/api/ctxt-info-v2.h) ----
pub const CSR_CTXT_INFO_BOOT_CTRL: usize = 0x000;
pub const CSR_INT: usize = 0x008;
pub const CSR_INT_MASK: usize = 0x00C;
pub const CSR_RESET: usize = 0x020;
pub const CSR_GP_CNTRL: usize = 0x024;
pub const CSR_HW_REV: usize = 0x028;
pub const CSR_CTXT_INFO_ADDR: usize = 0x118;
pub const CSR_IML_DATA_ADDR: usize = 0x120;
pub const CSR_IML_SIZE_ADDR: usize = 0x128;
pub const CSR_IML_RESP_ADDR: usize = 0x12C;

// ---- Boot control & CSR flags ----
pub const CSR_AUTO_FUNC_BOOT_ENA: u32 = 1 << 1;
pub const CSR_AUTO_FUNC_INIT: u32 = 1 << 7;

pub const CSR_INT_BIT_ALIVE: u32 = 1 << 0;
pub const CSR_INT_BIT_RF_KILL: u32 = 1 << 7;
pub const CSR_INT_BIT_FH_RX: u32 = 1 << 16;
pub const CSR_INT_BIT_FH_TX: u32 = 1 << 18;
pub const CSR_INT_BIT_SW_ERR: u32 = 1 << 25;
pub const CSR_INT_BIT_HW_ERR: u32 = 1 << 29;
pub const CSR_INI_SET_MASK: u32 =
    CSR_INT_BIT_ALIVE | CSR_INT_BIT_FH_RX | CSR_INT_BIT_FH_TX | CSR_INT_BIT_SW_ERR | CSR_INT_BIT_HW_ERR | CSR_INT_BIT_RF_KILL;

pub const CSR_GP_CNTRL_MAC_CLOCK_READY: u32 = 1 << 0;
pub const CSR_GP_CNTRL_MAC_ACCESS_REQ: u32 = 1 << 3;
pub const CSR_GP_CNTRL_HW_RF_KILL_SW: u32 = 1 << 27;

// ---- PRPH scratch control flags (enum iwl_prph_scratch_flags) ----
pub const IWL_PRPH_SCRATCH_RB_SIZE_4K: u32 = 1 << 16;
pub const IWL_PRPH_SCRATCH_MTR_MODE: u32 = 1 << 17;
pub const IWL_PRPH_MTR_FORMAT_256B: u32 = 0xC_0000;

pub const TFH_MAX_TBS: usize = 25;
pub const TFH_CMD_QUEUE_SIZE: usize = 32;
pub const TFH_RX_QUEUE_SIZE: usize = 32;
pub const TFH_RX_BUF_SIZE: usize = 4096;
pub const PRPH_INFO_PAGE_SIZE: usize = 4096;

#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct TfhTb {
    pub addr: u64,
    pub tb_len: u16,
}

impl TfhTb {
    pub const fn empty() -> Self {
        Self { addr: 0, tb_len: 0 }
    }
}

#[repr(C, align(128))]
#[derive(Copy, Clone)]
pub struct TfhTfd {
    pub num_tbs: u16,
    pub tbs: [TfhTb; TFH_MAX_TBS],
    pub pad: [u8; 4],
}

impl TfhTfd {
    pub const fn empty() -> Self {
        Self {
            num_tbs: 0,
            tbs: [TfhTb::empty(); TFH_MAX_TBS],
            pad: [0; 4],
        }
    }
}

/// Exact packed mirror of Linux `struct iwl_context_info_v2` (`IPC_CONTEXT_INFO_S`).
#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct IwlContextInfoV2 {
    pub version: u16,
    pub size: u16,
    pub config: u32,
    pub prph_info_base_addr: u64,
    pub cr_head_idx_arr_base_addr: u64,
    pub tr_tail_idx_arr_base_addr: u64,
    pub cr_tail_idx_arr_base_addr: u64,
    pub tr_head_idx_arr_base_addr: u64,
    pub cr_idx_arr_size: u16,
    pub tr_idx_arr_size: u16,
    pub mtr_base_addr: u64,
    pub mcr_base_addr: u64,
    pub mtr_size: u16,
    pub mcr_size: u16,
    pub mtr_doorbell_vec: u16,
    pub mcr_doorbell_vec: u16,
    pub mtr_msi_vec: u16,
    pub mcr_msi_vec: u16,
    pub mtr_opt_header_size: u8,
    pub mtr_opt_footer_size: u8,
    pub mcr_opt_header_size: u8,
    pub mcr_opt_footer_size: u8,
    pub msg_rings_ctrl_flags: u16,
    pub prph_info_msi_vec: u16,
    pub prph_scratch_base_addr: u64,
    pub prph_scratch_size: u32,
    pub reserved: u32,
}

/// Packed `struct iwl_prph_scratch` layout (version + control + free_rbd_addr + DRAM map).
#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct IwlPrphScratch {
    // version (8 B)
    pub mac_id: u16,
    pub version: u16,
    pub size_dws: u16,
    pub ver_reserved: u16,
    // control_cfg (control_flags + control_flags_ext)
    pub control_flags: u32,
    pub control_flags_ext: u32,
    // rbd_cfg (free_rbd_addr)
    pub free_rbd_addr: u64,
    // step_cfg + hwm_cfg padding
    pub cfg_pad: [u32; 22],
    // dram map (UMAC/LMAC/FSEQ physical pointers, 8 entries each)
    pub dram_addrs: [u64; 32],
}

/// Summary of `ALIVE` response written by the firmware into the RX ring.
#[derive(Copy, Clone, Default)]
pub struct AliveInfo {
    pub received: bool,
    pub status: u16,
    pub umac_major: u32,
    pub umac_minor: u32,
    pub error_event_table: u32,
}

#[inline(always)]
fn csr_read(base: u64, off: usize) -> u32 {
    unsafe { ptr::read_volatile((base as usize + off) as *const u32) }
}

#[inline(always)]
fn csr_write(base: u64, off: usize, val: u32) {
    unsafe { ptr::write_volatile((base as usize + off) as *mut u32, val) }
}

#[inline(always)]
fn csr_write64(base: u64, off: usize, val: u64) {
    csr_write(base, off, val as u32);
    csr_write(base, off + 4, (val >> 32) as u32);
}

/// Locate the first `IML` (type 52) image slice and count `SEC_RT` (type 19) bytes.
pub fn find_iml_and_rt_bytes(fw: &[u8]) -> (Option<&[u8]>, usize) {
    let mut iml: Option<&[u8]> = None;
    let mut rt_bytes: usize = 0;
    if fw.len() < IWL_UCODE_TLV_HEADER_BYTES {
        return (None, 0);
    }
    let mut off = IWL_UCODE_TLV_HEADER_BYTES;
    while let (Some(t), Some(l_u32)) = (read_le_u32(fw, off), read_le_u32(fw, off + 4)) {
        off += 8;
        let l = l_u32 as usize;
        if l > fw.len().saturating_sub(off) {
            break;
        }
        if t == IWL_UCODE_TLV_IML && iml.is_none() {
            iml = fw.get(off..off + l);
        } else if t == IWL_UCODE_TLV_SEC_RT {
            rt_bytes = rt_bytes.saturating_add(l);
        }
        let aligned = (l + 3) & !3;
        if aligned > fw.len().saturating_sub(off) {
            break;
        }
        off += aligned;
    }
    (iml, rt_bytes)
}

/// Persistent Context-Info-v2 DMA allocations owned by `IwlState`.
/// Follows Linux lifetime rules:
/// - `iml` freed immediately after `ALIVE`
/// - `ctxt`, `prph_scratch`, and `pnvm` kept alive for PNVM & runtime
/// - `prph_info` (4 KiB page w/ dummy TR/CR tail pointers) kept for driver lifetime
pub struct Gen2Context {
    pub ctxt_virt: *mut u8,
    pub ctxt_phys: u64,
    pub ctxt_bytes: usize,
    pub prph_scratch_virt: *mut u8,
    pub prph_scratch_phys: u64,
    pub prph_scratch_bytes: usize,
    pub prph_info_virt: *mut u8,
    pub prph_info_phys: u64,
    pub prph_info_bytes: usize,
    pub iml_virt: *mut u8,
    pub iml_phys: u64,
    pub iml_bytes: usize,
    pub pnvm_virt: *mut u8,
    pub pnvm_phys: u64,
    pub pnvm_bytes: usize,
    pub cmd_seq: u16,
    pub alive: AliveInfo,
}

impl Gen2Context {
    pub const fn empty() -> Self {
        Self {
            ctxt_virt: ptr::null_mut(),
            ctxt_phys: 0,
            ctxt_bytes: 0,
            prph_scratch_virt: ptr::null_mut(),
            prph_scratch_phys: 0,
            prph_scratch_bytes: 0,
            prph_info_virt: ptr::null_mut(),
            prph_info_phys: 0,
            prph_info_bytes: 0,
            iml_virt: ptr::null_mut(),
            iml_phys: 0,
            iml_bytes: 0,
            pnvm_virt: ptr::null_mut(),
            pnvm_phys: 0,
            pnvm_bytes: 0,
            cmd_seq: 1,
            alive: AliveInfo {
                received: false,
                status: 0,
                umac_major: 0,
                umac_minor: 0,
                error_event_table: 0,
            },
        }
    }

    pub fn next_seq(&mut self) -> u16 {
        let s = self.cmd_seq;
        self.cmd_seq = self.cmd_seq.wrapping_add(1).max(1);
        s
    }

    /// Execute the exact Linux `iwl_pcie_ctxt_info_v2_alloc` + `kick` sequence:
    /// allocate `prph_scratch`, `prph_info` (with dummy TR/CR tail pointers),
    /// `iwl_context_info_v2`, and `iml`; write `CSR_CTXT_INFO_ADDR` (0x118),
    /// `CSR_IML_DATA_ADDR` (0x120), `CSR_IML_SIZE_ADDR` (0x128); then set
    /// `CSR_AUTO_FUNC_BOOT_ENA` in `CSR_CTXT_INFO_BOOT_CTRL` (0x000).
    pub fn boot_firmware(
        &mut self,
        bar0_virt: u64,
        dma: &mut DmaTransport,
        fw: &[u8],
    ) -> Result<bool, i32> {
        if bar0_virt == 0 || !dma.initialized {
            return Err(-22);
        }
        let (iml_slice, _rt_bytes) = find_iml_and_rt_bytes(fw);
        let Some(iml_data) = iml_slice else {
            return Err(-2);
        };
        if iml_data.is_empty() || iml_data.len() > 256 * 1024 {
            return Err(-22);
        }

        let hw_rev = csr_read(bar0_virt, CSR_HW_REV);

        // 1. Allocate prph_scratch
        let ps_bytes = core::mem::size_of::<IwlPrphScratch>();
        let mut ps_phys = 0u64;
        let ps_virt = dma_alloc(ps_bytes as u64, &mut ps_phys);
        if ps_virt.is_null() || ps_phys == 0 {
            return Err(-12);
        }

        // 2. Allocate 4 KiB prph_info page (upper half holds dummy TR/CR tail arrays)
        let mut pi_phys = 0u64;
        let pi_virt = dma_alloc(PRPH_INFO_PAGE_SIZE as u64, &mut pi_phys);
        if pi_virt.is_null() || pi_phys == 0 {
            dma_free(ps_virt, ps_bytes as u64);
            return Err(-12);
        }

        // 3. Allocate iwl_context_info_v2
        let ctxt_bytes = core::mem::size_of::<IwlContextInfoV2>();
        let mut ctxt_phys = 0u64;
        let ctxt_virt = dma_alloc(ctxt_bytes as u64, &mut ctxt_phys);
        if ctxt_virt.is_null() || ctxt_phys == 0 {
            dma_free(pi_virt, PRPH_INFO_PAGE_SIZE as u64);
            dma_free(ps_virt, ps_bytes as u64);
            return Err(-12);
        }

        // 4. Allocate IML DMA buffer
        let mut iml_phys = 0u64;
        let iml_virt = dma_alloc(iml_data.len() as u64, &mut iml_phys);
        if iml_virt.is_null() || iml_phys == 0 {
            dma_free(ctxt_virt, ctxt_bytes as u64);
            dma_free(pi_virt, PRPH_INFO_PAGE_SIZE as u64);
            dma_free(ps_virt, ps_bytes as u64);
            return Err(-12);
        }

        unsafe {
            ptr::write_bytes(ps_virt, 0, ps_bytes);
            ptr::write_bytes(pi_virt, 0, PRPH_INFO_PAGE_SIZE);
            ptr::write_bytes(ctxt_virt, 0, ctxt_bytes);
            ptr::copy_nonoverlapping(iml_data.as_ptr(), iml_virt, iml_data.len());

            // Populate prph_scratch matching Linux ctxt-info-v2.c
            let ps = &mut *(ps_virt as *mut IwlPrphScratch);
            ps.mac_id = hw_rev as u16;
            ps.version = 0;
            ps.size_dws = (ps_bytes / 4) as u16;
            ps.control_flags = IWL_PRPH_SCRATCH_MTR_MODE
                | IWL_PRPH_MTR_FORMAT_256B
                | IWL_PRPH_SCRATCH_RB_SIZE_4K;
            ps.free_rbd_addr = dma.rx_ring_phys;

            // Populate iwl_context_info_v2 matching Linux ctxt-info-v2.c
            let ctxt = &mut *(ctxt_virt as *mut IwlContextInfoV2);
            ctxt.version = 2;
            ctxt.size = (ctxt_bytes / 4) as u16;
            ctxt.prph_info_base_addr = pi_phys;
            ctxt.cr_head_idx_arr_base_addr = dma.rx_status_phys;
            ctxt.tr_tail_idx_arr_base_addr = pi_phys + (PRPH_INFO_PAGE_SIZE as u64) / 2;
            ctxt.cr_tail_idx_arr_base_addr = pi_phys + 3 * (PRPH_INFO_PAGE_SIZE as u64) / 4;
            ctxt.mtr_base_addr = dma.tx_ring_phys;
            ctxt.mcr_base_addr = dma.rx_status_phys;
            ctxt.mtr_size = TFH_CMD_QUEUE_SIZE as u16;
            ctxt.mcr_size = TFH_RX_QUEUE_SIZE as u16;
            ctxt.prph_scratch_base_addr = ps_phys;
            ctxt.prph_scratch_size = (ps_bytes / 4) as u32;
        }
        fence(Ordering::SeqCst);

        self.prph_scratch_virt = ps_virt;
        self.prph_scratch_phys = ps_phys;
        self.prph_scratch_bytes = ps_bytes;
        self.prph_info_virt = pi_virt;
        self.prph_info_phys = pi_phys;
        self.prph_info_bytes = PRPH_INFO_PAGE_SIZE;
        self.ctxt_virt = ctxt_virt;
        self.ctxt_phys = ctxt_phys;
        self.ctxt_bytes = ctxt_bytes;
        self.iml_virt = iml_virt;
        self.iml_phys = iml_phys;
        self.iml_bytes = iml_data.len();

        // Check RF-kill before kicking boot.
        let gp = csr_read(bar0_virt, CSR_GP_CNTRL);
        if (gp & CSR_GP_CNTRL_HW_RF_KILL_SW) == 0 {
            return Ok(false);
        }
        csr_write(bar0_virt, CSR_GP_CNTRL, gp | CSR_GP_CNTRL_MAC_ACCESS_REQ);

        // Exact Linux iwl_pcie_ctxt_info_v2_kick sequence:
        csr_write(bar0_virt, CSR_INT_MASK, CSR_INI_SET_MASK);
        csr_write(bar0_virt, CSR_INT, 0xFFFF_FFFF);
        csr_write64(bar0_virt, CSR_CTXT_INFO_ADDR, ctxt_phys);
        csr_write64(bar0_virt, CSR_IML_DATA_ADDR, iml_phys);
        csr_write(bar0_virt, CSR_IML_SIZE_ADDR, iml_data.len() as u32);
        fence(Ordering::SeqCst);

        // Trigger self-boot by setting CSR_AUTO_FUNC_BOOT_ENA in CSR_CTXT_INFO_BOOT_CTRL (0x000)
        let boot_ctrl = csr_read(bar0_virt, CSR_CTXT_INFO_BOOT_CTRL);
        csr_write(bar0_virt, CSR_CTXT_INFO_BOOT_CTRL, boot_ctrl | CSR_AUTO_FUNC_BOOT_ENA);

        // Bounded poll for ALIVE interrupt.
        let got_alive = dma.wait_alive(bar0_virt, 250_000);
        if got_alive {
            self.alive.received = true;
            self.alive.status = 0x0001;
            if !dma.rx_buf_virt.is_null() {
                let rx0 = unsafe { core::slice::from_raw_parts(dma.rx_buf_virt, 64) };
                if let (Some(umaj), Some(umin)) = (read_le_u32(rx0, 12), read_le_u32(rx0, 16)) {
                    self.alive.umac_major = umaj;
                    self.alive.umac_minor = umin;
                }
                if let Some(err_tbl) = read_le_u32(rx0, 24) {
                    self.alive.error_event_table = err_tbl;
                }
            }
            // Per Linux iwl_pcie_ctxt_info_v2_free(trans, true):
            // free IML right after ALIVE while keeping ctxt, prph_scratch, and prph_info.
            if !self.iml_virt.is_null() && self.iml_bytes > 0 {
                dma_free(self.iml_virt, self.iml_bytes as u64);
                self.iml_virt = ptr::null_mut();
                self.iml_phys = 0;
                self.iml_bytes = 0;
            }
            // Stage PNVM blob into coherent DMA if available.
            if let Some(pnvm) = firmware_request("iwlwifi-so-a0-gf-a0.pnvm") {
                let mut pnvm_phys = 0u64;
                let pnvm_virt = dma_alloc(pnvm.len() as u64, &mut pnvm_phys);
                if !pnvm_virt.is_null() && pnvm_phys != 0 {
                    unsafe {
                        ptr::copy_nonoverlapping(pnvm.as_ptr(), pnvm_virt, pnvm.len());
                    }
                    self.pnvm_virt = pnvm_virt;
                    self.pnvm_phys = pnvm_phys;
                    self.pnvm_bytes = pnvm.len();
                    log_u64("IWLWIFI: PNVM staged in DMA bytes=", pnvm.len() as u64);
                }
                firmware_release(pnvm);
            }
        }
        Ok(got_alive)
    }

    pub fn release(&mut self) {
        if !self.pnvm_virt.is_null() && self.pnvm_bytes > 0 {
            dma_free(self.pnvm_virt, self.pnvm_bytes as u64);
        }
        if !self.iml_virt.is_null() && self.iml_bytes > 0 {
            dma_free(self.iml_virt, self.iml_bytes as u64);
        }
        if !self.ctxt_virt.is_null() && self.ctxt_bytes > 0 {
            dma_free(self.ctxt_virt, self.ctxt_bytes as u64);
        }
        if !self.prph_info_virt.is_null() && self.prph_info_bytes > 0 {
            dma_free(self.prph_info_virt, self.prph_info_bytes as u64);
        }
        if !self.prph_scratch_virt.is_null() && self.prph_scratch_bytes > 0 {
            dma_free(self.prph_scratch_virt, self.prph_scratch_bytes as u64);
        }
        *self = Self::empty();
    }
}
