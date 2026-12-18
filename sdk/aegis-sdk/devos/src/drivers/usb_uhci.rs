//! Universal Host Controller Interface (UHCI, USB 1.1) host controller driver.
//!
//! References:
//!   - Intel "Universal Host Controller Interface (UHCI) Design Guide" rev 1.1d
//!   - Linux `drivers/usb/host/uhci-hcd.c`, `uhci-hcd.h`, `uhci-q.c`, `uhci-hub.c`
//!   - QEMU `hw/usb/hcd-uhci.c`
//!
//! Scope: only the FIRST UHCI PCI function discovered is driven. UHCI
//! controllers are PCI functions with class 0x0C / subclass 0x03 / prog-if
//! 0x00. Their register window is an I/O BAR (BAR4 on Intel silicon; this
//! driver accepts the first I/O-space BAR so it also works on clones). The
//! schedule is a 1024-entry frame list whose entries all point at one queue
//! head chain:
//!
//!   control QH -> bulk QH -> HID keyboard QH -> HID mouse QH -> terminate
//!
//! Synchronous transfers run while the controller lock is held; HID interrupt
//! endpoints keep a persistent TD in their QH and are serviced from `poll()`.
//! Low-speed devices (USB 1.1) are supported for control and interrupt
//! transfers; low-speed bulk is rejected as required by the USB specification.

use crate::arch::x86_64::io::{inw, outb, outl, outw};
use crate::drivers::dma::{alloc_coherent, free_coherent};
use crate::drivers::keyboard::{self, KBD_MOD_ALT, KBD_MOD_CTRL, KBD_MOD_SHIFT};
use crate::sync::Spinlock;
use core::sync::atomic::{fence, Ordering};

/* ------------------------------------------------------------------------- */
/* I/O register map (offsets from the I/O BAR)                                */
/* ------------------------------------------------------------------------- */

const REG_USBCMD: u16 = 0x00;
const REG_USBSTS: u16 = 0x02;
const REG_USBINTR: u16 = 0x04;
const REG_FRNUM: u16 = 0x06;
const REG_FLBASEADD: u16 = 0x08;
const REG_SOFMOD: u16 = 0x0C;
const REG_PORTSC1: u16 = 0x10;

/* USBCMD bits */
const USBCMD_RS: u16 = 0x0001; /* Run/Stop */
const USBCMD_HCRESET: u16 = 0x0002; /* Host Controller Reset */
const USBCMD_CF: u16 = 0x0040; /* Configure Flag */
const USBCMD_MAXP: u16 = 0x0080; /* Max Packet: 1 = 64 bytes */

/* USBSTS bits */
const USBSTS_HCH: u16 = 0x0020;
const USBSTS_ALL: u16 = 0x003F;

/* PORTSC bits */
const PORT_CCS: u16 = 0x0001; /* Current Connect Status */
const PORT_CSC: u16 = 0x0002; /* Connect Status Change (RW1C) */
const PORT_PE: u16 = 0x0004; /* Port Enabled */
const PORT_PEC: u16 = 0x0008; /* Port Enable Change (RW1C) */
const PORT_LSDA: u16 = 0x0100; /* Low Speed Device Attached */
const PORT_PR: u16 = 0x0200; /* Port Reset */
const PORT_OCC: u16 = 0x0800; /* Over Current Change (RW1C) */
const PORT_SUSP: u16 = 0x1000; /* Port Suspend */
const PORT_RWC_BITS: u16 = PORT_CSC | PORT_PEC | PORT_OCC;
const PORT_WZ_BITS: u16 = 0xE000; /* reserved, write zeroes */

/* ------------------------------------------------------------------------- */
/* Link pointer / transfer descriptor bits                                   */
/* ------------------------------------------------------------------------- */

const UHCI_PTR_TERM: u32 = 1 << 0; /* Terminate */
const UHCI_PTR_QH: u32 = 1 << 1; /* Queue Head select */
const UHCI_PTR_DEPTH: u32 = 1 << 2; /* Depth-first select */
const UHCI_PTR_MASK: u32 = !0xF;

/* TD status bits */
const TD_ACTLEN_MASK: u32 = 0x07FF;
const TD_BITSTUFF: u32 = 1 << 17;
const TD_CRC_TIMEOUT: u32 = 1 << 18;
const TD_NAK: u32 = 1 << 19;
const TD_BABBLE: u32 = 1 << 20;
const TD_DATA_BUFFER: u32 = 1 << 21;
const TD_STALLED: u32 = 1 << 22;
const TD_ACTIVE: u32 = 1 << 23;
const TD_LOW_SPEED: u32 = 1 << 26;
const TD_ERR_SHIFT: u32 = 27;
const TD_ERROR_BITS: u32 = TD_BITSTUFF | TD_CRC_TIMEOUT | TD_BABBLE | TD_DATA_BUFFER | TD_STALLED;

/* TD token bits */
const TD_TOKEN_DEVADDR_SHIFT: u32 = 8;
const TD_TOKEN_ENDPOINT_SHIFT: u32 = 15;
const TD_TOKEN_TOGGLE: u32 = 1 << 19;
const TD_TOKEN_EXPLEN_SHIFT: u32 = 21;
const TD_TOKEN_EXPLEN_MASK: u32 = 0x7FF;

/* PID values */
const PID_OUT: u8 = 0xE1;
const PID_IN: u8 = 0x69;
const PID_SETUP: u8 = 0x2D;

/* ------------------------------------------------------------------------- */
/* Sizing / limits                                                           */
/* ------------------------------------------------------------------------- */

const MAX_PORTS: u8 = 8;
const FRAME_LIST_ENTRIES: usize = 1024;
const FRAME_LIST_BYTES: usize = FRAME_LIST_ENTRIES * 4;
const QH_COUNT: usize = 4;
const QH_POOL_BYTES: usize = QH_COUNT * core::mem::size_of::<UhciQh>();
const TD_POOL_LEN: usize = 160;
const TD_POOL_BYTES: usize = TD_POOL_LEN * core::mem::size_of::<UhciTd>();
/// Persistent HID interrupt TDs live at the front of the TD pool.
const TD_RESERVED: usize = 2;
const CTRL_DATA_BYTES: usize = 4096;
const CTRL_DATA_OFFSET: usize = 8; /* setup packet lives at offset 0 */
const CTRL_MAX_DATA: usize = CTRL_DATA_BYTES - CTRL_DATA_OFFSET;
const HID_REPORT_BYTES: usize = 64;
const HID_SLOTS: usize = 2;
const CONFIG_MAX: usize = 512;
const CHAIN_TIMEOUT_NS: u64 = 2_000_000_000;
const CHAIN_MAX_SPINS: u32 = 50_000_000;

const QH_CTRL: usize = 0;
const QH_BULK: usize = 1;
const QH_KBD: usize = 2;
const QH_MOUSE: usize = 3;

/* ------------------------------------------------------------------------- */
/* Data structures                                                           */
/* ------------------------------------------------------------------------- */

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum TransferDirection {
    In,
    Out,
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum HidKind {
    Keyboard,
    Mouse,
}

/// Hardware transfer descriptor (16 bytes, 16-byte aligned).
#[repr(C, align(16))]
struct UhciTd {
    link: u32,
    status: u32,
    token: u32,
    buffer: u32,
}

/// Hardware queue head (the controller only consumes the two link words;
/// the UHCI design guide leaves the rest of the 16-byte slot for software).
#[repr(C, align(16))]
struct UhciQh {
    link: u32,
    element: u32,
}

#[derive(Copy, Clone)]
struct HidDevice {
    active: bool,
    kind: HidKind,
    addr: u8,
    low_speed: bool,
    endpoint: u8,
    mps: u16,
    toggle: bool,
    errors: u8,
    qh: *mut UhciQh,
    td: *mut UhciTd,
    report: *mut u8,
    report_phys: u64,
    prev_keys: [u8; 6],
    repeat_key: u8,
    repeat_tick: u64,
}

impl HidDevice {
    const fn empty() -> Self {
        Self {
            active: false,
            kind: HidKind::Keyboard,
            addr: 0,
            low_speed: false,
            endpoint: 0,
            mps: 8,
            toggle: false,
            errors: 0,
            qh: core::ptr::null_mut(),
            td: core::ptr::null_mut(),
            report: core::ptr::null_mut(),
            report_phys: 0,
            prev_keys: [0; 6],
            repeat_key: 0,
            repeat_tick: 0,
        }
    }
}

pub struct UhciController {
    io_base: u16,
    num_ports: u8,
    ready: bool,
    next_addr: u8,
    frame_list: *mut u32,
    frame_phys: u64,
    qh_pool: *mut UhciQh,
    qh_phys: u64,
    td_pool: *mut UhciTd,
    td_phys: u64,
    ctrl_data: *mut u8,
    ctrl_data_phys: u64,
    ep0_mps: [u16; 128],
    bulk_toggle: [bool; 4096],
    hid: [HidDevice; HID_SLOTS],
}

unsafe impl Send for UhciController {}

impl UhciController {
    pub const fn new() -> Self {
        Self {
            io_base: 0,
            num_ports: 0,
            ready: false,
            next_addr: 1,
            frame_list: core::ptr::null_mut(),
            frame_phys: 0,
            qh_pool: core::ptr::null_mut(),
            qh_phys: 0,
            td_pool: core::ptr::null_mut(),
            td_phys: 0,
            ctrl_data: core::ptr::null_mut(),
            ctrl_data_phys: 0,
            ep0_mps: [8; 128],
            bulk_toggle: [false; 4096],
            hid: [const { HidDevice::empty() }; HID_SLOTS],
        }
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn port_count(&self) -> u8 {
        self.num_ports
    }

    pub fn io_port(&self) -> u16 {
        self.io_base
    }

    /* --------------------------------------------------------------------- */
    /* Register access                                                       */
    /* --------------------------------------------------------------------- */

    #[inline]
    fn read16(&self, reg: u16) -> u16 {
        unsafe { inw(self.io_base + reg) }
    }

    #[inline]
    fn write16(&self, reg: u16, value: u16) {
        unsafe { outw(self.io_base + reg, value) }
    }

    #[inline]
    fn write32(&self, reg: u16, value: u32) {
        unsafe { outl(self.io_base + reg, value) }
    }

    #[inline]
    fn write8(&self, reg: u16, value: u8) {
        unsafe { outb(self.io_base + reg, value) }
    }

    #[inline]
    fn port_reg(port: u8) -> u16 {
        REG_PORTSC1 + u16::from(port) * 2
    }

    /// Read-modify-write of a PORTSC register following the UHCI rules:
    /// R/WC bits are written as 1 to clear, reserved bits as 0.
    fn port_write(&self, port: u8, set: u16, clear: u16) {
        let reg = Self::port_reg(port);
        let mut status = self.read16(reg);
        status &= !(PORT_RWC_BITS | PORT_WZ_BITS);
        status |= set;
        status &= !clear;
        status |= PORT_RWC_BITS & clear;
        self.write16(reg, status);
    }

    /* --------------------------------------------------------------------- */
    /* Descriptor pool helpers                                               */
    /* --------------------------------------------------------------------- */

    fn qh(&self, index: usize) -> *mut UhciQh {
        self.qh_pool.wrapping_add(index)
    }

    fn td(&self, index: usize) -> *mut UhciTd {
        self.td_pool.wrapping_add(index)
    }

    fn qh_phys_of(&self, qh: *mut UhciQh) -> u32 {
        let offset = qh as usize - self.qh_pool as usize;
        self.qh_phys as u32 + offset as u32
    }

    fn td_phys_of(&self, td: *mut UhciTd) -> u32 {
        let offset = td as usize - self.td_pool as usize;
        self.td_phys as u32 + offset as u32
    }

    /* --------------------------------------------------------------------- */
    /* Controller bring-up                                                  */
    /* --------------------------------------------------------------------- */

    /// Probe, reset and enumerate the controller. Returns an error when the
    /// hardware cannot be brought into a usable state.
    unsafe fn init_hw(&mut self, dev: &crate::drivers::pci::PciDevice) -> Result<(), &'static str> {
        let result = self.init_hw_inner(dev);
        if result.is_err() {
            self.stop_controller();
            self.release_dma();
            self.ready = false;
        }
        result
    }

    unsafe fn init_hw_inner(
        &mut self,
        dev: &crate::drivers::pci::PciDevice,
    ) -> Result<(), &'static str> {
        if self.ready {
            return Ok(());
        }
        self.next_addr = 1;
        self.ep0_mps = [8; 128];
        self.bulk_toggle = [false; 4096];

        let mut io_base = 0u16;
        for bar in [dev.bar0, dev.bar1, dev.bar2, dev.bar3, dev.bar4, dev.bar5] {
            let base = bar & !0x3;
            if (bar & 0x1) != 0 && base != 0 && base <= u32::from(u16::MAX) {
                io_base = base as u16;
                break;
            }
        }
        if io_base == 0 {
            return Err("UHCI: controller has no I/O BAR");
        }
        self.io_base = io_base;

        // Ask the BIOS/SMM legacy support to release the controller. This
        // register only exists on Intel-compatible UHCI functions.
        if dev.vendor_id == 0x8086 {
            let legsup = crate::drivers::pci::read_config_u32(dev.bus, dev.slot, dev.func, 0xC0);
            if legsup != 0xFFFF_FFFF && (legsup & 0x8F00) != 0 {
                crate::drivers::pci::write_config_u32(dev.bus, dev.slot, dev.func, 0xC0, 0x8F00);
            }
        }

        let (frame_list, frame_phys) =
            alloc_coherent(FRAME_LIST_BYTES).ok_or("UHCI: frame list DMA allocation failed")?;
        self.frame_list = frame_list as *mut u32;
        self.frame_phys = frame_phys;

        let (qh_pool, qh_phys) =
            alloc_coherent(QH_POOL_BYTES).ok_or("UHCI: queue head DMA allocation failed")?;
        self.qh_pool = qh_pool as *mut UhciQh;
        self.qh_phys = qh_phys;

        let (td_pool, td_phys) = alloc_coherent(TD_POOL_BYTES)
            .ok_or("UHCI: transfer descriptor DMA allocation failed")?;
        self.td_pool = td_pool as *mut UhciTd;
        self.td_phys = td_phys;

        let (ctrl_data, ctrl_data_phys) =
            alloc_coherent(CTRL_DATA_BYTES).ok_or("UHCI: control buffer DMA allocation failed")?;
        self.ctrl_data = ctrl_data;
        self.ctrl_data_phys = ctrl_data_phys;

        // UHCI descriptors hold 32-bit physical addresses.
        if [frame_phys, qh_phys, td_phys, ctrl_data_phys]
            .iter()
            .any(|&phys| phys > u64::from(u32::MAX))
        {
            return Err("UHCI: DMA memory above the 4 GiB boundary");
        }

        // Initialize the QH chain: ctrl -> bulk -> kbd -> mouse -> terminate.
        for index in 0..QH_COUNT {
            let qh = self.qh(index);
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*qh).link), UHCI_PTR_TERM);
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*qh).element), UHCI_PTR_TERM);
        }
        for index in 0..QH_COUNT - 1 {
            let qh = self.qh(index);
            let next = self.qh(index + 1);
            core::ptr::write_volatile(
                core::ptr::addr_of_mut!((*qh).link),
                self.qh_phys_of(next) | UHCI_PTR_QH,
            );
        }

        let head = self.qh_phys_of(self.qh(QH_CTRL)) | UHCI_PTR_QH;
        for index in 0..FRAME_LIST_ENTRIES {
            core::ptr::write_volatile(self.frame_list.wrapping_add(index), head);
        }
        fence(Ordering::SeqCst);

        self.num_ports = self.detect_ports();
        self.reset_controller()?;
        self.ready = true;
        self.enumerate_ports();
        if !self.ready {
            return Err("UHCI: controller stopped during device enumeration");
        }
        Ok(())
    }

    fn detect_ports(&self) -> u8 {
        let mut ports = 0u8;
        for port in 0..MAX_PORTS {
            let status = self.read16(Self::port_reg(port));
            // Bit 7 is hardwired to 1 on implemented ports; 0xFFFF and QEMU's
            // 0xFF7F "disabled port" value mean the register does not exist.
            if (status & 0x0080) == 0 || status == 0xFFFF || status == 0xFF7F {
                break;
            }
            ports += 1;
        }
        if ports == 0 {
            2 // UHCI mandates at least two root ports
        } else {
            ports
        }
    }

    fn stop_controller(&mut self) {
        if self.io_base == 0 {
            return;
        }
        self.write16(REG_USBCMD, 0);
        for _ in 0..100_000 {
            if (self.read16(REG_USBSTS) & USBSTS_HCH) != 0 {
                return;
            }
            core::hint::spin_loop();
        }
    }

    fn start_controller(&mut self) -> Result<(), &'static str> {
        self.write16(REG_USBCMD, USBCMD_RS | USBCMD_CF | USBCMD_MAXP);
        for _ in 0..100_000 {
            if (self.read16(REG_USBSTS) & USBSTS_HCH) == 0 {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("UHCI: controller failed to start")
    }

    fn reset_controller(&mut self) -> Result<(), &'static str> {
        self.write16(REG_USBCMD, 0);
        for _ in 0..100_000 {
            if (self.read16(REG_USBSTS) & USBSTS_HCH) != 0 {
                break;
            }
            core::hint::spin_loop();
        }

        self.write16(REG_USBCMD, USBCMD_HCRESET);
        let mut reset_done = false;
        for _ in 0..100_000 {
            if (self.read16(REG_USBCMD) & USBCMD_HCRESET) == 0 {
                reset_done = true;
                break;
            }
            core::hint::spin_loop();
        }
        self.write16(REG_USBCMD, 0);
        if !reset_done {
            return Err("UHCI: host controller reset timeout");
        }

        self.write16(REG_USBSTS, USBSTS_ALL);
        self.write16(REG_USBINTR, 0);
        self.write16(REG_FRNUM, 0);
        self.write32(REG_FLBASEADD, self.frame_phys as u32);
        self.write8(REG_SOFMOD, 0x40);
        for port in 0..self.num_ports {
            self.port_write(port, 0, PORT_RWC_BITS);
        }
        self.start_controller()
    }

    unsafe fn release_dma(&mut self) {
        if !self.frame_list.is_null() {
            free_coherent(self.frame_list as *mut u8, FRAME_LIST_BYTES);
            self.frame_list = core::ptr::null_mut();
            self.frame_phys = 0;
        }
        if !self.qh_pool.is_null() {
            free_coherent(self.qh_pool as *mut u8, QH_POOL_BYTES);
            self.qh_pool = core::ptr::null_mut();
            self.qh_phys = 0;
        }
        if !self.td_pool.is_null() {
            free_coherent(self.td_pool as *mut u8, TD_POOL_BYTES);
            self.td_pool = core::ptr::null_mut();
            self.td_phys = 0;
        }
        if !self.ctrl_data.is_null() {
            free_coherent(self.ctrl_data, CTRL_DATA_BYTES);
            self.ctrl_data = core::ptr::null_mut();
            self.ctrl_data_phys = 0;
        }
        for slot in 0..HID_SLOTS {
            let report = self.hid[slot].report;
            if !report.is_null() {
                free_coherent(report, HID_REPORT_BYTES);
                self.hid[slot] = HidDevice::empty();
            }
        }
    }

    /* --------------------------------------------------------------------- */
    /* Root hub ports                                                        */
    /* --------------------------------------------------------------------- */

    /// Reset and enable one root port. Returns the device speed on success.
    fn reset_port(&mut self, port: u8) -> Option<bool> {
        let reg = Self::port_reg(port);
        if (self.read16(reg) & PORT_CCS) == 0 {
            return None;
        }
        self.port_write(port, 0, PORT_RWC_BITS);
        self.port_write(port, 0, PORT_SUSP);
        self.port_write(port, PORT_PR, 0);
        crate::drivers::pit::delay_ms(50);
        self.port_write(port, 0, PORT_PR);
        crate::drivers::pit::delay_ms(10);
        self.port_write(port, 0, PORT_RWC_BITS);

        let mut status = self.read16(reg);
        if (status & PORT_CCS) == 0 {
            return None;
        }
        if (status & PORT_PE) == 0 {
            self.port_write(port, PORT_PE, 0);
            crate::drivers::pit::delay_ms(10);
            status = self.read16(reg);
        }
        if (status & PORT_PE) == 0 {
            return None;
        }
        Some((status & PORT_LSDA) != 0)
    }

    unsafe fn enumerate_ports(&mut self) {
        // Disable every port first: all freshly attached devices answer at
        // address 0, so only the port currently being enumerated may be
        // enabled while SET_ADDRESS is issued.
        for port in 0..self.num_ports {
            self.port_write(port, 0, PORT_PE);
        }
        for port in 0..self.num_ports {
            self.port_write(port, 0, PORT_RWC_BITS);
        }

        for port in 0..self.num_ports {
            let status = self.read16(Self::port_reg(port));
            if (status & PORT_CCS) == 0 {
                continue;
            }
            let Some(low_speed) = self.reset_port(port) else {
                crate::drivers::serial::print("UHCI: port ");
                crate::drivers::serial::print_u64(u64::from(port) + 1);
                crate::drivers::serial::println(" reset failed");
                continue;
            };
            crate::drivers::serial::print("UHCI: device on port ");
            crate::drivers::serial::print_u64(u64::from(port) + 1);
            crate::drivers::serial::println(if low_speed {
                " (low-speed)"
            } else {
                " (full-speed)"
            });

            let Some(addr) = self.address_device(low_speed) else {
                crate::drivers::serial::println("UHCI: device addressing failed");
                self.port_write(port, 0, PORT_PE);
                continue;
            };
            if !self.configure_device(addr, low_speed) {
                crate::drivers::serial::print("UHCI: unsupported device at address ");
                crate::drivers::serial::print_u64(u64::from(addr));
                crate::drivers::serial::println("");
            }
        }
    }

    /// Reset the device at address 0, read its first descriptor and assign a
    /// unique USB address. Returns the new address.
    unsafe fn address_device(&mut self, low_speed: bool) -> Option<u8> {
        let mut dev_desc = [0u8; 8];
        let setup = setup_packet(0x80, 0x06, 0x0100, 0, 8);
        let got =
            self.control_xfer(0, low_speed, 8, setup, &mut dev_desc, TransferDirection::In)?;
        if got < 8 || dev_desc[1] != 0x01 {
            return None;
        }
        let mut mps = u16::from(dev_desc[7]);
        if !matches!(mps, 8 | 16 | 32 | 64) {
            mps = 8;
        }
        if low_speed {
            mps = 8;
        }

        let addr = self.next_addr;
        if addr == 0 || addr > 127 {
            return None;
        }
        let setup = setup_packet(0x00, 0x05, u16::from(addr), 0, 0);
        self.control_xfer(0, low_speed, mps, setup, &mut [], TransferDirection::Out)?;
        crate::drivers::pit::delay_ms(5);
        self.ep0_mps[addr as usize] = mps;
        self.next_addr = addr + 1;
        Some(addr)
    }

    /// Read descriptors, select the configuration and bring up a HID boot
    /// keyboard or mouse when one is present.
    unsafe fn configure_device(&mut self, addr: u8, low_speed: bool) -> bool {
        let mps = self.ep0_mps[addr as usize].max(8);

        let mut dev_desc = [0u8; 18];
        let setup = setup_packet(0x80, 0x06, 0x0100, 0, 18);
        if self
            .control_xfer(
                addr,
                low_speed,
                mps,
                setup,
                &mut dev_desc,
                TransferDirection::In,
            )
            .is_none()
        {
            return false;
        }
        if dev_desc[0] < 18 || dev_desc[1] != 0x01 {
            return false;
        }

        let mut header = [0u8; 9];
        let setup = setup_packet(0x80, 0x06, 0x0200, 0, 9);
        if self
            .control_xfer(
                addr,
                low_speed,
                mps,
                setup,
                &mut header,
                TransferDirection::In,
            )
            .is_none()
        {
            return false;
        }
        if header[1] != 0x02 {
            return false;
        }
        let total = usize::from(u16::from_le_bytes([header[2], header[3]]));
        let total = total.clamp(9, CONFIG_MAX);

        let mut config = [0u8; CONFIG_MAX];
        let setup = setup_packet(0x80, 0x06, 0x0200, 0, total as u16);
        let Some(got) = self.control_xfer(
            addr,
            low_speed,
            mps,
            setup,
            &mut config[..total],
            TransferDirection::In,
        ) else {
            return false;
        };
        if got < 9 {
            return false;
        }

        let config_value = config[5];
        if config_value == 0 {
            return false;
        }
        let mut offset = 0usize;
        let mut current_iface = 0u8;
        let mut current_kind: Option<HidKind> = None;
        let mut hid_iface = 0u8;
        let mut hid_kind: Option<HidKind> = None;
        let mut hid_ep = 0u8;
        let mut hid_mps = 0u16;

        while offset + 2 <= got {
            let dlen = usize::from(config[offset]);
            if dlen < 2 || offset + dlen > got {
                break;
            }
            let dtype = config[offset + 1];
            if dtype == 0x04 && dlen >= 9 {
                current_iface = config[offset + 2];
                let class = config[offset + 5];
                let subclass = config[offset + 6];
                let protocol = config[offset + 7];
                current_kind = if class == 0x03 && subclass == 0x01 {
                    match protocol {
                        1 => Some(HidKind::Keyboard),
                        2 => Some(HidKind::Mouse),
                        _ => None,
                    }
                } else {
                    None
                };
            } else if dtype == 0x05 && dlen >= 7 && current_kind.is_some() && hid_ep == 0 {
                let address = config[offset + 2];
                let attributes = config[offset + 3] & 0x03;
                let max_packet =
                    u16::from_le_bytes([config[offset + 4], config[offset + 5]]) & 0x07FF;
                if (address & 0x80) != 0 && attributes == 0x03 {
                    hid_ep = address & 0x0F;
                    hid_mps = max_packet;
                    hid_kind = current_kind;
                    hid_iface = current_iface;
                }
            }
            offset += dlen;
        }

        let Some(hid_kind) = hid_kind else {
            return false;
        };
        if hid_ep == 0 {
            return false;
        }

        // SET_CONFIGURATION
        let setup = setup_packet(0x00, 0x09, u16::from(config_value), 0, 0);
        if self
            .control_xfer(addr, low_speed, mps, setup, &mut [], TransferDirection::Out)
            .is_none()
        {
            return false;
        }

        // HID SET_PROTOCOL(boot) is required for fixed 8-byte reports.
        let setup = setup_packet(0x21, 0x0B, 0, u16::from(hid_iface), 0);
        if self
            .control_xfer(addr, low_speed, mps, setup, &mut [], TransferDirection::Out)
            .is_none()
        {
            return false;
        }
        // SET_IDLE(0) is best effort.
        let setup = setup_packet(0x21, 0x0A, 0, u16::from(hid_iface), 0);
        let _ = self.control_xfer(addr, low_speed, mps, setup, &mut [], TransferDirection::Out);

        self.configure_hid(addr, low_speed, hid_ep, hid_mps, hid_kind)
    }

    unsafe fn configure_hid(
        &mut self,
        addr: u8,
        low_speed: bool,
        endpoint: u8,
        mps: u16,
        kind: HidKind,
    ) -> bool {
        let slot = match kind {
            HidKind::Keyboard => 0,
            HidKind::Mouse => 1,
        };
        if self.hid[slot].active || endpoint == 0 {
            return false;
        }
        let minimum = match kind {
            HidKind::Keyboard => 8,
            HidKind::Mouse => 3,
        };
        if mps < minimum {
            return false;
        }
        let (report, report_phys) = match alloc_coherent(HID_REPORT_BYTES) {
            Some(pair) => pair,
            None => return false,
        };
        if report_phys > u64::from(u32::MAX) {
            free_coherent(report, HID_REPORT_BYTES);
            return false;
        }
        let mps = if low_speed {
            8
        } else {
            mps.clamp(1, HID_REPORT_BYTES as u16)
        };
        let qh_index = match kind {
            HidKind::Keyboard => QH_KBD,
            HidKind::Mouse => QH_MOUSE,
        };
        let td = self.td(slot);
        core::ptr::write_bytes(td as *mut u8, 0, core::mem::size_of::<UhciTd>());
        self.hid[slot] = HidDevice {
            active: true,
            kind,
            addr,
            low_speed,
            endpoint,
            mps,
            toggle: false,
            errors: 0,
            qh: self.qh(qh_index),
            td,
            report,
            report_phys,
            prev_keys: [0; 6],
            repeat_key: 0,
            repeat_tick: 0,
        };
        self.hid_queue(slot);

        let (name, model) = match kind {
            HidKind::Keyboard => ("USBKBD", "USB HID Boot Keyboard"),
            HidKind::Mouse => ("USBMOU", "USB HID Boot Mouse"),
        };
        let _ = crate::drivers::purple_detect::register(
            crate::drivers::purple_detect::DeviceCategory::Input,
            name,
            "USB-IF",
            model,
            "USB",
            u64::from(addr),
            0,
            crate::drivers::purple_detect::DeviceState::Active,
        );

        crate::drivers::serial::print("UHCI: HID ");
        crate::drivers::serial::print(if kind == HidKind::Keyboard {
            "keyboard"
        } else {
            "mouse"
        });
        crate::drivers::serial::print(" ready at address ");
        crate::drivers::serial::print_u64(u64::from(addr));
        crate::drivers::serial::print(", endpoint ");
        crate::drivers::serial::print_u64(u64::from(endpoint));
        crate::drivers::serial::println("");
        true
    }

    /* --------------------------------------------------------------------- */
    /* Transfer descriptors                                                  */
    /* --------------------------------------------------------------------- */

    unsafe fn init_td(
        &self,
        td: *mut UhciTd,
        pid: u8,
        addr: u8,
        endpoint: u8,
        toggle: bool,
        len: usize,
        buffer: u64,
        low_speed: bool,
    ) {
        let mut status = TD_ACTIVE | (3 << TD_ERR_SHIFT);
        if low_speed {
            status |= TD_LOW_SPEED;
        }
        let token = td_token(pid, addr, endpoint, toggle, len);
        core::ptr::write_volatile(core::ptr::addr_of_mut!((*td).link), UHCI_PTR_TERM);
        core::ptr::write_volatile(core::ptr::addr_of_mut!((*td).status), status);
        core::ptr::write_volatile(core::ptr::addr_of_mut!((*td).token), token);
        core::ptr::write_volatile(core::ptr::addr_of_mut!((*td).buffer), buffer as u32);
    }

    unsafe fn link_td(&self, prev: *mut UhciTd, next: *mut UhciTd) {
        if prev.is_null() {
            return;
        }
        core::ptr::write_volatile(
            core::ptr::addr_of_mut!((*prev).link),
            self.td_phys_of(next) | UHCI_PTR_DEPTH,
        );
    }

    /// Queue a fully built TD chain on `qh_index` and wait for every TD to
    /// retire. On error or timeout the controller is halted, the chain is
    /// neutralized and the controller restarted.
    unsafe fn run_chain(&mut self, qh_index: usize, first: *mut UhciTd, count: usize) -> bool {
        if !self.ready || self.qh_pool.is_null() || self.td_pool.is_null() || first.is_null() {
            return false;
        }
        let qh = self.qh(qh_index);
        fence(Ordering::SeqCst);
        core::ptr::write_volatile(
            core::ptr::addr_of_mut!((*qh).element),
            self.td_phys_of(first),
        );
        fence(Ordering::SeqCst);

        let start = crate::drivers::pit::monotonic_nanos();
        let mut spins = 0u32;
        let completed = loop {
            let mut all_done = true;
            let mut error = false;
            let mut chain_ok = true;
            let mut td = first;
            for index in 0..count {
                let status = core::ptr::read_volatile(core::ptr::addr_of!((*td).status));
                if (status & TD_ACTIVE) != 0 {
                    all_done = false;
                } else if (status & TD_ERROR_BITS) != 0 {
                    error = true;
                }
                if index + 1 < count {
                    let link = core::ptr::read_volatile(core::ptr::addr_of!((*td).link));
                    if (link & UHCI_PTR_TERM) != 0 {
                        chain_ok = false;
                        break;
                    }
                    td = (link & UHCI_PTR_MASK) as *mut UhciTd;
                }
            }
            if !chain_ok {
                break false;
            }
            if error {
                break false;
            }
            if all_done {
                break true;
            }
            spins = spins.wrapping_add(1);
            if spins > CHAIN_MAX_SPINS
                || crate::drivers::pit::monotonic_nanos().saturating_sub(start) > CHAIN_TIMEOUT_NS
            {
                break false;
            }
            core::hint::spin_loop();
        };

        if completed {
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*qh).element), UHCI_PTR_TERM);
            fence(Ordering::SeqCst);
        } else {
            self.abort_chain(qh_index, first, count);
        }
        completed
    }

    unsafe fn abort_chain(&mut self, qh_index: usize, first: *mut UhciTd, count: usize) {
        self.stop_controller();
        self.write16(REG_USBSTS, USBSTS_ALL);
        let qh = self.qh(qh_index);
        core::ptr::write_volatile(core::ptr::addr_of_mut!((*qh).element), UHCI_PTR_TERM);
        let mut td = first;
        for index in 0..count {
            let status = core::ptr::read_volatile(core::ptr::addr_of!((*td).status));
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*td).status), status & !TD_ACTIVE);
            if index + 1 < count {
                let link = core::ptr::read_volatile(core::ptr::addr_of!((*td).link));
                if (link & UHCI_PTR_TERM) != 0 {
                    break;
                }
                td = (link & UHCI_PTR_MASK) as *mut UhciTd;
            }
        }
        if self.start_controller().is_err() {
            self.ready = false;
        }
    }

    /// Perform one control transfer (setup + optional data + status).
    /// Returns the number of bytes transferred for IN transfers or the data
    /// length for OUT transfers.
    unsafe fn control_xfer(
        &mut self,
        addr: u8,
        low_speed: bool,
        mps: u16,
        setup: [u8; 8],
        data: &mut [u8],
        dir: TransferDirection,
    ) -> Option<usize> {
        if !self.ready || data.len() > CTRL_MAX_DATA {
            return None;
        }
        let mps = usize::from(mps.clamp(8, 64));
        let data_len = data.len();
        let data_tds = (data_len + mps - 1) / mps;
        let total_tds = 2 + data_tds;
        if total_tds > TD_POOL_LEN - TD_RESERVED {
            return None;
        }

        for (index, byte) in setup.iter().enumerate() {
            core::ptr::write_volatile(self.ctrl_data.wrapping_add(index), *byte);
        }
        if dir == TransferDirection::Out {
            for (index, byte) in data.iter().enumerate() {
                core::ptr::write_volatile(
                    self.ctrl_data.wrapping_add(CTRL_DATA_OFFSET + index),
                    *byte,
                );
            }
        }
        fence(Ordering::SeqCst);

        let first = self.td(TD_RESERVED);
        let setup_td = self.td(TD_RESERVED);
        self.init_td(
            setup_td,
            PID_SETUP,
            addr,
            0,
            false,
            8,
            self.ctrl_data_phys,
            low_speed,
        );
        let mut prev = setup_td;

        let mut offset = 0usize;
        let mut toggle = true; /* data stage starts at DATA1 */
        for packet in 0..data_tds {
            let chunk = (data_len - offset).min(mps);
            let td = self.td(TD_RESERVED + 1 + packet);
            let pid = match dir {
                TransferDirection::In => PID_IN,
                TransferDirection::Out => PID_OUT,
            };
            self.init_td(
                td,
                pid,
                addr,
                0,
                toggle,
                chunk,
                self.ctrl_data_phys + (CTRL_DATA_OFFSET + offset) as u64,
                low_speed,
            );
            self.link_td(prev, td);
            prev = td;
            toggle = !toggle;
            offset += chunk;
        }

        let status_pid = if data_len == 0 || dir == TransferDirection::In {
            PID_OUT
        } else {
            PID_IN
        };
        let status_td = self.td(TD_RESERVED + 1 + data_tds);
        self.init_td(status_td, status_pid, addr, 0, true, 0, 0, low_speed);
        self.link_td(prev, status_td);

        if !self.run_chain(QH_CTRL, first, total_tds) {
            return None;
        }

        let mut actual = 0usize;
        for packet in 0..data_tds {
            let td = self.td(TD_RESERVED + 1 + packet);
            let status = core::ptr::read_volatile(core::ptr::addr_of!((*td).status));
            actual = actual.saturating_add(td_actual_length(status));
        }
        let actual = actual.min(data_len);

        if dir == TransferDirection::In {
            fence(Ordering::SeqCst);
            for index in 0..actual {
                data[index] =
                    core::ptr::read_volatile(self.ctrl_data.wrapping_add(CTRL_DATA_OFFSET + index));
            }
            Some(actual)
        } else {
            Some(data_len)
        }
    }

    /// Bulk transfer using the bulk queue head. Low-speed bulk is invalid.
    unsafe fn bulk_xfer(
        &mut self,
        addr: u8,
        endpoint: u8,
        mps: u16,
        dir: TransferDirection,
        data: &mut [u8],
    ) -> Option<usize> {
        if !self.ready || data.is_empty() || data.len() > CTRL_MAX_DATA {
            return None;
        }
        let mps = usize::from(mps.clamp(1, 64));
        let data_len = data.len();
        let td_count = (data_len + mps - 1) / mps;
        if td_count > TD_POOL_LEN - TD_RESERVED {
            return None;
        }
        if dir == TransferDirection::Out {
            for (index, byte) in data.iter().enumerate() {
                core::ptr::write_volatile(
                    self.ctrl_data.wrapping_add(CTRL_DATA_OFFSET + index),
                    *byte,
                );
            }
        }
        fence(Ordering::SeqCst);

        let toggle_index = usize::from(addr & 0x7F) * 32
            + usize::from(endpoint & 0x0F) * 2
            + usize::from(dir == TransferDirection::In);
        let mut toggle = *self.bulk_toggle.get(toggle_index).unwrap_or(&false);

        let first = self.td(TD_RESERVED);
        let mut prev: *mut UhciTd = core::ptr::null_mut();
        let mut offset = 0usize;
        for packet in 0..td_count {
            let chunk = (data_len - offset).min(mps);
            let td = self.td(TD_RESERVED + packet);
            let pid = match dir {
                TransferDirection::In => PID_IN,
                TransferDirection::Out => PID_OUT,
            };
            self.init_td(
                td,
                pid,
                addr,
                endpoint,
                toggle,
                chunk,
                self.ctrl_data_phys + (CTRL_DATA_OFFSET + offset) as u64,
                false,
            );
            self.link_td(prev, td);
            prev = td;
            toggle = !toggle;
            offset += chunk;
        }

        if !self.run_chain(QH_BULK, first, td_count) {
            return None;
        }
        if let Some(saved) = self.bulk_toggle.get_mut(toggle_index) {
            *saved = toggle;
        }

        if dir == TransferDirection::In {
            let mut actual = 0usize;
            for packet in 0..td_count {
                let td = self.td(TD_RESERVED + packet);
                let status = core::ptr::read_volatile(core::ptr::addr_of!((*td).status));
                actual = actual.saturating_add(td_actual_length(status));
            }
            let actual = actual.min(data_len);
            fence(Ordering::SeqCst);
            for index in 0..actual {
                data[index] =
                    core::ptr::read_volatile(self.ctrl_data.wrapping_add(CTRL_DATA_OFFSET + index));
            }
            Some(actual)
        } else {
            Some(data_len)
        }
    }

    /// One interrupt IN packet on a full- or low-speed endpoint. Returns the
    /// number of bytes the device sent.
    unsafe fn interrupt_xfer(
        &mut self,
        addr: u8,
        low_speed: bool,
        endpoint: u8,
        mps: u16,
        data: &mut [u8],
    ) -> Option<usize> {
        if !self.ready || data.is_empty() {
            return None;
        }
        let mps = usize::from(mps.clamp(1, 64));
        let len = data.len().min(mps);
        let toggle_index = usize::from(addr & 0x7F) * 32 + usize::from(endpoint & 0x0F) * 2 + 1;
        let toggle = *self.bulk_toggle.get(toggle_index).unwrap_or(&false);

        let td = self.td(TD_RESERVED);
        self.init_td(
            td,
            PID_IN,
            addr,
            endpoint,
            toggle,
            len,
            self.ctrl_data_phys + CTRL_DATA_OFFSET as u64,
            low_speed,
        );
        if !self.run_chain(QH_BULK, td, 1) {
            return None;
        }
        if let Some(saved) = self.bulk_toggle.get_mut(toggle_index) {
            *saved = !toggle;
        }

        let status = core::ptr::read_volatile(core::ptr::addr_of!((*td).status));
        let actual = td_actual_length(status).min(len);
        fence(Ordering::SeqCst);
        for index in 0..actual {
            data[index] =
                core::ptr::read_volatile(self.ctrl_data.wrapping_add(CTRL_DATA_OFFSET + index));
        }
        Some(actual)
    }

    /* --------------------------------------------------------------------- */
    /* HID interrupt endpoints                                               */
    /* --------------------------------------------------------------------- */

    unsafe fn hid_queue(&mut self, slot: usize) {
        let dev = self.hid[slot];
        if !dev.active || dev.td.is_null() || dev.qh.is_null() {
            return;
        }
        let td = dev.td;
        let token = td_token(
            PID_IN,
            dev.addr,
            dev.endpoint,
            dev.toggle,
            usize::from(dev.mps),
        );
        let status = TD_ACTIVE | (3 << TD_ERR_SHIFT) | if dev.low_speed { TD_LOW_SPEED } else { 0 };
        core::ptr::write_volatile(core::ptr::addr_of_mut!((*td).link), UHCI_PTR_TERM);
        core::ptr::write_volatile(core::ptr::addr_of_mut!((*td).status), status);
        core::ptr::write_volatile(core::ptr::addr_of_mut!((*td).token), token);
        core::ptr::write_volatile(
            core::ptr::addr_of_mut!((*td).buffer),
            dev.report_phys as u32,
        );
        fence(Ordering::SeqCst);
        core::ptr::write_volatile(
            core::ptr::addr_of_mut!((*dev.qh).element),
            self.td_phys_of(td),
        );
        fence(Ordering::SeqCst);
    }

    unsafe fn poll_hid(&mut self, slot: usize) {
        let mut dev = self.hid[slot];
        if !dev.active || dev.td.is_null() {
            return;
        }
        let status = core::ptr::read_volatile(core::ptr::addr_of!((*dev.td).status));
        if (status & TD_ACTIVE) != 0 {
            return;
        }
        // The controller updates the QH element pointer after retiring the
        // TD. Only re-arm once it has released the queue head.
        let element = core::ptr::read_volatile(core::ptr::addr_of!((*dev.qh).element));
        if element != UHCI_PTR_TERM {
            return;
        }

        if (status & TD_ERROR_BITS) != 0 {
            dev.errors = dev.errors.saturating_add(1);
            if dev.errors >= 8 {
                dev.active = false;
                self.hid[slot] = dev;
                return;
            }
        } else if (status & TD_NAK) == 0 {
            fence(Ordering::SeqCst);
            let length = td_actual_length(status).min(usize::from(dev.mps));
            let report = core::slice::from_raw_parts(dev.report, length);
            match dev.kind {
                HidKind::Keyboard => Self::handle_kbd_report(&mut dev, report),
                HidKind::Mouse => Self::handle_mouse_report(report),
            }
            dev.toggle = !dev.toggle;
            dev.errors = 0;
        }
        self.hid[slot] = dev;
        self.hid_queue(slot);
    }

    /* --------------------------------------------------------------------- */
    /* HID report decoding                                                   */
    /* --------------------------------------------------------------------- */

    fn handle_kbd_report(dev: &mut HidDevice, report: &[u8]) {
        if report.len() < 8 {
            return;
        }
        let mod_byte = report[0];
        let mut modifiers = 0u8;
        if (mod_byte & 0x22) != 0 {
            modifiers |= KBD_MOD_SHIFT;
        }
        if (mod_byte & 0x11) != 0 {
            modifiers |= KBD_MOD_CTRL;
        }
        if (mod_byte & 0x44) != 0 {
            modifiers |= KBD_MOD_ALT;
        }

        let keys: [u8; 6] = match report[2..8].try_into() {
            Ok(keys) => keys,
            Err(_) => return,
        };
        let caps_pressed = keys.contains(&0x39) && !dev.prev_keys.contains(&0x39);
        if caps_pressed {
            keyboard::toggle_usb_caps();
        }
        let caps = keyboard::caps_lock_active();
        let now = crate::drivers::pit::get_ticks();

        // Keep modifier state in sync even when no printable key is held.
        keyboard::inject_usb_input(&[], modifiers);

        for &code in &keys {
            if code < 4 || code == 0x39 {
                continue;
            }
            let is_new = !dev.prev_keys.contains(&code);
            let should_emit = if is_new {
                dev.repeat_key = code;
                dev.repeat_tick = now;
                true
            } else if code == dev.repeat_key && now.saturating_sub(dev.repeat_tick) >= 40 {
                dev.repeat_tick = now.saturating_sub(34);
                true
            } else {
                false
            };
            if should_emit {
                let sequence = hid_usage_to_bytes(code, modifiers, caps);
                if !sequence.is_empty() {
                    keyboard::inject_usb_input(sequence, modifiers);
                }
            }
        }

        if !keys.contains(&dev.repeat_key) {
            dev.repeat_key = 0;
        }
        dev.prev_keys = keys;
    }

    fn handle_mouse_report(report: &[u8]) {
        if report.len() < 3 {
            return;
        }
        let buttons = report[0] & 0x07;
        let dx = report[1] as i8;
        // HID Y grows downwards, the PS/2 path the mouse driver consumes
        // treats positive dy as "up".
        let dy = (report[2] as i8).wrapping_neg();
        let mut flags = 0x08 | buttons; /* bit 3 is the PS/2 sync bit */
        if dx < 0 {
            flags |= 0x10;
        }
        if dy < 0 {
            flags |= 0x20;
        }
        // The PS/2 driver may be in 4-byte (wheel) mode; keep its packet
        // framing in sync by appending a zero wheel delta when needed.
        let wheel_mode = crate::drivers::mouse::MOUSE.lock().has_wheel;
        crate::drivers::mouse::handle_byte(flags);
        crate::drivers::mouse::handle_byte(dx as u8);
        crate::drivers::mouse::handle_byte(dy as u8);
        if wheel_mode {
            crate::drivers::mouse::handle_byte(0);
        }
    }
}

/* ------------------------------------------------------------------------- */
/* Global controller                                                         */
/* ------------------------------------------------------------------------- */

pub static UHCI: Spinlock<UhciController> = Spinlock::new(UhciController::new());

/// Probe PCI for the first UHCI controller and bring it up. Only the first
/// controller is driven (see the module documentation).
pub fn init() {
    let mut found: Option<crate::drivers::pci::PciDevice> = None;
    crate::drivers::pci::for_each_device(|dev| {
        if found.is_none() && dev.class_id == 0x0C && dev.subclass_id == 0x03 && dev.prog_if == 0x00
        {
            found = Some(*dev);
        }
    });

    let Some(dev) = found else {
        crate::drivers::serial::println("UHCI: no USB 1.1 host controller found");
        return;
    };

    crate::drivers::pci::enable_bus_mastering(dev.bus, dev.slot, dev.func);

    let mut uhci = UHCI.lock();
    match unsafe { uhci.init_hw(&dev) } {
        Ok(()) => {
            let _ = crate::drivers::purple_detect::register(
                crate::drivers::purple_detect::DeviceCategory::Bus,
                "UHCI",
                "Intel",
                "USB 1.1 UHCI Host Controller",
                "PCI",
                u64::from(uhci.io_base),
                dev.irq_line,
                crate::drivers::purple_detect::DeviceState::Active,
            );
            crate::drivers::serial::print("UHCI: USB 1.1 host controller online (I/O 0x");
            crate::drivers::serial::print_hex(u64::from(uhci.io_base));
            crate::drivers::serial::print(", Root Ports: ");
            crate::drivers::serial::print_u64(u64::from(uhci.num_ports));
            crate::drivers::serial::println(")");
        }
        Err(err) => {
            crate::drivers::serial::print("UHCI: initialization failed: ");
            crate::drivers::serial::println(err);
        }
    }
}

/// Service the HID interrupt endpoints. Must be called from the periodic
/// input-polling path (the module cannot hook `keyboard::poll_hardware`
/// itself without editing `keyboard.rs`).
pub fn poll() {
    if let Some(mut uhci) = UHCI.try_lock() {
        if !uhci.ready {
            return;
        }
        unsafe {
            uhci.poll_hid(0);
            uhci.poll_hid(1);
        }
    }
}

/// Alias matching `usb::poll_keyboard` for call-site convenience.
pub fn poll_keyboard() {
    poll();
}

/// Generic control transfer for an already addressed device.
///
/// `setup` is the raw 8-byte setup packet, `data` the data stage buffer and
/// `dir` the direction of the data stage. Returns the number of bytes
/// transferred, or `None` on timeout, stall or invalid arguments.
pub fn control_transfer(
    addr: u8,
    low_speed: bool,
    setup: [u8; 8],
    data: &mut [u8],
    dir: TransferDirection,
) -> Option<usize> {
    let mut uhci = UHCI.lock();
    if !uhci.ready {
        return None;
    }
    let mps = uhci.ep0_mps[usize::from(addr & 0x7F)].max(8);
    unsafe { uhci.control_xfer(addr, low_speed, mps, setup, data, dir) }
}

/// Bulk transfer on an addressed full-speed device. `mps` is the endpoint's
/// maximum packet size from its endpoint descriptor.
pub fn bulk_transfer(
    addr: u8,
    endpoint: u8,
    mps: u16,
    dir: TransferDirection,
    data: &mut [u8],
) -> Option<usize> {
    let mut uhci = UHCI.lock();
    if !uhci.ready {
        return None;
    }
    unsafe { uhci.bulk_xfer(addr, endpoint, mps, dir, data) }
}

/// One-shot interrupt IN transfer (for HID or any interrupt endpoint). The
/// persistent HID path used by `poll()` is separate and does not need this.
pub fn interrupt_in(
    addr: u8,
    low_speed: bool,
    endpoint: u8,
    mps: u16,
    data: &mut [u8],
) -> Option<usize> {
    let mut uhci = UHCI.lock();
    if !uhci.ready {
        return None;
    }
    unsafe { uhci.interrupt_xfer(addr, low_speed, endpoint, mps, data) }
}

/// Whether the UHCI controller has been initialized successfully.
pub fn is_ready() -> bool {
    UHCI.lock().ready
}

/* ------------------------------------------------------------------------- */
/* Helpers                                                                   */
/* ------------------------------------------------------------------------- */

const fn setup_packet(
    request_type: u8,
    request: u8,
    value: u16,
    index: u16,
    length: u16,
) -> [u8; 8] {
    [
        request_type,
        request,
        (value & 0xFF) as u8,
        (value >> 8) as u8,
        (index & 0xFF) as u8,
        (index >> 8) as u8,
        (length & 0xFF) as u8,
        (length >> 8) as u8,
    ]
}

fn td_token(pid: u8, addr: u8, endpoint: u8, toggle: bool, len: usize) -> u32 {
    let len = len.min(0x800) as u32;
    let toggle_bit = if toggle { TD_TOKEN_TOGGLE } else { 0 };
    u32::from(pid)
        | ((u32::from(addr) & 0x7F) << TD_TOKEN_DEVADDR_SHIFT)
        | ((u32::from(endpoint) & 0x0F) << TD_TOKEN_ENDPOINT_SHIFT)
        | toggle_bit
        | (len.wrapping_sub(1) & TD_TOKEN_EXPLEN_MASK) << TD_TOKEN_EXPLEN_SHIFT
}

fn td_actual_length(status: u32) -> usize {
    (((status & TD_ACTLEN_MASK) + 1) & TD_ACTLEN_MASK) as usize
}

fn hid_usage_to_bytes(usage: u8, modifiers: u8, caps: bool) -> &'static [u8] {
    let shift = (modifiers & KBD_MOD_SHIFT) != 0;
    let ctrl = (modifiers & KBD_MOD_CTRL) != 0;

    if (0x04..=0x1D).contains(&usage) {
        let idx = usize::from(usage - 0x04);
        if ctrl {
            const CTRL_LETTERS: [&[u8]; 26] = [
                b"\x01", b"\x02", b"\x03", b"\x04", b"\x05", b"\x06", b"\x07", b"\x08", b"\x09",
                b"\x0a", b"\x0b", b"\x0c", b"\x0d", b"\x0e", b"\x0f", b"\x10", b"\x11", b"\x12",
                b"\x13", b"\x14", b"\x15", b"\x16", b"\x17", b"\x18", b"\x19", b"\x1a",
            ];
            return CTRL_LETTERS[idx];
        }
        let upper = shift ^ caps;
        const LOWER: [&[u8]; 26] = [
            b"a", b"b", b"c", b"d", b"e", b"f", b"g", b"h", b"i", b"j", b"k", b"l", b"m", b"n",
            b"o", b"p", b"q", b"r", b"s", b"t", b"u", b"v", b"w", b"x", b"y", b"z",
        ];
        const UPPER: [&[u8]; 26] = [
            b"A", b"B", b"C", b"D", b"E", b"F", b"G", b"H", b"I", b"J", b"K", b"L", b"M", b"N",
            b"O", b"P", b"Q", b"R", b"S", b"T", b"U", b"V", b"W", b"X", b"Y", b"Z",
        ];
        return if upper { UPPER[idx] } else { LOWER[idx] };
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
        (0x4A, _) => b"\x1b[H",       // Home
        (0x4B, _) => b"\x1b[5~",      // Page Up
        (0x4C, _) => b"\x1b[3~",      // Delete
        (0x4D, _) => b"\x1b[F",       // End
        (0x4E, _) => b"\x1b[6~",      // Page Down
        (0x4F, _) => b"\x1b[C",       // Right
        (0x50, _) => b"\x1b[D",       // Left
        (0x51, true) => b"\x1b[1;2B", // Shift+Down
        (0x51, false) => b"\x1b[B",   // Down
        (0x52, true) => b"\x1b[1;2A", // Shift+Up
        (0x52, false) => b"\x1b[A",   // Up
        (0x54, _) => b"/",
        (0x55, _) => b"*",
        (0x56, _) => b"-",
        (0x57, _) => b"+",
        (0x59, _) => b"1",
        (0x5A, _) => b"2",
        (0x5B, _) => b"3",
        (0x5C, _) => b"4",
        (0x5D, _) => b"5",
        (0x5E, _) => b"6",
        (0x5F, _) => b"7",
        (0x60, _) => b"8",
        (0x61, _) => b"9",
        (0x62, _) => b"0",
        (0x63, _) => b".",
        _ => b"",
    }
}
