//! USB host controller drivers (APDRV ABI v3 module for Purple OS / Aegis64).
//!
//! Ports the kernel's USB host controller drivers out of the boot core:
//!
//! - **xHCI** (USB 3.x) from `src/drivers/usb.rs` (XC)
//! - **EHCI** (USB 2.0) from `src/drivers/usb_ehci.rs` (HC)
//! - **UHCI** (USB 1.1) from `src/drivers/usb_uhci.rs` (HC)
//!
//! The host-controller cores (reset/init, command/event/transfer rings,
//! control/bulk/interrupt transfers, root-port reset and enumeration) are
//! ported here. Device *class* drivers (HID, CDC-ACM, USB audio, mass
//! storage) need kernel-side registration APIs that the current APDRV ABI
//! does not expose; USB mass storage is the exception because ABI v3 has a
//! block-device registration surface, so the xHCI path registers its BOT LUN
//! as a block device. HID reports are decoded and logged as a placeholder.
//!
//! See `REPORT.md` for the per-controller port inventory, required kernel
//! services and verification status.

#![no_std]
#![no_main]

use aegis_driver_sdk::*;
use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::ops::{Deref, DerefMut};
use core::ptr;
use core::sync::atomic::{fence, AtomicBool, Ordering};

/* ========================================================================= */
/* Shared plumbing                                                           */
/* ========================================================================= */

/// Minimal SMP spin lock (the kernel `Spinlock` is not importable).
struct UsbSpinLock<T> {
    locked: AtomicBool,
    data: UnsafeCell<T>,
}

unsafe impl<T: Send> Sync for UsbSpinLock<T> {}

impl<T> UsbSpinLock<T> {
    const fn new(data: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            data: UnsafeCell::new(data),
        }
    }

    fn lock(&self) -> UsbSpinGuard<'_, T> {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        UsbSpinGuard { lock: self }
    }

    fn try_lock(&self) -> Option<UsbSpinGuard<'_, T>> {
        if self
            .locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            Some(UsbSpinGuard { lock: self })
        } else {
            None
        }
    }
}

struct UsbSpinGuard<'a, T> {
    lock: &'a UsbSpinLock<T>,
}

impl<T> Deref for UsbSpinGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.lock.data.get() }
    }
}

impl<T> DerefMut for UsbSpinGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T> Drop for UsbSpinGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
    }
}

#[inline(always)]
fn usb_dma_barrier() {
    fence(Ordering::SeqCst);
}

/// Allocate coherent DMA memory, returning `(cpu_ptr, phys_addr)`.
fn usb_dma_alloc(bytes: usize) -> Option<(*mut u8, u64)> {
    let mut phys = 0u64;
    let ptr = dma_alloc(bytes as u64, &mut phys);
    if ptr.is_null() || phys == 0 {
        None
    } else {
        Some((ptr, phys))
    }
}

const USB_HEX: [u8; 16] = *b"0123456789abcdef";

extern "C" {
    // Already declared by the SDK; redeclared here so raw byte logs do not
    // need a UTF-8 conversion (which would pull in core panic symbols).
    fn log_str(ptr: *const u8, len: usize);
}

fn usb_log_bytes(bytes: &[u8]) {
    unsafe { log_str(bytes.as_ptr(), bytes.len()) }
}

/// Log `value` as `0x…` (no newline).
fn usb_log_hex(value: u64) {
    let mut buf = [0u8; 18];
    let base = buf.as_mut_ptr();
    unsafe {
        *base = b'0';
        *base.add(1) = b'x';
    }
    let mut n = 2usize;
    let mut started = false;
    for i in (0..16).rev() {
        let nib = ((value >> (i * 4)) & 0xF) as u8;
        if nib != 0 || started || i == 0 {
            started = true;
            unsafe {
                *base.add(n) = *USB_HEX.as_ptr().add(nib as usize);
            }
            n += 1;
        }
    }
    usb_log_bytes(unsafe { core::slice::from_raw_parts(buf.as_ptr(), n) });
}

/// Bounded busy-wait used where the kernel used the PIT. The module ABI
/// exposes no timer import, so timing is a calibrated spin (documented gap).
fn usb_delay_spin(iters: u32) {
    for _ in 0..iters {
        core::hint::spin_loop();
    }
}

fn usb_delay_ms(ms: u32) {
    usb_delay_spin(ms.saturating_mul(100_000));
}

/// PCI class/subclass/prog-if of the supported USB host controllers.
const PCI_CLASS_SERIAL_BUS: u8 = 0x0C;
const PCI_SUBCLASS_USB: u8 = 0x03;
const PCI_PROG_IF_UHCI: u8 = 0x00;
const PCI_PROG_IF_EHCI: u8 = 0x20;
const PCI_PROG_IF_XHCI: u8 = 0x30;

/// MMIO window mapped for xHCI/EHCI (matches the kernel drivers).
const USB_MMIO_WINDOW: u64 = 0x1_0000;

/// Shared USB descriptor constants.
const USB_DT_INTERFACE: u8 = 0x04;
const USB_DT_ENDPOINT: u8 = 0x05;

/* ========================================================================= */
/* xHCI (USB 3.x) - ported from src/drivers/usb.rs                            */
/* ========================================================================= */

/* Capability Register Offsets */
const XHCI_CAP_HCSPARAMS1: usize = 0x04;
const XHCI_CAP_HCCPARAMS1: usize = 0x10;
const XHCI_CAP_DBOFF: usize = 0x14;
const XHCI_CAP_RTSOFF: usize = 0x18;

/* Operational Register Offsets (relative to op_base) */
const XHCI_OP_USBCMD: usize = 0x00;
const XHCI_OP_USBSTS: usize = 0x04;
const XHCI_OP_CRCR: usize = 0x18;
const XHCI_OP_DCBAAP: usize = 0x30;
const XHCI_OP_CONFIG: usize = 0x38;
const XHCI_OP_PORTS_BASE: usize = 0x400;

/* Runtime Interrupter 0 Offsets (relative to rt_base + 0x20) */
const XHCI_IR_IMAN: usize = 0x00;
const XHCI_IR_ERSTSZ: usize = 0x08;
const XHCI_IR_ERSTBA: usize = 0x10;
const XHCI_IR_ERDP: usize = 0x18;

/* USBCMD Register Bits */
const XHCI_CMD_RS: u32 = 0x0000_0001;
const XHCI_CMD_HCRST: u32 = 0x0000_0002;

/* USBSTS Register Bits */
const XHCI_STS_HCH: u32 = 0x0000_0001;
const XHCI_STS_CNR: u32 = 0x0000_0800;

/* PORTSC Register Bits */
const XHCI_PORT_CCS: u32 = 0x0000_0001;
const XHCI_PORT_PED: u32 = 0x0000_0002;
const XHCI_PORT_PR: u32 = 0x0000_0010;
const XHCI_PORT_PP: u32 = 0x0000_0200;
const XHCI_PORT_SPEED_MASK: u32 = 0x0000_3C00;

/* TRB Types */
const TRB_TYPE_NORMAL: u32 = 1;
const TRB_TYPE_SETUP_STAGE: u32 = 2;
const TRB_TYPE_DATA_STAGE: u32 = 3;
const TRB_TYPE_STATUS_STAGE: u32 = 4;
const TRB_TYPE_LINK: u32 = 6;
const TRB_TYPE_ENABLE_SLOT: u32 = 9;
const TRB_TYPE_DISABLE_SLOT: u32 = 10;
const TRB_TYPE_ADDRESS_DEV: u32 = 11;
const TRB_TYPE_CONFIG_EP: u32 = 12;
const TRB_TYPE_EVAL_CTX: u32 = 13;
const TRB_TYPE_TRANSFER_EVENT: u32 = 32;
const TRB_TYPE_CMD_COMPLETION: u32 = 33;

const XHCI_COMMAND_RING_TRBS: usize = 64;
const XHCI_EVENT_RING_TRBS: usize = 256;
const XHCI_XFER_RING_TRBS: usize = 32;
const XHCI_MSC_DMA_BYTES: usize = 4096;
const XHCI_PROBE_DMA_BYTES: usize = 1024;

#[repr(C, packed)]
#[derive(Copy, Clone, Default)]
struct XhciTrb {
    param: u64,
    status: u32,
    control: u32,
}

impl XhciTrb {
    const EMPTY: Self = Self {
        param: 0,
        status: 0,
        control: 0,
    };
}

#[repr(C, packed)]
#[derive(Copy, Clone, Default)]
struct XhciErstEntry {
    base: u64,
    size: u32,
    rsvd: u32,
}

#[derive(Copy, Clone)]
struct XhciTrbRing {
    ptr: *mut XhciTrb,
    phys: u64,
    len: usize,
    index: usize,
    cycle: u8,
    /// TRBs enqueued since the last observed completion. Used to refuse
    /// pushes that would overwrite an unconsumed entry.
    pending: usize,
}

impl XhciTrbRing {
    const fn empty() -> Self {
        Self {
            ptr: ptr::null_mut(),
            phys: 0,
            len: 0,
            index: 0,
            cycle: 1,
            pending: 0,
        }
    }

    unsafe fn alloc(trbs: usize) -> Result<Self, &'static str> {
        let bytes = trbs * core::mem::size_of::<XhciTrb>();
        let (ptr, phys) = usb_dma_alloc(bytes).ok_or("xHCI: failed to alloc TRB ring")?;
        let ptr = ptr as *mut XhciTrb;
        let link = ptr.add(trbs - 1);
        (*link).param = phys;
        (*link).status = 0;
        (*link).control = (TRB_TYPE_LINK << 10) | (1 << 1);
        Ok(Self {
            ptr,
            phys,
            len: trbs,
            index: 0,
            cycle: 1,
            pending: 0,
        })
    }

    unsafe fn push(
        &mut self,
        param: u64,
        status: u32,
        control_no_cycle: u32,
    ) -> Result<(), &'static str> {
        if self.len < 2 || self.pending >= self.len - 1 {
            return Err("xHCI: TRB ring full");
        }
        let trb = self.ptr.add(self.index);
        (*trb).param = param;
        (*trb).status = status;
        (*trb).control = control_no_cycle | u32::from(self.cycle);
        self.pending += 1;
        self.index += 1;
        if self.index == self.len - 1 {
            let link = self.ptr.add(self.index);
            (*link).control = (TRB_TYPE_LINK << 10) | (1 << 1) | u32::from(self.cycle);
            self.cycle ^= 1;
            self.index = 0;
        }
        Ok(())
    }

    fn on_completion(&mut self) {
        self.pending = 0;
    }
}

/// HID boot keyboard on an xHCI interrupt-IN endpoint. The class driver is
/// out of scope for this module; the report is decoded and logged.
#[derive(Copy, Clone)]
struct XhciKbdDevice {
    active: bool,
    slot_id: u8,
    dci: u8,
    mps: u16,
    int_ring: XhciTrbRing,
    report_buf: *mut u8,
    report_phys: u64,
}

impl XhciKbdDevice {
    const fn empty() -> Self {
        Self {
            active: false,
            slot_id: 0,
            dci: 0,
            mps: 8,
            int_ring: XhciTrbRing::empty(),
            report_buf: ptr::null_mut(),
            report_phys: 0,
        }
    }
}

/// One USB mass storage function driven through Bulk-Only Transport.
#[derive(Copy, Clone)]
struct XhciMscDevice {
    active: bool,
    slot_id: u8,
    bulk_in_dci: u8,
    bulk_out_dci: u8,
    bulk_in_ring: XhciTrbRing,
    bulk_out_ring: XhciTrbRing,
    dma_buf: *mut u8,
    dma_phys: u64,
    total_sectors: u64,
    block_size: u32,
    next_tag: u32,
    /// Kernel block-registry slot, `u32::MAX` when not registered.
    blk_slot: u32,
}

impl XhciMscDevice {
    const fn empty() -> Self {
        Self {
            active: false,
            slot_id: 0,
            bulk_in_dci: 0,
            bulk_out_dci: 0,
            bulk_in_ring: XhciTrbRing::empty(),
            bulk_out_ring: XhciTrbRing::empty(),
            dma_buf: ptr::null_mut(),
            dma_phys: 0,
            total_sectors: 0,
            block_size: 512,
            next_tag: 1,
            blk_slot: u32::MAX,
        }
    }
}

struct XhciController {
    cap_base: usize,
    op_base: usize,
    db_base: usize,
    rt_base: usize,
    is_ready: bool,
    max_slots: u8,
    max_ports: u8,
    active_ports: u8,
    ctx_size: usize,
    dcbaa: *mut u64,
    dcbaa_phys: u64,
    cmd_ring: XhciTrbRing,
    evt_ring: *mut XhciTrb,
    evt_ring_phys: u64,
    evt_index: usize,
    evt_cycle: u8,
    /// Events that did not match the waiter that popped them. They are kept
    /// for a later waiter instead of being dropped.
    pending_events: [XhciTrb; 16],
    pending_head: usize,
    pending_len: usize,
    kbd: XhciKbdDevice,
    msc: XhciMscDevice,
}

unsafe impl Send for XhciController {}

impl XhciController {
    const fn new() -> Self {
        Self {
            cap_base: 0,
            op_base: 0,
            db_base: 0,
            rt_base: 0,
            is_ready: false,
            max_slots: 0,
            max_ports: 0,
            active_ports: 0,
            ctx_size: 32,
            dcbaa: ptr::null_mut(),
            dcbaa_phys: 0,
            cmd_ring: XhciTrbRing::empty(),
            evt_ring: ptr::null_mut(),
            evt_ring_phys: 0,
            evt_index: 0,
            evt_cycle: 1,
            pending_events: [XhciTrb::EMPTY; 16],
            pending_head: 0,
            pending_len: 0,
            kbd: XhciKbdDevice::empty(),
            msc: XhciMscDevice::empty(),
        }
    }

    #[inline(always)]
    unsafe fn read_op32(&self, reg: usize) -> u32 {
        ptr::read_volatile((self.op_base + reg) as *const u32)
    }

    #[inline(always)]
    unsafe fn write_op32(&self, reg: usize, val: u32) {
        ptr::write_volatile((self.op_base + reg) as *mut u32, val);
    }

    #[inline(always)]
    unsafe fn write_op64(&self, reg: usize, val: u64) {
        ptr::write_volatile((self.op_base + reg) as *mut u64, val);
    }

    #[inline(always)]
    unsafe fn ring_doorbell(&self, slot: u8, target: u32) {
        let p = (self.db_base + (slot as usize) * 4) as *mut u32;
        ptr::write_volatile(p, target);
    }

    fn init_hw(&mut self, bar0: u64) -> Result<(), &'static str> {
        self.cap_base = bar0 as usize;

        unsafe {
            let cap_len = ptr::read_volatile(self.cap_base as *const u8) as usize;
            let dboff = ptr::read_volatile((self.cap_base + XHCI_CAP_DBOFF) as *const u32) as usize;
            let rtsoff = ptr::read_volatile((self.cap_base + XHCI_CAP_RTSOFF) as *const u32) as usize;
            let hcsparams1 = ptr::read_volatile((self.cap_base + XHCI_CAP_HCSPARAMS1) as *const u32);
            self.max_slots = ((hcsparams1 & 0xFF) as u8).min(64);
            self.max_ports = ((hcsparams1 >> 24) & 0xFF) as u8;
            if cap_len < 0x20
                || cap_len + 0x400 + (self.max_ports as usize) * 0x10 > 65536
                || dboff + ((self.max_slots as usize) + 1) * 4 > 65536
                || rtsoff + 0x40 > 65536
            {
                return Err("xHCI: MMIO offsets exceed mapped 64 KiB window");
            }
            self.op_base = self.cap_base + cap_len;
            self.db_base = self.cap_base + dboff;
            self.rt_base = self.cap_base + rtsoff;

            let hccparams1 = ptr::read_volatile((self.cap_base + XHCI_CAP_HCCPARAMS1) as *const u32);
            self.ctx_size = if (hccparams1 & (1 << 2)) != 0 { 64 } else { 32 };

            // 1. Wait until Controller is Ready (CNR == 0)
            let mut timeout = 50_000;
            while (self.read_op32(XHCI_OP_USBSTS) & XHCI_STS_CNR) != 0 && timeout > 0 {
                core::hint::spin_loop();
                timeout -= 1;
            }
            if timeout == 0 {
                return Err("xHCI: CNR timeout");
            }

            // 2. Halt the controller (RS = 0)
            let cmd = self.read_op32(XHCI_OP_USBCMD);
            self.write_op32(XHCI_OP_USBCMD, cmd & !XHCI_CMD_RS);
            timeout = 50_000;
            while (self.read_op32(XHCI_OP_USBSTS) & XHCI_STS_HCH) == 0 && timeout > 0 {
                core::hint::spin_loop();
                timeout -= 1;
            }
            if timeout == 0 {
                return Err("xHCI: HCH timeout");
            }

            // 3. Reset the controller (HCRST = 1)
            self.write_op32(XHCI_OP_USBCMD, XHCI_CMD_HCRST);
            timeout = 100_000;
            while ((self.read_op32(XHCI_OP_USBCMD) & XHCI_CMD_HCRST) != 0
                || (self.read_op32(XHCI_OP_USBSTS) & XHCI_STS_CNR) != 0)
                && timeout > 0
            {
                core::hint::spin_loop();
                timeout -= 1;
            }
            if timeout == 0 {
                return Err("xHCI: HCRST timeout");
            }

            // 4. Configure Max Slots Enabled
            self.write_op32(XHCI_OP_CONFIG, u32::from(self.max_slots));

            // 5. Allocate DCBAA
            let dcbaa_size = ((self.max_slots as usize + 1) * 8 + 4095) & !4095;
            let (dcbaa_ptr, dcbaa_phys) =
                usb_dma_alloc(dcbaa_size).ok_or("xHCI: failed to alloc DCBAA")?;
            self.dcbaa = dcbaa_ptr as *mut u64;
            self.dcbaa_phys = dcbaa_phys;
            self.write_op64(XHCI_OP_DCBAAP, dcbaa_phys);

            // 6. Allocate Command Ring
            self.cmd_ring = XhciTrbRing::alloc(XHCI_COMMAND_RING_TRBS)?;
            self.write_op64(XHCI_OP_CRCR, self.cmd_ring.phys | u64::from(self.cmd_ring.cycle));

            // 7. Allocate Event Ring & ERST for Interrupter 0
            let evt_bytes = XHCI_EVENT_RING_TRBS * core::mem::size_of::<XhciTrb>();
            let (evt_ptr, evt_phys) =
                usb_dma_alloc(evt_bytes).ok_or("xHCI: failed to alloc Event Ring")?;
            self.evt_ring = evt_ptr as *mut XhciTrb;
            self.evt_ring_phys = evt_phys;
            self.evt_index = 0;
            self.evt_cycle = 1;

            let (erst_ptr, erst_phys) = usb_dma_alloc(core::mem::size_of::<XhciErstEntry>())
                .ok_or("xHCI: failed to alloc ERST")?;
            let erst = erst_ptr as *mut XhciErstEntry;
            (*erst).base = evt_phys;
            (*erst).size = XHCI_EVENT_RING_TRBS as u32;
            (*erst).rsvd = 0;

            let ir0 = self.rt_base + 0x20;
            ptr::write_volatile((ir0 + XHCI_IR_IMAN) as *mut u32, 0x3);
            ptr::write_volatile((ir0 + XHCI_IR_ERSTSZ) as *mut u32, 1);
            ptr::write_volatile((ir0 + XHCI_IR_ERDP) as *mut u64, evt_phys | (1 << 3));
            ptr::write_volatile((ir0 + XHCI_IR_ERSTBA) as *mut u64, erst_phys);

            // 8. Start the Host Controller (RS = 1)
            let current_cmd = self.read_op32(XHCI_OP_USBCMD);
            self.write_op32(XHCI_OP_USBCMD, current_cmd | XHCI_CMD_RS);
            timeout = 50_000;
            while (self.read_op32(XHCI_OP_USBSTS) & XHCI_STS_HCH) != 0 && timeout > 0 {
                core::hint::spin_loop();
                timeout -= 1;
            }
            if timeout == 0 {
                return Err("xHCI: RS timeout");
            }

            self.is_ready = true;

            // 9. Count active ports and enumerate connected devices.
            self.active_ports = 0;
            for p in 0..self.max_ports {
                let port_reg = self.op_base + XHCI_OP_PORTS_BASE + (p as usize * 0x10);
                let portsc = ptr::read_volatile(port_reg as *const u32);
                if (portsc & XHCI_PORT_CCS) != 0 {
                    self.active_ports += 1;
                    if let Err(reason) = self.probe_port(p) {
                        if reason != "No device" {
                            log("USB: xHCI port ");
                            log_u64("", u64::from(p) + 1);
                            log(reason);
                            log("\n");
                        }
                    }
                }
            }
        }

        Ok(())
    }

    unsafe fn pop_event(&mut self) -> Option<XhciTrb> {
        if self.evt_ring.is_null() {
            return None;
        }
        let trb = ptr::read_volatile(self.evt_ring.add(self.evt_index));
        if (trb.control & 1) as u8 != self.evt_cycle {
            return None;
        }
        self.evt_index += 1;
        if self.evt_index == XHCI_EVENT_RING_TRBS {
            self.evt_index = 0;
            self.evt_cycle ^= 1;
        }
        let next_erdp =
            self.evt_ring_phys + (self.evt_index * core::mem::size_of::<XhciTrb>()) as u64;
        let ir0 = self.rt_base + 0x20;
        ptr::write_volatile((ir0 + XHCI_IR_ERDP) as *mut u64, next_erdp | (1 << 3));
        Some(trb)
    }

    fn push_pending(&mut self, ev: XhciTrb) {
        if self.pending_len >= self.pending_events.len() {
            return;
        }
        let idx = (self.pending_head + self.pending_len) % self.pending_events.len();
        unsafe { *self.pending_events.as_mut_ptr().add(idx) = ev };
        self.pending_len += 1;
    }

    fn pop_pending(&mut self) -> Option<XhciTrb> {
        if self.pending_len == 0 {
            return None;
        }
        let ev = unsafe { *self.pending_events.as_ptr().add(self.pending_head) };
        self.pending_head = (self.pending_head + 1) % self.pending_events.len();
        self.pending_len -= 1;
        Some(ev)
    }

    /// Handle an asynchronous keyboard transfer completion. Returns true when
    /// the event belonged to the HID interrupt endpoint (and was consumed).
    unsafe fn handle_kbd_event(&mut self, ev: &XhciTrb) -> bool {
        if !self.kbd.active {
            return false;
        }
        if ((ev.control >> 10) & 0x3F) != TRB_TYPE_TRANSFER_EVENT {
            return false;
        }
        let slot = ((ev.control >> 24) & 0xFF) as u8;
        let ep = ((ev.control >> 16) & 0x1F) as u8;
        if slot != self.kbd.slot_id || ep != self.kbd.dci {
            return false;
        }
        self.kbd.int_ring.on_completion();
        let cc = (ev.status >> 24) & 0xFF;
        if cc == 1 || cc == 13 {
            let report = core::slice::from_raw_parts(self.kbd.report_buf, 8);
            log_hid_boot_report(report);
        }
        self.queue_kbd_transfer();
        true
    }

    unsafe fn wait_for_event(&mut self, expected_type: u32) -> Result<XhciTrb, &'static str> {
        let mut examine_pending = self.pending_len;
        for _ in 0..400_000 {
            let next = if examine_pending > 0 {
                examine_pending -= 1;
                self.pop_pending()
            } else {
                self.pop_event()
            };
            if let Some(ev) = next {
                if self.handle_kbd_event(&ev) {
                    continue;
                }
                let ev_type = (ev.control >> 10) & 0x3F;
                if ev_type == expected_type {
                    let cc = (ev.status >> 24) & 0xFF;
                    if cc == 1 || cc == 13 {
                        return Ok(ev);
                    }
                    return Err("xHCI: completion error");
                }
                self.push_pending(ev);
            }
            core::hint::spin_loop();
        }
        Err("xHCI: event timeout")
    }

    /// Enqueue a command TRB and ring doorbell 0. Kept as the controller's
    /// public command surface (used by the ported command helpers).
    #[allow(dead_code)]
    fn send_command(&mut self, param: u64, status: u32, control: u32) -> Result<(), &'static str> {
        if !self.is_ready || self.cmd_ring.ptr.is_null() {
            return Err("xHCI: not ready");
        }
        unsafe {
            self.cmd_ring.push(param, status, control)?;
            self.ring_doorbell(0, 0);
        }
        Ok(())
    }

    unsafe fn exec_command(
        &mut self,
        param: u64,
        status: u32,
        control: u32,
    ) -> Result<XhciTrb, &'static str> {
        self.cmd_ring.push(param, status, control)?;
        self.ring_doorbell(0, 0);
        let ev = self.wait_for_event(TRB_TYPE_CMD_COMPLETION)?;
        self.cmd_ring.on_completion();
        Ok(ev)
    }

    unsafe fn control_transfer(
        &mut self,
        slot_id: u8,
        ep0: &mut XhciTrbRing,
        bm_request_type: u8,
        b_request: u8,
        w_value: u16,
        w_index: u16,
        w_length: u16,
        data_phys: u64,
    ) -> Result<(), &'static str> {
        let setup_packet: u64 = u64::from(bm_request_type)
            | (u64::from(b_request) << 8)
            | (u64::from(w_value) << 16)
            | (u64::from(w_index) << 32)
            | (u64::from(w_length) << 48);

        let dir_in = (bm_request_type & 0x80) != 0;
        let trt = if w_length == 0 {
            0u32
        } else if dir_in {
            3u32
        } else {
            2u32
        };

        ep0.push(
            setup_packet,
            8,
            (trt << 16) | (TRB_TYPE_SETUP_STAGE << 10) | (1 << 6),
        )?;

        if w_length > 0 {
            let data_dir = if dir_in { 1u32 << 16 } else { 0u32 };
            ep0.push(
                data_phys,
                u32::from(w_length),
                data_dir | (TRB_TYPE_DATA_STAGE << 10),
            )?;
        }

        let status_dir = if w_length == 0 || !dir_in {
            1u32 << 16
        } else {
            0u32
        };
        ep0.push(0, 0, status_dir | (TRB_TYPE_STATUS_STAGE << 10) | (1 << 5))?;

        self.ring_doorbell(slot_id, 1);
        let _ = self
            .wait_for_transfer(slot_id, 1)
            .map_err(|_| "xHCI: control transfer failed")?;
        ep0.on_completion();
        Ok(())
    }

    unsafe fn disable_slot(
        &mut self,
        slot_id: u8,
        out_ctx_ptr: *mut u8,
    ) -> Result<(), &'static str> {
        self.exec_command(
            0,
            0,
            (u32::from(slot_id) << 24) | (TRB_TYPE_DISABLE_SLOT << 10),
        )?;
        ptr::write_volatile(self.dcbaa.add(slot_id as usize), 0);
        dma_free(out_ctx_ptr, (32 * self.ctx_size) as u64);
        Ok(())
    }

    unsafe fn wait_for_transfer(&mut self, slot_id: u8, dci: u8) -> Result<u32, ()> {
        let mut examine_pending = self.pending_len;
        for _ in 0..400_000 {
            let next = if examine_pending > 0 {
                examine_pending -= 1;
                self.pop_pending()
            } else {
                self.pop_event()
            };
            let Some(ev) = next else {
                core::hint::spin_loop();
                continue;
            };
            if self.handle_kbd_event(&ev) {
                continue;
            }
            let ev_type = (ev.control >> 10) & 0x3F;
            let ev_slot = ((ev.control >> 24) & 0xFF) as u8;
            let ev_ep = ((ev.control >> 16) & 0x1F) as u8;
            if ev_type == TRB_TYPE_TRANSFER_EVENT && ev_slot == slot_id && ev_ep == dci {
                let cc = (ev.status >> 24) & 0xFF;
                if cc == 1 || cc == 13 {
                    return Ok(ev.status & 0x00FF_FFFF);
                }
                return Err(());
            }
            self.push_pending(ev);
        }
        Err(())
    }

    unsafe fn probe_port(&mut self, port_idx: u8) -> Result<(), &'static str> {
        let port_reg = self.op_base + XHCI_OP_PORTS_BASE + (port_idx as usize * 0x10);
        let mut portsc = ptr::read_volatile(port_reg as *const u32);
        if (portsc & XHCI_PORT_CCS) == 0 {
            return Err("No device");
        }

        // Reset port if not already enabled.
        if (portsc & XHCI_PORT_PED) == 0 {
            let reset_val = (portsc & XHCI_PORT_PP) | XHCI_PORT_PR;
            ptr::write_volatile(port_reg as *mut u32, reset_val);
            for _ in 0..200_000 {
                portsc = ptr::read_volatile(port_reg as *const u32);
                if (portsc & XHCI_PORT_PR) == 0 && (portsc & XHCI_PORT_PED) != 0 {
                    break;
                }
                core::hint::spin_loop();
            }
        }
        portsc = ptr::read_volatile(port_reg as *const u32);
        if (portsc & XHCI_PORT_PED) == 0 {
            return Err("xHCI: port failed to enable");
        }

        let speed = (portsc & XHCI_PORT_SPEED_MASK) >> 10;
        let port_num = u32::from(port_idx) + 1;

        // 1. Enable Slot
        let slot_ev = self.exec_command(0, 0, TRB_TYPE_ENABLE_SLOT << 10)?;
        let slot_id = ((slot_ev.control >> 24) & 0xFF) as u8;
        if slot_id == 0 || slot_id > self.max_slots {
            return Err("xHCI: invalid slot ID");
        }

        // 2. Allocate Output & Input Device Contexts + EP0 Ring
        let (out_ctx_ptr, out_ctx_phys) =
            usb_dma_alloc(32 * self.ctx_size).ok_or("xHCI: failed to alloc out ctx")?;
        ptr::write_volatile(self.dcbaa.add(slot_id as usize), out_ctx_phys);

        let Some((in_ctx_ptr, in_ctx_phys)) = usb_dma_alloc(33 * self.ctx_size) else {
            let _ = self.disable_slot(slot_id, out_ctx_ptr);
            return Err("xHCI: failed to alloc in ctx");
        };
        let Ok(mut ep0) = XhciTrbRing::alloc(XHCI_XFER_RING_TRBS) else {
            dma_free(in_ctx_ptr, (33 * self.ctx_size) as u64);
            let _ = self.disable_slot(slot_id, out_ctx_ptr);
            return Err("xHCI: failed to alloc EP0 ring");
        };
        let Some((dma_ptr, dma_phys)) = usb_dma_alloc(XHCI_PROBE_DMA_BYTES) else {
            dma_free(ep0.ptr as *mut u8, ring_bytes());
            dma_free(in_ctx_ptr, (33 * self.ctx_size) as u64);
            let _ = self.disable_slot(slot_id, out_ctx_ptr);
            return Err("xHCI: failed to alloc USB desc buf");
        };

        let ep0_mps: u16 = match speed {
            1 | 2 => 8, // Low/Full-Speed: safe initial MPS before DevDesc read
            3 => 64,    // High-Speed
            _ => 512,   // SuperSpeed
        };

        let icc = in_ctx_ptr as *mut u32;
        *icc.add(1) = (1 << 0) | (1 << 1); // Add Slot + EP0

        let slot_ctx = in_ctx_ptr.add(self.ctx_size) as *mut u32;
        *slot_ctx.add(0) = (1 << 27) | (speed << 20); // Context Entries = 1, Speed
        *slot_ctx.add(1) = port_num << 16; // Root Hub Port Number

        let ep0_ctx = in_ctx_ptr.add(2 * self.ctx_size) as *mut u32;
        *ep0_ctx.add(1) = (u32::from(ep0_mps) << 16) | (4 << 3) | (3 << 1); // Control EP, CErr=3
        ptr::write_unaligned(ep0_ctx.add(2) as *mut u64, ep0.phys | 1);
        *ep0_ctx.add(4) = 8; // Average TRB length

        let mut keep_slot = false;
        let result = (|| -> Result<(), &'static str> {
            // 3. Address Device
            self.exec_command(
                in_ctx_phys,
                0,
                (u32::from(slot_id) << 24) | (TRB_TYPE_ADDRESS_DEV << 10),
            )?;

            // 4. Read Device Descriptor (first 8 bytes) to refine EP0 MPS.
            self.control_transfer(slot_id, &mut ep0, 0x80, 6, 0x0100, 0, 8, dma_phys)?;
            let dev_mps = u16::from(*dma_ptr.add(7));
            if dev_mps != 0 && dev_mps != ep0_mps {
                ptr::write_bytes(in_ctx_ptr, 0, 33 * self.ctx_size);
                *icc.add(1) = 1 << 1;
                let ep0_eval = in_ctx_ptr.add(2 * self.ctx_size) as *mut u32;
                *ep0_eval.add(1) = (u32::from(dev_mps) << 16) | (4 << 3) | (3 << 1);
                ptr::write_unaligned(ep0_eval.add(2) as *mut u64, ep0.phys | 1);
                *ep0_eval.add(4) = 8;
                let _ = self.exec_command(
                    in_ctx_phys,
                    0,
                    (u32::from(slot_id) << 24) | (TRB_TYPE_EVAL_CTX << 10),
                );
            }

            // Full device descriptor: vendor/product identify the function.
            let mut vendor_id = 0u16;
            let mut product_id = 0u16;
            if self
                .control_transfer(slot_id, &mut ep0, 0x80, 6, 0x0100, 0, 18, dma_phys)
                .is_ok()
            {
                vendor_id = u16::from_le_bytes([*dma_ptr.add(8), *dma_ptr.add(9)]);
                product_id = u16::from_le_bytes([*dma_ptr.add(10), *dma_ptr.add(11)]);
            }

            // 5. Read Configuration Descriptor header + full payload.
            self.control_transfer(slot_id, &mut ep0, 0x80, 6, 0x0200, 0, 9, dma_phys)?;
            let total_len = u16::from_le_bytes([*dma_ptr.add(2), *dma_ptr.add(3)])
                .clamp(9, XHCI_PROBE_DMA_BYTES as u16);
            self.control_transfer(slot_id, &mut ep0, 0x80, 6, 0x0200, 0, total_len, dma_phys)?;
            let cfg = core::slice::from_raw_parts(dma_ptr, usize::from(total_len));
            let config_val = u16::from(*cfg.get(5).unwrap_or(&1));

            log("USB: xHCI device ");
            usb_log_hex(u64::from(vendor_id));
            log(":");
            usb_log_hex(u64::from(product_id));
            log("\n");

            #[derive(Copy, Clone, PartialEq, Eq)]
            enum IfaceKind {
                None,
                Kbd(u8),
                Msc(u8),
            }

            let mut off = usize::from(*cfg.first().unwrap_or(&9));
            let mut iface_kind = IfaceKind::None;
            let mut kbd_ep: Option<(u8, u8, u16)> = None;
            let mut msc_iface: Option<u8> = None;
            let mut msc_in: Option<(u8, u16)> = None;
            let mut msc_out: Option<(u8, u16)> = None;

            let cfg_base = cfg.as_ptr();
            while off + 2 <= cfg.len() {
                let dlen = usize::from(unsafe { *cfg_base.add(off) });
                if dlen < 2 || off + dlen > cfg.len() {
                    break;
                }
                let dtype = unsafe { *cfg_base.add(off + 1) };
                if dtype == USB_DT_INTERFACE && dlen >= 9 {
                    let iface_num = unsafe { *cfg_base.add(off + 2) };
                    let class = unsafe { *cfg_base.add(off + 5) };
                    let subclass = unsafe { *cfg_base.add(off + 6) };
                    let proto = unsafe { *cfg_base.add(off + 7) };
                    iface_kind = if class == 3 && subclass == 1 && proto == 1 {
                        IfaceKind::Kbd(iface_num)
                    } else if class == 8 && subclass == 6 && proto == 0x50 {
                        msc_iface = Some(iface_num);
                        msc_in = None;
                        msc_out = None;
                        IfaceKind::Msc(iface_num)
                    } else {
                        if class != 0 {
                            log("USB: unsupported interface class ");
                            log_u64("", u64::from(class));
                        }
                        IfaceKind::None
                    };
                } else if dtype == USB_DT_ENDPOINT && dlen >= 7 {
                    let ep_addr = unsafe { *cfg_base.add(off + 2) };
                    let ep_attr = unsafe { *cfg_base.add(off + 3) } & 0x03;
                    let mps = u16::from_le_bytes([
                        unsafe { *cfg_base.add(off + 4) },
                        unsafe { *cfg_base.add(off + 5) },
                    ]) & 0x07FF;
                    match iface_kind {
                        IfaceKind::Kbd(iface_num) if (ep_addr & 0x80) != 0 && ep_attr == 3 => {
                            if kbd_ep.is_none() {
                                kbd_ep = Some((iface_num, ep_addr, mps.max(8)));
                            }
                        }
                        IfaceKind::Msc(_) if ep_attr == 2 => {
                            if (ep_addr & 0x80) != 0 {
                                if msc_in.is_none() {
                                    msc_in = Some((ep_addr, mps.max(8)));
                                }
                            } else if msc_out.is_none() {
                                msc_out = Some((ep_addr, mps.max(8)));
                            }
                        }
                        _ => {}
                    }
                }
                off += dlen;
            }

            if !self.kbd.active {
                if let Some((iface_num, ep_addr, ep_mps)) = kbd_ep {
                    self.configure_kbd(
                        slot_id, port_num, config_val, iface_num, ep_addr, ep_mps, out_ctx_ptr,
                        in_ctx_ptr, in_ctx_phys, &mut ep0,
                    )?;
                    keep_slot = true;
                    return Ok(());
                }
            }

            if let (Some(_iface), Some((in_addr, in_mps)), Some((out_addr, out_mps))) =
                (msc_iface, msc_in, msc_out)
            {
                if !self.msc.active {
                    self.configure_msc(
                        slot_id, port_num, config_val, in_addr, in_mps, out_addr, out_mps,
                        out_ctx_ptr, in_ctx_ptr, in_ctx_phys, &mut ep0,
                    )?;
                    keep_slot = true;
                    return Ok(());
                }
            }

            Err("xHCI: unsupported USB device class")
        })();

        dma_free(dma_ptr, XHCI_PROBE_DMA_BYTES as u64);
        dma_free(in_ctx_ptr, (33 * self.ctx_size) as u64);
        if !keep_slot {
            // The EP0 ring is referenced by the slot's EP0 context, so it may
            // only be released after the slot has been disabled.
            if self.disable_slot(slot_id, out_ctx_ptr).is_ok() {
                dma_free(ep0.ptr as *mut u8, ring_bytes());
            }
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn configure_kbd(
        &mut self,
        slot_id: u8,
        port_num: u32,
        config_val: u16,
        iface_num: u8,
        ep_addr: u8,
        ep_mps: u16,
        out_ctx_ptr: *mut u8,
        in_ctx_ptr: *mut u8,
        in_ctx_phys: u64,
        ep0: &mut XhciTrbRing,
    ) -> Result<(), &'static str> {
        let ep_num = ep_addr & 0x0F;
        if ep_num == 0 || ep_num > 15 {
            return Err("xHCI: invalid endpoint number");
        }
        let dci = ep_num * 2 + 1;

        self.control_transfer(slot_id, ep0, 0x00, 9, config_val, 0, 0, 0)?;
        self.control_transfer(slot_id, ep0, 0x21, 0x0B, 0, u16::from(iface_num), 0, 0)?;
        let _ = self.control_transfer(slot_id, ep0, 0x21, 0x0A, 0, u16::from(iface_num), 0, 0);

        let int_ring = XhciTrbRing::alloc(XHCI_XFER_RING_TRBS)?;
        let Some((report_buf, report_phys)) = usb_dma_alloc(64) else {
            dma_free(int_ring.ptr as *mut u8, ring_bytes());
            return Err("xHCI: failed to alloc HID report buf");
        };

        let icc = in_ctx_ptr as *mut u32;
        ptr::write_bytes(in_ctx_ptr, 0, 33 * self.ctx_size);
        *icc.add(1) = (1 << 0) | (1 << u32::from(dci));

        ptr::copy_nonoverlapping(out_ctx_ptr, in_ctx_ptr.add(self.ctx_size), self.ctx_size);
        let new_slot = in_ctx_ptr.add(self.ctx_size) as *mut u32;
        *new_slot.add(0) = (*new_slot.add(0) & !(0x1F << 27)) | (u32::from(dci) << 27);

        let ep_ctx = in_ctx_ptr.add((usize::from(dci) + 1) * self.ctx_size) as *mut u32;
        *ep_ctx.add(0) = 6 << 16; // Interval = 6 (8 ms FS / 4 ms HS)
        *ep_ctx.add(1) = (u32::from(ep_mps) << 16) | (7 << 3) | (3 << 1); // Interrupt IN, CErr=3
        ptr::write_unaligned(ep_ctx.add(2) as *mut u64, int_ring.phys | 1);
        *ep_ctx.add(4) = 8 | (u32::from(ep_mps) << 16);

        if let Err(err) = self.exec_command(
            in_ctx_phys,
            0,
            (u32::from(slot_id) << 24) | (TRB_TYPE_CONFIG_EP << 10),
        ) {
            dma_free(report_buf, 64);
            dma_free(int_ring.ptr as *mut u8, ring_bytes());
            return Err(err);
        }

        self.kbd = XhciKbdDevice {
            active: true,
            slot_id,
            dci,
            mps: ep_mps,
            int_ring,
            report_buf,
            report_phys,
        };
        self.queue_kbd_transfer();

        log("USB: xHCI HID boot keyboard ready on slot ");
        log_u64("", u64::from(slot_id));
        log_u64("USB: xHCI port ", u64::from(port_num));
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn configure_msc(
        &mut self,
        slot_id: u8,
        port_num: u32,
        config_val: u16,
        in_addr: u8,
        in_mps: u16,
        out_addr: u8,
        out_mps: u16,
        out_ctx_ptr: *mut u8,
        in_ctx_ptr: *mut u8,
        in_ctx_phys: u64,
        ep0: &mut XhciTrbRing,
    ) -> Result<(), &'static str> {
        let in_num = in_addr & 0x0F;
        let out_num = out_addr & 0x0F;
        if in_num == 0 || in_num > 15 || out_num == 0 || out_num > 15 {
            return Err("xHCI: invalid MSC endpoint number");
        }
        let bulk_in_dci = in_num * 2 + 1;
        let bulk_out_dci = out_num * 2;
        let max_dci = bulk_in_dci.max(bulk_out_dci);

        self.control_transfer(slot_id, ep0, 0x00, 9, config_val, 0, 0, 0)?;

        let bulk_in_ring = XhciTrbRing::alloc(XHCI_XFER_RING_TRBS)?;
        let Ok(bulk_out_ring) = XhciTrbRing::alloc(XHCI_XFER_RING_TRBS) else {
            dma_free(bulk_in_ring.ptr as *mut u8, ring_bytes());
            return Err("xHCI: failed to alloc Bulk OUT ring");
        };
        let Some((dma_buf, dma_phys)) = usb_dma_alloc(XHCI_MSC_DMA_BYTES) else {
            dma_free(bulk_in_ring.ptr as *mut u8, ring_bytes());
            dma_free(bulk_out_ring.ptr as *mut u8, ring_bytes());
            return Err("xHCI: failed to alloc MSC DMA buf");
        };

        let icc = in_ctx_ptr as *mut u32;
        ptr::write_bytes(in_ctx_ptr, 0, 33 * self.ctx_size);
        *icc.add(1) = (1 << 0) | (1 << u32::from(bulk_in_dci)) | (1 << u32::from(bulk_out_dci));

        ptr::copy_nonoverlapping(out_ctx_ptr, in_ctx_ptr.add(self.ctx_size), self.ctx_size);
        let new_slot = in_ctx_ptr.add(self.ctx_size) as *mut u32;
        *new_slot.add(0) = (*new_slot.add(0) & !(0x1F << 27)) | (u32::from(max_dci) << 27);

        let bulk_out_ep = in_ctx_ptr.add((usize::from(bulk_out_dci) + 1) * self.ctx_size) as *mut u32;
        *bulk_out_ep.add(1) = (u32::from(out_mps) << 16) | (2 << 3) | (3 << 1); // Bulk OUT, CErr=3
        ptr::write_unaligned(bulk_out_ep.add(2) as *mut u64, bulk_out_ring.phys | 1);
        *bulk_out_ep.add(4) = 512;

        let bulk_in_ep = in_ctx_ptr.add((usize::from(bulk_in_dci) + 1) * self.ctx_size) as *mut u32;
        *bulk_in_ep.add(1) = (u32::from(in_mps) << 16) | (6 << 3) | (3 << 1); // Bulk IN, CErr=3
        ptr::write_unaligned(bulk_in_ep.add(2) as *mut u64, bulk_in_ring.phys | 1);
        *bulk_in_ep.add(4) = 512;

        if let Err(err) = self.exec_command(
            in_ctx_phys,
            0,
            (u32::from(slot_id) << 24) | (TRB_TYPE_CONFIG_EP << 10),
        ) {
            dma_free(dma_buf, XHCI_MSC_DMA_BYTES as u64);
            dma_free(bulk_in_ring.ptr as *mut u8, ring_bytes());
            dma_free(bulk_out_ring.ptr as *mut u8, ring_bytes());
            return Err(err);
        }

        self.msc = XhciMscDevice {
            active: true,
            slot_id,
            bulk_in_dci,
            bulk_out_dci,
            bulk_in_ring,
            bulk_out_ring,
            dma_buf,
            dma_phys,
            total_sectors: 0,
            block_size: 512,
            next_tag: 1,
            blk_slot: u32::MAX,
        };

        // Probe the LUN: TEST UNIT READY (retried) then READ CAPACITY(10).
        let mut ready = false;
        for tag in 1..=2u32 {
            let tur = UsbScsiCbw::test_unit_ready(tag, 0);
            if self.msc_bot(&tur, None, None).is_ok() {
                ready = true;
                break;
            }
        }
        let cap_cbw = UsbScsiCbw::read_capacity10(3, 0);
        let mut cap_buf = [0u8; 8];
        if ready && self.msc_bot(&cap_cbw, Some(&mut cap_buf), None).is_ok() {
            let last_lba = u32::from_be_bytes([cap_buf[0], cap_buf[1], cap_buf[2], cap_buf[3]]);
            let raw_bs = u32::from_be_bytes([cap_buf[4], cap_buf[5], cap_buf[6], cap_buf[7]]);
            let bs = if raw_bs.is_power_of_two() && (512..=4096).contains(&raw_bs) {
                raw_bs
            } else {
                512
            };
            self.msc.total_sectors = u64::from(last_lba) + 1;
            self.msc.block_size = bs;
        } else {
            self.release_msc();
            return Err("xHCI: USB MSC capacity query failed");
        }

        log("USB: xHCI mass storage ready on slot ");
        log_u64("", u64::from(slot_id));
        log_u64("USB: xHCI mass storage sectors ", self.msc.total_sectors);
        log_u64("USB: xHCI mass storage port ", u64::from(port_num));
        // The block device is registered by the probe entry after the
        // controller lock is released (avoids registry/controller ABBA).
        Ok(())
    }

    unsafe fn release_msc(&mut self) {
        let dev = self.msc;
        self.msc = XhciMscDevice::empty();
        if !dev.dma_buf.is_null() {
            dma_free(dev.dma_buf, XHCI_MSC_DMA_BYTES as u64);
        }
        if !dev.bulk_in_ring.ptr.is_null() {
            dma_free(dev.bulk_in_ring.ptr as *mut u8, ring_bytes());
        }
        if !dev.bulk_out_ring.ptr.is_null() {
            dma_free(dev.bulk_out_ring.ptr as *mut u8, ring_bytes());
        }
    }

    unsafe fn queue_kbd_transfer(&mut self) {
        if !self.kbd.active {
            return;
        }
        let phys = self.kbd.report_phys;
        let len = u32::from(self.kbd.mps.min(8));
        if self
            .kbd
            .int_ring
            .push(phys, len, (TRB_TYPE_NORMAL << 10) | (1 << 5) | (1 << 2))
            .is_err()
        {
            return;
        }
        self.ring_doorbell(self.kbd.slot_id, u32::from(self.kbd.dci));
    }

    /// Drain asynchronous events (HID interrupt completions) outside of a
    /// synchronous transfer. Requires a kernel poll hook to run periodically.
    #[allow(dead_code)]
    fn poll_events(&mut self) {
        if !self.is_ready || !self.kbd.active {
            return;
        }
        unsafe {
            let mut processed = 0usize;
            while processed < 16 {
                let Some(ev) = self.pop_event() else {
                    break;
                };
                processed += 1;
                if self.handle_kbd_event(&ev) {
                    continue;
                }
                self.push_pending(ev);
            }
        }
    }

    /* -- Bulk-Only Transport over the MSC bulk rings -- */

    unsafe fn msc_bulk_out(&mut self, data: &[u8]) -> Result<(), ()> {
        let slot = self.msc.slot_id;
        let dci = self.msc.bulk_out_dci;
        let mut offset = 0usize;
        while offset < data.len() {
            let chunk = (data.len() - offset).min(XHCI_MSC_DMA_BYTES);
            ptr::copy_nonoverlapping(data.as_ptr().add(offset), self.msc.dma_buf, chunk);
            usb_dma_barrier();
            let mut ring = self.msc.bulk_out_ring;
            ring.push(
                self.msc.dma_phys,
                chunk as u32,
                (TRB_TYPE_NORMAL << 10) | (1 << 5),
            )
            .map_err(|_| ())?;
            self.msc.bulk_out_ring = ring;
            self.ring_doorbell(slot, u32::from(dci));
            let residue = self.wait_for_transfer(slot, dci)?;
            self.msc.bulk_out_ring.on_completion();
            if residue != 0 {
                return Err(());
            }
            offset += chunk;
        }
        Ok(())
    }

    unsafe fn msc_bulk_in(&mut self, data: &mut [u8]) -> Result<usize, ()> {
        let slot = self.msc.slot_id;
        let dci = self.msc.bulk_in_dci;
        let mut offset = 0usize;
        while offset < data.len() {
            let chunk = (data.len() - offset).min(XHCI_MSC_DMA_BYTES);
            let mut ring = self.msc.bulk_in_ring;
            ring.push(
                self.msc.dma_phys,
                chunk as u32,
                (TRB_TYPE_NORMAL << 10) | (1 << 5) | (1 << 2),
            )
            .map_err(|_| ())?;
            self.msc.bulk_in_ring = ring;
            self.ring_doorbell(slot, u32::from(dci));
            let residue = self.wait_for_transfer(slot, dci)? as usize;
            self.msc.bulk_in_ring.on_completion();
            let got = chunk.saturating_sub(residue.min(chunk));
            usb_dma_barrier();
            ptr::copy_nonoverlapping(self.msc.dma_buf, data.as_mut_ptr().add(offset), got);
            offset += got;
            if got < chunk {
                break;
            }
        }
        Ok(offset)
    }

    unsafe fn msc_bot(
        &mut self,
        cbw: &UsbScsiCbw,
        data_in: Option<&mut [u8]>,
        data_out: Option<&[u8]>,
    ) -> Result<(), ()> {
        if !self.msc.active {
            return Err(());
        }
        self.msc_bulk_out(cbw.as_bytes())?;
        let mut in_len = 0usize;
        if let Some(buf) = data_out {
            self.msc_bulk_out(buf)?;
        } else if let Some(buf) = data_in {
            in_len = self.msc_bulk_in(buf)?;
        }
        let mut csw_bytes = [0u8; USB_BOT_CSW_LEN];
        if self.msc_bulk_in(&mut csw_bytes)? < USB_BOT_CSW_LEN {
            return Err(());
        }
        let csw = UsbScsiCsw::from_bytes(&csw_bytes).ok_or(())?;
        if csw.is_ok(u32::from_le(cbw.tag)) && (in_len == 0 || csw.data_residue == 0) {
            Ok(())
        } else {
            Err(())
        }
    }

    unsafe fn msc_read_blocks(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> i32 {
        if !self.msc.active || self.msc.block_size == 0 || count == 0 {
            return -19;
        }
        let bs = self.msc.block_size as usize;
        let total = (count as usize).saturating_mul(bs);
        if buf.len() < total
            || lba
                .checked_add(u64::from(count))
                .is_none_or(|end| end > self.msc.total_sectors)
            || lba > u32::MAX as u64
        {
            return -22;
        }
        let per_chunk = (XHCI_MSC_DMA_BYTES / bs).max(1).min(u16::MAX as usize);
        let mut done = 0usize;
        while done < count as usize {
            let chunk = (count as usize - done).min(per_chunk);
            let tag = self.alloc_msc_tag();
            let cbw = UsbScsiCbw::read10(
                tag,
                0,
                (lba + done as u64) as u32,
                chunk as u16,
                self.msc.block_size,
            );
            let off = done * bs;
            let data = unsafe { core::slice::from_raw_parts_mut(buf.as_mut_ptr().add(off), chunk * bs) };
            if self.msc_bot(&cbw, Some(data), None).is_err() {
                return -5;
            }
            done += chunk;
        }
        0
    }

    unsafe fn msc_write_blocks(&mut self, lba: u64, count: u32, buf: &[u8]) -> i32 {
        if !self.msc.active || self.msc.block_size == 0 || count == 0 {
            return -19;
        }
        let bs = self.msc.block_size as usize;
        let total = (count as usize).saturating_mul(bs);
        if buf.len() < total
            || lba
                .checked_add(u64::from(count))
                .is_none_or(|end| end > self.msc.total_sectors)
            || lba > u32::MAX as u64
        {
            return -22;
        }
        let per_chunk = (XHCI_MSC_DMA_BYTES / bs).max(1).min(u16::MAX as usize);
        let mut done = 0usize;
        while done < count as usize {
            let chunk = (count as usize - done).min(per_chunk);
            let tag = self.alloc_msc_tag();
            let cbw = UsbScsiCbw::write10(
                tag,
                0,
                (lba + done as u64) as u32,
                chunk as u16,
                self.msc.block_size,
            );
            let off = done * bs;
            let data = unsafe { core::slice::from_raw_parts(buf.as_ptr().add(off), chunk * bs) };
            if self.msc_bot(&cbw, None, Some(data)).is_err() {
                return -5;
            }
            done += chunk;
        }
        0
    }

    fn alloc_msc_tag(&mut self) -> u32 {
        let tag = self.msc.next_tag;
        self.msc.next_tag = self.msc.next_tag.wrapping_add(1).max(1);
        tag
    }
}

fn ring_bytes() -> u64 {
    (XHCI_XFER_RING_TRBS * core::mem::size_of::<XhciTrb>()) as u64
}

fn log_hid_boot_report(report: &[u8]) {
    if report.len() < 8 {
        return;
    }
    log("USB: HID boot report mods=");
    usb_log_hex(u64::from(report.get(0).copied().unwrap_or(0)));
    let mut i = 2;
    while i < 8 {
        let key = report.get(i).copied().unwrap_or(0);
        if key != 0 {
            log(" key=");
            usb_log_hex(u64::from(key));
        }
        i += 1;
    }
    log("\n");
}

static XHCI: UsbSpinLock<XhciController> = UsbSpinLock::new(XhciController::new());

/* -- USB mass-storage BOT/SCSI (ported from src/drivers/storage/usb.rs) --- */

const USB_BOT_CBW_SIGNATURE: u32 = 0x4342_5355; // "USBC" LE
const USB_BOT_CSW_SIGNATURE: u32 = 0x5342_5355; // "USBS" LE
const USB_BOT_CBW_LEN: usize = 31;
const USB_BOT_CSW_LEN: usize = 13;
const CBW_FLAG_DATA_OUT: u8 = 0x00;
const CBW_FLAG_DATA_IN: u8 = 0x80;
const SCSI_TEST_UNIT_READY: u8 = 0x00;
const SCSI_READ_CAPACITY_10: u8 = 0x25;
const SCSI_READ_10: u8 = 0x28;
const SCSI_WRITE_10: u8 = 0x2A;

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct UsbScsiCbw {
    signature: u32,
    tag: u32,
    data_transfer_length: u32,
    flags: u8,
    lun: u8,
    cb_length: u8,
    cb: [u8; 16],
}

impl UsbScsiCbw {
    fn base(tag: u32, lun: u8, cb_length: u8) -> Self {
        Self {
            signature: USB_BOT_CBW_SIGNATURE.to_le(),
            tag: tag.to_le(),
            data_transfer_length: 0,
            flags: CBW_FLAG_DATA_OUT,
            lun: lun & 0x0F,
            cb_length,
            cb: [0u8; 16],
        }
    }

    fn test_unit_ready(tag: u32, lun: u8) -> Self {
        let mut cbw = Self::base(tag, lun, 6);
        cbw.cb[0] = SCSI_TEST_UNIT_READY;
        cbw
    }

    fn read_capacity10(tag: u32, lun: u8) -> Self {
        let mut cbw = Self::base(tag, lun, 10);
        cbw.cb[0] = SCSI_READ_CAPACITY_10;
        cbw.data_transfer_length = 8u32.to_le();
        cbw.flags = CBW_FLAG_DATA_IN;
        cbw
    }

    fn read10(tag: u32, lun: u8, lba: u32, blocks: u16, block_size: u32) -> Self {
        let mut cbw = Self::base(tag, lun, 10);
        cbw.cb[0] = SCSI_READ_10;
        cbw.cb[2..6].copy_from_slice(&lba.to_be_bytes());
        cbw.cb[7..9].copy_from_slice(&blocks.to_be_bytes());
        cbw.data_transfer_length = (u32::from(blocks) * block_size).to_le();
        cbw.flags = CBW_FLAG_DATA_IN;
        cbw
    }

    fn write10(tag: u32, lun: u8, lba: u32, blocks: u16, block_size: u32) -> Self {
        let mut cbw = Self::base(tag, lun, 10);
        cbw.cb[0] = SCSI_WRITE_10;
        cbw.cb[2..6].copy_from_slice(&lba.to_be_bytes());
        cbw.cb[7..9].copy_from_slice(&blocks.to_be_bytes());
        cbw.data_transfer_length = (u32::from(blocks) * block_size).to_le();
        cbw.flags = CBW_FLAG_DATA_OUT;
        cbw
    }

    fn as_bytes(&self) -> &[u8; USB_BOT_CBW_LEN] {
        unsafe { &*(self as *const Self as *const [u8; USB_BOT_CBW_LEN]) }
    }
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct UsbScsiCsw {
    signature: u32,
    tag: u32,
    data_residue: u32,
    status: u8,
}

impl UsbScsiCsw {
    fn from_bytes(bytes: &[u8; USB_BOT_CSW_LEN]) -> Option<Self> {
        let csw = unsafe { *(bytes.as_ptr() as *const Self) };
        if u32::from_le(csw.signature) == USB_BOT_CSW_SIGNATURE {
            Some(csw)
        } else {
            None
        }
    }

    fn is_ok(&self, expected_tag: u32) -> bool {
        u32::from_le(self.tag) == expected_tag && self.status == 0
    }
}

const XHCI_BLK_NAME: &[u8] = b"usb0";

extern "C" fn xhci_blk_read(
    _ctx: *mut c_void,
    lba: u64,
    count: u32,
    buf: *mut u8,
    len: usize,
) -> i32 {
    if buf.is_null() || count == 0 {
        return -22;
    }
    let mut xhci = XHCI.lock();
    if !xhci.is_ready {
        return -19;
    }
    let data = unsafe { core::slice::from_raw_parts_mut(buf, len) };
    unsafe { xhci.msc_read_blocks(lba, count, data) }
}

extern "C" fn xhci_blk_write(
    _ctx: *mut c_void,
    lba: u64,
    count: u32,
    buf: *const u8,
    len: usize,
) -> i32 {
    if buf.is_null() || count == 0 {
        return -22;
    }
    let mut xhci = XHCI.lock();
    if !xhci.is_ready {
        return -19;
    }
    let data = unsafe { core::slice::from_raw_parts(buf, len) };
    unsafe { xhci.msc_write_blocks(lba, count, data) }
}

extern "C" fn xhci_blk_block_size(_ctx: *mut c_void) -> u32 {
    XHCI.lock().msc.block_size
}

extern "C" fn xhci_blk_total_blocks(_ctx: *mut c_void) -> u64 {
    XHCI.lock().msc.total_sectors
}

static XHCI_BLK_OPS: BlockOpsV1 = BlockOpsV1 {
    size: BLOCK_OPS_SIZE,
    version: 1,
    read: Some(xhci_blk_read),
    write: Some(xhci_blk_write),
    flush: None,
    block_size: Some(xhci_blk_block_size),
    total_blocks: Some(xhci_blk_total_blocks),
    quiesce: None,
    release: None,
    name: XHCI_BLK_NAME.as_ptr(),
    name_len: 4,
    category: 2, // StorageCategory::Usb
    reserved: 0,
};

/* ========================================================================= */
/* EHCI (USB 2.0) - ported from src/drivers/usb_ehci.rs                       */
/* ========================================================================= */

const EHCI_CAP_HCIVERSION: usize = 0x02;
const EHCI_CAP_HCSPARAMS: usize = 0x04;
const EHCI_CAP_HCCPARAMS: usize = 0x08;

const EHCI_OP_USBCMD: usize = 0x00;
const EHCI_OP_USBSTS: usize = 0x04;
const EHCI_OP_USBINTR: usize = 0x08;
const EHCI_OP_FRINDEX: usize = 0x0C;
const EHCI_OP_CTRLDSSEGMENT: usize = 0x10;
const EHCI_OP_PERIODICLISTBASE: usize = 0x14;
const EHCI_OP_ASYNCLISTADDR: usize = 0x18;
const EHCI_OP_CONFIGFLAG: usize = 0x40;
const EHCI_OP_PORTSC: usize = 0x44;

const EHCI_CMD_RUN: u32 = 1 << 0;
const EHCI_CMD_RESET: u32 = 1 << 1;
const EHCI_CMD_PSE: u32 = 1 << 4;
const EHCI_CMD_ASE: u32 = 1 << 5;
const EHCI_CMD_IAAD: u32 = 1 << 6;
const EHCI_CMD_ITC_1MS: u32 = 8 << 16;

const EHCI_STS_INT: u32 = 1 << 0;
const EHCI_STS_ERR: u32 = 1 << 1;
const EHCI_STS_PCD: u32 = 1 << 2;
const EHCI_STS_FLR: u32 = 1 << 3;
const EHCI_STS_HSE: u32 = 1 << 4;
const EHCI_STS_IAA: u32 = 1 << 5;
const EHCI_STS_PSS: u32 = 1 << 14;
const EHCI_STS_ASS: u32 = 1 << 15;
const EHCI_STS_HALTED: u32 = 1 << 12;
const EHCI_STS_RWC: u32 =
    EHCI_STS_INT | EHCI_STS_ERR | EHCI_STS_PCD | EHCI_STS_FLR | EHCI_STS_HSE | EHCI_STS_IAA;

const EHCI_PORT_CCS: u32 = 1 << 0;
const EHCI_PORT_CSC: u32 = 1 << 1;
const EHCI_PORT_PE: u32 = 1 << 2;
const EHCI_PORT_PEC: u32 = 1 << 3;
const EHCI_PORT_OCC: u32 = 1 << 5;
const EHCI_PORT_RESET: u32 = 1 << 8;
const EHCI_PORT_LS_MASK: u32 = 3 << 10;
const EHCI_PORT_LS_K: u32 = 1 << 10;
const EHCI_PORT_PP: u32 = 1 << 12;
const EHCI_PORT_OWNER: u32 = 1 << 13;
const EHCI_PORT_RWC: u32 = EHCI_PORT_CSC | EHCI_PORT_PEC | EHCI_PORT_OCC;

const QH_HLP: usize = 0;
const QH_EPCHAR: usize = 1;
const QH_EPCAP: usize = 2;
const QH_CURRENT: usize = 3;
const QH_NEXT_QTD: usize = 4;
const QH_ALT_QTD: usize = 5;
const QH_TOKEN: usize = 6;
const QH_BUF: usize = 7;
const QH_BUF_HI_LAST: usize = 16;

const QH_RL_SHIFT: u32 = 28;
const QH_HEAD: u32 = 1 << 15;
const QH_DTC: u32 = 1 << 14;
const QH_EPS_SHIFT: u32 = 12;
const QH_EPS_HIGH: u32 = 2;
const QH_EP_SHIFT: u32 = 8;
const QH_MAXPKT_SHIFT: u32 = 16;
const QH_MULT_SHIFT: u32 = 30;

const QTD_NEXT: usize = 0;
const QTD_ALT: usize = 1;
const QTD_TOKEN: usize = 2;
const QTD_BUF: usize = 3;
const QTD_BUF_HI: usize = 8;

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

const EHCI_PID_OUT: u32 = 0;
const EHCI_PID_IN: u32 = 1;
const EHCI_PID_SETUP: u32 = 2;

const QH_TYPE: u32 = 1 << 1;
const EHCI_LIST_END: u32 = 1;

const EHCI_PAGE_BYTES: usize = 4096;
const EHCI_DMA_PAGE: usize = EHCI_PAGE_BYTES;

const QH_ASYNC_HEAD_DWORD: usize = 0;
const QH_ASYNC_WORK_DWORD: usize = 24;
const QH_INTERRUPT_DWORD: usize = 48;

const QTD_DWORDS: usize = 16;
const QTD_INTERRUPT: usize = 0;
const QTD_SETUP: usize = 1;
const QTD_DATA: usize = 2;
const QTD_STATUS: usize = 3;

const EHCI_PERIODIC_ENTRIES: usize = 1024;

const EHCI_DATA_CTRL_OFFSET: usize = 0;
const EHCI_DATA_CTRL_BYTES: usize = 256;
const EHCI_DATA_KBD_OFFSET: usize = 256;
const EHCI_KBD_REPORT_LEN: usize = 8;
const EHCI_DATA_SETUP_OFFSET: usize = 512;

const EHCI_MAX_USB_ADDRESS: u8 = 127;
const EHCI_CONTROL_MAXPACKET: u32 = 64;
const EHCI_TRANSFER_SPINS: usize = 2_000_000;

#[derive(Copy, Clone, PartialEq, Eq)]
enum EhciDataDirection {
    In,
    Out,
    None,
}

/// HID boot keyboard state living on the periodic schedule.
#[derive(Copy, Clone)]
#[allow(dead_code)] // fields mirror the kernel driver state; not all are read
struct EhciKbdDevice {
    active: bool,
    addr: u8,
    ep_addr: u8,
    mps: u16,
    qh: *mut u32,
    qtd: *mut u32,
    qtd_phys: u64,
    report: *mut u8,
    report_phys: u64,
}

impl EhciKbdDevice {
    const fn empty() -> Self {
        Self {
            active: false,
            addr: 0,
            ep_addr: 0,
            mps: 8,
            qh: ptr::null_mut(),
            qtd: ptr::null_mut(),
            qtd_phys: 0,
            report: ptr::null_mut(),
            report_phys: 0,
        }
    }
}

/// EHCI host controller state.
struct EhciController {
    cap_base: usize,
    op_base: usize,
    version: u16,
    is_ready: bool,
    n_ports: u8,
    active_ports: u8,
    ppc: bool,
    running: bool,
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
    kbd: EhciKbdDevice,
}

unsafe impl Send for EhciController {}

impl EhciController {
    const fn new() -> Self {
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
            qh_pool: ptr::null_mut(),
            qh_pool_phys: 0,
            qtd_pool: ptr::null_mut(),
            qtd_pool_phys: 0,
            periodic: ptr::null_mut(),
            periodic_phys: 0,
            data: ptr::null_mut(),
            data_phys: 0,
            async_head: ptr::null_mut(),
            async_head_phys: 0,
            async_qh: ptr::null_mut(),
            async_qh_phys: 0,
            int_qh: ptr::null_mut(),
            int_qh_phys: 0,
            kbd: EhciKbdDevice::empty(),
        }
    }

    #[inline]
    unsafe fn read_cap32(&self, reg: usize) -> u32 {
        ptr::read_volatile((self.cap_base + reg) as *const u32)
    }

    #[inline]
    unsafe fn read_cap16(&self, reg: usize) -> u16 {
        ptr::read_volatile((self.cap_base + reg) as *const u16)
    }

    #[inline]
    unsafe fn read_op32(&self, reg: usize) -> u32 {
        ptr::read_volatile((self.op_base + reg) as *const u32)
    }

    #[inline]
    unsafe fn write_op32(&self, reg: usize, value: u32) {
        ptr::write_volatile((self.op_base + reg) as *mut u32, value);
    }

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
                return Err("EHCI: controller stopped responding");
            }
            if value & mask == done {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("EHCI: register handshake timed out")
    }

    /// Busy-wait for `ms` milliseconds. Uses FRINDEX once the controller runs;
    /// before that it falls back to a bounded spin loop.
    unsafe fn delay_ms(&self, ms: u32) {
        if !self.running {
            usb_delay_ms(ms);
            return;
        }
        let mut last = self.read_op32(EHCI_OP_FRINDEX) >> 3;
        let mut elapsed = 0u32;
        let limit = ms.saturating_mul(500_000).max(100_000);
        for _ in 0..limit {
            if elapsed >= ms {
                return;
            }
            let now = self.read_op32(EHCI_OP_FRINDEX) >> 3;
            if now != last {
                elapsed += now.wrapping_sub(last) & 0x7FF;
                last = now;
            }
            core::hint::spin_loop();
        }
    }

    fn init_hw(&mut self, loc: u32, bar0: u64) -> Result<(), &'static str> {
        if self.is_ready {
            return Ok(());
        }
        if bar0 == 0 || bar0 > u64::from(u32::MAX) {
            return Err("EHCI: requires a 32-bit MMIO BAR");
        }
        self.cap_base = bar0 as usize;

        unsafe {
            let caplength = usize::from(ptr::read_volatile(self.cap_base as *const u8));
            if caplength < 8 || caplength + EHCI_OP_PORTSC > USB_MMIO_WINDOW as usize {
                return Err("EHCI: invalid capability length");
            }
            self.op_base = self.cap_base + caplength;
            self.version = self.read_cap16(EHCI_CAP_HCIVERSION);

            let hcs_params = self.read_cap32(EHCI_CAP_HCSPARAMS);
            self.n_ports = ((hcs_params & 0xF) as u8).min(15);
            self.ppc = (hcs_params & (1 << 4)) != 0;
            if self.n_ports == 0 {
                return Err("EHCI: reports no root ports");
            }
            if caplength + EHCI_OP_PORTSC + usize::from(self.n_ports) * 4
                > USB_MMIO_WINDOW as usize
            {
                return Err("EHCI: port registers exceed the mapped MMIO window");
            }

            // Force the BIOS out and take OS ownership of the controller.
            self.handoff_legacy(loc);

            // Section 4.1: halt the controller, then reset it.
            let mut command = self.read_op32(EHCI_OP_USBCMD);
            command &= !(EHCI_CMD_RUN | EHCI_CMD_PSE | EHCI_CMD_ASE | EHCI_CMD_IAAD);
            self.write_op32(EHCI_OP_USBCMD, command);
            self.write_op32(EHCI_OP_USBINTR, 0);
            self.handshake(EHCI_OP_USBSTS, EHCI_STS_HALTED, EHCI_STS_HALTED, 100_000)?;

            self.write_op32(EHCI_OP_USBCMD, command | EHCI_CMD_RESET);
            self.handshake(EHCI_OP_USBCMD, EHCI_CMD_RESET, 0, 500_000)?;
            self.write_op32(EHCI_OP_USBSTS, EHCI_STS_RWC);

            self.alloc_schedules()?;

            // Program the schedule bases before enabling either schedule.
            self.write_op32(EHCI_OP_CTRLDSSEGMENT, 0);
            self.write_op32(EHCI_OP_PERIODICLISTBASE, ehci_dma32(self.periodic_phys)?);
            self.write_op32(EHCI_OP_ASYNCLISTADDR, ehci_dma32(self.async_head_phys)?);
            self.write_op32(EHCI_OP_USBINTR, 0);
            self.write_op32(EHCI_OP_USBCMD, EHCI_CMD_ITC_1MS | EHCI_CMD_RUN);
            self.running = true;
            self.handshake(EHCI_OP_USBSTS, EHCI_STS_HALTED, 0, 100_000)?;

            // Route all root ports from the companion controllers to EHCI.
            self.write_op32(EHCI_OP_CONFIGFLAG, 1);
            self.delay_ms(5);
            self.write_op32(
                EHCI_OP_USBCMD,
                EHCI_CMD_ITC_1MS | EHCI_CMD_RUN | EHCI_CMD_PSE | EHCI_CMD_ASE,
            );
            self.handshake(
                EHCI_OP_USBSTS,
                EHCI_STS_ASS | EHCI_STS_PSS,
                EHCI_STS_ASS | EHCI_STS_PSS,
                100_000,
            )?;

            self.is_ready = true;
            self.power_ports();
            self.enumerate_ports();
        }

        Ok(())
    }

    /// Walk the EHCI extended capability list and take ownership from the
    /// BIOS (USBLEGSUP semaphores, EHCI 1.0 section 5.1).
    unsafe fn handoff_legacy(&mut self, loc: u32) {
        let hcc_params = self.read_cap32(EHCI_CAP_HCCPARAMS);
        let mut offset = ((hcc_params >> 8) & 0xFF) as u8;
        let mut guard = 0u32;

        while offset != 0 && guard < 48 {
            guard += 1;
            let cap = cfg_read_u32(loc, u32::from(offset));
            match cap & 0xFF {
                0x01 => self.take_legacy_ownership(loc, offset, cap),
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

    unsafe fn take_legacy_ownership(&mut self, loc: u32, offset: u8, mut cap: u32) {
        const BIOS_SEMAPHORE: u32 = 1 << 16;
        const OS_SEMAPHORE: u32 = 1 << 24;

        let mut handoff_tried = false;
        if cap & BIOS_SEMAPHORE != 0 {
            handoff_tried = true;
            // Request ownership; the BIOS is expected to clear its semaphore.
            let value = cfg_read_u32(loc, u32::from(offset));
            cfg_write_u32(loc, u32::from(offset), value | OS_SEMAPHORE);
            // Give the BIOS up to ~1 s (bounded spin) to release the semaphore.
            for _ in 0..100 {
                cap = cfg_read_u32(loc, u32::from(offset));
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
            let value = cfg_read_u32(loc, u32::from(offset));
            cfg_write_u32(loc, u32::from(offset), value & !BIOS_SEMAPHORE);
            log("USB: EHCI BIOS handoff timed out, forcing ownership\n");
        }

        // Disable EHCI SMI generation (USBLEGCTLSTS).
        if offset <= 0xFB {
            cfg_write_u32(loc, u32::from(offset) + 4, 0);
        }

        if handoff_tried {
            // The BIOS may have left ports routed to the companions.
            self.write_op32(EHCI_OP_CONFIGFLAG, 0);
        }
    }

    unsafe fn alloc_schedules(&mut self) -> Result<(), &'static str> {
        let result = self.alloc_schedules_inner();
        if result.is_err() {
            self.release_schedules();
        }
        result
    }

    unsafe fn alloc_schedules_inner(&mut self) -> Result<(), &'static str> {
        let (qh_ptr, qh_phys) =
            usb_dma_alloc(EHCI_DMA_PAGE).ok_or("EHCI: out of memory for queue heads")?;
        self.qh_pool = qh_ptr as *mut u32;
        self.qh_pool_phys = qh_phys;

        let (qtd_ptr, qtd_phys) =
            usb_dma_alloc(EHCI_DMA_PAGE).ok_or("EHCI: out of memory for transfer descriptors")?;
        self.qtd_pool = qtd_ptr as *mut u32;
        self.qtd_pool_phys = qtd_phys;

        let (periodic_ptr, periodic_phys) = usb_dma_alloc(EHCI_PERIODIC_ENTRIES * 4)
            .ok_or("EHCI: out of memory for frame list")?;
        self.periodic = periodic_ptr as *mut u32;
        self.periodic_phys = periodic_phys;

        let (data_ptr, data_phys) =
            usb_dma_alloc(EHCI_DMA_PAGE).ok_or("EHCI: out of memory for DMA buffers")?;
        self.data = data_ptr;
        self.data_phys = data_phys;

        if self.qh_pool_phys > u64::from(u32::MAX)
            || self.qtd_pool_phys > u64::from(u32::MAX)
            || self.periodic_phys > u64::from(u32::MAX)
            || self.data_phys > u64::from(u32::MAX)
        {
            return Err("EHCI: DMA memory above 4 GB");
        }

        self.async_head = self.qh_pool.add(QH_ASYNC_HEAD_DWORD);
        self.async_head_phys = self.qh_pool_phys + (QH_ASYNC_HEAD_DWORD * 4) as u64;
        self.async_qh = self.qh_pool.add(QH_ASYNC_WORK_DWORD);
        self.async_qh_phys = self.qh_pool_phys + (QH_ASYNC_WORK_DWORD * 4) as u64;
        self.int_qh = self.qh_pool.add(QH_INTERRUPT_DWORD);
        self.int_qh_phys = self.qh_pool_phys + (QH_INTERRUPT_DWORD * 4) as u64;

        // Async ring: head (H bit set) <-> work QH. ASYNCLISTADDR points at the
        // head so the reclamation list always has a stable anchor.
        ehci_dma_write32(self.async_head, QH_HLP, ehci_dma32(self.async_qh_phys)? | QH_TYPE);
        ehci_dma_write32(self.async_head, QH_EPCHAR, QH_HEAD);
        ehci_dma_write32(self.async_head, QH_EPCAP, 0);
        ehci_dma_write32(self.async_head, QH_CURRENT, 0);
        ehci_dma_write32(self.async_head, QH_NEXT_QTD, EHCI_LIST_END);
        ehci_dma_write32(self.async_head, QH_ALT_QTD, EHCI_LIST_END);
        ehci_dma_write32(self.async_head, QH_TOKEN, QTD_HALT);

        ehci_dma_write32(self.async_qh, QH_HLP, ehci_dma32(self.async_head_phys)? | QH_TYPE);
        ehci_dma_write32(self.async_qh, QH_EPCHAR, 0);
        ehci_dma_write32(self.async_qh, QH_EPCAP, 0);
        ehci_dma_write32(self.async_qh, QH_CURRENT, 0);
        ehci_dma_write32(self.async_qh, QH_NEXT_QTD, EHCI_LIST_END);
        ehci_dma_write32(self.async_qh, QH_ALT_QTD, EHCI_LIST_END);
        ehci_dma_write32(self.async_qh, QH_TOKEN, QTD_HALT);

        // Periodic schedule: empty frame list entries are terminators.
        for index in 0..EHCI_PERIODIC_ENTRIES {
            ptr::write_volatile(self.periodic.add(index), EHCI_LIST_END);
        }
        usb_dma_barrier();
        Ok(())
    }

    unsafe fn release_schedules(&mut self) {
        if !self.qh_pool.is_null() {
            dma_free(self.qh_pool as *mut u8, EHCI_DMA_PAGE as u64);
            self.qh_pool = ptr::null_mut();
        }
        if !self.qtd_pool.is_null() {
            dma_free(self.qtd_pool as *mut u8, EHCI_DMA_PAGE as u64);
            self.qtd_pool = ptr::null_mut();
        }
        if !self.periodic.is_null() {
            dma_free(self.periodic as *mut u8, (EHCI_PERIODIC_ENTRIES * 4) as u64);
            self.periodic = ptr::null_mut();
        }
        if !self.data.is_null() {
            dma_free(self.data, EHCI_DMA_PAGE as u64);
            self.data = ptr::null_mut();
        }
    }

    unsafe fn power_ports(&mut self) {
        if !self.ppc {
            return;
        }
        for port in 0..usize::from(self.n_ports) {
            let reg = EHCI_OP_PORTSC + port * 4;
            let status = self.read_op32(reg);
            if status & EHCI_PORT_PP == 0 {
                self.write_op32(reg, (status & !EHCI_PORT_RWC) | EHCI_PORT_PP);
            }
        }
        // EHCI 1.0, 2.3.9: power-on to power-good is at most 20 ms.
        self.delay_ms(20);
    }

    unsafe fn enumerate_ports(&mut self) {
        self.active_ports = 0;
        for port in 0..usize::from(self.n_ports) {
            let status = self.read_op32(EHCI_OP_PORTSC + port * 4);
            if status & EHCI_PORT_CCS == 0 {
                continue;
            }
            if status & EHCI_PORT_OWNER != 0 {
                // The companion controller owns this port.
                continue;
            }
            self.active_ports = self.active_ports.saturating_add(1);
            if let Err(reason) = self.enumerate_port(port) {
                log("USB: EHCI port ");
                log_u64("", port as u64 + 1);
                log(reason);
                log("\n");
            }
        }
    }

    /// Reset a root port and leave it enabled for high-speed traffic.
    unsafe fn port_reset(&mut self, port: usize) -> Result<(), &'static str> {
        let reg = EHCI_OP_PORTSC + port * 4;
        let mut status = self.read_op32(reg);
        if status & EHCI_PORT_CCS == 0 {
            return Err("no device connected");
        }

        if self.ppc && status & EHCI_PORT_PP == 0 {
            self.write_op32(reg, (status & !EHCI_PORT_RWC) | EHCI_PORT_PP);
            self.delay_ms(20);
            status = self.read_op32(reg);
        }

        // A low-speed device belongs to the companion controller.
        if status & EHCI_PORT_PE == 0 && status & EHCI_PORT_LS_MASK == EHCI_PORT_LS_K {
            self.write_op32(reg, (status & !EHCI_PORT_RWC) | EHCI_PORT_OWNER);
            return Err("low-speed device handed to companion controller");
        }

        // Drive reset for the 50 ms required by the USB 2.0 specification.
        self.write_op32(
            reg,
            (status & !(EHCI_PORT_RWC | EHCI_PORT_PE | EHCI_PORT_OWNER)) | EHCI_PORT_RESET,
        );
        self.delay_ms(50);

        // Complete the reset: software must clear PORT_RESET.
        status = self.read_op32(reg);
        self.write_op32(reg, status & !(EHCI_PORT_RWC | EHCI_PORT_RESET));
        for _ in 0..10_000 {
            status = self.read_op32(reg);
            if status & EHCI_PORT_RESET == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        if status & EHCI_PORT_RESET != 0 {
            return Err("port reset timed out");
        }
        if status & EHCI_PORT_CCS == 0 {
            return Err("device disconnected during reset");
        }
        if status & EHCI_PORT_PE == 0 {
            // Full-speed device: let the companion controller own it.
            self.write_op32(reg, (status & !EHCI_PORT_RWC) | EHCI_PORT_OWNER);
            return Err("full-speed device handed to companion controller");
        }

        // Acknowledge the reset/change bits and let the port settle.
        self.write_op32(reg, (status & !EHCI_PORT_RWC) | EHCI_PORT_RWC);
        self.delay_ms(2);
        Ok(())
    }

    unsafe fn enumerate_port(&mut self, port: usize) -> Result<(), &'static str> {
        self.port_reset(port)?;

        let addr = self.next_addr;
        if addr == 0 || addr > EHCI_MAX_USB_ADDRESS {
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
        let total = usize::from(u16::from_le_bytes([
            *cfg_header.get(2).unwrap_or(&0),
            *cfg_header.get(3).unwrap_or(&0),
        ]));
        if total < 9 {
            return Err("invalid USB configuration descriptor length");
        }
        let total = total.min(EHCI_DATA_CTRL_BYTES);

        let mut config = [0u8; EHCI_DATA_CTRL_BYTES];
        let cfg_slice = core::slice::from_raw_parts_mut(config.as_mut_ptr(), total);
        let got = self.control_in(addr, 0x80, 6, 0x0200, 0, cfg_slice)?;
        let config = core::slice::from_raw_parts(config.as_ptr(), got.min(total));

        let config_value = config.get(5).copied().unwrap_or(0);
        let mut interface = 0u8;
        let mut keyboard_interface = false;
        let mut keyboard_endpoint: Option<(u8, u8, u16, u8)> = None;
        let mut is_hub = false;

        // Walk the descriptor chain, validating every length before use.
        let base = config.as_ptr();
        let mut offset = usize::from(config.first().copied().unwrap_or(9));
        while offset + 2 <= config.len() {
            let length = usize::from(unsafe { *base.add(offset) });
            if length < 2 || offset + length > config.len() {
                break;
            }
            match unsafe { *base.add(offset + 1) } {
                USB_DT_INTERFACE if length >= 9 => {
                    interface = unsafe { *base.add(offset + 2) };
                    let class = unsafe { *base.add(offset + 5) };
                    let subclass = unsafe { *base.add(offset + 6) };
                    let protocol = unsafe { *base.add(offset + 7) };
                    is_hub = class == 9;
                    // HID class, boot subclass, keyboard protocol.
                    keyboard_interface = class == 3 && subclass == 1 && protocol == 1;
                }
                USB_DT_ENDPOINT if length >= 7 => {
                    let ep_addr = unsafe { *base.add(offset + 2) };
                    let attributes = unsafe { *base.add(offset + 3) } & 0x03;
                    let mps = u16::from_le_bytes([
                        unsafe { *base.add(offset + 4) },
                        unsafe { *base.add(offset + 5) },
                    ]) & 0x07FF;
                    let interval = unsafe { *base.add(offset + 6) };
                    if keyboard_interface
                        && keyboard_endpoint.is_none()
                        && ep_addr & 0x80 != 0
                        && attributes == 3
                    {
                        keyboard_endpoint =
                            Some((interface, ep_addr, mps.max(1), interval.max(1)));
                    }
                }
                _ => {}
            }
            offset += length;
        }

        if is_hub {
            log("USB: EHCI hub found but hub/split-transaction support is not implemented\n");
            return Ok(());
        }

        if let Some((iface, ep_addr, mps, interval)) = keyboard_endpoint {
            if self.kbd.active {
                log("USB: EHCI additional HID keyboard ignored (one supported)\n");
                return Ok(());
            }
            self.control_no_data(addr, 0x00, 9, u16::from(config_value), 0)?;
            self.configure_kbd(addr, iface, ep_addr, mps, interval)?;
            log("USB: EHCI HID boot keyboard ready on address ");
            log_u64("", u64::from(addr));
            log_u64("USB: EHCI port ", port as u64 + 1);
            return Ok(());
        }

        log("USB: EHCI high-speed device at address ");
        log_u64("", u64::from(addr));
        log("USB: EHCI device has no supported interface\n");
        Ok(())
    }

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
        self.control_transfer_locked(addr, setup, buffer, EhciDataDirection::In)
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
        self.control_transfer_locked(addr, setup, &mut [], EhciDataDirection::None)
            .map(|_| ())
    }

    /// Execute one control transfer on the async schedule and wait for the
    /// status qTD to complete.
    unsafe fn control_transfer_locked(
        &mut self,
        addr: u8,
        setup: [u8; 8],
        data: &mut [u8],
        dir: EhciDataDirection,
    ) -> Result<usize, &'static str> {
        if !self.is_ready {
            return Err("EHCI controller is not ready");
        }
        if addr > EHCI_MAX_USB_ADDRESS {
            return Err("invalid USB device address");
        }

        let w_length = usize::from(u16::from_le_bytes([
            *setup.get(6).unwrap_or(&0),
            *setup.get(7).unwrap_or(&0),
        ]));
        let setup_in = setup.get(0).copied().unwrap_or(0) & 0x80 != 0;
        let length = if w_length == 0 {
            0
        } else {
            if data.len() < w_length {
                return Err("control data buffer too small");
            }
            if w_length > EHCI_DATA_CTRL_BYTES {
                return Err("control transfer exceeds the DMA bounce buffer");
            }
            if dir == EhciDataDirection::None {
                return Err("control transfer direction missing");
            }
            if (dir == EhciDataDirection::In) != setup_in {
                return Err("control direction does not match the SETUP packet");
            }
            w_length
        };

        // Stage the SETUP packet and any OUT payload in coherent DMA memory.
        ptr::copy_nonoverlapping(
            setup.as_ptr(),
            self.data.add(EHCI_DATA_SETUP_OFFSET),
            setup.len(),
        );
        if length > 0 && dir == EhciDataDirection::Out {
            ptr::copy_nonoverlapping(data.as_ptr(), self.data.add(EHCI_DATA_CTRL_OFFSET), length);
        }
        usb_dma_barrier();

        let setup_qtd = self.qtd(QTD_SETUP);
        let data_qtd = self.qtd(QTD_DATA);
        let status_qtd = self.qtd(QTD_STATUS);

        let setup_dma = self.data_phys + EHCI_DATA_SETUP_OFFSET as u64;
        if length > 0 {
            ehci_qtd_fill(
                setup_qtd.0,
                ehci_dma32(data_qtd.1)?,
                EHCI_LIST_END,
                ehci_qtd_token(EHCI_PID_SETUP, false, 8, 3, false),
                setup_dma,
                8,
            )?;
            let data_pid = match dir {
                EhciDataDirection::In => EHCI_PID_IN,
                _ => EHCI_PID_OUT,
            };
            ehci_qtd_fill(
                data_qtd.0,
                ehci_dma32(status_qtd.1)?,
                EHCI_LIST_END,
                ehci_qtd_token(data_pid, true, length, 3, false),
                self.data_phys,
                length,
            )?;
            let status_pid = if dir == EhciDataDirection::In {
                EHCI_PID_OUT
            } else {
                EHCI_PID_IN
            };
            ehci_qtd_fill(
                status_qtd.0,
                EHCI_LIST_END,
                EHCI_LIST_END,
                ehci_qtd_token(status_pid, true, 0, 3, true),
                0,
                0,
            )?;
        } else {
            ehci_qtd_fill(
                setup_qtd.0,
                ehci_dma32(data_qtd.1)?,
                EHCI_LIST_END,
                ehci_qtd_token(EHCI_PID_SETUP, false, 8, 3, false),
                setup_dma,
                8,
            )?;
            ehci_qtd_fill(
                data_qtd.0,
                EHCI_LIST_END,
                EHCI_LIST_END,
                ehci_qtd_token(EHCI_PID_IN, true, 0, 3, true),
                0,
                0,
            )?;
        }
        usb_dma_barrier();

        // High-speed control endpoints always use a 64-byte max packet and
        // take the data toggle from the qTDs (DTC set).
        self.async_prepare(
            u32::from(addr)
                | (QH_EPS_HIGH << QH_EPS_SHIFT)
                | (4 << QH_RL_SHIFT)
                | (EHCI_CONTROL_MAXPACKET << QH_MAXPKT_SHIFT)
                | QH_DTC,
            1 << QH_MULT_SHIFT,
        );
        self.async_start(setup_qtd.1, 0)?;

        let last_qtd = if length > 0 { status_qtd.0 } else { data_qtd.0 };
        let last_token = match self.async_wait(last_qtd, EHCI_TRANSFER_SPINS) {
            Ok(token) => token,
            Err(reason) => {
                self.async_stop();
                return Err(reason);
            }
        };

        let mut failed = last_token & QTD_ERRORS != 0;
        if ehci_qtd_failed(setup_qtd.0) || ehci_qtd_failed(last_qtd) {
            failed = true;
        }
        if length > 0 && ehci_qtd_failed(data_qtd.0) {
            failed = true;
        }
        let transferred = if length > 0 {
            let token = ehci_dma_read32(data_qtd.0, QTD_TOKEN);
            let residual = ((token & QTD_LEN_MASK) >> QTD_LEN_SHIFT) as usize;
            length.saturating_sub(residual)
        } else {
            0
        };

        self.async_stop();

        if failed {
            return Err("EHCI control transfer failed");
        }
        if length > 0 && dir == EhciDataDirection::In {
            ptr::copy_nonoverlapping(
                self.data.add(EHCI_DATA_CTRL_OFFSET),
                data.as_mut_ptr(),
                transferred.min(data.len()),
            );
        }
        Ok(transferred)
    }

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
        ehci_dma_write32(qh, QH_EPCHAR, epchar);
        ehci_dma_write32(qh, QH_EPCAP, epcap);
        ehci_dma_write32(qh, QH_CURRENT, 0);
        for field in QH_BUF..=QH_BUF_HI_LAST {
            ehci_dma_write32(qh, field, 0);
        }
        ehci_dma_write32(qh, QH_ALT_QTD, EHCI_LIST_END);
        ehci_dma_write32(qh, QH_NEXT_QTD, EHCI_LIST_END);
        ehci_dma_write32(qh, QH_TOKEN, QTD_HALT);
        usb_dma_barrier();
    }

    unsafe fn async_start(
        &mut self,
        first_qtd_phys: u64,
        token_value: u32,
    ) -> Result<(), &'static str> {
        let qh = self.async_qh;
        ehci_dma_write32(qh, QH_ALT_QTD, EHCI_LIST_END);
        ehci_dma_write32(qh, QH_NEXT_QTD, ehci_dma32(first_qtd_phys)?);
        usb_dma_barrier();
        ehci_dma_write32(qh, QH_TOKEN, token_value);
        usb_dma_barrier();
        Ok(())
    }

    unsafe fn async_stop(&mut self) {
        let qh = self.async_qh;
        ehci_dma_write32(qh, QH_NEXT_QTD, EHCI_LIST_END);
        ehci_dma_write32(qh, QH_ALT_QTD, EHCI_LIST_END);
        usb_dma_barrier();
        ehci_dma_write32(qh, QH_TOKEN, QTD_HALT);
        usb_dma_barrier();
    }

    /// Wait until `last_qtd` is inactive or the queue head halts.
    unsafe fn async_wait(&mut self, last_qtd: *mut u32, limit: usize) -> Result<u32, &'static str> {
        let qh = self.async_qh;
        for _ in 0..limit {
            let token = ehci_dma_read32(last_qtd, QTD_TOKEN);
            if token & QTD_ACTIVE == 0 {
                return Ok(token);
            }
            let qh_token = ehci_dma_read32(qh, QH_TOKEN);
            if qh_token & (QTD_HALT | QTD_ACTIVE) == QTD_HALT {
                return Ok(qh_token);
            }
            core::hint::spin_loop();
        }
        if self.read_op32(EHCI_OP_USBSTS) & EHCI_STS_HSE != 0 {
            Err("EHCI host system error")
        } else {
            Err("EHCI transfer timed out")
        }
    }

    /// One-shot interrupt IN transfer on the async schedule.
    #[allow(dead_code)]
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
        if data.is_empty() || data.len() > EHCI_DATA_CTRL_BYTES {
            return Err("invalid interrupt transfer buffer");
        }
        let mps = mps.clamp(1, 1024);
        let length = data.len().min(usize::from(mps));

        let qtd = self.qtd(QTD_SETUP);
        ehci_qtd_fill(
            qtd.0,
            EHCI_LIST_END,
            EHCI_LIST_END,
            ehci_qtd_token(EHCI_PID_IN, false, length, 3, true),
            self.data_phys,
            length,
        )?;
        usb_dma_barrier();

        let toggle = ehci_dma_read32(self.async_qh, QH_TOKEN) & QTD_TOGGLE;
        self.async_prepare(
            u32::from(addr)
                | (u32::from(ep_num) << QH_EP_SHIFT)
                | (QH_EPS_HIGH << QH_EPS_SHIFT)
                | (u32::from(mps) << QH_MAXPKT_SHIFT)
                | (4 << QH_RL_SHIFT),
            1 << QH_MULT_SHIFT,
        );
        self.async_start(qtd.1, toggle)?;

        let last_token = match self.async_wait(qtd.0, EHCI_TRANSFER_SPINS) {
            Ok(token) => token,
            Err(reason) => {
                self.async_stop();
                return Err(reason);
            }
        };
        let mut failed = last_token & QTD_ERRORS != 0;
        if ehci_qtd_failed(qtd.0) {
            failed = true;
        }
        let token = ehci_dma_read32(qtd.0, QTD_TOKEN);
        let residual = ((token & QTD_LEN_MASK) >> QTD_LEN_SHIFT) as usize;
        let transferred = length.saturating_sub(residual.min(length));

        let toggle_after = ehci_dma_read32(self.async_qh, QH_TOKEN) & QTD_TOGGLE;
        self.async_stop();
        // Keep the endpoint toggle across one-shot calls.
        ehci_dma_write32(self.async_qh, QH_TOKEN, toggle_after | QTD_HALT);

        if failed {
            return Err("EHCI interrupt transfer failed");
        }
        ptr::copy_nonoverlapping(self.data, data.as_mut_ptr(), transferred.min(data.len()));
        Ok(transferred)
    }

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
        ehci_dma_write32(qh, QH_HLP, EHCI_LIST_END);
        ehci_dma_write32(
            qh,
            QH_EPCHAR,
            u32::from(addr)
                | (ep_num << QH_EP_SHIFT)
                | (QH_EPS_HIGH << QH_EPS_SHIFT)
                | (u32::from(mps) << QH_MAXPKT_SHIFT),
        );
        // Mult = 1, S-mask = uframe 0.
        ehci_dma_write32(qh, QH_EPCAP, (1 << QH_MULT_SHIFT) | 1);
        ehci_dma_write32(qh, QH_CURRENT, 0);
        ehci_dma_write32(qh, QH_ALT_QTD, EHCI_LIST_END);
        ehci_dma_write32(qh, QH_NEXT_QTD, EHCI_LIST_END);
        ehci_dma_write32(qh, QH_TOKEN, 0);
        usb_dma_barrier();

        self.kbd = EhciKbdDevice {
            active: true,
            addr,
            ep_addr,
            mps,
            qh,
            qtd: self.qtd(QTD_INTERRUPT).0,
            qtd_phys: self.qtd(QTD_INTERRUPT).1,
            report: self.data.add(EHCI_DATA_KBD_OFFSET),
            report_phys: self.data_phys + EHCI_DATA_KBD_OFFSET as u64,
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
        ehci_qtd_fill(
            self.kbd.qtd,
            EHCI_LIST_END,
            EHCI_LIST_END,
            ehci_qtd_token(EHCI_PID_IN, false, EHCI_KBD_REPORT_LEN, 3, true),
            self.kbd.report_phys,
            EHCI_KBD_REPORT_LEN,
        )?;
        usb_dma_barrier();

        let qh = self.kbd.qh;
        // DTC is clear for interrupt endpoints: the queue head owns the
        // data toggle, so preserve it across re-arms.
        let toggle = ehci_dma_read32(qh, QH_TOKEN) & QTD_TOGGLE;
        ehci_dma_write32(qh, QH_ALT_QTD, EHCI_LIST_END);
        ehci_dma_write32(qh, QH_NEXT_QTD, ehci_dma32(self.kbd.qtd_phys)?);
        usb_dma_barrier();
        ehci_dma_write32(qh, QH_TOKEN, toggle);
        usb_dma_barrier();
        Ok(())
    }

    /// Link the interrupt queue head into the frame list at `interval`.
    unsafe fn program_periodic(&mut self, qh_phys: u64, interval: u8) {
        let uframes = 1usize << (interval.clamp(1, 16) - 1);
        let step = (uframes / 8).max(1).min(EHCI_PERIODIC_ENTRIES);
        for index in (0..EHCI_PERIODIC_ENTRIES).step_by(step) {
            ptr::write_volatile(self.periodic.add(index), (qh_phys as u32) | QH_TYPE);
        }
        usb_dma_barrier();
    }

    /// Service the keyboard interrupt endpoint if its qTD completed.
    #[allow(dead_code)]
    unsafe fn poll_kbd(&mut self) {
        if !self.kbd.active {
            return;
        }
        let token = ehci_dma_read32(self.kbd.qtd, QTD_TOKEN);
        if token & QTD_ACTIVE != 0 {
            return;
        }

        if token & QTD_ERRORS == 0 {
            let residual = ((token & QTD_LEN_MASK) >> QTD_LEN_SHIFT) as usize;
            let got = EHCI_KBD_REPORT_LEN.saturating_sub(residual.min(EHCI_KBD_REPORT_LEN));
            if got > 0 {
                let mut report = [0u8; EHCI_KBD_REPORT_LEN];
                ptr::copy_nonoverlapping(self.kbd.report, report.as_mut_ptr(), got);
                log_hid_boot_report(&report);
            }
        }
        let _ = self.arm_kbd_qtd();
    }
}

#[inline]
unsafe fn ehci_dma_read32(base: *mut u32, index: usize) -> u32 {
    ptr::read_volatile(base.add(index))
}

#[inline]
unsafe fn ehci_dma_write32(base: *mut u32, index: usize, value: u32) {
    ptr::write_volatile(base.add(index), value);
}

/// Truncate a physical address to the 32-bit EHCI descriptor format.
fn ehci_dma32(phys: u64) -> Result<u32, &'static str> {
    if phys > u64::from(u32::MAX) {
        Err("EHCI DMA address above 4 GB")
    } else {
        Ok(phys as u32)
    }
}

fn ehci_qtd_token(pid: u32, toggle: bool, length: usize, cerr: u32, ioc: bool) -> u32 {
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
unsafe fn ehci_qtd_fill(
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
        ehci_dma_write32(qtd, QTD_BUF + index, 0);
        // Keep the Appendix B high buffer pointers clear: addresses from
        // this allocator are below 4 GB.
        ehci_dma_write32(qtd, QTD_BUF_HI + index, 0);
    }
    if length > 0 {
        let mut page = buffer_phys & !0xFFF;
        let offset = (buffer_phys & 0xFFF) as u32;
        ehci_dma_write32(qtd, QTD_BUF, page as u32 | offset);
        let mut remaining = offset as usize + length;
        let mut index = 0;
        while remaining > 0x1000 {
            index += 1;
            if index >= 5 {
                return Err("EHCI transfer spans more than five pages");
            }
            page += 0x1000;
            ehci_dma_write32(qtd, QTD_BUF + index, page as u32);
            remaining -= 0x1000;
        }
    }

    ehci_dma_write32(qtd, QTD_NEXT, next);
    ehci_dma_write32(qtd, QTD_ALT, alt);
    ehci_dma_write32(qtd, QTD_TOKEN, token);
    Ok(())
}

unsafe fn ehci_qtd_failed(qtd: *mut u32) -> bool {
    let token = ehci_dma_read32(qtd, QTD_TOKEN);
    token & (QTD_ERRORS | QTD_ACTIVE) != 0
}

static EHCI: UsbSpinLock<EhciController> = UsbSpinLock::new(EhciController::new());

fn ehci_probe(handle: u32) -> i32 {
    let loc = dev_loc(handle);
    if loc == 0 {
        return -19;
    }
    if EHCI.lock().is_ready {
        return PROBE_NOMATCH;
    }
    let (kind, bar0) = dev_bar(handle, 0);
    if kind != 0 || bar0 == 0 {
        log("USB: EHCI BAR0 is not an assigned MMIO BAR\n");
        return -19;
    }
    if bar0 > u64::from(u32::MAX) {
        log("USB: EHCI requires a 32-bit MMIO BAR\n");
        return -19;
    }
    enable_bus_mastering(loc);
    if mmio_map(bar0, USB_MMIO_WINDOW) == 0 {
        log("USB: failed to map EHCI MMIO BAR\n");
        return -12;
    }
    let mut ehci = EHCI.lock();
    if ehci.is_ready {
        return PROBE_NOMATCH;
    }
    match ehci.init_hw(loc, bar0) {
        Ok(()) => {
            let version = ehci.version;
            let ports = ehci.n_ports;
            let active = ehci.active_ports;
            log("USB: EHCI USB 2.0 Host Controller online (EHCI ");
            log_u64("", u64::from(version >> 8));
            log_u64("USB: EHCI ports: ", u64::from(ports));
            log_u64("USB: EHCI active devices: ", u64::from(active));
            PROBE_OK
        }
        Err(reason) => {
            log("USB: EHCI initialization failed: ");
            log(reason);
            log("\n");
            -19
        }
    }
}

/* ========================================================================= */
/* UHCI (USB 1.1) - ported from src/drivers/usb_uhci.rs                       */
/* ========================================================================= */

extern "C" {
    fn port_read_u16(port: u16) -> u16;
    fn port_write_u16(port: u16, value: u16);
    fn port_write_u32(port: u16, value: u32);
    fn port_write_u8(port: u16, value: u8);
}

const UHCI_REG_USBCMD: u16 = 0x00;
const UHCI_REG_USBSTS: u16 = 0x02;
const UHCI_REG_USBINTR: u16 = 0x04;
const UHCI_REG_FRNUM: u16 = 0x06;
const UHCI_REG_FLBASEADD: u16 = 0x08;
const UHCI_REG_SOFMOD: u16 = 0x0C;
const UHCI_REG_PORTSC1: u16 = 0x10;

const UHCI_USBCMD_RS: u16 = 0x0001;
const UHCI_USBCMD_HCRESET: u16 = 0x0002;
const UHCI_USBCMD_CF: u16 = 0x0040;
const UHCI_USBCMD_MAXP: u16 = 0x0080;

const UHCI_USBSTS_HCH: u16 = 0x0020;
const UHCI_USBSTS_ALL: u16 = 0x003F;

const UHCI_PORT_CCS: u16 = 0x0001;
const UHCI_PORT_CSC: u16 = 0x0002;
const UHCI_PORT_PE: u16 = 0x0004;
const UHCI_PORT_PEC: u16 = 0x0008;
const UHCI_PORT_LSDA: u16 = 0x0100;
const UHCI_PORT_PR: u16 = 0x0200;
const UHCI_PORT_OCC: u16 = 0x0800;
const UHCI_PORT_SUSP: u16 = 0x1000;
const UHCI_PORT_RWC_BITS: u16 = UHCI_PORT_CSC | UHCI_PORT_PEC | UHCI_PORT_OCC;
const UHCI_PORT_WZ_BITS: u16 = 0xE000;

const UHCI_PTR_TERM: u32 = 1 << 0;
const UHCI_PTR_QH: u32 = 1 << 1;
const UHCI_PTR_DEPTH: u32 = 1 << 2;
const UHCI_PTR_MASK: u32 = !0xF;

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
const TD_ERROR_BITS: u32 =
    TD_BITSTUFF | TD_CRC_TIMEOUT | TD_BABBLE | TD_DATA_BUFFER | TD_STALLED;

const TD_TOKEN_DEVADDR_SHIFT: u32 = 8;
const TD_TOKEN_ENDPOINT_SHIFT: u32 = 15;
const TD_TOKEN_TOGGLE: u32 = 1 << 19;
const TD_TOKEN_EXPLEN_SHIFT: u32 = 21;
const TD_TOKEN_EXPLEN_MASK: u32 = 0x7FF;

const UHCI_PID_OUT: u8 = 0xE1;
const UHCI_PID_IN: u8 = 0x69;
const UHCI_PID_SETUP: u8 = 0x2D;

const UHCI_MAX_PORTS: u8 = 8;
const UHCI_FRAME_LIST_ENTRIES: usize = 1024;
const UHCI_FRAME_LIST_BYTES: usize = UHCI_FRAME_LIST_ENTRIES * 4;
const UHCI_QH_COUNT: usize = 4;
const UHCI_QH_POOL_BYTES: usize = UHCI_QH_COUNT * core::mem::size_of::<UhciQh>();
const UHCI_TD_POOL_LEN: usize = 160;
const UHCI_TD_POOL_BYTES: usize = UHCI_TD_POOL_LEN * core::mem::size_of::<UhciTd>();
const UHCI_TD_RESERVED: usize = 2;
const UHCI_CTRL_DATA_BYTES: usize = 4096;
const UHCI_CTRL_DATA_OFFSET: usize = 8;
const UHCI_CTRL_MAX_DATA: usize = UHCI_CTRL_DATA_BYTES - UHCI_CTRL_DATA_OFFSET;
const UHCI_HID_REPORT_BYTES: usize = 64;
const UHCI_HID_SLOTS: usize = 2;
const UHCI_CONFIG_MAX: usize = 512;
const UHCI_CHAIN_MAX_SPINS: u32 = 50_000_000;

const UHCI_QH_CTRL: usize = 0;
#[allow(dead_code)]
const UHCI_QH_BULK: usize = 1;
const UHCI_QH_KBD: usize = 2;
const UHCI_QH_MOUSE: usize = 3;

#[derive(Copy, Clone, PartialEq, Eq)]
enum UhciTransferDirection {
    In,
    Out,
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum UhciHidKind {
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

/// Hardware queue head (the controller only consumes the two link words).
#[repr(C, align(16))]
struct UhciQh {
    link: u32,
    element: u32,
}

#[derive(Copy, Clone)]
#[allow(dead_code)] // fields mirror the kernel driver state; not all are read
struct UhciHidDevice {
    active: bool,
    kind: UhciHidKind,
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
}

impl UhciHidDevice {
    const EMPTY: Self = Self {
        active: false,
        kind: UhciHidKind::Keyboard,
        addr: 0,
        low_speed: false,
        endpoint: 0,
        mps: 8,
        toggle: false,
        errors: 0,
        qh: ptr::null_mut(),
        td: ptr::null_mut(),
        report: ptr::null_mut(),
        report_phys: 0,
    };
}

struct UhciController {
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
    hid: [UhciHidDevice; UHCI_HID_SLOTS],
}

unsafe impl Send for UhciController {}

impl UhciController {
    const fn new() -> Self {
        Self {
            io_base: 0,
            num_ports: 0,
            ready: false,
            next_addr: 1,
            frame_list: ptr::null_mut(),
            frame_phys: 0,
            qh_pool: ptr::null_mut(),
            qh_phys: 0,
            td_pool: ptr::null_mut(),
            td_phys: 0,
            ctrl_data: ptr::null_mut(),
            ctrl_data_phys: 0,
            ep0_mps: [8; 128],
            bulk_toggle: [false; 4096],
            hid: [UhciHidDevice::EMPTY; UHCI_HID_SLOTS],
        }
    }

    #[inline]
    fn read16(&self, reg: u16) -> u16 {
        unsafe { port_read_u16(self.io_base + reg) }
    }

    #[inline]
    fn write16(&self, reg: u16, value: u16) {
        unsafe { port_write_u16(self.io_base + reg, value) }
    }

    #[inline]
    fn write32(&self, reg: u16, value: u32) {
        unsafe { port_write_u32(self.io_base + reg, value) }
    }

    #[inline]
    fn write8(&self, reg: u16, value: u8) {
        unsafe { port_write_u8(self.io_base + reg, value) }
    }

    #[inline]
    fn port_reg(port: u8) -> u16 {
        UHCI_REG_PORTSC1 + u16::from(port) * 2
    }

    /// Millisecond delay via the frame number once the controller runs.
    fn delay_ms(&self, ms: u32) {
        if !self.ready {
            usb_delay_ms(ms);
            return;
        }
        let mut last = self.read16(UHCI_REG_FRNUM) & 0x7FF;
        let mut elapsed = 0u32;
        let limit = ms.saturating_mul(500_000).max(100_000);
        for _ in 0..limit {
            if elapsed >= ms {
                return;
            }
            let now = self.read16(UHCI_REG_FRNUM) & 0x7FF;
            if now != last {
                elapsed += u32::from(now.wrapping_sub(last) & 0x7FF);
                last = now;
            }
            core::hint::spin_loop();
        }
    }

    /// Read-modify-write of a PORTSC register following the UHCI rules:
    /// R/WC bits are written as 1 to clear, reserved bits as 0.
    fn port_write(&self, port: u8, set: u16, clear: u16) {
        let reg = Self::port_reg(port);
        let mut status = self.read16(reg);
        status &= !(UHCI_PORT_RWC_BITS | UHCI_PORT_WZ_BITS);
        status |= set;
        status &= !clear;
        status |= UHCI_PORT_RWC_BITS & clear;
        self.write16(reg, status);
    }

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

    fn init_hw(&mut self, loc: u32, vendor: u16, io_base: u16) -> Result<(), &'static str> {
        let result = self.init_hw_inner(loc, vendor, io_base);
        if result.is_err() {
            self.stop_controller();
            self.release_dma();
            self.ready = false;
        }
        result
    }

    fn init_hw_inner(
        &mut self,
        loc: u32,
        vendor: u16,
        io_base: u16,
    ) -> Result<(), &'static str> {
        if self.ready {
            return Ok(());
        }
        if io_base == 0 {
            return Err("UHCI: controller has no I/O BAR");
        }
        self.io_base = io_base;
        self.next_addr = 1;
        self.ep0_mps = [8; 128];
        self.bulk_toggle = [false; 4096];

        // Ask the BIOS/SMM legacy support to release the controller. This
        // register only exists on Intel-compatible UHCI functions.
        if vendor == 0x8086 {
            let legsup = cfg_read_u32(loc, 0xC0);
            if legsup != 0xFFFF_FFFF && (legsup & 0x8F00) != 0 {
                cfg_write_u32(loc, 0xC0, 0x8F00);
            }
        }

        let (frame_list, frame_phys) =
            usb_dma_alloc(UHCI_FRAME_LIST_BYTES).ok_or("UHCI: frame list DMA allocation failed")?;
        self.frame_list = frame_list as *mut u32;
        self.frame_phys = frame_phys;

        let (qh_pool, qh_phys) =
            usb_dma_alloc(UHCI_QH_POOL_BYTES).ok_or("UHCI: queue head DMA allocation failed")?;
        self.qh_pool = qh_pool as *mut UhciQh;
        self.qh_phys = qh_phys;

        let (td_pool, td_phys) = usb_dma_alloc(UHCI_TD_POOL_BYTES)
            .ok_or("UHCI: transfer descriptor DMA allocation failed")?;
        self.td_pool = td_pool as *mut UhciTd;
        self.td_phys = td_phys;

        let (ctrl_data, ctrl_data_phys) =
            usb_dma_alloc(UHCI_CTRL_DATA_BYTES).ok_or("UHCI: control buffer DMA allocation failed")?;
        self.ctrl_data = ctrl_data;
        self.ctrl_data_phys = ctrl_data_phys;

        // UHCI descriptors hold 32-bit physical addresses.
        if [frame_phys, qh_phys, td_phys, ctrl_data_phys]
            .iter()
            .any(|&p| p > u64::from(u32::MAX))
        {
            return Err("UHCI: DMA memory above the 4 GiB boundary");
        }

        // Initialize the QH chain: ctrl -> bulk -> kbd -> mouse -> terminate.
        for index in 0..UHCI_QH_COUNT {
            let qh = self.qh(index);
            unsafe {
                ptr::write_volatile(ptr::addr_of_mut!((*qh).link), UHCI_PTR_TERM);
                ptr::write_volatile(ptr::addr_of_mut!((*qh).element), UHCI_PTR_TERM);
            }
        }
        for index in 0..UHCI_QH_COUNT - 1 {
            let qh = self.qh(index);
            let next = self.qh(index + 1);
            unsafe {
                ptr::write_volatile(
                    ptr::addr_of_mut!((*qh).link),
                    self.qh_phys_of(next) | UHCI_PTR_QH,
                );
            }
        }

        let head = self.qh_phys_of(self.qh(UHCI_QH_CTRL)) | UHCI_PTR_QH;
        for index in 0..UHCI_FRAME_LIST_ENTRIES {
            unsafe {
                ptr::write_volatile(self.frame_list.wrapping_add(index), head);
            }
        }
        usb_dma_barrier();

        self.num_ports = self.detect_ports();
        self.reset_controller()?;
        self.ready = true;
        unsafe { self.enumerate_ports() };
        if !self.ready {
            return Err("UHCI: controller stopped during device enumeration");
        }
        Ok(())
    }

    fn detect_ports(&self) -> u8 {
        let mut ports = 0u8;
        for port in 0..UHCI_MAX_PORTS {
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
        self.write16(UHCI_REG_USBCMD, 0);
        for _ in 0..100_000 {
            if (self.read16(UHCI_REG_USBSTS) & UHCI_USBSTS_HCH) != 0 {
                return;
            }
            core::hint::spin_loop();
        }
    }

    fn start_controller(&mut self) -> Result<(), &'static str> {
        self.write16(
            UHCI_REG_USBCMD,
            UHCI_USBCMD_RS | UHCI_USBCMD_CF | UHCI_USBCMD_MAXP,
        );
        for _ in 0..100_000 {
            if (self.read16(UHCI_REG_USBSTS) & UHCI_USBSTS_HCH) == 0 {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("UHCI: controller failed to start")
    }

    fn reset_controller(&mut self) -> Result<(), &'static str> {
        self.write16(UHCI_REG_USBCMD, 0);
        for _ in 0..100_000 {
            if (self.read16(UHCI_REG_USBSTS) & UHCI_USBSTS_HCH) != 0 {
                break;
            }
            core::hint::spin_loop();
        }

        self.write16(UHCI_REG_USBCMD, UHCI_USBCMD_HCRESET);
        let mut reset_done = false;
        for _ in 0..100_000 {
            if (self.read16(UHCI_REG_USBCMD) & UHCI_USBCMD_HCRESET) == 0 {
                reset_done = true;
                break;
            }
            core::hint::spin_loop();
        }
        self.write16(UHCI_REG_USBCMD, 0);
        if !reset_done {
            return Err("UHCI: host controller reset timeout");
        }

        self.write16(UHCI_REG_USBSTS, UHCI_USBSTS_ALL);
        self.write16(UHCI_REG_USBINTR, 0);
        self.write16(UHCI_REG_FRNUM, 0);
        self.write32(UHCI_REG_FLBASEADD, self.frame_phys as u32);
        self.write8(UHCI_REG_SOFMOD, 0x40);
        for port in 0..self.num_ports {
            self.port_write(port, 0, UHCI_PORT_RWC_BITS);
        }
        self.start_controller()
    }

    fn release_dma(&mut self) {
        if !self.frame_list.is_null() {
            dma_free(self.frame_list as *mut u8, UHCI_FRAME_LIST_BYTES as u64);
            self.frame_list = ptr::null_mut();
            self.frame_phys = 0;
        }
        if !self.qh_pool.is_null() {
            dma_free(self.qh_pool as *mut u8, UHCI_QH_POOL_BYTES as u64);
            self.qh_pool = ptr::null_mut();
            self.qh_phys = 0;
        }
        if !self.td_pool.is_null() {
            dma_free(self.td_pool as *mut u8, UHCI_TD_POOL_BYTES as u64);
            self.td_pool = ptr::null_mut();
            self.td_phys = 0;
        }
        if !self.ctrl_data.is_null() {
            dma_free(self.ctrl_data, UHCI_CTRL_DATA_BYTES as u64);
            self.ctrl_data = ptr::null_mut();
            self.ctrl_data_phys = 0;
        }
        for slot in 0..UHCI_HID_SLOTS {
            let report = unsafe { (*self.hid.as_ptr().add(slot)).report };
            if !report.is_null() {
                dma_free(report, UHCI_HID_REPORT_BYTES as u64);
                unsafe { *self.hid.as_mut_ptr().add(slot) = UhciHidDevice::EMPTY };
            }
        }
    }

    /// Reset and enable one root port. Returns the device speed on success.
    fn reset_port(&mut self, port: u8) -> Option<bool> {
        let reg = Self::port_reg(port);
        if (self.read16(reg) & UHCI_PORT_CCS) == 0 {
            return None;
        }
        self.port_write(port, 0, UHCI_PORT_RWC_BITS);
        self.port_write(port, 0, UHCI_PORT_SUSP);
        self.port_write(port, UHCI_PORT_PR, 0);
        self.delay_ms(50);
        self.port_write(port, 0, UHCI_PORT_PR);
        self.delay_ms(10);
        self.port_write(port, 0, UHCI_PORT_RWC_BITS);

        let mut status = self.read16(reg);
        if (status & UHCI_PORT_CCS) == 0 {
            return None;
        }
        if (status & UHCI_PORT_PE) == 0 {
            self.port_write(port, UHCI_PORT_PE, 0);
            self.delay_ms(10);
            status = self.read16(reg);
        }
        if (status & UHCI_PORT_PE) == 0 {
            return None;
        }
        Some((status & UHCI_PORT_LSDA) != 0)
    }

    unsafe fn enumerate_ports(&mut self) {
        // Disable every port first: all freshly attached devices answer at
        // address 0, so only the port currently being enumerated may be
        // enabled while SET_ADDRESS is issued.
        for port in 0..self.num_ports {
            self.port_write(port, 0, UHCI_PORT_PE);
        }
        for port in 0..self.num_ports {
            self.port_write(port, 0, UHCI_PORT_RWC_BITS);
        }

        for port in 0..self.num_ports {
            let status = self.read16(Self::port_reg(port));
            if (status & UHCI_PORT_CCS) == 0 {
                continue;
            }
            let Some(low_speed) = self.reset_port(port) else {
                log("UHCI: port ");
                log_u64("", u64::from(port) + 1);
                log(" reset failed\n");
                continue;
            };
            log("UHCI: device on port ");
            log_u64("", u64::from(port) + 1);
            log(if low_speed {
                " (low-speed)\n"
            } else {
                " (full-speed)\n"
            });

            let Some(addr) = self.address_device(low_speed) else {
                log("UHCI: device addressing failed\n");
                self.port_write(port, 0, UHCI_PORT_PE);
                continue;
            };
            if !self.configure_device(addr, low_speed) {
                log("UHCI: unsupported device at address ");
                log_u64("", u64::from(addr));
            }
        }
    }

    /// Reset the device at address 0, read its first descriptor and assign a
    /// unique USB address. Returns the new address.
    unsafe fn address_device(&mut self, low_speed: bool) -> Option<u8> {
        let mut dev_desc = [0u8; 8];
        let setup = uhci_setup_packet(0x80, 0x06, 0x0100, 0, 8);
        let got = self.control_xfer(
            0,
            low_speed,
            8,
            setup,
            &mut dev_desc,
            UhciTransferDirection::In,
        )?;
        if got < 8 || *dev_desc.get(1)? != 0x01 {
            return None;
        }
        let mut mps = u16::from(*dev_desc.get(7)?);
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
        let setup = uhci_setup_packet(0x00, 0x05, u16::from(addr), 0, 0);
        self.control_xfer(
            0,
            low_speed,
            mps,
            setup,
            &mut [],
            UhciTransferDirection::Out,
        )?;
        self.delay_ms(5);
        unsafe { *self.ep0_mps.as_mut_ptr().add(addr as usize) = mps };
        self.next_addr = addr + 1;
        Some(addr)
    }

    /// Read descriptors, select the configuration and bring up a HID boot
    /// keyboard or mouse when one is present.
    unsafe fn configure_device(&mut self, addr: u8, low_speed: bool) -> bool {
        let mps = unsafe { *self.ep0_mps.as_ptr().add(addr as usize) }.max(8);

        let mut dev_desc = [0u8; 18];
        let setup = uhci_setup_packet(0x80, 0x06, 0x0100, 0, 18);
        if self
            .control_xfer(
                addr,
                low_speed,
                mps,
                setup,
                &mut dev_desc,
                UhciTransferDirection::In,
            )
            .is_none()
        {
            return false;
        }
        if *dev_desc.first().unwrap_or(&0) < 18 || *dev_desc.get(1).unwrap_or(&0) != 0x01 {
            return false;
        }

        let mut header = [0u8; 9];
        let setup = uhci_setup_packet(0x80, 0x06, 0x0200, 0, 9);
        if self
            .control_xfer(
                addr,
                low_speed,
                mps,
                setup,
                &mut header,
                UhciTransferDirection::In,
            )
            .is_none()
        {
            return false;
        }
        if *header.get(1).unwrap_or(&0) != 0x02 {
            return false;
        }
        let total = usize::from(u16::from_le_bytes([
            *header.get(2).unwrap_or(&0),
            *header.get(3).unwrap_or(&0),
        ]));
        let total = total.clamp(9, UHCI_CONFIG_MAX);

        let mut config = [0u8; UHCI_CONFIG_MAX];
        let setup = uhci_setup_packet(0x80, 0x06, 0x0200, 0, total as u16);
        let cfg_slice = unsafe { core::slice::from_raw_parts_mut(config.as_mut_ptr(), total) };
        let Some(got) = self.control_xfer(
            addr,
            low_speed,
            mps,
            setup,
            cfg_slice,
            UhciTransferDirection::In,
        ) else {
            return false;
        };
        if got < 9 {
            return false;
        }

        let config_value = *config.get(5).unwrap_or(&0);
        if config_value == 0 {
            return false;
        }
        let base = config.as_ptr();
        let mut offset = 0usize;
        let mut current_iface = 0u8;
        let mut current_kind: Option<UhciHidKind> = None;
        let mut hid_iface = 0u8;
        let mut hid_kind: Option<UhciHidKind> = None;
        let mut hid_ep = 0u8;
        let mut hid_mps = 0u16;

        while offset + 2 <= got {
            let dlen = usize::from(unsafe { *base.add(offset) });
            if dlen < 2 || offset + dlen > got {
                break;
            }
            let dtype = unsafe { *base.add(offset + 1) };
            if dtype == USB_DT_INTERFACE && dlen >= 9 {
                current_iface = unsafe { *base.add(offset + 2) };
                let class = unsafe { *base.add(offset + 5) };
                let subclass = unsafe { *base.add(offset + 6) };
                let protocol = unsafe { *base.add(offset + 7) };
                current_kind = if class == 0x03 && subclass == 0x01 {
                    match protocol {
                        1 => Some(UhciHidKind::Keyboard),
                        2 => Some(UhciHidKind::Mouse),
                        _ => None,
                    }
                } else {
                    None
                };
            } else if dtype == USB_DT_ENDPOINT && dlen >= 7 && current_kind.is_some() && hid_ep == 0 {
                let address = unsafe { *base.add(offset + 2) };
                let attributes = unsafe { *base.add(offset + 3) } & 0x03;
                let max_packet = u16::from_le_bytes([
                    unsafe { *base.add(offset + 4) },
                    unsafe { *base.add(offset + 5) },
                ]) & 0x07FF;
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
        let setup = uhci_setup_packet(0x00, 0x09, u16::from(config_value), 0, 0);
        if self
            .control_xfer(addr, low_speed, mps, setup, &mut [], UhciTransferDirection::Out)
            .is_none()
        {
            return false;
        }

        // HID SET_PROTOCOL(boot) is required for fixed 8-byte reports.
        let setup = uhci_setup_packet(0x21, 0x0B, 0, u16::from(hid_iface), 0);
        if self
            .control_xfer(addr, low_speed, mps, setup, &mut [], UhciTransferDirection::Out)
            .is_none()
        {
            return false;
        }
        // SET_IDLE(0) is best effort.
        let setup = uhci_setup_packet(0x21, 0x0A, 0, u16::from(hid_iface), 0);
        let _ = self.control_xfer(addr, low_speed, mps, setup, &mut [], UhciTransferDirection::Out);

        self.configure_hid(addr, low_speed, hid_ep, hid_mps, hid_kind)
    }

    unsafe fn configure_hid(
        &mut self,
        addr: u8,
        low_speed: bool,
        endpoint: u8,
        mps: u16,
        kind: UhciHidKind,
    ) -> bool {
        let slot = match kind {
            UhciHidKind::Keyboard => 0,
            UhciHidKind::Mouse => 1,
        };
        let existing = unsafe { (*self.hid.as_ptr().add(slot)).active };
        if existing || endpoint == 0 {
            return false;
        }
        let minimum = match kind {
            UhciHidKind::Keyboard => 8,
            UhciHidKind::Mouse => 3,
        };
        if mps < minimum {
            return false;
        }
        let Some((report, report_phys)) = usb_dma_alloc(UHCI_HID_REPORT_BYTES) else {
            return false;
        };
        if report_phys > u64::from(u32::MAX) {
            dma_free(report, UHCI_HID_REPORT_BYTES as u64);
            return false;
        }
        let mps = if low_speed {
            8
        } else {
            mps.clamp(1, UHCI_HID_REPORT_BYTES as u16)
        };
        let qh_index = match kind {
            UhciHidKind::Keyboard => UHCI_QH_KBD,
            UhciHidKind::Mouse => UHCI_QH_MOUSE,
        };
        let td = self.td(slot);
        unsafe {
            ptr::write_bytes(td as *mut u8, 0, core::mem::size_of::<UhciTd>());
            *self.hid.as_mut_ptr().add(slot) = UhciHidDevice {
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
            };
        }
        self.hid_queue(slot);

        log("UHCI: HID ");
        log(match kind {
            UhciHidKind::Keyboard => "keyboard",
            UhciHidKind::Mouse => "mouse",
        });
        log(" ready at address ");
        log_u64("", u64::from(addr));
        true
    }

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
        let token = uhci_td_token(pid, addr, endpoint, toggle, len);
        ptr::write_volatile(ptr::addr_of_mut!((*td).link), UHCI_PTR_TERM);
        ptr::write_volatile(ptr::addr_of_mut!((*td).status), status);
        ptr::write_volatile(ptr::addr_of_mut!((*td).token), token);
        ptr::write_volatile(ptr::addr_of_mut!((*td).buffer), buffer as u32);
    }

    unsafe fn link_td(&self, prev: *mut UhciTd, next: *mut UhciTd) {
        if prev.is_null() {
            return;
        }
        ptr::write_volatile(
            ptr::addr_of_mut!((*prev).link),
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
        usb_dma_barrier();
        ptr::write_volatile(ptr::addr_of_mut!((*qh).element), self.td_phys_of(first));
        usb_dma_barrier();

        let mut spins = 0u32;
        let completed = loop {
            let mut all_done = true;
            let mut error = false;
            let mut chain_ok = true;
            let mut td = first;
            for index in 0..count {
                let status = ptr::read_volatile(ptr::addr_of!((*td).status));
                if (status & TD_ACTIVE) != 0 {
                    all_done = false;
                } else if (status & TD_ERROR_BITS) != 0 {
                    error = true;
                }
                if index + 1 < count {
                    let link = ptr::read_volatile(ptr::addr_of!((*td).link));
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
            if spins > UHCI_CHAIN_MAX_SPINS {
                break false;
            }
            core::hint::spin_loop();
        };

        if completed {
            ptr::write_volatile(ptr::addr_of_mut!((*qh).element), UHCI_PTR_TERM);
            usb_dma_barrier();
        } else {
            self.abort_chain(qh_index, first, count);
        }
        completed
    }

    unsafe fn abort_chain(&mut self, qh_index: usize, first: *mut UhciTd, count: usize) {
        self.stop_controller();
        self.write16(UHCI_REG_USBSTS, UHCI_USBSTS_ALL);
        let qh = self.qh(qh_index);
        ptr::write_volatile(ptr::addr_of_mut!((*qh).element), UHCI_PTR_TERM);
        let mut td = first;
        for index in 0..count {
            let status = ptr::read_volatile(ptr::addr_of!((*td).status));
            ptr::write_volatile(ptr::addr_of_mut!((*td).status), status & !TD_ACTIVE);
            if index + 1 < count {
                let link = ptr::read_volatile(ptr::addr_of!((*td).link));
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
    unsafe fn control_xfer(
        &mut self,
        addr: u8,
        low_speed: bool,
        mps: u16,
        setup: [u8; 8],
        data: &mut [u8],
        dir: UhciTransferDirection,
    ) -> Option<usize> {
        if !self.ready || data.len() > UHCI_CTRL_MAX_DATA {
            return None;
        }
        let mps = usize::from(mps.clamp(8, 64));
        let data_len = data.len();
        let data_tds = (data_len + mps - 1) / mps;
        let total_tds = 2 + data_tds;
        if total_tds > UHCI_TD_POOL_LEN - UHCI_TD_RESERVED {
            return None;
        }

        for (index, byte) in setup.iter().enumerate() {
            ptr::write_volatile(self.ctrl_data.wrapping_add(index), *byte);
        }
        if dir == UhciTransferDirection::Out {
            let mut index = 0usize;
            for byte in data.iter() {
                ptr::write_volatile(self.ctrl_data.wrapping_add(UHCI_CTRL_DATA_OFFSET + index), *byte);
                index += 1;
            }
        }
        usb_dma_barrier();

        let first = self.td(UHCI_TD_RESERVED);
        let setup_td = self.td(UHCI_TD_RESERVED);
        self.init_td(
            setup_td,
            UHCI_PID_SETUP,
            addr,
            0,
            false,
            8,
            self.ctrl_data_phys,
            low_speed,
        );
        let mut prev = setup_td;

        let mut offset = 0usize;
        let mut toggle = true; // data stage starts at DATA1
        for packet in 0..data_tds {
            let chunk = (data_len - offset).min(mps);
            let td = self.td(UHCI_TD_RESERVED + 1 + packet);
            let pid = match dir {
                UhciTransferDirection::In => UHCI_PID_IN,
                UhciTransferDirection::Out => UHCI_PID_OUT,
            };
            self.init_td(
                td,
                pid,
                addr,
                0,
                toggle,
                chunk,
                self.ctrl_data_phys + (UHCI_CTRL_DATA_OFFSET + offset) as u64,
                low_speed,
            );
            self.link_td(prev, td);
            prev = td;
            toggle = !toggle;
            offset += chunk;
        }

        let status_pid = if data_len == 0 || dir == UhciTransferDirection::In {
            UHCI_PID_OUT
        } else {
            UHCI_PID_IN
        };
        let status_td = self.td(UHCI_TD_RESERVED + 1 + data_tds);
        self.init_td(status_td, status_pid, addr, 0, true, 0, 0, low_speed);
        self.link_td(prev, status_td);

        if !self.run_chain(UHCI_QH_CTRL, first, total_tds) {
            return None;
        }

        let mut actual = 0usize;
        for packet in 0..data_tds {
            let td = self.td(UHCI_TD_RESERVED + 1 + packet);
            let status = ptr::read_volatile(ptr::addr_of!((*td).status));
            actual = actual.saturating_add(uhci_td_actual_length(status));
        }
        let actual = actual.min(data_len);

        if dir == UhciTransferDirection::In {
            usb_dma_barrier();
            let dst = data.as_mut_ptr();
            for index in 0..actual {
                *dst.add(index) =
                    ptr::read_volatile(self.ctrl_data.wrapping_add(UHCI_CTRL_DATA_OFFSET + index));
            }
            Some(actual)
        } else {
            Some(data_len)
        }
    }

    /// Bulk transfer using the bulk queue head. Low-speed bulk is invalid.
    #[allow(dead_code)]
    unsafe fn bulk_xfer(
        &mut self,
        addr: u8,
        endpoint: u8,
        mps: u16,
        dir: UhciTransferDirection,
        data: &mut [u8],
    ) -> Option<usize> {
        if !self.ready || data.is_empty() || data.len() > UHCI_CTRL_MAX_DATA {
            return None;
        }
        let mps = usize::from(mps.clamp(1, 64));
        let data_len = data.len();
        let td_count = (data_len + mps - 1) / mps;
        if td_count > UHCI_TD_POOL_LEN - UHCI_TD_RESERVED {
            return None;
        }
        if dir == UhciTransferDirection::Out {
            let mut index = 0usize;
            for byte in data.iter() {
                ptr::write_volatile(self.ctrl_data.wrapping_add(UHCI_CTRL_DATA_OFFSET + index), *byte);
                index += 1;
            }
        }
        usb_dma_barrier();

        let toggle_index = usize::from(addr & 0x7F) * 32
            + usize::from(endpoint & 0x0F) * 2
            + usize::from(dir == UhciTransferDirection::In);
        let mut toggle = *self.bulk_toggle.get(toggle_index).unwrap_or(&false);

        let first = self.td(UHCI_TD_RESERVED);
        let mut prev: *mut UhciTd = ptr::null_mut();
        let mut offset = 0usize;
        for packet in 0..td_count {
            let chunk = (data_len - offset).min(mps);
            let td = self.td(UHCI_TD_RESERVED + packet);
            let pid = match dir {
                UhciTransferDirection::In => UHCI_PID_IN,
                UhciTransferDirection::Out => UHCI_PID_OUT,
            };
            self.init_td(
                td,
                pid,
                addr,
                endpoint,
                toggle,
                chunk,
                self.ctrl_data_phys + (UHCI_CTRL_DATA_OFFSET + offset) as u64,
                false,
            );
            self.link_td(prev, td);
            prev = td;
            toggle = !toggle;
            offset += chunk;
        }

        if !self.run_chain(UHCI_QH_BULK, first, td_count) {
            return None;
        }
        if let Some(saved) = self.bulk_toggle.get_mut(toggle_index) {
            *saved = toggle;
        }

        if dir == UhciTransferDirection::In {
            let mut actual = 0usize;
            for packet in 0..td_count {
                let td = self.td(UHCI_TD_RESERVED + packet);
                let status = ptr::read_volatile(ptr::addr_of!((*td).status));
                actual = actual.saturating_add(uhci_td_actual_length(status));
            }
            let actual = actual.min(data_len);
            usb_dma_barrier();
            let dst = data.as_mut_ptr();
            for index in 0..actual {
                *dst.add(index) =
                    ptr::read_volatile(self.ctrl_data.wrapping_add(UHCI_CTRL_DATA_OFFSET + index));
            }
            Some(actual)
        } else {
            Some(data_len)
        }
    }

    /// One interrupt IN packet on a full- or low-speed endpoint.
    #[allow(dead_code)]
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

        let td = self.td(UHCI_TD_RESERVED);
        self.init_td(
            td,
            UHCI_PID_IN,
            addr,
            endpoint,
            toggle,
            len,
            self.ctrl_data_phys + UHCI_CTRL_DATA_OFFSET as u64,
            low_speed,
        );
        if !self.run_chain(UHCI_QH_BULK, td, 1) {
            return None;
        }
        if let Some(saved) = self.bulk_toggle.get_mut(toggle_index) {
            *saved = !toggle;
        }

        let status = ptr::read_volatile(ptr::addr_of!((*td).status));
        let actual = uhci_td_actual_length(status).min(len);
        usb_dma_barrier();
        let dst = data.as_mut_ptr();
        for index in 0..actual {
            *dst.add(index) =
                ptr::read_volatile(self.ctrl_data.wrapping_add(UHCI_CTRL_DATA_OFFSET + index));
        }
        Some(actual)
    }

    unsafe fn hid_queue(&mut self, slot: usize) {
        let dev = *self.hid.as_ptr().add(slot);
        if !dev.active || dev.td.is_null() || dev.qh.is_null() {
            return;
        }
        let td = dev.td;
        let token = uhci_td_token(
            UHCI_PID_IN,
            dev.addr,
            dev.endpoint,
            dev.toggle,
            usize::from(dev.mps),
        );
        let status = TD_ACTIVE | (3 << TD_ERR_SHIFT) | if dev.low_speed { TD_LOW_SPEED } else { 0 };
        ptr::write_volatile(ptr::addr_of_mut!((*td).link), UHCI_PTR_TERM);
        ptr::write_volatile(ptr::addr_of_mut!((*td).status), status);
        ptr::write_volatile(ptr::addr_of_mut!((*td).token), token);
        ptr::write_volatile(ptr::addr_of_mut!((*td).buffer), dev.report_phys as u32);
        usb_dma_barrier();
        ptr::write_volatile(ptr::addr_of_mut!((*dev.qh).element), self.td_phys_of(td));
        usb_dma_barrier();
    }

    unsafe fn poll_hid(&mut self, slot: usize) {
        let mut dev = *self.hid.as_ptr().add(slot);
        if !dev.active || dev.td.is_null() {
            return;
        }
        let status = ptr::read_volatile(ptr::addr_of!((*dev.td).status));
        if (status & TD_ACTIVE) != 0 {
            return;
        }
        // The controller updates the QH element pointer after retiring the
        // TD. Only re-arm once it has released the queue head.
        let element = ptr::read_volatile(ptr::addr_of!((*dev.qh).element));
        if element != UHCI_PTR_TERM {
            return;
        }

        if (status & TD_ERROR_BITS) != 0 {
            dev.errors = dev.errors.saturating_add(1);
            if dev.errors >= 8 {
                dev.active = false;
                *self.hid.as_mut_ptr().add(slot) = dev;
                return;
            }
        } else if (status & TD_NAK) == 0 {
            usb_dma_barrier();
            let length = uhci_td_actual_length(status).min(usize::from(dev.mps));
            let report = core::slice::from_raw_parts(dev.report, length);
            log_hid_boot_report(report);
            dev.toggle = !dev.toggle;
            dev.errors = 0;
        }
        *self.hid.as_mut_ptr().add(slot) = dev;
        self.hid_queue(slot);
    }
}

fn uhci_setup_packet(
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

fn uhci_td_token(pid: u8, addr: u8, endpoint: u8, toggle: bool, len: usize) -> u32 {
    let len = len.min(0x800) as u32;
    let toggle_bit = if toggle { TD_TOKEN_TOGGLE } else { 0 };
    u32::from(pid)
        | ((u32::from(addr) & 0x7F) << TD_TOKEN_DEVADDR_SHIFT)
        | ((u32::from(endpoint) & 0x0F) << TD_TOKEN_ENDPOINT_SHIFT)
        | toggle_bit
        | (len.wrapping_sub(1) & TD_TOKEN_EXPLEN_MASK) << TD_TOKEN_EXPLEN_SHIFT
}

fn uhci_td_actual_length(status: u32) -> usize {
    (((status & TD_ACTLEN_MASK) + 1) & TD_ACTLEN_MASK) as usize
}

static UHCI: UsbSpinLock<UhciController> = UsbSpinLock::new(UhciController::new());

fn uhci_probe(handle: u32) -> i32 {
    let loc = dev_loc(handle);
    let ids = dev_id(handle);
    let vendor = (ids[0] & 0xFFFF) as u16;
    if loc == 0 {
        return -19;
    }
    if UHCI.lock().ready {
        return PROBE_NOMATCH;
    }
    let mut io_base = 0u16;
    for bar_index in 0..6u32 {
        let (kind, base) = dev_bar(handle, bar_index);
        if kind == 1 && base != 0 && base <= u64::from(u16::MAX) {
            io_base = base as u16;
            break;
        }
    }
    if io_base == 0 {
        log("UHCI: controller has no I/O BAR\n");
        return -19;
    }
    enable_bus_mastering(loc);
    let mut uhci = UHCI.lock();
    if uhci.ready {
        return PROBE_NOMATCH;
    }
    match uhci.init_hw(loc, vendor, io_base) {
        Ok(()) => {
            log("UHCI: USB 1.1 host controller online (I/O 0x");
            usb_log_hex(u64::from(uhci.io_base));
            log_u64("UHCI: root ports: ", u64::from(uhci.num_ports));
            PROBE_OK
        }
        Err(err) => {
            log("UHCI: initialization failed: ");
            log(err);
            log("\n");
            -19
        }
    }
}

/// Service the HID interrupt endpoints. Must be called from a periodic
/// input-polling path; the module ABI has no poll callback yet.
#[allow(dead_code)]
fn uhci_poll() {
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

/* ========================================================================= */
/* Entry points                                                              */
/* ========================================================================= */

fn xhci_probe(handle: u32) -> i32 {
    let loc = dev_loc(handle);
    if loc == 0 {
        return -19;
    }
    // One controller instance per module; decline a second device before
    // touching its BAR so it can be claimed by another module.
    if XHCI.lock().is_ready {
        return PROBE_NOMATCH;
    }
    let (kind, bar0) = dev_bar(handle, 0);
    if kind != 0 || bar0 == 0 {
        log("USB: xHCI BAR0 is not an assigned MMIO BAR\n");
        return -19;
    }
    enable_bus_mastering(loc);
    if mmio_map(bar0, USB_MMIO_WINDOW) == 0 {
        log("USB: failed to map xHCI MMIO BAR\n");
        return -12;
    }
    let mut xhci = XHCI.lock();
    if xhci.is_ready {
        return PROBE_NOMATCH;
    }
    let rc = match xhci.init_hw(bar0) {
        Ok(()) => {
            log("USB: xHCI USB 3.0 Host Controller online (Slots: ");
            log_u64("", u64::from(xhci.max_slots));
            log_u64("USB: xHCI root ports: ", u64::from(xhci.max_ports));
            log_u64("USB: xHCI active devices: ", u64::from(xhci.active_ports));
            PROBE_OK
        }
        Err(reason) => {
            log("USB: xHCI initialization failed: ");
            log(reason);
            log("\n");
            -19
        }
    };
    let register_msc = xhci.msc.active && xhci.msc.blk_slot == u32::MAX;
    drop(xhci);
    if register_msc {
        match block_register(&XHCI_BLK_OPS, ptr::null_mut()) {
            Some(slot) => {
                XHCI.lock().msc.blk_slot = slot;
                log("USB: xHCI mass storage registered as usb0 (slot ");
                log_u64("", u64::from(slot));
            }
            None => log("USB: xHCI blk_register failed\n"),
        }
    }
    rc
}

#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let ids = dev_id(handle);
    if ids[3] != 1 {
        return PROBE_NOMATCH; // not a PCI device
    }
    let class = ((ids[1] >> 16) & 0xFF) as u8;
    let subclass = ((ids[1] >> 8) & 0xFF) as u8;
    let prog_if = (ids[1] & 0xFF) as u8;
    if class != PCI_CLASS_SERIAL_BUS || subclass != PCI_SUBCLASS_USB {
        return PROBE_NOMATCH;
    }
    match prog_if {
        PCI_PROG_IF_XHCI => xhci_probe(handle),
        PCI_PROG_IF_EHCI => ehci_probe(handle),
        PCI_PROG_IF_UHCI => uhci_probe(handle),
        _ => PROBE_NOMATCH,
    }
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    log("USB: host controller driver module initialized\n");
    0
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    let slot = {
        let mut xhci = XHCI.lock();
        let slot = xhci.msc.blk_slot;
        xhci.msc.blk_slot = u32::MAX;
        slot
    };
    if slot != u32::MAX {
        // Unload is refused by the kernel while the device is bound; this is
        // the orderly path if fini is ever reached.
        let _ = block_unregister(slot);
    }
    0
}

#[no_mangle]
pub extern "C" fn apdrv_remove(handle: u32) -> i32 {
    let _ = handle;
    0
}

#[no_mangle]
pub extern "C" fn apdrv_suspend(handle: u32, state: u32) -> i32 {
    let _ = (handle, state);
    0
}

#[no_mangle]
pub extern "C" fn apdrv_resume(handle: u32) -> i32 {
    let _ = handle;
    0
}

#[no_mangle]
pub extern "C" fn apdrv_shutdown(handle: u32) -> i32 {
    let _ = handle;
    0
}

/// `memcmp` is not part of the driver ABI import surface, but the AArch64
/// code generator emits calls to it (e.g. for slice comparisons). Keep the
/// module self-contained with a local implementation. Volatile reads stop
/// LLVM from recognising the loop and replacing it with a call to itself.
#[cfg(not(target_arch = "x86_64"))]
#[no_mangle]
pub unsafe extern "C" fn memcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    let mut i = 0usize;
    while i < n {
        let x = core::ptr::read_volatile(a.add(i));
        let y = core::ptr::read_volatile(b.add(i));
        if x != y {
            return i32::from(x) - i32::from(y);
        }
        i += 1;
    }
    0
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

aegis_driver_sdk::apdrv_module! {
    caps: CAP_PCI | CAP_MMIO | CAP_DMA_COHERENT | CAP_BLOCK,
    flags: 0,
    matches: [
        (match_pci(0, 0, 0x0C, 0x03, 0x30, MATCH_CLASS | MATCH_SUBCLASS | MATCH_PROG_IF)),
        (match_pci(0, 0, 0x0C, 0x03, 0x20, MATCH_CLASS | MATCH_SUBCLASS | MATCH_PROG_IF)),
        (match_pci(0, 0, 0x0C, 0x03, 0x00, MATCH_CLASS | MATCH_SUBCLASS | MATCH_PROG_IF)),
    ],
}
