//! Enhanced Host Controller Interface (EHCI, USB 2.0) host driver for Aegis64.
//!
//! The driver takes ownership of the EHCI controller, sets up the asynchronous
//! queue head list and the periodic frame list in coherent DMA memory, resets
//! and enumerates the root ports, and drives the HID boot keyboard through a
//! periodic interrupt queue head.
//!
//! Only high-speed devices are managed here. Full- and low-speed devices are
//! handed over to the companion controller (UHCI/OHCI) by setting the port
//! owner bit, as required by the EHCI specification (section 4.2.2); split
//! transactions through a USB 2.0 transaction translator are not implemented.
//!
//! References:
//! - Enhanced Host Controller Interface Specification for USB, revision 1.0
//! - Linux `drivers/usb/host/ehci.h`, `ehci-hcd.c`, `ehci-q.c`, `ehci-hub.c`
//!   and `pci-quirks.c`

use crate::drivers::dma::{alloc_coherent, free_coherent};
use crate::drivers::keyboard::{self, KBD_MOD_ALT, KBD_MOD_CTRL, KBD_MOD_SHIFT};
use crate::drivers::pci::{self, PciDevice};
use crate::drivers::purple_detect::{self, DeviceCategory, DeviceState};
use crate::drivers::serial;
use crate::sync::Spinlock;

// ---------------------------------------------------------------------------
// PCI identification
// ---------------------------------------------------------------------------

const PCI_CLASS_SERIAL_BUS: u8 = 0x0C;
const PCI_SUBCLASS_USB: u8 = 0x03;
const PCI_PROG_IF_EHCI: u8 = 0x20;

/// The driver only ever touches the first 64 KiB of BAR0.
const MMIO_WINDOW: usize = 0x1_0000;

// ---------------------------------------------------------------------------
// Host Controller Capability Registers (offsets from BAR0)
// ---------------------------------------------------------------------------

#[allow(dead_code)]
const CAP_CAPLENGTH: usize = 0x00;
const CAP_HCIVERSION: usize = 0x02;
const CAP_HCSPARAMS: usize = 0x04;
const CAP_HCCPARAMS: usize = 0x08;

// ---------------------------------------------------------------------------
// Host Controller Operational Registers (offsets from op_base)
// ---------------------------------------------------------------------------

const OP_USBCMD: usize = 0x00;
const OP_USBSTS: usize = 0x04;
const OP_USBINTR: usize = 0x08;
const OP_FRINDEX: usize = 0x0C;
const OP_CTRLDSSEGMENT: usize = 0x10;
const OP_PERIODICLISTBASE: usize = 0x14;
const OP_ASYNCLISTADDR: usize = 0x18;
const OP_CONFIGFLAG: usize = 0x40;
const OP_PORTSC: usize = 0x44;

// USBCMD bits.
const CMD_RUN: u32 = 1 << 0;
const CMD_RESET: u32 = 1 << 1;
const CMD_PSE: u32 = 1 << 4;
const CMD_ASE: u32 = 1 << 5;
const CMD_IAAD: u32 = 1 << 6;
const CMD_ITC_1MS: u32 = 8 << 16;

// USBSTS bits.
const STS_INT: u32 = 1 << 0;
const STS_ERR: u32 = 1 << 1;
const STS_PCD: u32 = 1 << 2;
const STS_FLR: u32 = 1 << 3;
const STS_HSE: u32 = 1 << 4;
const STS_IAA: u32 = 1 << 5;
const STS_PSS: u32 = 1 << 14;
const STS_ASS: u32 = 1 << 15;
const STS_HALTED: u32 = 1 << 12;
const STS_RWC: u32 = STS_INT | STS_ERR | STS_PCD | STS_FLR | STS_HSE | STS_IAA;

// PORTSC bits.
const PORT_CCS: u32 = 1 << 0;
const PORT_CSC: u32 = 1 << 1;
const PORT_PE: u32 = 1 << 2;
const PORT_PEC: u32 = 1 << 3;
const PORT_OCC: u32 = 1 << 5;
const PORT_RESET: u32 = 1 << 8;
const PORT_LS_MASK: u32 = 3 << 10;
const PORT_LS_K: u32 = 1 << 10;
const PORT_PP: u32 = 1 << 12;
const PORT_OWNER: u32 = 1 << 13;
const PORT_RWC: u32 = PORT_CSC | PORT_PEC | PORT_OCC;

// ---------------------------------------------------------------------------
// Queue Head / Queue Element Transfer Descriptor layout
// ---------------------------------------------------------------------------

// Queue head dword indices (EHCI 1.0 section 3.6, 32-bit addressing layout).
const QH_HLP: usize = 0;
const QH_EPCHAR: usize = 1;
const QH_EPCAP: usize = 2;
const QH_CURRENT: usize = 3;
const QH_NEXT_QTD: usize = 4;
const QH_ALT_QTD: usize = 5;
const QH_TOKEN: usize = 6;
const QH_BUF: usize = 7;
/// Last dword of the Appendix B high buffer-pointer area.
const QH_BUF_HI_LAST: usize = 16;

// Endpoint characteristics fields.
const QH_RL_SHIFT: u32 = 28;
const QH_HEAD: u32 = 1 << 15;
const QH_DTC: u32 = 1 << 14;
const QH_EPS_SHIFT: u32 = 12;
const QH_EPS_HIGH: u32 = 2;
const QH_EP_SHIFT: u32 = 8;
const QH_MAXPKT_SHIFT: u32 = 16;

// Endpoint capabilities fields.
const QH_MULT_SHIFT: u32 = 30;

// qTD dword indices (EHCI 1.0 section 3.5, plus the Appendix B high dwords).
const QTD_NEXT: usize = 0;
const QTD_ALT: usize = 1;
const QTD_TOKEN: usize = 2;
const QTD_BUF: usize = 3;
const QTD_BUF_HI: usize = 8;

// qTD token fields.
const QTD_TOGGLE: u32 = 1 << 31;
const QTD_LEN_SHIFT: u32 = 16;
const QTD_LEN_MASK: u32 = 0x7FFF << QTD_LEN_SHIFT;
const QTD_IOC: u32 = 1 << 15;
const QTD_CERR_SHIFT: u32 = 10;
const QTD_PID_SHIFT: u32 = 8;
const QTD_ACTIVE: u32 = 1 << 7;
const QTD_HALT: u32 = 1 << 6;
const QTD_DBE: u32 = 1 << 5;
const QTD_BABBLE: u32 = 1 << 4;
const QTD_XACT: u32 = 1 << 3;
const QTD_MMF: u32 = 1 << 2;
const QTD_ERRORS: u32 = QTD_HALT | QTD_DBE | QTD_BABBLE | QTD_XACT | QTD_MMF;

// PID codes (EHCI table 3-16).
const PID_OUT: u32 = 0;
const PID_IN: u32 = 1;
const PID_SETUP: u32 = 2;

// Link pointer type tags and list terminator.
const QH_TYPE: u32 = 1 << 1;
const LIST_END: u32 = 1;

// ---------------------------------------------------------------------------
// Driver memory layout
// ---------------------------------------------------------------------------

const PAGE_BYTES: usize = 4096;
const DMA_PAGE: usize = PAGE_BYTES;

// One queue-head page: dword offsets of the async head, the async work QH and
// the periodic interrupt QH. Queue heads are 32-byte aligned and spaced for
// the 64-bit addressing layout (17 dwords rounded up to 24, i.e. 96 bytes):
// the high buffer-pointer dwords exist whenever HCCPARAMS advertises 64-bit
// addressing and must never overlap the next queue head.
const QH_ASYNC_HEAD_DWORD: usize = 0;
const QH_ASYNC_WORK_DWORD: usize = 24;
const QH_INTERRUPT_DWORD: usize = 48;

// One qTD page: the interrupt qTD is permanent, the control qTDs are reused
// for every synchronous control transfer. Each qTD occupies the 64-bit layout
// (13 dwords) rounded up to a 32-byte boundary (16 dwords).
const QTD_DWORDS: usize = 16;
const QTD_INTERRUPT: usize = 0;
const QTD_SETUP: usize = 1;
const QTD_DATA: usize = 2;
const QTD_STATUS: usize = 3;

const PERIODIC_ENTRIES: usize = 1024;

// Data page layout (coherent bounce buffers for all DMA payloads).
const DATA_CTRL_OFFSET: usize = 0;
const DATA_CTRL_BYTES: usize = 256;
const DATA_KBD_OFFSET: usize = 256;
const KBD_REPORT_LEN: usize = 8;
const DATA_SETUP_OFFSET: usize = 512;

const MAX_USB_ADDRESS: u8 = 127;
const CONTROL_MAXPACKET: u32 = 64;
const TRANSFER_SPINS: usize = 2_000_000;

/// Direction of the data stage of a control transfer.
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum DataDirection {
    In,
    Out,
    None,
}

/// HID boot keyboard state living on the periodic schedule.
#[derive(Copy, Clone)]
#[allow(dead_code)]
struct KbdDevice {
    active: bool,
    addr: u8,
    ep_addr: u8,
    mps: u16,
    qh: *mut u32,
    qtd: *mut u32,
    qtd_phys: u64,
    report: *mut u8,
    report_phys: u64,
    prev_keys: [u8; 6],
    repeat_key: u8,
    repeat_tick: u64,
}

impl KbdDevice {
    const fn empty() -> Self {
        Self {
            active: false,
            addr: 0,
            ep_addr: 0,
            mps: 8,
            qh: core::ptr::null_mut(),
            qtd: core::ptr::null_mut(),
            qtd_phys: 0,
            report: core::ptr::null_mut(),
            report_phys: 0,
            prev_keys: [0; 6],
            repeat_key: 0,
            repeat_tick: 0,
        }
    }
}

/// EHCI host controller state.
pub struct EhciController {
    /// MMIO base address (PCI BAR0).
    pub cap_base: usize,
    /// Operational register base (`cap_base + CAPLENGTH`).
    pub op_base: usize,
    /// EHCI interface version from HCIVERSION.
    pub version: u16,
    /// Whether the controller was reset and started successfully.
    pub is_ready: bool,
    /// Number of root ports reported by HCSPARAMS.
    pub n_ports: u8,
    /// Root ports that had a device connected when the bus was scanned.
    pub active_ports: u8,
    /// Whether the controller implements per-port power switching.
    ppc: bool,
    /// Whether the controller is running (enables FRINDEX-based delays).
    running: bool,
    /// Next USB address to assign during enumeration.
    next_addr: u8,
    qh_pool: *mut u32,
    qh_pool_phys: u64,
    qtd_pool: *mut u32,
    qtd_pool_phys: u64,
    periodic: *mut u32,
    periodic_phys: u64,
    data: *mut u8,
    data_phys: u64,
    async_head: *mut u32,
    async_head_phys: u64,
    async_qh: *mut u32,
    async_qh_phys: u64,
    int_qh: *mut u32,
    int_qh_phys: u64,
    kbd: KbdDevice,
}

// The controller owns raw DMA pointers; access is serialized by the spinlock.
unsafe impl Send for EhciController {}

impl EhciController {
    pub const fn new() -> Self {
        Self {
            cap_base: 0,
            op_base: 0,
            version: 0,
            is_ready: false,
            n_ports: 0,
            active_ports: 0,
            ppc: false,
            running: false,
            next_addr: 1,
            qh_pool: core::ptr::null_mut(),
            qh_pool_phys: 0,
            qtd_pool: core::ptr::null_mut(),
            qtd_pool_phys: 0,
            periodic: core::ptr::null_mut(),
            periodic_phys: 0,
            data: core::ptr::null_mut(),
            data_phys: 0,
            async_head: core::ptr::null_mut(),
            async_head_phys: 0,
            async_qh: core::ptr::null_mut(),
            async_qh_phys: 0,
            int_qh: core::ptr::null_mut(),
            int_qh_phys: 0,
            kbd: KbdDevice::empty(),
        }
    }

    // -- MMIO access --------------------------------------------------------

    #[inline]
    unsafe fn read_cap32(&self, reg: usize) -> u32 {
        core::ptr::read_volatile((self.cap_base + reg) as *const u32)
    }

    #[inline]
    unsafe fn read_cap16(&self, reg: usize) -> u16 {
        core::ptr::read_volatile((self.cap_base + reg) as *const u16)
    }

    #[inline]
    unsafe fn read_op32(&self, reg: usize) -> u32 {
        core::ptr::read_volatile((self.op_base + reg) as *const u32)
    }

    #[inline]
    unsafe fn write_op32(&self, reg: usize, value: u32) {
        core::ptr::write_volatile((self.op_base + reg) as *mut u32, value);
    }

    /// Poll a register until `(value & mask) == done`, with a bounded count.
    unsafe fn handshake(
        &self,
        reg: usize,
        mask: u32,
        done: u32,
        limit: u32,
    ) -> Result<(), &'static str> {
        for _ in 0..limit {
            let value = self.read_op32(reg);
            if value == u32::MAX {
                return Err("EHCI controller stopped responding");
            }
            if value & mask == done {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("EHCI register handshake timed out")
    }

    /// Busy-wait for `ms` milliseconds. Uses FRINDEX once the controller runs;
    /// before that it falls back to a bounded spin loop.
    unsafe fn delay_ms(&self, ms: u32) {
        if !self.running {
            for _ in 0..ms.saturating_mul(10_000) {
                core::hint::spin_loop();
            }
            return;
        }
        let mut last = self.read_op32(OP_FRINDEX) >> 3;
        let mut elapsed = 0u32;
        let limit = ms.saturating_mul(500_000).max(100_000);
        for _ in 0..limit {
            if elapsed >= ms {
                return;
            }
            let now = self.read_op32(OP_FRINDEX) >> 3;
            if now != last {
                elapsed += now.wrapping_sub(last) & 0x7FF;
                last = now;
            }
            core::hint::spin_loop();
        }
    }

    // -- Initialization -----------------------------------------------------

    fn init_hw(&mut self, dev: &PciDevice, bar0: u64) -> Result<(), &'static str> {
        if self.is_ready {
            return Ok(());
        }
        if bar0 == 0 || bar0 > u64::from(u32::MAX) {
            return Err("EHCI requires a 32-bit MMIO BAR");
        }
        self.cap_base = bar0 as usize;

        unsafe {
            let caplength = usize::from(core::ptr::read_volatile(self.cap_base as *const u8));
            if caplength < 8 || caplength + OP_PORTSC > MMIO_WINDOW {
                return Err("Invalid EHCI capability length");
            }
            self.op_base = self.cap_base + caplength;
            self.version = self.read_cap16(CAP_HCIVERSION);

            let hcs_params = self.read_cap32(CAP_HCSPARAMS);
            self.n_ports = ((hcs_params & 0xF) as u8).min(15);
            self.ppc = (hcs_params & (1 << 4)) != 0;
            if self.n_ports == 0 {
                return Err("EHCI reports no root ports");
            }
            if caplength + OP_PORTSC + usize::from(self.n_ports) * 4 > MMIO_WINDOW {
                return Err("EHCI port registers exceed the mapped MMIO window");
            }

            // Force the BIOS out and take OS ownership of the controller.
            self.handoff_legacy(dev);

            // Section 4.1: halt the controller, then reset it.
            let mut command = self.read_op32(OP_USBCMD);
            command &= !(CMD_RUN | CMD_PSE | CMD_ASE | CMD_IAAD);
            self.write_op32(OP_USBCMD, command);
            self.write_op32(OP_USBINTR, 0);
            self.handshake(OP_USBSTS, STS_HALTED, STS_HALTED, 100_000)?;

            self.write_op32(OP_USBCMD, command | CMD_RESET);
            self.handshake(OP_USBCMD, CMD_RESET, 0, 500_000)?;
            self.write_op32(OP_USBSTS, STS_RWC);

            self.alloc_schedules()?;

            // Program the schedule bases before enabling either schedule.
            self.write_op32(OP_CTRLDSSEGMENT, 0);
            self.write_op32(OP_PERIODICLISTBASE, dma32(self.periodic_phys)?);
            self.write_op32(OP_ASYNCLISTADDR, dma32(self.async_head_phys)?);
            self.write_op32(OP_USBINTR, 0);
            self.write_op32(OP_USBCMD, CMD_ITC_1MS | CMD_RUN);
            self.running = true;
            self.handshake(OP_USBSTS, STS_HALTED, 0, 100_000)?;

            // Route all root ports from the companion controllers to EHCI.
            self.write_op32(OP_CONFIGFLAG, 1);
            self.delay_ms(5);
            self.write_op32(OP_USBCMD, CMD_ITC_1MS | CMD_RUN | CMD_PSE | CMD_ASE);
            self.handshake(OP_USBSTS, STS_ASS | STS_PSS, STS_ASS | STS_PSS, 100_000)?;

            self.is_ready = true;
            self.power_ports();
            self.enumerate_ports();
        }

        Ok(())
    }

    /// Walk the EHCI extended capability list and take ownership from the
    /// BIOS (USBLEGSUP semaphores, EHCI 1.0 section 5.1).
    unsafe fn handoff_legacy(&mut self, dev: &PciDevice) {
        let hcc_params = self.read_cap32(CAP_HCCPARAMS);
        let mut offset = ((hcc_params >> 8) & 0xFF) as u8;
        let mut guard = 0u32;

        while offset != 0 && guard < 48 {
            guard += 1;
            let cap = pci::read_config_u32(dev.bus, dev.slot, dev.func, offset);
            match cap & 0xFF {
                0x01 => self.take_legacy_ownership(dev, offset, cap),
                0x00 => break,
                _ => {}
            }
            let next = ((cap >> 8) & 0xFF) as u8;
            if next == offset {
                break;
            }
            offset = next;
        }
    }

    unsafe fn take_legacy_ownership(&mut self, dev: &PciDevice, offset: u8, mut cap: u32) {
        const BIOS_SEMAPHORE: u32 = 1 << 16;
        const OS_SEMAPHORE: u32 = 1 << 24;

        let mut handoff_tried = false;
        if cap & BIOS_SEMAPHORE != 0 {
            handoff_tried = true;
            // Request ownership; the BIOS is expected to clear its semaphore.
            let value = pci::read_config_u32(dev.bus, dev.slot, dev.func, offset);
            pci::write_config_u32(dev.bus, dev.slot, dev.func, offset, value | OS_SEMAPHORE);
            // Give the BIOS up to ~1 s (bounded spin) to release the semaphore.
            for _ in 0..100 {
                cap = pci::read_config_u32(dev.bus, dev.slot, dev.func, offset);
                if cap & BIOS_SEMAPHORE == 0 {
                    break;
                }
                for _ in 0..100_000 {
                    core::hint::spin_loop();
                }
            }
        }

        if cap & BIOS_SEMAPHORE != 0 {
            // Buggy BIOS: force the semaphore closed and hope nothing breaks.
            let value = pci::read_config_u32(dev.bus, dev.slot, dev.func, offset);
            pci::write_config_u32(dev.bus, dev.slot, dev.func, offset, value & !BIOS_SEMAPHORE);
            serial::println("USB: EHCI BIOS handoff timed out, forcing ownership");
        }

        // Disable EHCI SMI generation (USBLEGCTLSTS).
        if offset <= 0xFB {
            pci::write_config_u32(dev.bus, dev.slot, dev.func, offset + 4, 0);
        }

        if handoff_tried {
            // The BIOS may have left ports routed to the companions.
            self.write_op32(OP_CONFIGFLAG, 0);
        }
    }

    /// Allocate and initialize the async queue head ring, the periodic frame
    /// list and the DMA bounce page, releasing everything on failure.
    unsafe fn alloc_schedules(&mut self) -> Result<(), &'static str> {
        let result = self.alloc_schedules_inner();
        if result.is_err() {
            self.release_schedules();
        }
        result
    }

    unsafe fn alloc_schedules_inner(&mut self) -> Result<(), &'static str> {
        let (qh_ptr, qh_phys) =
            alloc_coherent(DMA_PAGE).ok_or("EHCI: out of memory for queue heads")?;
        self.qh_pool = qh_ptr as *mut u32;
        self.qh_pool_phys = qh_phys;

        let (qtd_ptr, qtd_phys) =
            alloc_coherent(DMA_PAGE).ok_or("EHCI: out of memory for transfer descriptors")?;
        self.qtd_pool = qtd_ptr as *mut u32;
        self.qtd_pool_phys = qtd_phys;

        let (periodic_ptr, periodic_phys) =
            alloc_coherent(PERIODIC_ENTRIES * 4).ok_or("EHCI: out of memory for frame list")?;
        self.periodic = periodic_ptr as *mut u32;
        self.periodic_phys = periodic_phys;

        let (data_ptr, data_phys) =
            alloc_coherent(DMA_PAGE).ok_or("EHCI: out of memory for DMA buffers")?;
        self.data = data_ptr;
        self.data_phys = data_phys;

        if self.qh_pool_phys > u64::from(u32::MAX)
            || self.qtd_pool_phys > u64::from(u32::MAX)
            || self.periodic_phys > u64::from(u32::MAX)
            || self.data_phys > u64::from(u32::MAX)
        {
            return Err("EHCI DMA memory above 4 GB");
        }

        self.async_head = self.qh_pool.add(QH_ASYNC_HEAD_DWORD);
        self.async_head_phys = self.qh_pool_phys + (QH_ASYNC_HEAD_DWORD * 4) as u64;
        self.async_qh = self.qh_pool.add(QH_ASYNC_WORK_DWORD);
        self.async_qh_phys = self.qh_pool_phys + (QH_ASYNC_WORK_DWORD * 4) as u64;
        self.int_qh = self.qh_pool.add(QH_INTERRUPT_DWORD);
        self.int_qh_phys = self.qh_pool_phys + (QH_INTERRUPT_DWORD * 4) as u64;

        // Async ring: head (H bit set) <-> work QH. ASYNCLISTADDR points at the
        // head so the reclamation list always has a stable anchor.
        dma_write32(
            self.async_head,
            QH_HLP,
            dma32(self.async_qh_phys)? | QH_TYPE,
        );
        dma_write32(self.async_head, QH_EPCHAR, QH_HEAD);
        dma_write32(self.async_head, QH_EPCAP, 0);
        dma_write32(self.async_head, QH_CURRENT, 0);
        dma_write32(self.async_head, QH_NEXT_QTD, LIST_END);
        dma_write32(self.async_head, QH_ALT_QTD, LIST_END);
        dma_write32(self.async_head, QH_TOKEN, QTD_HALT);

        dma_write32(
            self.async_qh,
            QH_HLP,
            dma32(self.async_head_phys)? | QH_TYPE,
        );
        dma_write32(self.async_qh, QH_EPCHAR, 0);
        dma_write32(self.async_qh, QH_EPCAP, 0);
        dma_write32(self.async_qh, QH_CURRENT, 0);
        dma_write32(self.async_qh, QH_NEXT_QTD, LIST_END);
        dma_write32(self.async_qh, QH_ALT_QTD, LIST_END);
        dma_write32(self.async_qh, QH_TOKEN, QTD_HALT);

        // Periodic schedule: empty frame list entries are terminators.
        for index in 0..PERIODIC_ENTRIES {
            core::ptr::write_volatile(self.periodic.add(index), LIST_END);
        }
        dma_barrier();
        Ok(())
    }

    unsafe fn release_schedules(&mut self) {
        if !self.qh_pool.is_null() {
            free_coherent(self.qh_pool as *mut u8, DMA_PAGE);
            self.qh_pool = core::ptr::null_mut();
        }
        if !self.qtd_pool.is_null() {
            free_coherent(self.qtd_pool as *mut u8, DMA_PAGE);
            self.qtd_pool = core::ptr::null_mut();
        }
        if !self.periodic.is_null() {
            free_coherent(self.periodic as *mut u8, PERIODIC_ENTRIES * 4);
            self.periodic = core::ptr::null_mut();
        }
        if !self.data.is_null() {
            free_coherent(self.data, DMA_PAGE);
            self.data = core::ptr::null_mut();
        }
    }

    // -- Ports --------------------------------------------------------------

    unsafe fn power_ports(&mut self) {
        if !self.ppc {
            return;
        }
        for port in 0..usize::from(self.n_ports) {
            let reg = OP_PORTSC + port * 4;
            let status = self.read_op32(reg);
            if status & PORT_PP == 0 {
                self.write_op32(reg, (status & !PORT_RWC) | PORT_PP);
            }
        }
        // EHCI 1.0, 2.3.9: power-on to power-good is at most 20 ms.
        self.delay_ms(20);
    }

    unsafe fn enumerate_ports(&mut self) {
        self.active_ports = 0;
        for port in 0..usize::from(self.n_ports) {
            let status = self.read_op32(OP_PORTSC + port * 4);
            if status & PORT_CCS == 0 {
                continue;
            }
            if status & PORT_OWNER != 0 {
                // The companion controller owns this port; EHCI only gets it
                // back after a disconnect (EHCI 1.0, section 4.2.2).
                continue;
            }
            self.active_ports = self.active_ports.saturating_add(1);
            if let Err(reason) = self.enumerate_port(port) {
                serial::print("USB: EHCI port ");
                serial::print_u64(port as u64 + 1);
                serial::print(": ");
                serial::println(reason);
            }
        }
    }

    /// Reset a root port and leave it enabled for high-speed traffic.
    unsafe fn port_reset(&mut self, port: usize) -> Result<(), &'static str> {
        let reg = OP_PORTSC + port * 4;
        let mut status = self.read_op32(reg);
        if status & PORT_CCS == 0 {
            return Err("no device connected");
        }

        if self.ppc && status & PORT_PP == 0 {
            self.write_op32(reg, (status & !PORT_RWC) | PORT_PP);
            self.delay_ms(20);
            status = self.read_op32(reg);
        }

        // A low-speed device belongs to the companion controller.
        if status & PORT_PE == 0 && status & PORT_LS_MASK == PORT_LS_K {
            self.write_op32(reg, (status & !PORT_RWC) | PORT_OWNER);
            return Err("low-speed device handed to companion controller");
        }

        // Drive reset for the 50 ms required by the USB 2.0 specification.
        self.write_op32(
            reg,
            (status & !(PORT_RWC | PORT_PE | PORT_OWNER)) | PORT_RESET,
        );
        self.delay_ms(50);

        // Complete the reset: software must clear PORT_RESET.
        status = self.read_op32(reg);
        self.write_op32(reg, status & !(PORT_RWC | PORT_RESET));
        for _ in 0..10_000 {
            status = self.read_op32(reg);
            if status & PORT_RESET == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        if status & PORT_RESET != 0 {
            return Err("port reset timed out");
        }
        if status & PORT_CCS == 0 {
            return Err("device disconnected during reset");
        }
        if status & PORT_PE == 0 {
            // Full-speed device: let the companion controller own it.
            self.write_op32(reg, (status & !PORT_RWC) | PORT_OWNER);
            return Err("full-speed device handed to companion controller");
        }

        // Acknowledge the reset/change bits and let the port settle.
        self.write_op32(reg, (status & !PORT_RWC) | PORT_RWC);
        self.delay_ms(2);
        Ok(())
    }

    unsafe fn enumerate_port(&mut self, port: usize) -> Result<(), &'static str> {
        self.port_reset(port)?;

        let addr = self.next_addr;
        if addr == 0 || addr > MAX_USB_ADDRESS {
            return Err("USB address space exhausted");
        }

        // Read the device descriptor header at address 0.
        let mut header = [0u8; 8];
        let got = self.control_in(0, 0x80, 6, 0x0100, 0, &mut header)?;
        if got < 8 {
            return Err("short USB device descriptor");
        }

        // Assign a unique address, then give the device its 2 ms recovery.
        self.control_no_data(0, 0x00, 5, u16::from(addr), 0)?;
        self.delay_ms(2);
        self.next_addr = self.next_addr.saturating_add(1);

        let mut device = [0u8; 18];
        let got = self.control_in(addr, 0x80, 6, 0x0100, 0, &mut device)?;
        if got < 18 {
            return Err("short USB device descriptor");
        }

        // Configuration descriptor header, then the complete descriptor.
        let mut cfg_header = [0u8; 9];
        let got = self.control_in(addr, 0x80, 6, 0x0200, 0, &mut cfg_header)?;
        if got < 9 {
            return Err("short USB configuration descriptor");
        }
        let total = usize::from(u16::from_le_bytes([cfg_header[2], cfg_header[3]]));
        if total < 9 {
            return Err("invalid USB configuration descriptor length");
        }
        let total = total.min(DATA_CTRL_BYTES);

        let mut config = [0u8; DATA_CTRL_BYTES];
        let got = self.control_in(addr, 0x80, 6, 0x0200, 0, &mut config[..total])?;
        let config = &config[..got.min(total)];

        let config_value = config.get(5).copied().unwrap_or(0);
        let mut interface = 0u8;
        let mut keyboard_interface = false;
        let mut keyboard_endpoint: Option<(u8, u8, u16, u8)> = None;
        let mut is_hub = false;

        // Walk the descriptor chain, validating every length before use.
        let mut offset = usize::from(config.first().copied().unwrap_or(9));
        while offset + 2 <= config.len() {
            let length = usize::from(config[offset]);
            if length < 2 || offset + length > config.len() {
                break;
            }
            match config[offset + 1] {
                4 if length >= 9 => {
                    interface = config[offset + 2];
                    let class = config[offset + 5];
                    let subclass = config[offset + 6];
                    let protocol = config[offset + 7];
                    is_hub = class == 9;
                    // HID class, boot subclass, keyboard protocol.
                    keyboard_interface = class == 3 && subclass == 1 && protocol == 1;
                }
                5 if length >= 7 => {
                    let ep_addr = config[offset + 2];
                    let attributes = config[offset + 3] & 0x03;
                    let mps = u16::from_le_bytes([config[offset + 4], config[offset + 5]]) & 0x07FF;
                    let interval = config[offset + 6];
                    if keyboard_interface
                        && keyboard_endpoint.is_none()
                        && ep_addr & 0x80 != 0
                        && attributes == 3
                    {
                        keyboard_endpoint = Some((interface, ep_addr, mps.max(1), interval.max(1)));
                    }
                }
                _ => {}
            }
            offset += length;
        }

        if is_hub {
            serial::println(
                "USB: EHCI hub found but hub/split-transaction support is not implemented",
            );
            return Ok(());
        }

        if let Some((iface, ep_addr, mps, interval)) = keyboard_endpoint {
            if self.kbd.active {
                serial::println("USB: EHCI additional HID keyboard ignored (one supported)");
                return Ok(());
            }
            self.control_no_data(addr, 0x00, 9, u16::from(config_value), 0)?;
            self.configure_kbd(addr, iface, ep_addr, mps, interval)?;
            serial::print("USB: EHCI HID boot keyboard ready on address ");
            serial::print_u64(u64::from(addr));
            serial::print(" (port ");
            serial::print_u64(port as u64 + 1);
            serial::println(")");
            return Ok(());
        }

        serial::print("USB: EHCI high-speed device at address ");
        serial::print_u64(u64::from(addr));
        serial::println(" has no supported interface");
        Ok(())
    }

    // -- Control transfers --------------------------------------------------

    unsafe fn control_in(
        &mut self,
        addr: u8,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        buffer: &mut [u8],
    ) -> Result<usize, &'static str> {
        let length = buffer.len().min(usize::from(u16::MAX)) as u16;
        let setup = [
            request_type,
            request,
            (value & 0xFF) as u8,
            (value >> 8) as u8,
            (index & 0xFF) as u8,
            (index >> 8) as u8,
            (length & 0xFF) as u8,
            (length >> 8) as u8,
        ];
        self.control_transfer_locked(addr, setup, buffer, DataDirection::In)
    }

    unsafe fn control_no_data(
        &mut self,
        addr: u8,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
    ) -> Result<(), &'static str> {
        let setup = [
            request_type,
            request,
            (value & 0xFF) as u8,
            (value >> 8) as u8,
            (index & 0xFF) as u8,
            (index >> 8) as u8,
            0,
            0,
        ];
        self.control_transfer_locked(addr, setup, &mut [], DataDirection::None)
            .map(|_| ())
    }

    /// Execute one control transfer on the async schedule and wait for the
    /// status qTD to complete.
    unsafe fn control_transfer_locked(
        &mut self,
        addr: u8,
        setup: [u8; 8],
        data: &mut [u8],
        dir: DataDirection,
    ) -> Result<usize, &'static str> {
        if !self.is_ready {
            return Err("EHCI controller is not ready");
        }
        if addr > MAX_USB_ADDRESS {
            return Err("invalid USB device address");
        }

        let w_length = usize::from(u16::from_le_bytes([setup[6], setup[7]]));
        let setup_in = setup[0] & 0x80 != 0;
        let length = if w_length == 0 {
            0
        } else {
            if data.len() < w_length {
                return Err("control data buffer too small");
            }
            if w_length > DATA_CTRL_BYTES {
                return Err("control transfer exceeds the DMA bounce buffer");
            }
            if dir == DataDirection::None {
                return Err("control transfer direction missing");
            }
            if (dir == DataDirection::In) != setup_in {
                return Err("control direction does not match the SETUP packet");
            }
            w_length
        };

        // Stage the SETUP packet and any OUT payload in coherent DMA memory.
        core::ptr::copy_nonoverlapping(
            setup.as_ptr(),
            self.data.add(DATA_SETUP_OFFSET),
            setup.len(),
        );
        if length > 0 && dir == DataDirection::Out {
            core::ptr::copy_nonoverlapping(data.as_ptr(), self.data.add(DATA_CTRL_OFFSET), length);
        }
        dma_barrier();

        let setup_qtd = self.qtd(QTD_SETUP);
        let data_qtd = self.qtd(QTD_DATA);
        let status_qtd = self.qtd(QTD_STATUS);

        let setup_dma = self.data_phys + DATA_SETUP_OFFSET as u64;
        if length > 0 {
            qtd_fill(
                setup_qtd.0,
                dma32(data_qtd.1)?,
                LIST_END,
                qtd_token(PID_SETUP, false, 8, 3, false),
                setup_dma,
                8,
            )?;
            let data_pid = match dir {
                DataDirection::In => PID_IN,
                _ => PID_OUT,
            };
            qtd_fill(
                data_qtd.0,
                dma32(status_qtd.1)?,
                LIST_END,
                qtd_token(data_pid, true, length, 3, false),
                self.data_phys,
                length,
            )?;
            let status_pid = if dir == DataDirection::In {
                PID_OUT
            } else {
                PID_IN
            };
            qtd_fill(
                status_qtd.0,
                LIST_END,
                LIST_END,
                qtd_token(status_pid, true, 0, 3, true),
                0,
                0,
            )?;
        } else {
            qtd_fill(
                setup_qtd.0,
                dma32(data_qtd.1)?,
                LIST_END,
                qtd_token(PID_SETUP, false, 8, 3, false),
                setup_dma,
                8,
            )?;
            qtd_fill(
                data_qtd.0,
                LIST_END,
                LIST_END,
                qtd_token(PID_IN, true, 0, 3, true),
                0,
                0,
            )?;
        }
        dma_barrier();

        // High-speed control endpoints always use a 64-byte max packet and
        // take the data toggle from the qTDs (DTC set).
        self.async_prepare(
            u32::from(addr)
                | (QH_EPS_HIGH << QH_EPS_SHIFT)
                | (4 << QH_RL_SHIFT)
                | (CONTROL_MAXPACKET << QH_MAXPKT_SHIFT)
                | QH_DTC,
            1 << QH_MULT_SHIFT,
        );
        self.async_start(setup_qtd.1, 0)?;

        let last_qtd = if length > 0 { status_qtd.0 } else { data_qtd.0 };
        let last_token = match self.async_wait(last_qtd, TRANSFER_SPINS) {
            Ok(token) => token,
            Err(reason) => {
                self.async_stop();
                return Err(reason);
            }
        };

        let mut failed = last_token & QTD_ERRORS != 0;
        if qtd_failed(setup_qtd.0) || qtd_failed(last_qtd) {
            failed = true;
        }
        if length > 0 && qtd_failed(data_qtd.0) {
            failed = true;
        }
        let transferred = if length > 0 {
            let token = dma_read32(data_qtd.0, QTD_TOKEN);
            let residual = ((token & QTD_LEN_MASK) >> QTD_LEN_SHIFT) as usize;
            length.saturating_sub(residual)
        } else {
            0
        };

        self.async_stop();

        if failed {
            return Err("EHCI control transfer failed");
        }
        if length > 0 && dir == DataDirection::In {
            core::ptr::copy_nonoverlapping(
                self.data.add(DATA_CTRL_OFFSET),
                data.as_mut_ptr(),
                transferred.min(data.len()),
            );
        }
        Ok(transferred)
    }

    // -- Async queue helpers ------------------------------------------------

    /// Pointer and physical address of a qTD slot in the qTD page.
    unsafe fn qtd(&self, index: usize) -> (*mut u32, u64) {
        let dword = index * QTD_DWORDS;
        (
            self.qtd_pool.add(dword),
            self.qtd_pool_phys + (dword * 4) as u64,
        )
    }

    /// Program a work queue head for the next transfer.
    unsafe fn async_prepare(&mut self, epchar: u32, epcap: u32) {
        let qh = self.async_qh;
        dma_write32(qh, QH_EPCHAR, epchar);
        dma_write32(qh, QH_EPCAP, epcap);
        dma_write32(qh, QH_CURRENT, 0);
        for field in QH_BUF..=QH_BUF_HI_LAST {
            dma_write32(qh, field, 0);
        }
        dma_write32(qh, QH_ALT_QTD, LIST_END);
        dma_write32(qh, QH_NEXT_QTD, LIST_END);
        dma_write32(qh, QH_TOKEN, QTD_HALT);
        dma_barrier();
    }

    unsafe fn async_start(
        &mut self,
        first_qtd_phys: u64,
        token_value: u32,
    ) -> Result<(), &'static str> {
        let qh = self.async_qh;
        dma_write32(qh, QH_ALT_QTD, LIST_END);
        dma_write32(qh, QH_NEXT_QTD, dma32(first_qtd_phys)?);
        dma_barrier();
        dma_write32(qh, QH_TOKEN, token_value);
        dma_barrier();
        Ok(())
    }

    unsafe fn async_stop(&mut self) {
        let qh = self.async_qh;
        dma_write32(qh, QH_NEXT_QTD, LIST_END);
        dma_write32(qh, QH_ALT_QTD, LIST_END);
        dma_barrier();
        dma_write32(qh, QH_TOKEN, QTD_HALT);
        dma_barrier();
    }

    /// Wait until `last_qtd` is inactive or the queue head halts.
    unsafe fn async_wait(&mut self, last_qtd: *mut u32, limit: usize) -> Result<u32, &'static str> {
        let qh = self.async_qh;
        for _ in 0..limit {
            let token = dma_read32(last_qtd, QTD_TOKEN);
            if token & QTD_ACTIVE == 0 {
                return Ok(token);
            }
            let qh_token = dma_read32(qh, QH_TOKEN);
            if qh_token & (QTD_HALT | QTD_ACTIVE) == QTD_HALT {
                return Ok(qh_token);
            }
            core::hint::spin_loop();
        }
        if self.read_op32(OP_USBSTS) & STS_HSE != 0 {
            Err("EHCI host system error")
        } else {
            Err("EHCI transfer timed out")
        }
    }

    // -- Interrupt IN -------------------------------------------------------

    /// One-shot interrupt IN transfer on the async schedule.
    unsafe fn interrupt_in_locked(
        &mut self,
        addr: u8,
        ep_addr: u8,
        mps: u16,
        data: &mut [u8],
    ) -> Result<usize, &'static str> {
        if !self.is_ready {
            return Err("EHCI controller is not ready");
        }
        let ep_num = ep_addr & 0x0F;
        if ep_num == 0 || ep_addr & 0x80 == 0 {
            return Err("not an interrupt IN endpoint");
        }
        if data.is_empty() || data.len() > DATA_CTRL_BYTES {
            return Err("invalid interrupt transfer buffer");
        }
        let mps = mps.clamp(1, 1024);
        let length = data.len().min(usize::from(mps));

        let qtd = self.qtd(QTD_SETUP);
        qtd_fill(
            qtd.0,
            LIST_END,
            LIST_END,
            qtd_token(PID_IN, false, length, 3, true),
            self.data_phys,
            length,
        )?;
        dma_barrier();

        let toggle = dma_read32(self.async_qh, QH_TOKEN) & QTD_TOGGLE;
        self.async_prepare(
            u32::from(addr)
                | (u32::from(ep_num) << QH_EP_SHIFT)
                | (QH_EPS_HIGH << QH_EPS_SHIFT)
                | (u32::from(mps) << QH_MAXPKT_SHIFT)
                | (4 << QH_RL_SHIFT),
            1 << QH_MULT_SHIFT,
        );
        self.async_start(qtd.1, toggle)?;

        let last_token = match self.async_wait(qtd.0, TRANSFER_SPINS) {
            Ok(token) => token,
            Err(reason) => {
                self.async_stop();
                return Err(reason);
            }
        };
        let mut failed = last_token & QTD_ERRORS != 0;
        if qtd_failed(qtd.0) {
            failed = true;
        }
        let token = dma_read32(qtd.0, QTD_TOKEN);
        let residual = ((token & QTD_LEN_MASK) >> QTD_LEN_SHIFT) as usize;
        let transferred = length.saturating_sub(residual.min(length));

        let toggle_after = dma_read32(self.async_qh, QH_TOKEN) & QTD_TOGGLE;
        self.async_stop();
        // Keep the endpoint toggle across one-shot calls.
        dma_write32(self.async_qh, QH_TOKEN, toggle_after | QTD_HALT);

        if failed {
            return Err("EHCI interrupt transfer failed");
        }
        core::ptr::copy_nonoverlapping(self.data, data.as_mut_ptr(), transferred.min(data.len()));
        Ok(transferred)
    }

    // -- HID boot keyboard --------------------------------------------------

    unsafe fn configure_kbd(
        &mut self,
        addr: u8,
        interface: u8,
        ep_addr: u8,
        mps: u16,
        interval: u8,
    ) -> Result<(), &'static str> {
        // Put the HID interface into boot protocol mode; SET_IDLE is best
        // effort because boot keyboards keep working without it.
        self.control_no_data(addr, 0x21, 0x0B, 0, u16::from(interface))?;
        let _ = self.control_no_data(addr, 0x21, 0x0A, 0, u16::from(interface));

        let qh = self.int_qh;
        let ep_num = u32::from(ep_addr & 0x0F);
        let mps = mps.clamp(1, 1024);
        dma_write32(qh, QH_HLP, LIST_END);
        dma_write32(
            qh,
            QH_EPCHAR,
            u32::from(addr)
                | (ep_num << QH_EP_SHIFT)
                | (QH_EPS_HIGH << QH_EPS_SHIFT)
                | (u32::from(mps) << QH_MAXPKT_SHIFT),
        );
        // Mult = 1, S-mask = uframe 0.
        dma_write32(qh, QH_EPCAP, (1 << QH_MULT_SHIFT) | 1);
        dma_write32(qh, QH_CURRENT, 0);
        dma_write32(qh, QH_ALT_QTD, LIST_END);
        dma_write32(qh, QH_NEXT_QTD, LIST_END);
        dma_write32(qh, QH_TOKEN, 0);
        dma_barrier();

        self.kbd = KbdDevice {
            active: true,
            addr,
            ep_addr,
            mps,
            qh,
            qtd: self.qtd(QTD_INTERRUPT).0,
            qtd_phys: self.qtd(QTD_INTERRUPT).1,
            report: self.data.add(DATA_KBD_OFFSET),
            report_phys: self.data_phys + DATA_KBD_OFFSET as u64,
            prev_keys: [0; 6],
            repeat_key: 0,
            repeat_tick: 0,
        };
        self.arm_kbd_qtd()?;
        self.program_periodic(self.int_qh_phys, interval);
        Ok(())
    }

    /// Arm the persistent interrupt qTD and let the queue head fetch it.
    unsafe fn arm_kbd_qtd(&mut self) -> Result<(), &'static str> {
        if !self.kbd.active {
            return Ok(());
        }
        qtd_fill(
            self.kbd.qtd,
            LIST_END,
            LIST_END,
            qtd_token(PID_IN, false, KBD_REPORT_LEN, 3, true),
            self.kbd.report_phys,
            KBD_REPORT_LEN,
        )?;
        dma_barrier();

        let qh = self.kbd.qh;
        // DTC is clear for interrupt endpoints: the queue head owns the
        // data toggle, so preserve it across re-arms.
        let toggle = dma_read32(qh, QH_TOKEN) & QTD_TOGGLE;
        dma_write32(qh, QH_ALT_QTD, LIST_END);
        dma_write32(qh, QH_NEXT_QTD, dma32(self.kbd.qtd_phys)?);
        dma_barrier();
        dma_write32(qh, QH_TOKEN, toggle);
        dma_barrier();
        Ok(())
    }

    /// Link the interrupt queue head into the frame list at `interval`.
    unsafe fn program_periodic(&mut self, qh_phys: u64, interval: u8) {
        let uframes = 1usize << (interval.clamp(1, 16) - 1);
        let step = (uframes / 8).max(1).min(PERIODIC_ENTRIES);
        for index in (0..PERIODIC_ENTRIES).step_by(step) {
            core::ptr::write_volatile(self.periodic.add(index), (qh_phys as u32) | QH_TYPE);
        }
        dma_barrier();
    }

    /// Service the keyboard interrupt endpoint if its qTD completed.
    unsafe fn poll_kbd(&mut self) {
        if !self.kbd.active {
            return;
        }
        let token = dma_read32(self.kbd.qtd, QTD_TOKEN);
        if token & QTD_ACTIVE != 0 {
            return;
        }

        if token & QTD_ERRORS == 0 {
            let residual = ((token & QTD_LEN_MASK) >> QTD_LEN_SHIFT) as usize;
            let got = KBD_REPORT_LEN.saturating_sub(residual.min(KBD_REPORT_LEN));
            if got > 0 {
                let mut report = [0u8; KBD_REPORT_LEN];
                core::ptr::copy_nonoverlapping(self.kbd.report, report.as_mut_ptr(), got);
                process_hid_report(&mut self.kbd, &report);
            }
        }
        let _ = self.arm_kbd_qtd();
    }
}

// ---------------------------------------------------------------------------
// DMA helpers
// ---------------------------------------------------------------------------

#[inline]
fn dma_barrier() {
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
}

#[inline]
unsafe fn dma_read32(base: *mut u32, index: usize) -> u32 {
    core::ptr::read_volatile(base.add(index))
}

#[inline]
unsafe fn dma_write32(base: *mut u32, index: usize, value: u32) {
    core::ptr::write_volatile(base.add(index), value);
}

/// Truncate a physical address to the 32-bit EHCI descriptor format.
fn dma32(phys: u64) -> Result<u32, &'static str> {
    if phys > u64::from(u32::MAX) {
        Err("EHCI DMA address above 4 GB")
    } else {
        Ok(phys as u32)
    }
}

fn qtd_token(pid: u32, toggle: bool, length: usize, cerr: u32, ioc: bool) -> u32 {
    let mut token = ((length as u32) & 0x7FFF) << QTD_LEN_SHIFT;
    if toggle {
        token |= QTD_TOGGLE;
    }
    if ioc {
        token |= QTD_IOC;
    }
    token | ((cerr & 0x3) << QTD_CERR_SHIFT) | ((pid & 0x3) << QTD_PID_SHIFT) | QTD_ACTIVE
}

/// Fill one qTD: link pointers, token and the up-to-five page buffer list.
unsafe fn qtd_fill(
    qtd: *mut u32,
    next: u32,
    alt: u32,
    token: u32,
    buffer_phys: u64,
    length: usize,
) -> Result<(), &'static str> {
    if buffer_phys > u64::from(u32::MAX) {
        return Err("EHCI buffer above 4 GB");
    }
    if length > 0 {
        let end = buffer_phys
            .checked_add(length as u64)
            .ok_or("EHCI buffer address overflow")?;
        if end > 0x1_0000_0000 {
            return Err("EHCI buffer above 4 GB");
        }
    }

    for index in 0..5 {
        dma_write32(qtd, QTD_BUF + index, 0);
        // Keep the Appendix B high buffer pointers clear: addresses from
        // this kernel's allocator are below 4 GB.
        dma_write32(qtd, QTD_BUF_HI + index, 0);
    }
    if length > 0 {
        let mut page = buffer_phys & !0xFFF;
        let offset = (buffer_phys & 0xFFF) as u32;
        dma_write32(qtd, QTD_BUF, page as u32 | offset);
        let mut remaining = offset as usize + length;
        let mut index = 0;
        while remaining > 0x1000 {
            index += 1;
            if index >= 5 {
                return Err("EHCI transfer spans more than five pages");
            }
            page += 0x1000;
            dma_write32(qtd, QTD_BUF + index, page as u32);
            remaining -= 0x1000;
        }
    }

    dma_write32(qtd, QTD_NEXT, next);
    dma_write32(qtd, QTD_ALT, alt);
    dma_write32(qtd, QTD_TOKEN, token);
    Ok(())
}

unsafe fn qtd_failed(qtd: *mut u32) -> bool {
    let token = dma_read32(qtd, QTD_TOKEN);
    token & (QTD_ERRORS | QTD_ACTIVE) != 0
}

// ---------------------------------------------------------------------------
// HID boot keyboard report handling
// ---------------------------------------------------------------------------

fn process_hid_report(kbd: &mut KbdDevice, report: &[u8]) {
    if report.len() < 8 {
        return;
    }
    let modifiers_byte = report[0];
    let mut modifiers = 0u8;
    if modifiers_byte & 0x22 != 0 {
        modifiers |= KBD_MOD_SHIFT;
    }
    if modifiers_byte & 0x11 != 0 {
        modifiers |= KBD_MOD_CTRL;
    }
    if modifiers_byte & 0x44 != 0 {
        modifiers |= KBD_MOD_ALT;
    }

    let mut keys = [0u8; 6];
    keys.copy_from_slice(&report[2..8]);

    if keys.contains(&0x39) && !kbd.prev_keys.contains(&0x39) {
        keyboard::toggle_usb_caps();
    }
    let caps = keyboard::caps_lock_active();
    let now = crate::drivers::pit::get_ticks();

    // Keep the modifier state in sync even when no printable key is held.
    keyboard::inject_usb_input(&[], modifiers);

    for &usage in &keys {
        if usage < 4 || usage == 0x39 {
            continue;
        }
        let is_new = !kbd.prev_keys.contains(&usage);
        let should_emit = if is_new {
            kbd.repeat_key = usage;
            kbd.repeat_tick = now;
            true
        } else if usage == kbd.repeat_key && now.saturating_sub(kbd.repeat_tick) >= 40 {
            kbd.repeat_tick = now.saturating_sub(34);
            true
        } else {
            false
        };
        if should_emit {
            let sequence = hid_usage_to_bytes(usage, modifiers, caps);
            if !sequence.is_empty() {
                keyboard::inject_usb_input(sequence, modifiers);
            }
        }
    }

    if !keys.contains(&kbd.repeat_key) {
        kbd.repeat_key = 0;
    }
    kbd.prev_keys = keys;
}

/// Translate a HID keyboard usage code into the byte sequence the kernel
/// keyboard input queue expects.
fn hid_usage_to_bytes(usage: u8, modifiers: u8, caps: bool) -> &'static [u8] {
    let shift = modifiers & KBD_MOD_SHIFT != 0;
    let ctrl = modifiers & KBD_MOD_CTRL != 0;

    if (0x04..=0x1D).contains(&usage) {
        let index = usize::from(usage - 0x04);
        if ctrl {
            const CTRL_LETTERS: [&[u8]; 26] = [
                b"\x01", b"\x02", b"\x03", b"\x04", b"\x05", b"\x06", b"\x07", b"\x08", b"\x09",
                b"\x0a", b"\x0b", b"\x0c", b"\x0d", b"\x0e", b"\x0f", b"\x10", b"\x11", b"\x12",
                b"\x13", b"\x14", b"\x15", b"\x16", b"\x17", b"\x18", b"\x19", b"\x1a",
            ];
            return CTRL_LETTERS[index];
        }
        const LOWER: [&[u8]; 26] = [
            b"a", b"b", b"c", b"d", b"e", b"f", b"g", b"h", b"i", b"j", b"k", b"l", b"m", b"n",
            b"o", b"p", b"q", b"r", b"s", b"t", b"u", b"v", b"w", b"x", b"y", b"z",
        ];
        const UPPER: [&[u8]; 26] = [
            b"A", b"B", b"C", b"D", b"E", b"F", b"G", b"H", b"I", b"J", b"K", b"L", b"M", b"N",
            b"O", b"P", b"Q", b"R", b"S", b"T", b"U", b"V", b"W", b"X", b"Y", b"Z",
        ];
        return if shift ^ caps {
            UPPER[index]
        } else {
            LOWER[index]
        };
    }

    match (usage, shift) {
        (0x1E, false) => b"1",
        (0x1E, true) => b"!",
        (0x1F, false) => b"2",
        (0x1F, true) => b"@",
        (0x20, false) => b"3",
        (0x20, true) => b"#",
        (0x21, false) => b"4",
        (0x21, true) => b"$",
        (0x22, false) => b"5",
        (0x22, true) => b"%",
        (0x23, false) => b"6",
        (0x23, true) => b"^",
        (0x24, false) => b"7",
        (0x24, true) => b"&",
        (0x25, false) => b"8",
        (0x25, true) => b"*",
        (0x26, false) => b"9",
        (0x26, true) => b"(",
        (0x27, false) => b"0",
        (0x27, true) => b")",
        (0x28, _) | (0x58, _) => b"\n",
        (0x29, _) => b"\x1b",
        (0x2A, _) => b"\x08",
        (0x2B, _) => b"\t",
        (0x2C, _) => b" ",
        (0x2D, false) => b"-",
        (0x2D, true) => b"_",
        (0x2E, false) => b"=",
        (0x2E, true) => b"+",
        (0x2F, false) => b"[",
        (0x2F, true) => b"{",
        (0x30, false) => b"]",
        (0x30, true) => b"}",
        (0x31, false) | (0x32, false) => b"\\",
        (0x31, true) | (0x32, true) => b"|",
        (0x33, false) => b";",
        (0x33, true) => b":",
        (0x34, false) => b"'",
        (0x34, true) => b"\"",
        (0x35, false) => b"`",
        (0x35, true) => b"~",
        (0x36, false) => b",",
        (0x36, true) => b"<",
        (0x37, false) => b".",
        (0x37, true) => b">",
        (0x38, false) => b"/",
        (0x38, true) => b"?",
        (0x4A, _) => b"\x1b[H",  // Home
        (0x4B, _) => b"\x1b[5~", // Page Up
        (0x4C, _) => b"\x1b[3~", // Delete
        (0x4D, _) => b"\x1b[F",  // End
        (0x4E, _) => b"\x1b[6~", // Page Down
        (0x4F, _) => b"\x1b[C",  // Right
        (0x50, _) => b"\x1b[D",  // Left
        (0x51, true) => b"\x1b[1;2B",
        (0x51, false) => b"\x1b[B",
        (0x52, true) => b"\x1b[1;2A",
        (0x52, false) => b"\x1b[A",
        _ => b"",
    }
}

// ---------------------------------------------------------------------------
// Global controller and public entry points
// ---------------------------------------------------------------------------

pub static EHCI: Spinlock<EhciController> = Spinlock::new(EhciController::new());

/// Probe for an EHCI controller, initialize it and register it with
/// PurpleDetect. Does nothing when no controller is present.
pub fn init() {
    let mut ehci_pci: Option<PciDevice> = None;
    pci::for_each_device(|dev| {
        if dev.class_id == PCI_CLASS_SERIAL_BUS
            && dev.subclass_id == PCI_SUBCLASS_USB
            && dev.prog_if == PCI_PROG_IF_EHCI
        {
            ehci_pci = Some(*dev);
        }
    });

    let Some(dev) = ehci_pci else {
        return;
    };
    if dev.bar0 & 1 != 0 {
        serial::println("USB: EHCI BAR0 is not a memory BAR");
        return;
    }
    let bar0 = dev.bar_addr_64(0);
    if bar0 == 0 {
        serial::println("USB: EHCI BAR0 is not assigned");
        return;
    }
    pci::enable_bus_mastering(dev.bus, dev.slot, dev.func);
    if crate::mm::vmm::map_mmio_range(bar0, MMIO_WINDOW).is_err() {
        serial::println("USB: failed to map EHCI MMIO BAR");
        return;
    }

    let mut ehci = EHCI.lock();
    if ehci.is_ready {
        return;
    }
    match ehci.init_hw(&dev, bar0) {
        Ok(()) => {
            let version = ehci.version;
            let ports = ehci.n_ports;
            let active = ehci.active_ports;
            drop(ehci);
            serial::print("USB: EHCI USB 2.0 Host Controller online (EHCI ");
            serial::print_u64(u64::from(version >> 8));
            serial::print(".");
            serial::print_u64(u64::from(version & 0xFF));
            serial::print(", Ports: ");
            serial::print_u64(u64::from(ports));
            serial::print(", Devices: ");
            serial::print_u64(u64::from(active));
            serial::println(")");
            let _ = purple_detect::register(
                DeviceCategory::Bus,
                "EHCI",
                dev.vendor_name(),
                "USB 2.0 Host Controller",
                "PCI",
                bar0,
                dev.irq_line,
                DeviceState::Active,
            );
        }
        Err(reason) => {
            drop(ehci);
            serial::print("USB: EHCI initialization failed: ");
            serial::println(reason);
        }
    }
}

/// Perform one control transfer.
///
/// `setup` is the 8-byte USB SETUP packet, `data` is the data-stage buffer and
/// `dir` selects the data-stage direction. Returns the number of bytes
/// transferred in the data stage, or `None` when the controller is not ready
/// or the transfer failed.
pub fn control_transfer(
    addr: u8,
    setup: [u8; 8],
    data: &mut [u8],
    dir: DataDirection,
) -> Option<usize> {
    let mut ehci = EHCI.lock();
    if !ehci.is_ready {
        return None;
    }
    unsafe { ehci.control_transfer_locked(addr, setup, data, dir).ok() }
}

/// Perform a one-shot interrupt IN transfer.
///
/// Returns the number of bytes received, or `None` on failure. The persistent
/// HID keyboard endpoint is serviced separately by [`poll_keyboard`].
pub fn interrupt_in(addr: u8, ep_addr: u8, mps: u16, data: &mut [u8]) -> Option<usize> {
    let mut ehci = EHCI.lock();
    if !ehci.is_ready {
        return None;
    }
    unsafe { ehci.interrupt_in_locked(addr, ep_addr, mps, data).ok() }
}

/// Poll the HID boot keyboard interrupt endpoint, if one is active.
pub fn poll_keyboard() {
    if let Some(mut ehci) = EHCI.try_lock() {
        if ehci.is_ready {
            unsafe { ehci.poll_kbd() };
        }
    }
}

/// Whether the EHCI controller was initialized successfully.
pub fn is_ready() -> bool {
    EHCI.lock().is_ready
}
