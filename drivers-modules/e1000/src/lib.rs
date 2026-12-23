//! Intel 8254x (e1000) Gigabit Ethernet driver — Aegis64 APDRV module.
//!
//! Independently compiled hardware driver (ABI v2). All kernel services
//! are reached through the stable import surface declared below; the
//! hardware register/DMA logic is the genuine implementation formerly
//! compiled into the kernel (`src/drivers/e1000.rs`, removed).
//!
//! Entry points consumed by the APDRV loader:
//! - `driver_init` / `driver_fini` / `driver_probe` (header entries)
//! - `net_send` / `net_recv` / `net_mac` / `net_ready` (export table)
//!   used by the kernel network stack when this module is bound.

#![no_std]
#![no_main]

use core::sync::atomic::{fence, AtomicBool, Ordering};

// ---- Kernel driver ABI (imports, resolved by name at load time) ----

extern "C" {
    /// Locate a PCI device; returns raw BAR0 (0 = not found) and packs
    /// bus<<16 | slot<<8 | func into `loc_out` when non-null.
    fn pci_find_bar0(vendor: u16, device: u16, loc_out: *mut u32) -> u64;
    fn pci_enable_bus_mastering(bus: u8, slot: u8, func: u8);
    /// Identity-map an MMIO aperture; returns virt base or 0.
    fn mmio_map_range(phys: u64, size: u64) -> u64;
    /// Coherent DMA allocation; returns virt ptr (null on failure) and
    /// writes the bus address to `phys_out`.
    fn dma_alloc_coherent(size: u64, phys_out: *mut u64) -> *mut u8;
    fn dma_free_coherent(ptr: *mut u8, size: u64);
    /// Serial log sink.
    fn log_str(ptr: *const u8, len: usize);
}

fn log(msg: &str) {
    unsafe { log_str(msg.as_ptr(), msg.len()) }
}

// ---- Device constants (Intel 8254x register map) ----

const VENDOR_INTEL: u16 = 0x8086;
const DEV_82540EM: u16 = 0x100E;
const DEV_82545EM: u16 = 0x100F;
const DEV_82574L: u16 = 0x10D3;

const REG_CTRL: usize = 0x0000;
const REG_EERD: usize = 0x0014;
const REG_ICR: usize = 0x00C0;
const REG_IMC: usize = 0x00D8;
const REG_RCTL: usize = 0x0100;
const REG_TCTL: usize = 0x0400;
const REG_TIPG: usize = 0x0410;
const REG_RDBAL: usize = 0x2800;
const REG_RDBAH: usize = 0x2804;
const REG_RDLEN: usize = 0x2808;
const REG_RDH: usize = 0x2810;
const REG_RDT: usize = 0x2818;
const REG_TDBAL: usize = 0x3800;
const REG_TDBAH: usize = 0x3804;
const REG_TDLEN: usize = 0x3808;
const REG_TDH: usize = 0x3810;
const REG_TDT: usize = 0x3818;
const REG_MTA: usize = 0x5200;
const REG_RAL: usize = 0x5400;
const REG_RAH: usize = 0x5404;

const CTRL_SLU: u32 = 0x40;
const CTRL_RST: u32 = 1 << 26;
const RCTL_EN: u32 = 0x02;
const RCTL_BAM: u32 = 0x8000;
const RCTL_SECRC: u32 = 0x0400_0000;
const TCTL_EN: u32 = 0x02;
const TCTL_PSP: u32 = 0x08;
const EERD_START: u32 = 0x01;
const EERD_DONE: u32 = 0x10;

const NUM_RX: usize = 32;
const NUM_TX: usize = 32;
const BUF_SIZE: usize = 2048;
const ETH_HEADER_LEN: usize = 14;

#[repr(C, packed)]
#[derive(Copy, Clone, Default)]
struct RxDesc {
    buffer_addr: u64,
    length: u16,
    csum: u16,
    status: u8,
    errors: u8,
    special: u16,
}

#[repr(C, packed)]
#[derive(Copy, Clone, Default)]
struct TxDesc {
    buffer_addr: u64,
    length: u16,
    cso: u8,
    cmd: u8,
    status: u8,
    css: u8,
    special: u16,
}

struct Dev {
    mmio: usize,
    mac: [u8; 6],
    ready: bool,
    rx_descs: *mut RxDesc,
    rx_bufs: [*mut u8; NUM_RX],
    rx_tail: usize,
    rx_discarding: bool,
    tx_descs: *mut TxDesc,
    tx_bufs: [*mut u8; NUM_TX],
    tx_tail: usize,
}

impl Dev {
    const fn new() -> Self {
        Self {
            mmio: 0,
            mac: [0; 6],
            ready: false,
            rx_descs: core::ptr::null_mut(),
            rx_bufs: [core::ptr::null_mut(); NUM_RX],
            rx_tail: 0,
            rx_discarding: false,
            tx_descs: core::ptr::null_mut(),
            tx_bufs: [core::ptr::null_mut(); NUM_TX],
            tx_tail: 0,
        }
    }

    /// Release every coherent DMA allocation owned by the device.
    unsafe fn release_dma(&mut self) {
        if !self.rx_descs.is_null() {
            dma_free_coherent(
                self.rx_descs as *mut u8,
                (NUM_RX * core::mem::size_of::<RxDesc>()) as u64,
            );
            self.rx_descs = core::ptr::null_mut();
        }
        for i in 0..NUM_RX {
            let p = self.rx_bufs[i];
            if !p.is_null() {
                dma_free_coherent(p, BUF_SIZE as u64);
                self.rx_bufs[i] = core::ptr::null_mut();
            }
        }
        if !self.tx_descs.is_null() {
            dma_free_coherent(
                self.tx_descs as *mut u8,
                (NUM_TX * core::mem::size_of::<TxDesc>()) as u64,
            );
            self.tx_descs = core::ptr::null_mut();
        }
        for i in 0..NUM_TX {
            let p = self.tx_bufs[i];
            if !p.is_null() {
                dma_free_coherent(p, BUF_SIZE as u64);
                self.tx_bufs[i] = core::ptr::null_mut();
            }
        }
    }

    unsafe fn read_reg(&self, reg: usize) -> u32 {
        core::ptr::read_volatile((self.mmio + reg) as *const u32)
    }

    unsafe fn write_reg(&self, reg: usize, val: u32) {
        core::ptr::write_volatile((self.mmio + reg) as *mut u32, val);
    }

    fn read_eeprom(&self, addr: u8) -> u16 {
        unsafe {
            self.write_reg(REG_EERD, ((addr as u32) << 8) | EERD_START);
            for _ in 0..10_000 {
                let v = self.read_reg(REG_EERD);
                if v & EERD_DONE != 0 {
                    return ((v >> 16) & 0xFFFF) as u16;
                }
                core::hint::spin_loop();
            }
        }
        0
    }

    fn init_hw(&mut self, mmio: usize) -> Result<(), ()> {
        self.mmio = mmio;
        unsafe {
            let ctrl = self.read_reg(REG_CTRL);
            self.write_reg(REG_CTRL, ctrl | CTRL_RST);
            let mut reset_done = false;
            for _ in 0..50_000 {
                if self.read_reg(REG_CTRL) & CTRL_RST == 0 {
                    reset_done = true;
                    break;
                }
                core::hint::spin_loop();
            }
            if !reset_done {
                return Err(());
            }
        }
        let (w0, w1, w2) = (
            self.read_eeprom(0),
            self.read_eeprom(1),
            self.read_eeprom(2),
        );
        if w0 != 0 || w1 != 0 || w2 != 0 {
            self.mac = [
                (w0 & 0xFF) as u8,
                (w0 >> 8) as u8,
                (w1 & 0xFF) as u8,
                (w1 >> 8) as u8,
                (w2 & 0xFF) as u8,
                (w2 >> 8) as u8,
            ];
        } else {
            unsafe {
                let ral = self.read_reg(REG_RAL);
                let rah = self.read_reg(REG_RAH);
                self.mac = [
                    (ral & 0xFF) as u8,
                    ((ral >> 8) & 0xFF) as u8,
                    ((ral >> 16) & 0xFF) as u8,
                    ((ral >> 24) & 0xFF) as u8,
                    (rah & 0xFF) as u8,
                    ((rah >> 8) & 0xFF) as u8,
                ];
            }
        }
        if self.mac == [0; 6] {
            return Err(());
        }

        let rx_ring = NUM_RX * core::mem::size_of::<RxDesc>();
        let mut rx_phys = 0u64;
        let rx_ptr = unsafe { dma_alloc_coherent(rx_ring as u64, &mut rx_phys) };
        if rx_ptr.is_null() {
            return Err(());
        }
        self.rx_descs = rx_ptr as *mut RxDesc;
        for i in 0..NUM_RX {
            let mut phys = 0u64;
            let buf = unsafe { dma_alloc_coherent(BUF_SIZE as u64, &mut phys) };
            if buf.is_null() {
                unsafe { self.release_dma() };
                return Err(());
            }
            self.rx_bufs[i] = buf;
            unsafe {
                let d = self.rx_descs.add(i);
                core::ptr::addr_of_mut!((*d).buffer_addr).write_unaligned(phys);
                core::ptr::addr_of_mut!((*d).status).write_volatile(0);
            }
        }

        let tx_ring = NUM_TX * core::mem::size_of::<TxDesc>();
        let mut tx_phys = 0u64;
        let tx_ptr = unsafe { dma_alloc_coherent(tx_ring as u64, &mut tx_phys) };
        if tx_ptr.is_null() {
            unsafe { self.release_dma() };
            return Err(());
        }
        self.tx_descs = tx_ptr as *mut TxDesc;
        for i in 0..NUM_TX {
            let mut phys = 0u64;
            let buf = unsafe { dma_alloc_coherent(BUF_SIZE as u64, &mut phys) };
            if buf.is_null() {
                unsafe { self.release_dma() };
                return Err(());
            }
            self.tx_bufs[i] = buf;
            unsafe {
                let d = self.tx_descs.add(i);
                core::ptr::addr_of_mut!((*d).buffer_addr).write_unaligned(phys);
                core::ptr::addr_of_mut!((*d).cmd).write_volatile(0);
                core::ptr::addr_of_mut!((*d).status).write_volatile(1);
            }
        }

        unsafe {
            for i in 0..128 {
                self.write_reg(REG_MTA + i * 4, 0);
            }
            self.write_reg(REG_RDBAL, (rx_phys & 0xFFFF_FFFF) as u32);
            self.write_reg(REG_RDBAH, (rx_phys >> 32) as u32);
            self.write_reg(REG_RDLEN, rx_ring as u32);
            self.write_reg(REG_RDH, 0);
            self.write_reg(REG_RDT, (NUM_RX - 1) as u32);
            self.rx_tail = 0;
            self.write_reg(REG_RCTL, RCTL_EN | RCTL_BAM | RCTL_SECRC);

            self.write_reg(REG_TDBAL, (tx_phys & 0xFFFF_FFFF) as u32);
            self.write_reg(REG_TDBAH, (tx_phys >> 32) as u32);
            self.write_reg(REG_TDLEN, tx_ring as u32);
            self.write_reg(REG_TDH, 0);
            self.write_reg(REG_TDT, 0);
            self.tx_tail = 0;
            self.write_reg(REG_TIPG, 0x0060_200A);
            self.write_reg(REG_TCTL, TCTL_EN | TCTL_PSP | (15 << 4) | (64 << 12));

            let ctrl = self.read_reg(REG_CTRL);
            self.write_reg(REG_CTRL, ctrl | CTRL_SLU);
            self.write_reg(REG_IMC, 0xFFFF_FFFF);
            let _ = self.read_reg(REG_ICR);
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
            let desc = self.tx_descs.add(tail);
            let status = core::ptr::addr_of_mut!((*desc).status);
            if status.read_volatile() & 1 == 0 {
                return Err(());
            }
            fence(Ordering::Acquire);
            core::ptr::copy_nonoverlapping(packet.as_ptr(), unsafe { *self.tx_bufs.get_unchecked(tail) }, packet.len());
            core::ptr::addr_of_mut!((*desc).length).write_volatile(packet.len() as u16);
            core::ptr::addr_of_mut!((*desc).cmd).write_volatile(0x01 | 0x02 | 0x08);
            status.write_volatile(0);
            fence(Ordering::Release);
            self.tx_tail = (tail + 1) % NUM_TX;
            self.write_reg(REG_TDT, self.tx_tail as u32);
        }
        Ok(())
    }

    fn poll_receive(&mut self, buf: &mut [u8]) -> usize {
        if !self.ready {
            return 0;
        }
        for _ in 0..NUM_RX {
            unsafe {
                let tail = self.rx_tail;
                let desc = self.rx_descs.add(tail);
                let status = core::ptr::addr_of_mut!((*desc).status);
                let flags = status.read_volatile();
                if flags & 0x01 == 0 {
                    return 0;
                }
                fence(Ordering::Acquire);
                let len = usize::from(core::ptr::addr_of!((*desc).length).read_volatile());
                let errors = core::ptr::addr_of!((*desc).errors).read_volatile();
                let end = flags & 0x02 != 0;
                let valid = end
                    && !self.rx_discarding
                    && errors == 0
                    && (ETH_HEADER_LEN..=BUF_SIZE.min(buf.len())).contains(&len);
                self.rx_discarding = !end;
                if valid {
                    core::ptr::copy_nonoverlapping(unsafe { *self.rx_bufs.get_unchecked(tail) }, buf.as_mut_ptr(), len);
                }
                status.write_volatile(0);
                fence(Ordering::Release);
                self.write_reg(REG_RDT, tail as u32);
                self.rx_tail = (tail + 1) % NUM_RX;
                if valid {
                    return len;
                }
            }
        }
        0
    }
}

static mut DEV: Dev = Dev::new();
static LOCK: AtomicBool = AtomicBool::new(false);

fn lock_dev() -> *mut Dev {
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

fn log_mac(mac: &[u8; 6]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 80];
    let prefix = b"e1000 module: MAC ";
    buf[..prefix.len()].copy_from_slice(prefix);
    let mut n = prefix.len();
    for (i, b) in mac.iter().enumerate() {
        if i > 0 {
            unsafe { *buf.get_unchecked_mut(n) = b':' };
            n += 1;
        }
        unsafe {
            *buf.get_unchecked_mut(n) = HEX[(b >> 4) as usize];
            *buf.get_unchecked_mut(n + 1) = HEX[(b & 0xF) as usize];
        }
        n += 2;
    }
    unsafe { *buf.get_unchecked_mut(n) = b'\n' };
    // All bytes are ASCII by construction; pass raw to the kernel log.
    unsafe { log_str(buf.as_ptr(), n + 1) }
}

// ---- Loader entry points (header entry_init/probe/fini) ----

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
            d.write_reg(REG_IMC, 0xFFFF_FFFF);
            d.write_reg(REG_RCTL, 0);
            d.write_reg(REG_TCTL, 0);
            let _ = d.read_reg(REG_ICR);
        }
    }
    unsafe { d.release_dma() };
    d.ready = false;
    unlock_dev();
    0
}

#[no_mangle]
pub extern "C" fn driver_probe(vendor: u32, device: u32) -> i32 {
    if vendor != VENDOR_INTEL as u32
        || ![DEV_82540EM, DEV_82545EM, DEV_82574L].contains(&(device as u16))
    {
        return -1;
    }
    let mut loc: u32 = 0;
    let bar0 = unsafe { pci_find_bar0(vendor as u16, device as u16, &mut loc) };
    if bar0 == 0 || bar0 & 1 != 0 {
        log("e1000 probe: device not found\n");
        return -1;
    }
    let (bus, slot, func) = ((loc >> 16) as u8, (loc >> 8) as u8, loc as u8);
    unsafe { pci_enable_bus_mastering(bus, slot, func) };
    let mmio = unsafe { mmio_map_range(bar0 & !0xF, 128 * 1024) };
    if mmio == 0 {
        log("e1000 probe: mmio map failed\n");
        return -1;
    }
    let dev = lock_dev();
    let rc = unsafe { &mut *dev }.init_hw(mmio as usize);
    let mac = unsafe { &*dev }.mac;
    unlock_dev();
    match rc {
        Ok(()) => {
            log_mac(&mac);
            0
        }
        Err(()) => {
            log("e1000 probe: init_hw failed\n");
            -1
        }
    }
}

// ---- Network exports (ABI v2) ----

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
    if rc.is_ok() {
        0
    } else {
        -1
    }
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
