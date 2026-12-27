//! Intel I225 / I226 & Killer E3100/E3100G 2.5GbE PCIe Ethernet driver (`igc`)
//! — Aegis64 APDRV module (ABI v2).
//!
//! Full coherent DMA TX/RX descriptor ring driver using the stable APDRV ABI v2
//! import surface (`pci_find_bar0`, `pci_enable_bus_mastering`, `mmio_map_range`,
//! `dma_alloc_coherent`, `dma_free_coherent`, `log_str`) and exposing
//! `net_ready`, `net_mac`, `net_send`, and `net_recv`.

#![no_std]
#![no_main]

use core::sync::atomic::{fence, AtomicBool, Ordering};

extern "C" {
    fn pci_find_bar0(vendor: u16, device: u16, loc_out: *mut u32) -> u64;
    fn pci_enable_bus_mastering(bus: u8, slot: u8, func: u8);
    fn mmio_map_range(phys: u64, size: u64) -> u64;
    fn dma_alloc_coherent(size: u64, phys_out: *mut u64) -> *mut u8;
    fn dma_free_coherent(ptr: *mut u8, size: u64);
    fn log_str(ptr: *const u8, len: usize);
}

fn log(msg: &str) {
    unsafe { log_str(msg.as_ptr(), msg.len()) }
}

const VENDOR_INTEL: u16 = 0x8086;
const SUPPORTED_DEVICES: &[u16] = &[
    0x15F2, // Intel I225-LM 2.5GbE
    0x15F3, // Intel I225-V 2.5GbE
    0x125B, // Intel I226-LM 2.5GbE
    0x125C, // Intel I226-V 2.5GbE
    0x125D, // Intel I226-IT 2.5GbE
    0x5502, // Intel I225-LMvP 2.5GbE
    0x3100, // Killer E3100G 2.5GbE (I225)
    0x3101, // Killer E3100 2.5GbE (I225)
];

const MMIO_SIZE: u64 = 128 * 1024;
const REG_CTRL: usize = 0x0000;
const REG_STATUS: usize = 0x0008;
const REG_ICR: usize = 0x1500;
const REG_IMC: usize = 0x150C;
const REG_RCTL: usize = 0x0100;
const REG_TCTL: usize = 0x0400;
const REG_RDBAL0: usize = 0xC000;
const REG_RDBAH0: usize = 0xC004;
const REG_RDLEN0: usize = 0xC008;
const REG_RDH0: usize = 0xC010;
const REG_RDT0: usize = 0xC018;
const REG_RXDCTL0: usize = 0xC028;
const REG_TDBAL0: usize = 0xE000;
const REG_TDBAH0: usize = 0xE004;
const REG_TDLEN0: usize = 0xE008;
const REG_TDH0: usize = 0xE010;
const REG_TDT0: usize = 0xE018;
const REG_TXDCTL0: usize = 0xE028;
const REG_RAL0: usize = 0x5400;
const REG_RAH0: usize = 0x5404;

const CTRL_RST: u32 = 0x0400_0000;
const CTRL_SLU: u32 = 0x0000_0040;
const STATUS_LU: u32 = 0x0000_0002;
const RCTL_EN: u32 = 0x02;
const RCTL_BAM: u32 = 0x8000;
const RCTL_SECRC: u32 = 0x0400_0000;
const TCTL_EN: u32 = 0x02;
const TCTL_PSP: u32 = 0x08;
const XDCTL_ENABLE: u32 = 1 << 25;
const RESET_POLL_LIMIT: u32 = 100_000;

const NUM_RX: usize = 32;
const NUM_TX: usize = 32;
const BUF_SIZE: usize = 2048;
const ETH_HEADER_LEN: usize = 14;

#[repr(C, align(16))]
#[derive(Copy, Clone)]
struct IgcRxDesc {
    addr: u64,
    status_len: u64,
}

#[repr(C, align(16))]
#[derive(Copy, Clone)]
struct IgcTxDesc {
    addr: u64,
    cmd_type_len: u32,
    olinfo_status: u32,
}

const RX_RING_BYTES: usize = NUM_RX * core::mem::size_of::<IgcRxDesc>();
const TX_RING_BYTES: usize = NUM_TX * core::mem::size_of::<IgcTxDesc>();

struct IgcDev {
    mmio: usize,
    mac: [u8; 6],
    device_id: u16,
    link_up: bool,
    ready: bool,
    rx_descs: *mut IgcRxDesc,
    rx_bufs: [*mut u8; NUM_RX],
    rx_phys: [u64; NUM_RX],
    rx_tail: usize,
    tx_descs: *mut IgcTxDesc,
    tx_bufs: [*mut u8; NUM_TX],
    tx_phys: [u64; NUM_TX],
    tx_tail: usize,
}

impl IgcDev {
    const fn new() -> Self {
        Self {
            mmio: 0,
            mac: [0; 6],
            device_id: 0,
            link_up: false,
            ready: false,
            rx_descs: core::ptr::null_mut(),
            rx_bufs: [core::ptr::null_mut(); NUM_RX],
            rx_phys: [0; NUM_RX],
            rx_tail: 0,
            tx_descs: core::ptr::null_mut(),
            tx_bufs: [core::ptr::null_mut(); NUM_TX],
            tx_phys: [0; NUM_TX],
            tx_tail: 0,
        }
    }

    #[inline]
    unsafe fn read32(&self, off: usize) -> u32 {
        core::ptr::read_volatile((self.mmio + off) as *const u32)
    }

    #[inline]
    unsafe fn write32(&self, off: usize, val: u32) {
        core::ptr::write_volatile((self.mmio + off) as *mut u32, val)
    }

    unsafe fn release_dma(&mut self) {
        if !self.rx_descs.is_null() {
            dma_free_coherent(self.rx_descs as *mut u8, RX_RING_BYTES as u64);
            self.rx_descs = core::ptr::null_mut();
        }
        for i in 0..NUM_RX {
            if !self.rx_bufs[i].is_null() {
                dma_free_coherent(self.rx_bufs[i], BUF_SIZE as u64);
                self.rx_bufs[i] = core::ptr::null_mut();
            }
        }
        if !self.tx_descs.is_null() {
            dma_free_coherent(self.tx_descs as *mut u8, TX_RING_BYTES as u64);
            self.tx_descs = core::ptr::null_mut();
        }
        for i in 0..NUM_TX {
            if !self.tx_bufs[i].is_null() {
                dma_free_coherent(self.tx_bufs[i], BUF_SIZE as u64);
                self.tx_bufs[i] = core::ptr::null_mut();
            }
        }
    }

    fn init_hw(&mut self, mmio: usize, dev_id: u16) -> Result<(), ()> {
        self.mmio = mmio;
        self.device_id = dev_id;
        unsafe {
            self.write32(REG_IMC, 0xFFFF_FFFF);
            let ral = self.read32(REG_RAL0);
            let rah = self.read32(REG_RAH0);
            self.mac = [
                (ral & 0xFF) as u8,
                ((ral >> 8) & 0xFF) as u8,
                ((ral >> 16) & 0xFF) as u8,
                ((ral >> 24) & 0xFF) as u8,
                (rah & 0xFF) as u8,
                ((rah >> 8) & 0xFF) as u8,
            ];

            let ctrl = self.read32(REG_CTRL);
            self.write32(REG_CTRL, ctrl | CTRL_RST);
            for _ in 0..RESET_POLL_LIMIT {
                if self.read32(REG_CTRL) & CTRL_RST == 0 {
                    break;
                }
                core::hint::spin_loop();
            }
            self.write32(REG_IMC, 0xFFFF_FFFF);

            let mut rx_ring_phys = 0u64;
            let rx_ptr = dma_alloc_coherent(RX_RING_BYTES as u64, &mut rx_ring_phys);
            if rx_ptr.is_null() {
                return Err(());
            }
            self.rx_descs = rx_ptr as *mut IgcRxDesc;
            for i in 0..NUM_RX {
                let mut phys = 0u64;
                let buf = dma_alloc_coherent(BUF_SIZE as u64, &mut phys);
                if buf.is_null() {
                    self.release_dma();
                    return Err(());
                }
                self.rx_bufs[i] = buf;
                self.rx_phys[i] = phys;
                let d = self.rx_descs.add(i);
                core::ptr::addr_of_mut!((*d).addr).write_volatile(phys);
                core::ptr::addr_of_mut!((*d).status_len).write_volatile(0);
            }

            let mut tx_ring_phys = 0u64;
            let tx_ptr = dma_alloc_coherent(TX_RING_BYTES as u64, &mut tx_ring_phys);
            if tx_ptr.is_null() {
                self.release_dma();
                return Err(());
            }
            self.tx_descs = tx_ptr as *mut IgcTxDesc;
            for i in 0..NUM_TX {
                let mut phys = 0u64;
                let buf = dma_alloc_coherent(BUF_SIZE as u64, &mut phys);
                if buf.is_null() {
                    self.release_dma();
                    return Err(());
                }
                self.tx_bufs[i] = buf;
                self.tx_phys[i] = phys;
                let d = self.tx_descs.add(i);
                core::ptr::addr_of_mut!((*d).addr).write_volatile(phys);
                core::ptr::addr_of_mut!((*d).cmd_type_len).write_volatile(0);
                core::ptr::addr_of_mut!((*d).olinfo_status).write_volatile(1); // DD=1
            }

            self.write32(REG_RDBAL0, (rx_ring_phys & 0xFFFF_FFFF) as u32);
            self.write32(REG_RDBAH0, (rx_ring_phys >> 32) as u32);
            self.write32(REG_RDLEN0, RX_RING_BYTES as u32);
            self.write32(REG_RDH0, 0);
            self.write32(REG_RDT0, (NUM_RX - 1) as u32);
            self.write32(REG_RXDCTL0, XDCTL_ENABLE);
            self.write32(REG_RCTL, RCTL_EN | RCTL_BAM | RCTL_SECRC);

            self.write32(REG_TDBAL0, (tx_ring_phys & 0xFFFF_FFFF) as u32);
            self.write32(REG_TDBAH0, (tx_ring_phys >> 32) as u32);
            self.write32(REG_TDLEN0, TX_RING_BYTES as u32);
            self.write32(REG_TDH0, 0);
            self.write32(REG_TDT0, 0);
            self.write32(REG_TXDCTL0, XDCTL_ENABLE);
            self.write32(REG_TCTL, TCTL_EN | TCTL_PSP);

            let c = self.read32(REG_CTRL);
            self.write32(REG_CTRL, c | CTRL_SLU);
            let _ = self.read32(REG_ICR);
            self.link_up = self.read32(REG_STATUS) & STATUS_LU != 0;
            self.rx_tail = 0;
            self.tx_tail = 0;
        }
        self.ready = true;
        Ok(())
    }

    fn transmit(&mut self, packet: &[u8]) -> Result<(), ()> {
        if !self.ready || !(ETH_HEADER_LEN..=BUF_SIZE).contains(&packet.len()) {
            return Err(());
        }
        unsafe {
            let tail = self.tx_tail;
            let d = self.tx_descs.add(tail);
            if core::ptr::addr_of!((*d).olinfo_status).read_volatile() & 1 == 0 {
                return Err(());
            }
            fence(Ordering::Acquire);
            core::ptr::copy_nonoverlapping(packet.as_ptr(), self.tx_bufs[tail], packet.len());
            // Advanced TX data descriptor: DTYP=3 (bits 23:20), DEXT (bit 29), RS (bit 27), IFCS (bit 25), EOP (bit 24)
            let cmd = (packet.len() as u32) | (3 << 20) | (1 << 24) | (1 << 25) | (1 << 27) | (1 << 29);
            core::ptr::addr_of_mut!((*d).addr).write_volatile(self.tx_phys[tail]);
            core::ptr::addr_of_mut!((*d).cmd_type_len).write_volatile(cmd);
            core::ptr::addr_of_mut!((*d).olinfo_status).write_volatile((packet.len() as u32) << 14);
            fence(Ordering::Release);
            self.tx_tail = (tail + 1) % NUM_TX;
            self.write32(REG_TDT0, self.tx_tail as u32);
        }
        Ok(())
    }

    fn poll_receive(&mut self, out: &mut [u8]) -> usize {
        if !self.ready {
            return 0;
        }
        for _ in 0..NUM_RX {
            unsafe {
                let tail = self.rx_tail;
                let d = self.rx_descs.add(tail);
                let st = core::ptr::addr_of!((*d).status_len).read_volatile();
                if st & 1 == 0 {
                    return 0;
                }
                fence(Ordering::Acquire);
                let len = ((st >> 32) & 0xFFFF) as usize;
                let valid = (ETH_HEADER_LEN..=BUF_SIZE.min(out.len())).contains(&len);
                if valid {
                    core::ptr::copy_nonoverlapping(self.rx_bufs[tail], out.as_mut_ptr(), len);
                }
                core::ptr::addr_of_mut!((*d).addr).write_volatile(self.rx_phys[tail]);
                core::ptr::addr_of_mut!((*d).status_len).write_volatile(0);
                fence(Ordering::Release);
                self.write32(REG_RDT0, tail as u32);
                self.rx_tail = (tail + 1) % NUM_RX;
                if valid {
                    return len;
                }
            }
        }
        0
    }
}

static mut DEV: IgcDev = IgcDev::new();
static LOCK: AtomicBool = AtomicBool::new(false);

fn lock_dev() -> *mut IgcDev {
    while LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    unsafe { &mut *core::ptr::addr_of_mut!(DEV) }
}

fn unlock_dev() {
    LOCK.store(false, Ordering::Release);
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    let dev = lock_dev();
    let d = unsafe { &mut *dev };
    if d.mmio != 0 {
        unsafe {
            d.write32(REG_IMC, 0xFFFF_FFFF);
            d.write32(REG_RCTL, 0);
            d.write32(REG_TCTL, 0);
        }
    }
    unsafe { d.release_dma() };
    d.ready = false;
    unlock_dev();
    0
}

#[no_mangle]
pub extern "C" fn driver_probe(vendor: u32, device: u32) -> i32 {
    if vendor != VENDOR_INTEL as u32 || !SUPPORTED_DEVICES.contains(&(device as u16)) {
        return -1;
    }
    let mut loc: u32 = 0;
    let bar0 = unsafe { pci_find_bar0(vendor as u16, device as u16, &mut loc) };
    if bar0 == 0 || (bar0 & 1) != 0 {
        log("igc probe: BAR0 not found or I/O space\n");
        return -1;
    }
    let (bus, slot, func) = ((loc >> 16) as u8, (loc >> 8) as u8, loc as u8);
    unsafe { pci_enable_bus_mastering(bus, slot, func) };
    let mmio = unsafe { mmio_map_range(bar0 & !0xF, MMIO_SIZE) };
    if mmio == 0 {
        log("igc probe: mmio map failed\n");
        return -1;
    }
    let dev = lock_dev();
    let rc = unsafe { &mut *dev }.init_hw(mmio as usize, device as u16);
    unlock_dev();
    if rc.is_ok() {
        log("igc module: Intel/Killer 2.5GbE DMA TX/RX rings online\n");
        0
    } else {
        log("igc probe: init_hw failed\n");
        -1
    }
}

#[no_mangle]
pub extern "C" fn net_ready() -> i32 {
    let dev = lock_dev();
    let ready = unsafe { &*dev }.ready;
    unlock_dev();
    ready as i32
}

#[no_mangle]
pub extern "C" fn net_mac(out: *mut u8) -> i32 {
    if out.is_null() {
        return -1;
    }
    let dev = lock_dev();
    let mac = unsafe { &*dev }.mac;
    unlock_dev();
    unsafe { core::ptr::copy_nonoverlapping(mac.as_ptr(), out, 6) };
    0
}

#[no_mangle]
pub extern "C" fn net_send(ptr: *const u8, len: usize) -> i32 {
    if ptr.is_null() || len == 0 {
        return -1;
    }
    let packet = unsafe { core::slice::from_raw_parts(ptr, len) };
    let dev = lock_dev();
    let rc = unsafe { &mut *dev }.transmit(packet);
    unlock_dev();
    if rc.is_ok() { 0 } else { -1 }
}

#[no_mangle]
pub extern "C" fn net_recv(ptr: *mut u8, cap: usize) -> i32 {
    if ptr.is_null() || cap == 0 {
        return 0;
    }
    let buf = unsafe { core::slice::from_raw_parts_mut(ptr, cap) };
    let dev = lock_dev();
    let n = unsafe { &mut *dev }.poll_receive(buf);
    unlock_dev();
    n as i32
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        #[cfg(target_arch = "x86_64")]
        unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
        #[cfg(not(target_arch = "x86_64"))]
        core::hint::spin_loop();
    }
}
