//! Realtek RTL8139 Fast Ethernet driver — Aegis64 APDRV module.
//!
//! Independently compiled hardware driver (ABI v2), extracted from the
//! formerly kernel-resident `src/drivers/rtl8139.rs` (which remains as
//! the compiled-in fallback used only when this module is absent).
//! All kernel services are reached through the stable import surface
//! declared below; the register/DMA logic is unchanged.
//!
//! Entry points consumed by the APDRV loader:
//! - `driver_init` / `driver_fini` / `driver_probe` (header entries)
//! - `net_send` / `net_recv` / `net_mac` / `net_ready` (export table)
//!   used by the kernel network stack when this module is bound.
//!   Polling model: interrupt mask is left at 0, as in the kernel driver.

#![no_std]
#![no_main]

use core::sync::atomic::{fence, AtomicBool, Ordering};

// ---- Kernel driver ABI (imports, resolved by name at load time) ----

extern "C" {
    /// Locate a PCI device; returns raw BAR0 (for this PIO device: the
    /// I/O port base with bit 0 set) and packs bus<<16 | slot<<8 | func
    /// into `loc_out` when non-null.
    fn pci_find_bar0(vendor: u16, device: u16, loc_out: *mut u32) -> u64;
    fn pci_enable_bus_mastering(bus: u8, slot: u8, func: u8);
    /// Coherent DMA allocation; returns virt ptr (null on failure) and
    /// writes the bus address to `phys_out`.
    fn dma_alloc_coherent(size: u64, phys_out: *mut u64) -> *mut u8;
    fn dma_free_coherent(ptr: *mut u8, size: u64);
    /// x86 port I/O (Driver ABI v2 port_* exports).
    fn port_read_u8(port: u16) -> u8;
    fn port_read_u16(port: u16) -> u16;
    fn port_read_u32(port: u16) -> u32;
    fn port_write_u8(port: u16, value: u8);
    fn port_write_u16(port: u16, value: u16);
    fn port_write_u32(port: u16, value: u32);
    /// Serial log sink.
    fn log_str(ptr: *const u8, len: usize);
}

fn log(msg: &str) {
    unsafe { log_str(msg.as_ptr(), msg.len()) }
}

fn log_mac(mac: &[u8; 6]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 32];
    let prefix = b"rtl8139 module: MAC ";
    buf[..prefix.len()].copy_from_slice(prefix);
    let mut n = prefix.len();
    for (i, b) in mac.iter().enumerate() {
        if i > 0 {
            unsafe { *buf.get_unchecked_mut(n) = b':' };
            n += 1;
        }
        unsafe {
            *buf.get_unchecked_mut(n) = *HEX.get_unchecked((b >> 4) as usize);
            *buf.get_unchecked_mut(n + 1) = *HEX.get_unchecked((b & 0xF) as usize);
        }
        n += 2;
    }
    unsafe { *buf.get_unchecked_mut(n) = b'\n' };
    unsafe { log_str(buf.as_ptr(), n + 1) }
}

// ---- Device constants (register map after Linux 8139too.c) ----

const VENDOR_REALTEK: u16 = 0x10EC;
const DEV_RTL8139: u16 = 0x8139;

const REG_MAC0: u16 = 0x00;
const REG_TX_STATUS0: u16 = 0x10;
const REG_TX_ADDR0: u16 = 0x20;
const REG_RX_BUF: u16 = 0x30;
const REG_CHIP_CMD: u16 = 0x37;
const REG_CAPR: u16 = 0x38;
const REG_CBR: u16 = 0x3A;
const REG_INTR_MASK: u16 = 0x3C;
const REG_TX_CONFIG: u16 = 0x40;
const REG_RX_CONFIG: u16 = 0x44;
const REG_CONFIG1: u16 = 0x52;

const CMD_RESET: u8 = 0x10;
const CMD_RX_EN: u8 = 0x08;
const CMD_TX_EN: u8 = 0x04;

const RX_CFG_AB: u32 = 0x0008;
const RX_CFG_APM: u32 = 0x0002;
const RX_CFG_WRAP: u32 = 0x0080;

const RX_RING_LEN: usize = 8192;
const RX_MAX_LENGTH: usize = 1536;
const RX_BUF_LEN: usize = RX_RING_LEN + 16 + RX_MAX_LENGTH;
const TX_BUF_LEN: usize = 2048;
const ETH_HEADER_LEN: usize = 14;

struct Dev {
    io_base: u16,
    mac: [u8; 6],
    ready: bool,
    rx_buf: *mut u8,
    rx_buf_phys: u64,
    tx_bufs: [*mut u8; 4],
    tx_bufs_phys: [u64; 4],
    tx_cur: usize,
    rx_read_ptr: usize,
}

impl Dev {
    const fn new() -> Self {
        Self {
            io_base: 0,
            mac: [0; 6],
            ready: false,
            rx_buf: core::ptr::null_mut(),
            rx_buf_phys: 0,
            tx_bufs: [core::ptr::null_mut(); 4],
            tx_bufs_phys: [0; 4],
            tx_cur: 0,
            rx_read_ptr: 0,
        }
    }

    /// Release every coherent DMA buffer owned by the device.
    unsafe fn release_dma(&mut self) {
        if !self.rx_buf.is_null() {
            dma_free_coherent(self.rx_buf, RX_BUF_LEN as u64);
            self.rx_buf = core::ptr::null_mut();
            self.rx_buf_phys = 0;
        }
        for i in 0..self.tx_bufs.len() {
            let p = self.tx_bufs[i];
            if !p.is_null() {
                dma_free_coherent(p, TX_BUF_LEN as u64);
                self.tx_bufs[i] = core::ptr::null_mut();
                self.tx_bufs_phys[i] = 0;
            }
        }
    }

    fn init_hw(&mut self, io_base: u16) -> Result<(), ()> {
        self.io_base = io_base;
        unsafe {
            // 1. Power on chip via Config1 (wake up), 2. software reset.
            port_write_u8(self.io_base + REG_CONFIG1, 0x00);
            port_write_u8(self.io_base + REG_CHIP_CMD, CMD_RESET);
            let mut timeout = 10000;
            while (port_read_u8(self.io_base + REG_CHIP_CMD) & CMD_RESET) != 0 && timeout > 0 {
                core::hint::spin_loop();
                timeout -= 1;
            }
            if timeout == 0 {
                return Err(());
            }

            // 3. Read hardware MAC address.
            let mut off: u16 = 0;
            for slot in self.mac.iter_mut() {
                *slot = port_read_u8(self.io_base + REG_MAC0 + off);
                off += 1;
            }

            // 4. Allocate DMA buffer for RX ring.
            let mut rx_phys: u64 = 0;
            let rx_ptr = dma_alloc_coherent(RX_BUF_LEN as u64, &mut rx_phys);
            if rx_ptr.is_null() {
                return Err(());
            }
            if rx_phys > u64::from(u32::MAX) {
                dma_free_coherent(rx_ptr, RX_BUF_LEN as u64);
                return Err(());
            }
            self.rx_buf = rx_ptr;
            self.rx_buf_phys = rx_phys;
            port_write_u32(self.io_base + REG_RX_BUF, rx_phys as u32);

            // 5. Allocate DMA buffers for TX (4 buffers).
            for i in 0..self.tx_bufs.len() {
                let mut tx_phys: u64 = 0;
                let tx_ptr = dma_alloc_coherent(TX_BUF_LEN as u64, &mut tx_phys);
                if tx_ptr.is_null() {
                    self.release_dma();
                    return Err(());
                }
                if tx_phys > u64::from(u32::MAX) {
                    dma_free_coherent(tx_ptr, TX_BUF_LEN as u64);
                    self.release_dma();
                    return Err(());
                }
                self.tx_bufs[i] = tx_ptr;
                self.tx_bufs_phys[i] = tx_phys;
                port_write_u32(self.io_base + REG_TX_ADDR0 + (i as u16) * 4, tx_phys as u32);
            }

            // 6. Polled mode: interrupt mask stays 0.
            port_write_u16(self.io_base + REG_INTR_MASK, 0x0000);

            // 7. Configure RX (broadcast, physical match, wrap).
            port_write_u32(self.io_base + REG_RX_CONFIG, RX_CFG_AB | RX_CFG_APM | RX_CFG_WRAP);

            // 8. Enable RX and TX.
            port_write_u8(self.io_base + REG_CHIP_CMD, CMD_RX_EN | CMD_TX_EN);
        }
        self.ready = true;
        Ok(())
    }

    fn transmit(&mut self, packet: &[u8]) -> Result<(), ()> {
        if !self.ready || !(ETH_HEADER_LEN..=TX_BUF_LEN).contains(&packet.len()) {
            return Err(());
        }
        unsafe {
            let cur = self.tx_cur;
            let status_port = self.io_base + REG_TX_STATUS0 + (cur as u16 * 4);
            if port_read_u32(status_port) & (1 << 13) == 0 {
                return Err(()); // slot busy
            }
            fence(Ordering::Acquire);
            // cur is tx_cur % 4, always < 4.
            let dst_buf = *self.tx_bufs.get_unchecked(cur);
            core::ptr::copy_nonoverlapping(packet.as_ptr(), dst_buf, packet.len());
            let len = packet.len().max(60);
            dst_buf.add(packet.len()).write_bytes(0, len - packet.len());
            fence(Ordering::Release);
            port_write_u32(status_port, len as u32);
            self.tx_cur = (cur + 1) % 4;
        }
        Ok(())
    }

    fn poll_receive(&mut self, buf: &mut [u8]) -> usize {
        if !self.ready {
            return 0;
        }
        unsafe {
            let cmd = port_read_u8(self.io_base + REG_CHIP_CMD);
            if (cmd & 0x01) != 0 {
                return 0; // buffer empty (BUFE)
            }
            let cur_ptr = self.rx_read_ptr;
            let header_ptr = self.rx_buf.add(cur_ptr) as *const u16;
            let status = core::ptr::read_volatile(header_ptr);
            let length = core::ptr::read_volatile(header_ptr.add(1)) as usize;
            if length == 0xfff0 {
                return 0; // DMA of this packet still in progress
            }
            if !(4..=RX_MAX_LENGTH).contains(&length) {
                // Discard pending ring contents; length cannot be trusted.
                self.rx_read_ptr = usize::from(port_read_u16(self.io_base + REG_CBR)) % RX_RING_LEN & !3;
                port_write_u16(self.io_base + REG_CAPR, (self.rx_read_ptr as u16).wrapping_sub(16));
                return 0;
            }
            let payload_len = length - 4;
            let valid = status & 0x3f == 1 && (ETH_HEADER_LEN..=buf.len()).contains(&payload_len);
            if valid {
                fence(Ordering::Acquire);
                // The packet may wrap around the end of the RX ring.
                let start = cur_ptr + 4;
                let first = (RX_RING_LEN - start).min(payload_len);
                core::ptr::copy_nonoverlapping(
                    self.rx_buf.add(start),
                    buf.as_mut_ptr(),
                    first,
                );
                if first < payload_len {
                    core::ptr::copy_nonoverlapping(
                        self.rx_buf,
                        buf.as_mut_ptr().add(first),
                        payload_len - first,
                    );
                }
            }
            self.rx_read_ptr = ((cur_ptr + length + 7) & !3) % RX_RING_LEN;
            // CAPR -= 16 per RTL8139 hardware erratum.
            port_write_u16(self.io_base + REG_CAPR, (self.rx_read_ptr as u16).wrapping_sub(16));
            if valid {
                payload_len
            } else {
                0
            }
        }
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

// ---- Loader entry points (header entry_init/probe/fini) ----

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    let dev = lock_dev();
    let d = unsafe { &mut *dev };
    if d.ready {
        unsafe {
            // Stop the chip (RX/TX) and reset it before releasing DMA.
            port_write_u16(d.io_base + REG_INTR_MASK, 0);
            port_write_u8(d.io_base + REG_CHIP_CMD, 0);
            port_write_u8(d.io_base + REG_CHIP_CMD, CMD_RESET);
            let mut timeout = 10000;
            while (port_read_u8(d.io_base + REG_CHIP_CMD) & CMD_RESET) != 0 && timeout > 0 {
                core::hint::spin_loop();
                timeout -= 1;
            }
        }
        d.ready = false;
    }
    unsafe { d.release_dma() };
    unlock_dev();
    0
}

#[no_mangle]
pub extern "C" fn driver_probe(vendor: u32, device: u32) -> i32 {
    if vendor != VENDOR_REALTEK as u32 || device != DEV_RTL8139 as u32 {
        return -1;
    }
    let mut loc: u32 = 0;
    let bar0 = unsafe { pci_find_bar0(vendor as u16, device as u16, &mut loc) };
    let address = bar0 & !0x3;
    if bar0 & 1 == 0 || address == 0 || address > u64::from(u16::MAX) - 0xff {
        log("rtl8139 probe: invalid PCI I/O aperture\n");
        return -1;
    }
    let (bus, slot, func) = ((loc >> 16) as u8, (loc >> 8) as u8, loc as u8);
    unsafe { pci_enable_bus_mastering(bus, slot, func) };
    let dev = lock_dev();
    let rc = unsafe { &mut *dev }.init_hw(address as u16);
    let mac = unsafe { &*dev }.mac;
    unlock_dev();
    match rc {
        Ok(()) => {
            log_mac(&mac);
            0
        }
        Err(()) => {
            log("rtl8139 probe: init_hw failed\n");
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
