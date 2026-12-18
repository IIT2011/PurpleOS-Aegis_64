//! Extensible Host Controller Interface (xHCI USB 3.0) & USB HID Boot Keyboard driver for Aegis64.
//!
//! Derived from Linux Kernel reference implementation:
//!   - `drivers/usb/host/xhci.h`
//!   - `drivers/usb/host/xhci-pci.c`
//!   - `drivers/usb/host/xhci-ring.c`
//!   - `drivers/usb/host/xhci-mem.c`
//!   - eXtensible Host Controller Interface for Universal Serial Bus (xHCI) Rev 1.2

use crate::drivers::dma::{alloc_coherent, free_coherent};
use crate::drivers::keyboard::{self, KBD_MOD_ALT, KBD_MOD_CTRL, KBD_MOD_SHIFT};
use crate::drivers::storage::usb::{
    CommandBlockWrapper, UsbBulkTransport, UsbMassStorageDevice,
};
use crate::sync::Spinlock;

/* Capability Register Offsets */
pub const XHCI_CAP_CAPLENGTH: usize = 0x00;
pub const XHCI_CAP_HCIVERSION: usize = 0x02;
pub const XHCI_CAP_HCSPARAMS1: usize = 0x04;
pub const XHCI_CAP_HCSPARAMS2: usize = 0x08;
pub const XHCI_CAP_HCSPARAMS3: usize = 0x0C;
pub const XHCI_CAP_HCCPARAMS1: usize = 0x10;
pub const XHCI_CAP_DBOFF: usize = 0x14;
pub const XHCI_CAP_RTSOFF: usize = 0x18;

/* Operational Register Offsets (relative to op_base) */
pub const XHCI_OP_USBCMD: usize = 0x00;
pub const XHCI_OP_USBSTS: usize = 0x04;
pub const XHCI_OP_PAGESIZE: usize = 0x08;
pub const XHCI_OP_DNCTRL: usize = 0x14;
pub const XHCI_OP_CRCR: usize = 0x18;
pub const XHCI_OP_DCBAAP: usize = 0x30;
pub const XHCI_OP_CONFIG: usize = 0x38;
pub const XHCI_OP_PORTS_BASE: usize = 0x400;

/* Runtime Interrupter 0 Offsets (relative to rt_base + 0x20) */
const XHCI_IR_IMAN: usize = 0x00;
const XHCI_IR_ERSTSZ: usize = 0x08;
const XHCI_IR_ERSTBA: usize = 0x10;
const XHCI_IR_ERDP: usize = 0x18;

/* USBCMD Register Bits */
pub const XHCI_CMD_RS: u32 = 0x00000001;
pub const XHCI_CMD_HCRST: u32 = 0x00000002;
pub const XHCI_CMD_INTE: u32 = 0x00000004;

/* USBSTS Register Bits */
pub const XHCI_STS_HCH: u32 = 0x00000001;
pub const XHCI_STS_HSE: u32 = 0x00000004;
pub const XHCI_STS_EINT: u32 = 0x00000008;
pub const XHCI_STS_PCD: u32 = 0x00000010;
pub const XHCI_STS_CNR: u32 = 0x00000800;

/* PORTSC Register Bits */
pub const XHCI_PORT_CCS: u32 = 0x00000001;
pub const XHCI_PORT_PED: u32 = 0x00000002;
pub const XHCI_PORT_PR: u32 = 0x00000010;
pub const XHCI_PORT_PLS_MASK: u32 = 0x000001E0;
pub const XHCI_PORT_PP: u32 = 0x00000200;
pub const XHCI_PORT_SPEED_MASK: u32 = 0x00003C00;

/* TRB Types */
pub const TRB_TYPE_NORMAL: u32 = 1;
pub const TRB_TYPE_SETUP_STAGE: u32 = 2;
pub const TRB_TYPE_DATA_STAGE: u32 = 3;
pub const TRB_TYPE_STATUS_STAGE: u32 = 4;
pub const TRB_TYPE_LINK: u32 = 6;
pub const TRB_TYPE_ENABLE_SLOT: u32 = 9;
pub const TRB_TYPE_DISABLE_SLOT: u32 = 10;
pub const TRB_TYPE_ADDRESS_DEV: u32 = 11;
pub const TRB_TYPE_CONFIG_EP: u32 = 12;
pub const TRB_TYPE_EVAL_CTX: u32 = 13;
pub const TRB_TYPE_TRANSFER_EVENT: u32 = 32;
pub const TRB_TYPE_CMD_COMPLETION: u32 = 33;

pub const COMMAND_RING_TRBS: usize = 64;
const EVENT_RING_TRBS: usize = 64;
const XFER_RING_TRBS: usize = 32;
const MAX_USB_MSC: usize = 4;
const MSC_DMA_BYTES: usize = 4096;

#[repr(C, packed)]
#[derive(Copy, Clone, Default)]
pub struct XhciTrb {
    pub param: u64,
    pub status: u32,
    pub control: u32,
}

#[repr(C, packed)]
#[derive(Copy, Clone, Default)]
struct ErstEntry {
    base: u64,
    size: u32,
    rsvd: u32,
}

#[derive(Copy, Clone)]
struct TrbRing {
    ptr: *mut XhciTrb,
    phys: u64,
    len: usize,
    index: usize,
    cycle: u8,
    /// TRBs enqueued since the last observed completion. Used to refuse
    /// pushes that would overwrite an unconsumed entry.
    pending: usize,
}

impl TrbRing {
    const fn empty() -> Self {
        Self {
            ptr: core::ptr::null_mut(),
            phys: 0,
            len: 0,
            index: 0,
            cycle: 1,
            pending: 0,
        }
    }

    unsafe fn alloc(trbs: usize) -> Result<Self, &'static str> {
        let bytes = trbs * core::mem::size_of::<XhciTrb>();
        let (ptr, phys) = alloc_coherent(bytes).ok_or("Failed to alloc TRB ring")?;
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
            return Err("TRB ring full");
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

    /// Called once the transfer/command completion for the enqueued TRBs has
    /// been observed, making the ring's capacity available again.
    fn on_completion(&mut self) {
        self.pending = 0;
    }
}

struct UsbKbdDevice {
    active: bool,
    slot_id: u8,
    dci: u8,
    mps: u16,
    int_ring: TrbRing,
    report_buf: *mut u8,
    report_phys: u64,
    prev_keys: [u8; 6],
    repeat_key: u8,
    repeat_tick: u64,
}

impl UsbKbdDevice {
    const fn empty() -> Self {
        Self {
            active: false,
            slot_id: 0,
            dci: 0,
            mps: 8,
            int_ring: TrbRing::empty(),
            report_buf: core::ptr::null_mut(),
            report_phys: 0,
            prev_keys: [0; 6],
            repeat_key: 0,
            repeat_tick: 0,
        }
    }
}

#[derive(Copy, Clone)]
struct UsbMscDevice {
    active: bool,
    slot_id: u8,
    bulk_in_dci: u8,
    bulk_out_dci: u8,
    bulk_in_ring: TrbRing,
    bulk_out_ring: TrbRing,
    dma_buf: *mut u8,
    dma_phys: u64,
}

impl UsbMscDevice {
    const fn empty() -> Self {
        Self {
            active: false,
            slot_id: 0,
            bulk_in_dci: 0,
            bulk_out_dci: 0,
            bulk_in_ring: TrbRing::empty(),
            bulk_out_ring: TrbRing::empty(),
            dma_buf: core::ptr::null_mut(),
            dma_phys: 0,
        }
    }
}

const USB_MSC_NAMES: [&str; MAX_USB_MSC] = ["usb1", "usb2", "usb3", "usb4"];
static mut USB_MSC_DEVS: [UsbMassStorageDevice; MAX_USB_MSC] =
    [const { UsbMassStorageDevice::empty() }; MAX_USB_MSC];

pub struct XhciController {
    pub cap_base: usize,
    pub op_base: usize,
    pub db_base: usize,
    pub rt_base: usize,
    pub is_ready: bool,
    pub max_slots: u8,
    pub max_ports: u8,
    pub active_ports: u8,
    ctx_size: usize,
    dcbaa: *mut u64,
    dcbaa_phys: u64,
    cmd_ring: TrbRing,
    evt_ring: *mut XhciTrb,
    evt_ring_phys: u64,
    evt_index: usize,
    evt_cycle: u8,
    /// Events that did not match the waiter that popped them. They are kept
    /// for a later waiter instead of being dropped.
    pending_events: [XhciTrb; 16],
    pending_head: usize,
    pending_len: usize,
    kbd: UsbKbdDevice,
    msc: [UsbMscDevice; MAX_USB_MSC],
}

unsafe impl Send for XhciController {}
unsafe impl Sync for XhciController {}

impl XhciController {
    pub const fn new() -> Self {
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
            dcbaa: core::ptr::null_mut(),
            dcbaa_phys: 0,
            cmd_ring: TrbRing::empty(),
            evt_ring: core::ptr::null_mut(),
            evt_ring_phys: 0,
            evt_index: 0,
            evt_cycle: 1,
            pending_events: [XhciTrb {
                param: 0,
                status: 0,
                control: 0,
            }; 16],
            pending_head: 0,
            pending_len: 0,
            kbd: UsbKbdDevice::empty(),
            msc: [UsbMscDevice::empty(); MAX_USB_MSC],
        }
    }

    #[inline(always)]
    unsafe fn read_op32(&self, reg: usize) -> u32 {
        core::ptr::read_volatile((self.op_base + reg) as *const u32)
    }

    #[inline(always)]
    unsafe fn write_op32(&self, reg: usize, val: u32) {
        core::ptr::write_volatile((self.op_base + reg) as *mut u32, val);
    }

    #[inline(always)]
    unsafe fn write_op64(&self, reg: usize, val: u64) {
        core::ptr::write_volatile((self.op_base + reg) as *mut u64, val);
    }

    #[inline(always)]
    unsafe fn ring_doorbell(&self, slot: u8, target: u32) {
        let ptr = (self.db_base + (slot as usize) * 4) as *mut u32;
        core::ptr::write_volatile(ptr, target);
    }

    pub fn init_hw(&mut self, bar0: u64) -> Result<(), &'static str> {
        self.cap_base = bar0 as usize;

        unsafe {
            let cap_len = core::ptr::read_volatile(self.cap_base as *const u8) as usize;
            let dboff =
                core::ptr::read_volatile((self.cap_base + XHCI_CAP_DBOFF) as *const u32) as usize;
            let rtsoff =
                core::ptr::read_volatile((self.cap_base + XHCI_CAP_RTSOFF) as *const u32) as usize;
            let hcsparams1 =
                core::ptr::read_volatile((self.cap_base + XHCI_CAP_HCSPARAMS1) as *const u32);
            self.max_slots = ((hcsparams1 & 0xFF) as u8).min(64);
            self.max_ports = ((hcsparams1 >> 24) & 0xFF) as u8;
            if cap_len < 0x20
                || cap_len + 0x400 + (self.max_ports as usize) * 0x10 > 65536
                || dboff + ((self.max_slots as usize) + 1) * 4 > 65536
                || rtsoff + 0x40 > 65536
            {
                return Err("xHCI MMIO offsets exceed mapped 64 KiB window");
            }
            self.op_base = self.cap_base + cap_len;
            self.db_base = self.cap_base + dboff;
            self.rt_base = self.cap_base + rtsoff;

            let hccparams1 =
                core::ptr::read_volatile((self.cap_base + XHCI_CAP_HCCPARAMS1) as *const u32);
            self.ctx_size = if (hccparams1 & (1 << 2)) != 0 { 64 } else { 32 };

            // 1. Wait until Controller is Ready (CNR == 0)
            let mut timeout = 50_000;
            while (self.read_op32(XHCI_OP_USBSTS) & XHCI_STS_CNR) != 0 && timeout > 0 {
                core::hint::spin_loop();
                timeout -= 1;
            }
            if timeout == 0 {
                return Err("xHCI CNR timeout");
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
                return Err("xHCI HCH timeout");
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
                return Err("xHCI HCRST timeout");
            }

            // 4. Configure Max Slots Enabled
            self.write_op32(XHCI_OP_CONFIG, u32::from(self.max_slots));

            // 5. Allocate DCBAA
            let dcbaa_size = ((self.max_slots as usize + 1) * 8 + 4095) & !4095;
            let (dcbaa_ptr, dcbaa_phys) =
                alloc_coherent(dcbaa_size).ok_or("Failed to alloc DCBAA")?;
            self.dcbaa = dcbaa_ptr as *mut u64;
            self.dcbaa_phys = dcbaa_phys;
            self.write_op64(XHCI_OP_DCBAAP, dcbaa_phys);

            // 6. Allocate Command Ring
            self.cmd_ring = TrbRing::alloc(COMMAND_RING_TRBS)?;
            self.write_op64(XHCI_OP_CRCR, self.cmd_ring.phys | u64::from(self.cmd_ring.cycle));

            // 7. Allocate Event Ring & ERST for Interrupter 0
            let evt_bytes = EVENT_RING_TRBS * core::mem::size_of::<XhciTrb>();
            let (evt_ptr, evt_phys) =
                alloc_coherent(evt_bytes).ok_or("Failed to alloc Event Ring")?;
            self.evt_ring = evt_ptr as *mut XhciTrb;
            self.evt_ring_phys = evt_phys;
            self.evt_index = 0;
            self.evt_cycle = 1;

            let (erst_ptr, erst_phys) =
                alloc_coherent(core::mem::size_of::<ErstEntry>()).ok_or("Failed to alloc ERST")?;
            let erst = erst_ptr as *mut ErstEntry;
            (*erst).base = evt_phys;
            (*erst).size = EVENT_RING_TRBS as u32;
            (*erst).rsvd = 0;

            let ir0 = self.rt_base + 0x20;
            core::ptr::write_volatile((ir0 + XHCI_IR_IMAN) as *mut u32, 0x3);
            core::ptr::write_volatile((ir0 + XHCI_IR_ERSTSZ) as *mut u32, 1);
            core::ptr::write_volatile((ir0 + XHCI_IR_ERDP) as *mut u64, evt_phys | (1 << 3));
            core::ptr::write_volatile((ir0 + XHCI_IR_ERSTBA) as *mut u64, erst_phys);

            // 8. Start the Host Controller (RS = 1)
            let current_cmd = self.read_op32(XHCI_OP_USBCMD);
            self.write_op32(XHCI_OP_USBCMD, current_cmd | XHCI_CMD_RS);
            timeout = 50_000;
            while (self.read_op32(XHCI_OP_USBSTS) & XHCI_STS_HCH) != 0 && timeout > 0 {
                core::hint::spin_loop();
                timeout -= 1;
            }
            if timeout == 0 {
                return Err("xHCI RS timeout");
            }

            self.is_ready = true;

            // 9. Count active ports and enumerate connected HID keyboard / MSC devices
            self.active_ports = 0;
            for p in 0..self.max_ports {
                let port_reg = self.op_base + XHCI_OP_PORTS_BASE + (p as usize * 0x10);
                let portsc = core::ptr::read_volatile(port_reg as *const u32);
                if (portsc & XHCI_PORT_CCS) != 0 {
                    self.active_ports += 1;
                    let _ = self.probe_port(p);
                }
            }
        }

        Ok(())
    }

    unsafe fn pop_event(&mut self) -> Option<XhciTrb> {
        if self.evt_ring.is_null() {
            return None;
        }
        let trb = core::ptr::read_volatile(self.evt_ring.add(self.evt_index));
        if (trb.control & 1) as u8 != self.evt_cycle {
            return None;
        }
        self.evt_index += 1;
        if self.evt_index == EVENT_RING_TRBS {
            self.evt_index = 0;
            self.evt_cycle ^= 1;
        }
        let next_erdp = self.evt_ring_phys + (self.evt_index * core::mem::size_of::<XhciTrb>()) as u64;
        let ir0 = self.rt_base + 0x20;
        core::ptr::write_volatile((ir0 + XHCI_IR_ERDP) as *mut u64, next_erdp | (1 << 3));
        Some(trb)
    }

    fn push_pending(&mut self, ev: XhciTrb) {
        if self.pending_len >= self.pending_events.len() {
            return;
        }
        let idx = (self.pending_head + self.pending_len) % self.pending_events.len();
        self.pending_events[idx] = ev;
        self.pending_len += 1;
    }

    fn pop_pending(&mut self) -> Option<XhciTrb> {
        if self.pending_len == 0 {
            return None;
        }
        let ev = self.pending_events[self.pending_head];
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
            self.process_hid_report(report);
        }
        self.queue_kbd_transfer();
        true
    }

    unsafe fn wait_for_event(&mut self, expected_type: u32) -> Result<XhciTrb, &'static str> {
        // Examine events deferred by earlier waiters exactly once; newly
        // deferred events are kept for the next waiter.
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
                    return Err("xHCI completion error");
                }
                self.push_pending(ev);
            }
            core::hint::spin_loop();
        }
        Err("xHCI event timeout")
    }

    /// Enqueue a command TRB and ring doorbell 0.
    pub fn send_command(
        &mut self,
        param: u64,
        status: u32,
        control: u32,
    ) -> Result<(), &'static str> {
        if !self.is_ready || self.cmd_ring.ptr.is_null() {
            return Err("xHCI not ready");
        }
        unsafe {
            self.cmd_ring.push(param, status, control)?;
            self.ring_doorbell(0, 0);
        }
        Ok(())
    }

    unsafe fn exec_command(&mut self, param: u64, status: u32, control: u32) -> Result<XhciTrb, &'static str> {
        self.cmd_ring.push(param, status, control)?;
        self.ring_doorbell(0, 0);
        let ev = self.wait_for_event(TRB_TYPE_CMD_COMPLETION)?;
        self.cmd_ring.on_completion();
        Ok(ev)
    }

    unsafe fn control_transfer(
        &mut self,
        slot_id: u8,
        ep0: &mut TrbRing,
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

        let status_dir = if w_length == 0 || !dir_in { 1u32 << 16 } else { 0u32 };
        ep0.push(
            0,
            0,
            status_dir | (TRB_TYPE_STATUS_STAGE << 10) | (1 << 5),
        )?;

        self.ring_doorbell(slot_id, 1);
        let ev = self.wait_for_event(TRB_TYPE_TRANSFER_EVENT)?;
        ep0.on_completion();
        if ((ev.control >> 24) & 0xFF) as u8 != slot_id {
            return Err("Unexpected slot transfer completion");
        }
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
        core::ptr::write_volatile(self.dcbaa.add(slot_id as usize), 0);
        free_coherent(out_ctx_ptr, 32 * self.ctx_size);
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
        let mut portsc = core::ptr::read_volatile(port_reg as *const u32);
        if (portsc & XHCI_PORT_CCS) == 0 {
            return Err("No device");
        }

        // Reset port if not already enabled
        if (portsc & XHCI_PORT_PED) == 0 {
            let reset_val = (portsc & XHCI_PORT_PP) | XHCI_PORT_PR;
            core::ptr::write_volatile(port_reg as *mut u32, reset_val);
            for _ in 0..200_000 {
                portsc = core::ptr::read_volatile(port_reg as *const u32);
                if (portsc & XHCI_PORT_PR) == 0 && (portsc & XHCI_PORT_PED) != 0 {
                    break;
                }
                core::hint::spin_loop();
            }
        }
        portsc = core::ptr::read_volatile(port_reg as *const u32);
        if (portsc & XHCI_PORT_PED) == 0 {
            return Err("Port failed to enable");
        }

        let speed = (portsc & XHCI_PORT_SPEED_MASK) >> 10;
        let port_num = u32::from(port_idx) + 1;

        // 1. Enable Slot
        let slot_ev = self.exec_command(0, 0, TRB_TYPE_ENABLE_SLOT << 10)?;
        let slot_id = ((slot_ev.control >> 24) & 0xFF) as u8;
        if slot_id == 0 || slot_id > self.max_slots {
            return Err("Invalid slot ID");
        }

        // 2. Allocate Output & Input Device Contexts + EP0 Ring
        let (out_ctx_ptr, out_ctx_phys) =
            alloc_coherent(32 * self.ctx_size).ok_or("Failed to alloc out ctx")?;
        core::ptr::write_volatile(self.dcbaa.add(slot_id as usize), out_ctx_phys);

        let Some((in_ctx_ptr, in_ctx_phys)) = alloc_coherent(33 * self.ctx_size) else {
            let _ = self.disable_slot(slot_id, out_ctx_ptr);
            return Err("Failed to alloc in ctx");
        };
        let Ok(mut ep0) = TrbRing::alloc(XFER_RING_TRBS) else {
            free_coherent(in_ctx_ptr, 33 * self.ctx_size);
            let _ = self.disable_slot(slot_id, out_ctx_ptr);
            return Err("Failed to alloc EP0 ring");
        };
        let Some((dma_ptr, dma_phys)) = alloc_coherent(512) else {
            free_coherent(ep0.ptr as *mut u8, XFER_RING_TRBS * core::mem::size_of::<XhciTrb>());
            free_coherent(in_ctx_ptr, 33 * self.ctx_size);
            let _ = self.disable_slot(slot_id, out_ctx_ptr);
            return Err("Failed to alloc USB desc buf");
        };

        let ep0_mps: u16 = match speed {
            1 | 2 => 8, // Low/Full-Speed: safe 8-byte initial MPS before DevDesc read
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
        core::ptr::write_unaligned(ep0_ctx.add(2) as *mut u64, ep0.phys | 1);
        *ep0_ctx.add(4) = 8; // Average TRB length

        let mut keep_slot = false;
        let result = (|| -> Result<(), &'static str> {
            // 3. Address Device
            self.exec_command(
                in_ctx_phys,
                0,
                (u32::from(slot_id) << 24) | (TRB_TYPE_ADDRESS_DEV << 10),
            )?;

            // 4. Read Device Descriptor (first 8 bytes) to refine EP0 MPS if Full-Speed uses 64
            self.control_transfer(slot_id, &mut ep0, 0x80, 6, 0x0100, 0, 8, dma_phys)?;
            let dev_mps = u16::from(*dma_ptr.add(7));
            if dev_mps != 0 && dev_mps != ep0_mps {
                core::ptr::write_bytes(in_ctx_ptr, 0, 33 * self.ctx_size);
                *icc.add(1) = 1 << 1;
                let ep0_eval = in_ctx_ptr.add(2 * self.ctx_size) as *mut u32;
                *ep0_eval.add(1) = (u32::from(dev_mps) << 16) | (4 << 3) | (3 << 1);
                core::ptr::write_unaligned(ep0_eval.add(2) as *mut u64, ep0.phys | 1);
                *ep0_eval.add(4) = 8;
                let _ = self.exec_command(
                    in_ctx_phys,
                    0,
                    (u32::from(slot_id) << 24) | (TRB_TYPE_EVAL_CTX << 10),
                );
            }

            // 5. Read Configuration Descriptor header + full payload
            self.control_transfer(slot_id, &mut ep0, 0x80, 6, 0x0200, 0, 9, dma_phys)?;
            let total_len = u16::from_le_bytes([*dma_ptr.add(2), *dma_ptr.add(3)]).clamp(9, 256);
            self.control_transfer(slot_id, &mut ep0, 0x80, 6, 0x0200, 0, total_len, dma_phys)?;
            let cfg = core::slice::from_raw_parts(dma_ptr, usize::from(total_len));
            let config_val = u16::from(*cfg.get(5).unwrap_or(&1));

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

            while off + 2 <= cfg.len() {
                let dlen = usize::from(cfg[off]);
                if dlen < 2 || off + dlen > cfg.len() {
                    break;
                }
                let dtype = cfg[off + 1];
                if dtype == 4 && dlen >= 9 {
                    let iface_num = cfg[off + 2];
                    let class = cfg[off + 5];
                    let subclass = cfg[off + 6];
                    let proto = cfg[off + 7];
                    iface_kind = if class == 3 && subclass == 1 && proto == 1 {
                        IfaceKind::Kbd(iface_num)
                    } else if class == 8 && subclass == 6 && proto == 0x50 {
                        msc_iface = Some(iface_num);
                        msc_in = None;
                        msc_out = None;
                        IfaceKind::Msc(iface_num)
                    } else {
                        IfaceKind::None
                    };
                } else if dtype == 5 && dlen >= 7 {
                    let ep_addr = cfg[off + 2];
                    let ep_attr = cfg[off + 3] & 0x03;
                    let mps = u16::from_le_bytes([cfg[off + 4], cfg[off + 5]]) & 0x07FF;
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
                        slot_id,
                        port_num,
                        config_val,
                        iface_num,
                        ep_addr,
                        ep_mps,
                        out_ctx_ptr,
                        in_ctx_ptr,
                        in_ctx_phys,
                        &mut ep0,
                    )?;
                    keep_slot = true;
                    return Ok(());
                }
            }

            if let (Some(_iface), Some((in_addr, in_mps)), Some((out_addr, out_mps))) =
                (msc_iface, msc_in, msc_out)
            {
                if let Some(msc_idx) = self.msc.iter().position(|dev| !dev.active) {
                    self.configure_msc(
                        msc_idx,
                        slot_id,
                        port_num,
                        config_val,
                        in_addr,
                        in_mps,
                        out_addr,
                        out_mps,
                        out_ctx_ptr,
                        in_ctx_ptr,
                        in_ctx_phys,
                        &mut ep0,
                    )?;
                    keep_slot = true;
                    return Ok(());
                }
            }

            Err("Unsupported USB device class")
        })();

        free_coherent(dma_ptr, 512);
        free_coherent(in_ctx_ptr, 33 * self.ctx_size);
        if !keep_slot {
            // The EP0 ring is referenced by the slot's EP0 context, so it may
            // only be released after the slot has been disabled. When the
            // slot stays addressed (keyboard/MSC), the ring stays live.
            if self.disable_slot(slot_id, out_ctx_ptr).is_ok() {
                free_coherent(ep0.ptr as *mut u8, XFER_RING_TRBS * core::mem::size_of::<XhciTrb>());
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
        ep0: &mut TrbRing,
    ) -> Result<(), &'static str> {
        let ep_num = ep_addr & 0x0F;
        if ep_num == 0 || ep_num > 15 {
            return Err("Invalid endpoint number");
        }
        let dci = ep_num * 2 + 1;

        self.control_transfer(slot_id, ep0, 0x00, 9, config_val, 0, 0, 0)?;
        self.control_transfer(slot_id, ep0, 0x21, 0x0B, 0, u16::from(iface_num), 0, 0)?;
        let _ = self.control_transfer(slot_id, ep0, 0x21, 0x0A, 0, u16::from(iface_num), 0, 0);

        let int_ring = TrbRing::alloc(XFER_RING_TRBS)?;
        let Some((report_buf, report_phys)) = alloc_coherent(64) else {
            free_coherent(int_ring.ptr as *mut u8, XFER_RING_TRBS * core::mem::size_of::<XhciTrb>());
            return Err("Failed to alloc HID report buf");
        };

        let icc = in_ctx_ptr as *mut u32;
        core::ptr::write_bytes(in_ctx_ptr, 0, 33 * self.ctx_size);
        *icc.add(1) = (1 << 0) | (1 << u32::from(dci));

        core::ptr::copy_nonoverlapping(out_ctx_ptr, in_ctx_ptr.add(self.ctx_size), self.ctx_size);
        let new_slot = in_ctx_ptr.add(self.ctx_size) as *mut u32;
        *new_slot.add(0) = (*new_slot.add(0) & !(0x1F << 27)) | (u32::from(dci) << 27);

        let ep_ctx = in_ctx_ptr.add((usize::from(dci) + 1) * self.ctx_size) as *mut u32;
        *ep_ctx.add(0) = 6 << 16; // Interval = 6 (8ms FS / 4ms HS)
        *ep_ctx.add(1) = (u32::from(ep_mps) << 16) | (7 << 3) | (3 << 1); // Interrupt IN, CErr=3
        core::ptr::write_unaligned(ep_ctx.add(2) as *mut u64, int_ring.phys | 1);
        *ep_ctx.add(4) = 8 | (u32::from(ep_mps) << 16);

        if let Err(err) = self.exec_command(
            in_ctx_phys,
            0,
            (u32::from(slot_id) << 24) | (TRB_TYPE_CONFIG_EP << 10),
        ) {
            free_coherent(report_buf, 64);
            free_coherent(int_ring.ptr as *mut u8, XFER_RING_TRBS * core::mem::size_of::<XhciTrb>());
            return Err(err);
        }

        self.kbd = UsbKbdDevice {
            active: true,
            slot_id,
            dci,
            mps: ep_mps,
            int_ring,
            report_buf,
            report_phys,
            prev_keys: [0; 6],
            repeat_key: 0,
            repeat_tick: 0,
        };
        self.queue_kbd_transfer();

        crate::drivers::serial::print("USB: HID Boot Keyboard ready on xHCI Slot ");
        crate::drivers::serial::print_u64(u64::from(slot_id));
        crate::drivers::serial::print(" (Port ");
        crate::drivers::serial::print_u64(u64::from(port_num));
        crate::drivers::serial::println(")");
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn configure_msc(
        &mut self,
        msc_idx: usize,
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
        ep0: &mut TrbRing,
    ) -> Result<(), &'static str> {
        let in_num = in_addr & 0x0F;
        let out_num = out_addr & 0x0F;
        if in_num == 0 || in_num > 15 || out_num == 0 || out_num > 15 {
            return Err("Invalid MSC endpoint number");
        }
        let bulk_in_dci = in_num * 2 + 1;
        let bulk_out_dci = out_num * 2;
        let max_dci = bulk_in_dci.max(bulk_out_dci);

        self.control_transfer(slot_id, ep0, 0x00, 9, config_val, 0, 0, 0)?;

        let bulk_in_ring = TrbRing::alloc(XFER_RING_TRBS)?;
        let Ok(bulk_out_ring) = TrbRing::alloc(XFER_RING_TRBS) else {
            free_coherent(bulk_in_ring.ptr as *mut u8, XFER_RING_TRBS * core::mem::size_of::<XhciTrb>());
            return Err("Failed to alloc Bulk OUT ring");
        };
        let Some((dma_buf, dma_phys)) = alloc_coherent(MSC_DMA_BYTES) else {
            free_coherent(bulk_in_ring.ptr as *mut u8, XFER_RING_TRBS * core::mem::size_of::<XhciTrb>());
            free_coherent(bulk_out_ring.ptr as *mut u8, XFER_RING_TRBS * core::mem::size_of::<XhciTrb>());
            return Err("Failed to alloc MSC DMA buf");
        };

        let icc = in_ctx_ptr as *mut u32;
        core::ptr::write_bytes(in_ctx_ptr, 0, 33 * self.ctx_size);
        *icc.add(1) = (1 << 0) | (1 << u32::from(bulk_in_dci)) | (1 << u32::from(bulk_out_dci));

        core::ptr::copy_nonoverlapping(out_ctx_ptr, in_ctx_ptr.add(self.ctx_size), self.ctx_size);
        let new_slot = in_ctx_ptr.add(self.ctx_size) as *mut u32;
        *new_slot.add(0) = (*new_slot.add(0) & !(0x1F << 27)) | (u32::from(max_dci) << 27);

        let bulk_out_ep =
            in_ctx_ptr.add((usize::from(bulk_out_dci) + 1) * self.ctx_size) as *mut u32;
        *bulk_out_ep.add(1) = (u32::from(out_mps) << 16) | (2 << 3) | (3 << 1); // Bulk OUT, CErr=3
        core::ptr::write_unaligned(bulk_out_ep.add(2) as *mut u64, bulk_out_ring.phys | 1);
        *bulk_out_ep.add(4) = 512;

        let bulk_in_ep =
            in_ctx_ptr.add((usize::from(bulk_in_dci) + 1) * self.ctx_size) as *mut u32;
        *bulk_in_ep.add(1) = (u32::from(in_mps) << 16) | (6 << 3) | (3 << 1); // Bulk IN, CErr=3
        core::ptr::write_unaligned(bulk_in_ep.add(2) as *mut u64, bulk_in_ring.phys | 1);
        *bulk_in_ep.add(4) = 512;

        if let Err(err) = self.exec_command(
            in_ctx_phys,
            0,
            (u32::from(slot_id) << 24) | (TRB_TYPE_CONFIG_EP << 10),
        ) {
            free_coherent(dma_buf, MSC_DMA_BYTES);
            free_coherent(bulk_in_ring.ptr as *mut u8, XFER_RING_TRBS * core::mem::size_of::<XhciTrb>());
            free_coherent(bulk_out_ring.ptr as *mut u8, XFER_RING_TRBS * core::mem::size_of::<XhciTrb>());
            return Err(err);
        }

        self.msc[msc_idx] = UsbMscDevice {
            active: true,
            slot_id,
            bulk_in_dci,
            bulk_out_dci,
            bulk_in_ring,
            bulk_out_ring,
            dma_buf,
            dma_phys,
        };

        let capacity = {
            let mut transport = XhciMscTransport { xhci: self, msc_idx };
            let mut ready = false;
            for tag in 1..=2u32 {
                let tur = CommandBlockWrapper::scsi_test_unit_ready(tag, 0);
                if UsbMassStorageDevice::transfer_with_bot_transport(
                    &mut transport,
                    &tur,
                    None,
                    None,
                )
                .is_ok()
                {
                    ready = true;
                    break;
                }
            }
            let cap_cbw = CommandBlockWrapper::scsi_read_capacity10(3, 0);
            let mut cap_buf = [0u8; 8];
            if ready
                && UsbMassStorageDevice::transfer_with_bot_transport(
                    &mut transport,
                    &cap_cbw,
                    Some(&mut cap_buf),
                    None,
                )
                .is_ok()
            {
                let last_lba = u32::from_be_bytes([cap_buf[0], cap_buf[1], cap_buf[2], cap_buf[3]]);
                let raw_bs = u32::from_be_bytes([cap_buf[4], cap_buf[5], cap_buf[6], cap_buf[7]]);
                let bs = if raw_bs.is_power_of_two() && (512..=4096).contains(&raw_bs) {
                    raw_bs
                } else {
                    512
                };
                Some((u64::from(last_lba) + 1, bs))
            } else {
                None
            }
        };

        let Some((total_sectors, block_size)) = capacity else {
            let dev = self.msc[msc_idx];
            self.msc[msc_idx] = UsbMscDevice::empty();
            free_coherent(dev.dma_buf, MSC_DMA_BYTES);
            free_coherent(dev.bulk_in_ring.ptr as *mut u8, XFER_RING_TRBS * core::mem::size_of::<XhciTrb>());
            free_coherent(dev.bulk_out_ring.ptr as *mut u8, XFER_RING_TRBS * core::mem::size_of::<XhciTrb>());
            return Err("USB MSC capacity query failed");
        };

        let dev = &mut *core::ptr::addr_of_mut!(USB_MSC_DEVS[msc_idx]);
        dev.configure(USB_MSC_NAMES[msc_idx], slot_id, 0, total_sectors, block_size);
        crate::drivers::block_dev::register(dev);

        crate::drivers::serial::print("USB: Mass Storage ready on xHCI Slot ");
        crate::drivers::serial::print_u64(u64::from(slot_id));
        crate::drivers::serial::print(" (Port ");
        crate::drivers::serial::print_u64(u64::from(port_num));
        crate::drivers::serial::print(", Sectors=");
        crate::drivers::serial::print_u64(total_sectors);
        crate::drivers::serial::println(")");
        Ok(())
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

    fn poll_keyboard_events(&mut self) {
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
                if !self.handle_kbd_event(&ev) {
                    // Keep completions for other waiters instead of losing them.
                    self.push_pending(ev);
                }
            }
        }
    }

    fn process_hid_report(&mut self, report: &[u8]) {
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

        let keys: [u8; 6] = report[2..8].try_into().unwrap_or([0; 6]);
        let caps_pressed = keys.contains(&0x39) && !self.kbd.prev_keys.contains(&0x39);
        if caps_pressed {
            keyboard::toggle_usb_caps();
        }
        let caps = keyboard::caps_lock_active();
        let now = crate::drivers::pit::get_ticks();

        // Sync modifier state even if no printable key is held
        keyboard::inject_usb_input(&[], modifiers);

        for &kc in &keys {
            if kc < 4 || kc == 0x39 {
                continue;
            }
            let is_new = !self.kbd.prev_keys.contains(&kc);
            let should_emit = if is_new {
                self.kbd.repeat_key = kc;
                self.kbd.repeat_tick = now;
                true
            } else if kc == self.kbd.repeat_key && now.saturating_sub(self.kbd.repeat_tick) >= 40 {
                self.kbd.repeat_tick = now.saturating_sub(34);
                true
            } else {
                false
            };
            if should_emit {
                let seq = hid_usage_to_bytes(kc, modifiers, caps);
                if !seq.is_empty() {
                    keyboard::inject_usb_input(seq, modifiers);
                }
            }
        }

        if !keys.contains(&self.kbd.repeat_key) {
            self.kbd.repeat_key = 0;
        }
        self.kbd.prev_keys = keys;
    }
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
            b"a", b"b", b"c", b"d", b"e", b"f", b"g", b"h", b"i", b"j", b"k", b"l", b"m",
            b"n", b"o", b"p", b"q", b"r", b"s", b"t", b"u", b"v", b"w", b"x", b"y", b"z",
        ];
        const UPPER: [&[u8]; 26] = [
            b"A", b"B", b"C", b"D", b"E", b"F", b"G", b"H", b"I", b"J", b"K", b"L", b"M",
            b"N", b"O", b"P", b"Q", b"R", b"S", b"T", b"U", b"V", b"W", b"X", b"Y", b"Z",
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
        (0x4A, _) => b"\x1b[H",  // Home
        (0x4B, _) => b"\x1b[5~", // Page Up
        (0x4C, _) => b"\x1b[3~", // Delete
        (0x4D, _) => b"\x1b[F",  // End
        (0x4E, _) => b"\x1b[6~", // Page Down
        (0x4F, _) => b"\x1b[C",    // Right
        (0x50, _) => b"\x1b[D",    // Left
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

pub static XHCI: Spinlock<XhciController> = Spinlock::new(XhciController::new());

pub fn init() {
    let mut xhci_pci = None;
    crate::drivers::pci::for_each_device(|dev| {
        if dev.class_id == 0x0C && dev.subclass_id == 0x03 && dev.prog_if == 0x30 {
            xhci_pci = Some(*dev);
        }
    });

    if let Some(dev) = xhci_pci {
        crate::drivers::pci::enable_bus_mastering(dev.bus, dev.slot, dev.func);
        let bar0 = if (dev.bar0 & 0x6) == 0x4 {
            ((dev.bar1 as u64) << 32) | ((dev.bar0 & !0xF) as u64)
        } else {
            (dev.bar0 & !0xF) as u64
        };
        if crate::mm::vmm::map_mmio_range(bar0, 65536).is_err() {
            crate::drivers::serial::println("USB: failed to map xHCI MMIO BAR");
            return;
        }
        let mut xhci = XHCI.lock();
        if xhci.init_hw(bar0).is_ok() {
            crate::drivers::serial::print("USB: xHCI USB 3.0 Host Controller online (Slots: ");
            crate::drivers::serial::print_u64(u64::from(xhci.max_slots));
            crate::drivers::serial::print(", Root Ports: ");
            crate::drivers::serial::print_u64(u64::from(xhci.max_ports));
            crate::drivers::serial::print(", Active Devices: ");
            crate::drivers::serial::print_u64(u64::from(xhci.active_ports));
            crate::drivers::serial::println(", Command Ring Online)");
        }
    } else {
        crate::drivers::serial::println(
            "USB: Host Controller Subsystem initialized (UHCI/EHCI legacy fallback)",
        );
    }
}

pub fn poll_keyboard() {
    if let Some(mut xhci) = XHCI.try_lock() {
        xhci.poll_keyboard_events();
    }
}

struct XhciMscTransport<'a> {
    xhci: &'a mut XhciController,
    msc_idx: usize,
}

impl UsbBulkTransport for XhciMscTransport<'_> {
    fn bulk_out(&mut self, data: &[u8]) -> Result<(), ()> {
        let dev = self.xhci.msc.get(self.msc_idx).copied().filter(|d| d.active).ok_or(())?;
        let mut offset = 0usize;
        while offset < data.len() {
            let chunk = (data.len() - offset).min(MSC_DMA_BYTES);
            unsafe {
                core::ptr::copy_nonoverlapping(data.as_ptr().add(offset), dev.dma_buf, chunk);
                core::arch::x86_64::_mm_mfence();
                self.xhci.msc[self.msc_idx]
                    .bulk_out_ring
                    .push(
                        dev.dma_phys,
                        chunk as u32,
                        (TRB_TYPE_NORMAL << 10) | (1 << 5),
                    )
                    .map_err(|_| ())?;
                self.xhci.ring_doorbell(dev.slot_id, u32::from(dev.bulk_out_dci));
                let residue = self.xhci.wait_for_transfer(dev.slot_id, dev.bulk_out_dci)?;
                self.xhci.msc[self.msc_idx].bulk_out_ring.on_completion();
                if residue != 0 {
                    // Short OUT transfer: the device did not consume the whole
                    // chunk, so the BOT sequence must not be reported as success.
                    return Err(());
                }
            }
            offset += chunk;
        }
        Ok(())
    }

    fn bulk_in(&mut self, data: &mut [u8]) -> Result<usize, ()> {
        let dev = self.xhci.msc.get(self.msc_idx).copied().filter(|d| d.active).ok_or(())?;
        let mut offset = 0usize;
        while offset < data.len() {
            let chunk = (data.len() - offset).min(MSC_DMA_BYTES);
            let residue = unsafe {
                self.xhci.msc[self.msc_idx]
                    .bulk_in_ring
                    .push(
                        dev.dma_phys,
                        chunk as u32,
                        (TRB_TYPE_NORMAL << 10) | (1 << 5) | (1 << 2),
                    )
                    .map_err(|_| ())?;
                self.xhci.ring_doorbell(dev.slot_id, u32::from(dev.bulk_in_dci));
                let residue = self.xhci.wait_for_transfer(dev.slot_id, dev.bulk_in_dci)? as usize;
                self.xhci.msc[self.msc_idx].bulk_in_ring.on_completion();
                residue
            };
            unsafe {
                core::arch::x86_64::_mm_mfence();
                let got = chunk.saturating_sub(residue.min(chunk));
                core::ptr::copy_nonoverlapping(dev.dma_buf, data.as_mut_ptr().add(offset), got);
                offset += got;
                if got < chunk {
                    break;
                }
            }
        }
        Ok(offset)
    }
}

pub fn msc_bot_transfer(
    slot_id: u8,
    cbw: &CommandBlockWrapper,
    data_in: Option<&mut [u8]>,
    data_out: Option<&[u8]>,
) -> Result<(), ()> {
    let mut xhci = XHCI.lock();
    if !xhci.is_ready {
        return Err(());
    }
    let msc_idx = xhci
        .msc
        .iter()
        .position(|dev| dev.active && dev.slot_id == slot_id)
        .ok_or(())?;
    let mut transport = XhciMscTransport {
        xhci: &mut xhci,
        msc_idx,
    };
    UsbMassStorageDevice::transfer_with_bot_transport(&mut transport, cbw, data_in, data_out)
}

pub fn is_ready() -> bool {
    XHCI.lock().is_ready
}
