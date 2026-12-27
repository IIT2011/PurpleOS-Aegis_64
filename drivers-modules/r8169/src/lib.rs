//! Realtek RTL8111/8168 (1GbE), RTL8125 (2.5GbE), and RTL8126 (5GbE) PCIe
//! Ethernet driver (`r8169`) — Aegis64 APDRV module (ABI v2).
//!
//! Independently compiled hardware driver using the APDRV ABI v2 import
//! surface (`pci_find_bar0`, `pci_enable_bus_mastering`, `mmio_map_range`,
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

const VENDOR_REALTEK: u16 = 0x10EC;
const SUPPORTED_DEVICES: &[u16] = &[
    0x8168, // RTL8111/8168/8411
    0x8161, // RTL8168
    0x8169, // RTL8169
    0x8125, // RTL8125 2.5GbE
    0x8126, // RTL8126 5GbE
    0x8136, // RTL8101/8102/8106E
    0x3000, // Killer E3000 (RTL8125)
];

const REG_IDR0: usize = 0x00;
const REG_IDR4: usize = 0x04;
const REG_TNPDS_LO: usize = 0x20;
const REG_TNPDS_HI: usize = 0x24;
const REG_CMD: usize = 0x37;
const REG_TPPOLL: usize = 0x38;
const REG_IMR: usize = 0x3C;
const REG_ISR: usize = 0x3E;
const REG_TCR: usize = 0x40;
const REG_RCR: usize = 0x44;
const REG_9346CR: usize = 0x50;
const REG_RMS: usize = 0xDA;
const REG_CPLUS_CMD: usize = 0xE0;
const REG_RDSAR_LO: usize = 0xE4;
const REG_RDSAR_HI: usize = 0xE8;
const REG_MTPS: usize = 0xEC;

const CMD_TX_ENABLE: u8 = 0x04;
const CMD_RX_ENABLE: u8 = 0x08;
const CMD_RESET: u8 = 0x10;
const TPPOLL_NPQ: u8 = 0x40;
const CFG9346_LOCK: u8 = 0x00;
const CFG9346_UNLOCK: u8 = 0xC0;

const RCR_APM: u32 = 0x02;
const RCR_AM: u32 = 0x04;
const RCR_AB: u32 = 0x08;
const RCR_MXDMA_UNLIMITED: u32 = 7 << 8;
const RCR_RXFTH_NONE: u32 = 7 << 13;

const TCR_IFG_STD: u32 = 3 << 24;
const TCR_MXDMA_UNLIMITED: u32 = 7 << 8;

const DESC_OWN: u32 = 1 << 31;
const DESC_EOR: u32 = 1 << 30;
const DESC_FS: u32 = 1 << 29;
const DESC_LS: u32 = 1 << 28;
const DESC_RES_ERR: u32 = 1 << 21;
const DESC_LEN_MASK: u32 = 0x3FFF;

const NUM_RX: usize = 32;
const NUM_TX: usize = 16;
const BUF_SIZE: usize = 2048;
const ETH_HEADER_LEN: usize = 14;
const ETH_MIN_FRAME: usize = 60;
const MMIO_SIZE: u64 = 64 * 1024;
const RESET_POLL_LIMIT: u32 = 100_000;

#[repr(C, align(16))]
#[derive(Copy, Clone)]
struct R8169Desc {
    opts1: u32,
    opts2: u32,
    addr: u64,
}

const RX_RING_BYTES: usize = NUM_RX * core::mem::size_of::<R8169Desc>();
const TX_RING_BYTES: usize = NUM_TX * core::mem::size_of::<R8169Desc>();

struct R8169Dev {
    mmio: usize,
    mac: [u8; 6],
    ready: bool,
    rx_descs: *mut R8169Desc,
    rx_bufs: [*mut u8; NUM_RX],
    rx_phys: [u64; NUM_RX],
    rx_cur: usize,
    tx_descs: *mut R8169Desc,
    tx_bufs: [*mut u8; NUM_TX],
    tx_phys: [u64; NUM_TX],
    tx_cur: usize,
}

impl R8169Dev {
    const fn new() -> Self {
        Self {
            mmio: 0,
            mac: [0; 6],
            ready: false,
            rx_descs: core::ptr::null_mut(),
            rx_bufs: [core::ptr::null_mut(); NUM_RX],
            rx_phys: [0; NUM_RX],
            rx_cur: 0,
            tx_descs: core::ptr::null_mut(),
            tx_bufs: [core::ptr::null_mut(); NUM_TX],
            tx_phys: [0; NUM_TX],
            tx_cur: 0,
        }
    }

    #[inline]
    unsafe fn r8(&self, off: usize) -> u8 {
        core::ptr::read_volatile((self.mmio + off) as *const u8)
    }
    #[inline]
    unsafe fn w8(&self, off: usize, v: u8) {
        core::ptr::write_volatile((self.mmio + off) as *mut u8, v)
    }
    #[inline]
    unsafe fn w16(&self, off: usize, v: u16) {
        core::ptr::write_volatile((self.mmio + off) as *mut u16, v)
    }
    #[inline]
    unsafe fn r32(&self, off: usize) -> u32 {
        core::ptr::read_volatile((self.mmio + off) as *const u32)
    }
    #[inline]
    unsafe fn w32(&self, off: usize, v: u32) {
        core::ptr::write_volatile((self.mmio + off) as *mut u32, v)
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

    fn init_hw(&mut self, mmio: usize) -> Result<(), ()> {
        self.mmio = mmio;
        unsafe {
            self.w16(REG_IMR, 0);
            self.w16(REG_ISR, 0xFFFF);
            self.w8(REG_CMD, CMD_RESET);
            let mut ok = false;
            for _ in 0..RESET_POLL_LIMIT {
                if self.r8(REG_CMD) & CMD_RESET == 0 {
                    ok = true;
                    break;
                }
                core::hint::spin_loop();
            }
            if !ok {
                return Err(());
            }

            let lo = self.r32(REG_IDR0);
            let hi = self.r32(REG_IDR4);
            self.mac = [
                (lo & 0xFF) as u8,
                ((lo >> 8) & 0xFF) as u8,
                ((lo >> 16) & 0xFF) as u8,
                ((lo >> 24) & 0xFF) as u8,
                (hi & 0xFF) as u8,
                ((hi >> 8) & 0xFF) as u8,
            ];
            if self.mac == [0; 6] {
                return Err(());
            }

            let mut rx_ring_phys = 0u64;
            let rx_ptr = dma_alloc_coherent(RX_RING_BYTES as u64, &mut rx_ring_phys);
            if rx_ptr.is_null() {
                return Err(());
            }
            self.rx_descs = rx_ptr as *mut R8169Desc;
            for i in 0..NUM_RX {
                let mut phys = 0u64;
                let buf = dma_alloc_coherent(BUF_SIZE as u64, &mut phys);
                if buf.is_null() {
                    self.release_dma();
                    return Err(());
                }
                self.rx_bufs[i] = buf;
                self.rx_phys[i] = phys;
                let eor = if i + 1 == NUM_RX { DESC_EOR } else { 0 };
                let d = self.rx_descs.add(i);
                core::ptr::addr_of_mut!((*d).opts1).write_volatile(DESC_OWN | eor | (BUF_SIZE as u32));
                core::ptr::addr_of_mut!((*d).opts2).write_volatile(0);
                core::ptr::addr_of_mut!((*d).addr).write_volatile(phys);
            }

            let mut tx_ring_phys = 0u64;
            let tx_ptr = dma_alloc_coherent(TX_RING_BYTES as u64, &mut tx_ring_phys);
            if tx_ptr.is_null() {
                self.release_dma();
                return Err(());
            }
            self.tx_descs = tx_ptr as *mut R8169Desc;
            for i in 0..NUM_TX {
                let mut phys = 0u64;
                let buf = dma_alloc_coherent(BUF_SIZE as u64, &mut phys);
                if buf.is_null() {
                    self.release_dma();
                    return Err(());
                }
                self.tx_bufs[i] = buf;
                self.tx_phys[i] = phys;
                let eor = if i + 1 == NUM_TX { DESC_EOR } else { 0 };
                let d = self.tx_descs.add(i);
                core::ptr::addr_of_mut!((*d).opts1).write_volatile(eor);
                core::ptr::addr_of_mut!((*d).opts2).write_volatile(0);
                core::ptr::addr_of_mut!((*d).addr).write_volatile(phys);
            }

            self.w8(REG_9346CR, CFG9346_UNLOCK);
            self.w16(REG_RMS, BUF_SIZE as u16);
            self.w8(REG_MTPS, 0x3B);
            self.w16(REG_CPLUS_CMD, 0);
            self.w32(REG_RDSAR_LO, (rx_ring_phys & 0xFFFF_FFFF) as u32);
            self.w32(REG_RDSAR_HI, (rx_ring_phys >> 32) as u32);
            self.w32(REG_TNPDS_LO, (tx_ring_phys & 0xFFFF_FFFF) as u32);
            self.w32(REG_TNPDS_HI, (tx_ring_phys >> 32) as u32);
            self.w32(REG_TCR, TCR_IFG_STD | TCR_MXDMA_UNLIMITED);
            self.w32(REG_RCR, RCR_APM | RCR_AM | RCR_AB | RCR_MXDMA_UNLIMITED | RCR_RXFTH_NONE);
            self.w8(REG_CMD, CMD_TX_ENABLE | CMD_RX_ENABLE);
            self.w8(REG_9346CR, CFG9346_LOCK);
            self.rx_cur = 0;
            self.tx_cur = 0;
        }
        self.ready = true;
        Ok(())
    }

    fn transmit(&mut self, packet: &[u8]) -> Result<(), ()> {
        if !self.ready || !(ETH_HEADER_LEN..=BUF_SIZE).contains(&packet.len()) {
            return Err(());
        }
        unsafe {
            let idx = self.tx_cur;
            let d = self.tx_descs.add(idx);
            let opts1 = core::ptr::addr_of!((*d).opts1).read_volatile();
            if opts1 & DESC_OWN != 0 {
                return Err(());
            }
            fence(Ordering::Acquire);
            let dst = self.tx_bufs[idx];
            core::ptr::copy_nonoverlapping(packet.as_ptr(), dst, packet.len());
            let mut send_len = packet.len();
            if send_len < ETH_MIN_FRAME {
                core::ptr::write_bytes(dst.add(send_len), 0, ETH_MIN_FRAME - send_len);
                send_len = ETH_MIN_FRAME;
            }
            let eor = if idx + 1 == NUM_TX { DESC_EOR } else { 0 };
            core::ptr::addr_of_mut!((*d).opts2).write_volatile(0);
            core::ptr::addr_of_mut!((*d).addr).write_volatile(self.tx_phys[idx]);
            fence(Ordering::Release);
            core::ptr::addr_of_mut!((*d).opts1)
                .write_volatile(DESC_OWN | eor | DESC_FS | DESC_LS | (send_len as u32));
            self.tx_cur = (idx + 1) % NUM_TX;
            self.w8(REG_TPPOLL, TPPOLL_NPQ);
        }
        Ok(())
    }

    fn poll_receive(&mut self, out: &mut [u8]) -> usize {
        if !self.ready {
            return 0;
        }
        for _ in 0..NUM_RX {
            unsafe {
                let idx = self.rx_cur;
                let d = self.rx_descs.add(idx);
                let opts1 = core::ptr::addr_of!((*d).opts1).read_volatile();
                if opts1 & DESC_OWN != 0 {
                    return 0;
                }
                fence(Ordering::Acquire);
                let err = (opts1 & DESC_RES_ERR) != 0;
                let raw_len = (opts1 & DESC_LEN_MASK) as usize;
                let frame_len = raw_len.saturating_sub(4);
                let valid = !err && (ETH_HEADER_LEN..=BUF_SIZE.min(out.len())).contains(&frame_len);
                if valid {
                    core::ptr::copy_nonoverlapping(self.rx_bufs[idx], out.as_mut_ptr(), frame_len);
                }
                let eor = if idx + 1 == NUM_RX { DESC_EOR } else { 0 };
                core::ptr::addr_of_mut!((*d).opts2).write_volatile(0);
                core::ptr::addr_of_mut!((*d).addr).write_volatile(self.rx_phys[idx]);
                fence(Ordering::Release);
                core::ptr::addr_of_mut!((*d).opts1)
                    .write_volatile(DESC_OWN | eor | (BUF_SIZE as u32));
                self.rx_cur = (idx + 1) % NUM_RX;
                if valid {
                    return frame_len;
                }
            }
        }
        0
    }
}

static mut DEV: R8169Dev = R8169Dev::new();
static LOCK: AtomicBool = AtomicBool::new(false);

fn lock_dev() -> *mut R8169Dev {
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
            d.w16(REG_IMR, 0);
            d.w8(REG_CMD, 0);
        }
    }
    unsafe { d.release_dma() };
    d.ready = false;
    unlock_dev();
    0
}

#[no_mangle]
pub extern "C" fn driver_probe(vendor: u32, device: u32) -> i32 {
    if vendor != VENDOR_REALTEK as u32 || !SUPPORTED_DEVICES.contains(&(device as u16)) {
        return -1;
    }
    let mut loc: u32 = 0;
    let bar0 = unsafe { pci_find_bar0(vendor as u16, device as u16, &mut loc) };
    if bar0 == 0 || (bar0 & 1) != 0 {
        log("r8169 probe: MMIO BAR not found\n");
        return -1;
    }
    let (bus, slot, func) = ((loc >> 16) as u8, (loc >> 8) as u8, loc as u8);
    unsafe { pci_enable_bus_mastering(bus, slot, func) };
    let mmio = unsafe { mmio_map_range(bar0 & !0xF, MMIO_SIZE) };
    if mmio == 0 {
        log("r8169 probe: mmio map failed\n");
        return -1;
    }
    let dev = lock_dev();
    let rc = unsafe { &mut *dev }.init_hw(mmio as usize);
    unlock_dev();
    if rc.is_ok() {
        log("r8169 module: initialized Realtek PCIe NIC\n");
        0
    } else {
        log("r8169 probe: init_hw failed\n");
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
