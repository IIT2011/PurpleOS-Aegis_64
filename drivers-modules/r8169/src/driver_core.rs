//! Realtek RTL8111/8168 (1GbE), RTL8125 (2.5GbE), and RTL8126 (5GbE) PCIe
//! Ethernet driver for Aegis64.
//!
//! Register map and ring programming follow the Realtek RTL8168/RTL8125
//! datasheets and the Linux `r8169` driver (`drivers/net/ethernet/realtek/r8169_main.c`).
//! The driver is polled: interrupts stay masked (`IMR = 0`) and `recv` drains
//! completed RX descriptors.

use core::sync::atomic::{fence, Ordering};

use crate::drivers::dma::{alloc_coherent, free_coherent};
use crate::drivers::pci::{enable_bus_mastering, find_device, PciDevice};
use crate::drivers::purple_detect::{self, DeviceCategory, DeviceState};
use crate::drivers::serial;
use crate::mm::vmm;
use crate::sync::Spinlock;

// ---- Device identification ----

pub const REALTEK_VENDOR: u16 = 0x10EC;

const SUPPORTED_DEVICES: &[(u16, &str)] = &[
    (0x8168, "RTL8111/8168/8411 PCIe GbE"),
    (0x8161, "RTL8168 PCIe GbE"),
    (0x8169, "RTL8169 PCI GbE"),
    (0x8125, "RTL8125 2.5GbE"),
    (0x8126, "RTL8126 5GbE"),
    (0x8136, "RTL8101/8102/8106E PCIe Fast Ethernet"),
    (0x3000, "Killer E3000 2.5GbE (RTL8125)"),
];

// ---- Register map (offsets from MMIO BAR) ----

const REG_IDR0: usize = 0x00; // MAC bytes 0..3
const REG_IDR4: usize = 0x04; // MAC bytes 4..5
const REG_TNPDS_LO: usize = 0x20; // TX normal priority descriptor base (low)
const REG_TNPDS_HI: usize = 0x24; // TX normal priority descriptor base (high)
const REG_CMD: usize = 0x37; // Command register (8-bit)
const REG_TPPOLL: usize = 0x38; // TX Priority Polling (8-bit)
const REG_IMR: usize = 0x3C; // Interrupt Mask (16-bit)
const REG_ISR: usize = 0x3E; // Interrupt Status (16-bit)
const REG_TCR: usize = 0x40; // TX Configuration (32-bit)
const REG_RCR: usize = 0x44; // RX Configuration (32-bit)
const REG_9346CR: usize = 0x50; // EEPROM/Config unlock (8-bit)
const REG_PHYSTATUS: usize = 0x6C; // PHY Status (8-bit)
const REG_RMS: usize = 0xDA; // RX Packet Max Size (16-bit)
const REG_CPLUS_CMD: usize = 0xE0; // C+ Command (16-bit)
const REG_RDSAR_LO: usize = 0xE4; // RX Descriptor Start Addr (low)
const REG_RDSAR_HI: usize = 0xE8; // RX Descriptor Start Addr (high)
const REG_MTPS: usize = 0xEC; // Max TX Packet Size (8-bit, 128B units)

// ---- Register bits ----

const CMD_TX_ENABLE: u8 = 0x04;
const CMD_RX_ENABLE: u8 = 0x08;
const CMD_RESET: u8 = 0x10;

const TPPOLL_NPQ: u8 = 0x40; // Normal priority queue poll

const CFG9346_LOCK: u8 = 0x00;
const CFG9346_UNLOCK: u8 = 0xC0;

const PHYSTATUS_LINK: u8 = 0x02;

// Accept physical match + broadcast + multicast; 1024B DMA burst, no threshold.
const RCR_AAP: u32 = 0x01;
const RCR_APM: u32 = 0x02;
const RCR_AM: u32 = 0x04;
const RCR_AB: u32 = 0x08;
const RCR_MXDMA_UNLIMITED: u32 = 7 << 8;
const RCR_RXFTH_NONE: u32 = 7 << 13;

// Standard interframe gap + unlimited DMA burst.
const TCR_IFG_STD: u32 = 3 << 24;
const TCR_MXDMA_UNLIMITED: u32 = 7 << 8;

const CPLUS_RX_VLAN: u16 = 0x0040;
const CPLUS_RX_CHKSUM: u16 = 0x0020;

// ---- Descriptor bits ----

const DESC_OWN: u32 = 1 << 31;
const DESC_EOR: u32 = 1 << 30;
const DESC_FS: u32 = 1 << 29;
const DESC_LS: u32 = 1 << 28;
const DESC_RES_ERR: u32 = 1 << 21;
const DESC_LEN_MASK: u32 = 0x3FFF;

// ---- Ring geometry ----

const NUM_RX: usize = 32;
const NUM_TX: usize = 16;
const BUF_SIZE: usize = 2048;
const ETH_HEADER_LEN: usize = 14;
const ETH_MIN_FRAME: usize = 60;
const MMIO_SIZE: usize = 64 * 1024;
const RESET_POLL_LIMIT: u32 = 100_000;
const TX_POLL_LIMIT: u32 = 100_000;

#[repr(C, align(16))]
#[derive(Copy, Clone)]
struct R8169Desc {
    opts1: u32,
    opts2: u32,
    addr: u64,
}

const _: [(); 16] = [(); core::mem::size_of::<R8169Desc>()];

const RX_RING_BYTES: usize = NUM_RX * core::mem::size_of::<R8169Desc>();
const TX_RING_BYTES: usize = NUM_TX * core::mem::size_of::<R8169Desc>();

struct R8169Device {
    mmio: usize,
    mac: [u8; 6],
    device_id: u16,
    ready: bool,
    rx_descs: *mut R8169Desc,
    rx_ring_phys: u64,
    rx_bufs: [*mut u8; NUM_RX],
    rx_idx: usize,
    tx_descs: *mut R8169Desc,
    tx_ring_phys: u64,
    tx_bufs: [*mut u8; NUM_TX],
    tx_idx: usize,
}

// Only accessed through the `R8169` spinlock.
unsafe impl Send for R8169Device {}

impl R8169Device {
    const fn new() -> Self {
        Self {
            mmio: 0,
            mac: [0; 6],
            device_id: 0,
            ready: false,
            rx_descs: core::ptr::null_mut(),
            rx_ring_phys: 0,
            rx_bufs: [core::ptr::null_mut(); NUM_RX],
            rx_idx: 0,
            tx_descs: core::ptr::null_mut(),
            tx_ring_phys: 0,
            tx_bufs: [core::ptr::null_mut(); NUM_TX],
            tx_idx: 0,
        }
    }

    #[inline]
    fn read8(&self, off: usize) -> u8 {
        unsafe { ((self.mmio + off) as *const u8).read_volatile() }
    }

    #[inline]
    fn write8(&self, off: usize, val: u8) {
        unsafe { ((self.mmio + off) as *mut u8).write_volatile(val) }
    }

    #[inline]
    fn write16(&self, off: usize, val: u16) {
        unsafe { ((self.mmio + off) as *mut u16).write_volatile(val) }
    }

    #[inline]
    fn read32(&self, off: usize) -> u32 {
        unsafe { ((self.mmio + off) as *const u32).read_volatile() }
    }

    #[inline]
    fn write32(&self, off: usize, val: u32) {
        unsafe { ((self.mmio + off) as *mut u32).write_volatile(val) }
    }

    fn reset(&self) -> bool {
        self.write8(REG_CMD, CMD_RESET);
        for _ in 0..RESET_POLL_LIMIT {
            if self.read8(REG_CMD) & CMD_RESET == 0 {
                return true;
            }
            core::hint::spin_loop();
        }
        false
    }

    fn read_mac(&self) -> [u8; 6] {
        let lo = self.read32(REG_IDR0);
        let hi = self.read32(REG_IDR4);
        [
            (lo & 0xFF) as u8,
            ((lo >> 8) & 0xFF) as u8,
            ((lo >> 16) & 0xFF) as u8,
            ((lo >> 24) & 0xFF) as u8,
            (hi & 0xFF) as u8,
            ((hi >> 8) & 0xFF) as u8,
        ]
    }

    fn link_up(&self) -> bool {
        self.read8(REG_PHYSTATUS) & PHYSTATUS_LINK != 0
    }

    fn release_dma(&mut self) {
        unsafe {
            for slot in self.rx_bufs.iter_mut() {
                if !slot.is_null() {
                    free_coherent(*slot, BUF_SIZE);
                    *slot = core::ptr::null_mut();
                }
            }
            for slot in self.tx_bufs.iter_mut() {
                if !slot.is_null() {
                    free_coherent(*slot, BUF_SIZE);
                    *slot = core::ptr::null_mut();
                }
            }
            if !self.rx_descs.is_null() {
                free_coherent(self.rx_descs as *mut u8, RX_RING_BYTES);
                self.rx_descs = core::ptr::null_mut();
                self.rx_ring_phys = 0;
            }
            if !self.tx_descs.is_null() {
                free_coherent(self.tx_descs as *mut u8, TX_RING_BYTES);
                self.tx_descs = core::ptr::null_mut();
                self.tx_ring_phys = 0;
            }
        }
    }

    fn init_hw(&mut self, mmio: usize, device_id: u16) -> Result<(), &'static str> {
        self.mmio = mmio;
        self.device_id = device_id;

        if !self.reset() {
            return Err("software reset timed out");
        }

        // Mask and clear all interrupts (polled mode).
        self.write16(REG_IMR, 0);
        self.write16(REG_ISR, 0xFFFF);

        let mac = self.read_mac();
        if !valid_mac(mac) {
            return Err("invalid MAC address in IDR0..IDR5");
        }
        self.mac = mac;

        let (rx_ptr, rx_phys) = unsafe { alloc_coherent(RX_RING_BYTES) }
            .ok_or("failed to allocate RX descriptor ring")?;
        let (tx_ptr, tx_phys) = unsafe { alloc_coherent(TX_RING_BYTES) }
            .ok_or_else(|| {
                unsafe { free_coherent(rx_ptr, RX_RING_BYTES) };
                "failed to allocate TX descriptor ring"
            })?;
        self.rx_descs = rx_ptr as *mut R8169Desc;
        self.rx_ring_phys = rx_phys;
        self.tx_descs = tx_ptr as *mut R8169Desc;
        self.tx_ring_phys = tx_phys;

        for i in 0..NUM_RX {
            let (buf, phys) = match unsafe { alloc_coherent(BUF_SIZE) } {
                Some(pair) => pair,
                None => {
                    self.release_dma();
                    return Err("failed to allocate RX buffer");
                }
            };
            self.rx_bufs[i] = buf;
            let eor = if i == NUM_RX - 1 { DESC_EOR } else { 0 };
            unsafe {
                self.rx_descs.add(i).write_volatile(R8169Desc {
                    opts1: DESC_OWN | eor | (BUF_SIZE as u32 & DESC_LEN_MASK),
                    opts2: 0,
                    addr: phys,
                });
            }
        }

        for i in 0..NUM_TX {
            let (buf, phys) = match unsafe { alloc_coherent(BUF_SIZE) } {
                Some(pair) => pair,
                None => {
                    self.release_dma();
                    return Err("failed to allocate TX buffer");
                }
            };
            self.tx_bufs[i] = buf;
            let eor = if i == NUM_TX - 1 { DESC_EOR } else { 0 };
            unsafe {
                self.tx_descs.add(i).write_volatile(R8169Desc {
                    opts1: eor,
                    opts2: 0,
                    addr: phys,
                });
            }
        }

        self.rx_idx = 0;
        self.tx_idx = 0;
        fence(Ordering::Release);

        // Unlock protected config registers.
        self.write8(REG_9346CR, CFG9346_UNLOCK);

        self.write16(REG_CPLUS_CMD, CPLUS_RX_VLAN | CPLUS_RX_CHKSUM);
        self.write16(REG_RMS, 0x05F3); // 1523 bytes
        self.write8(REG_MTPS, 0x3B); // ~7.5 KiB ceiling in 128B units

        self.write32(REG_RDSAR_LO, (self.rx_ring_phys & 0xFFFF_FFFF) as u32);
        self.write32(REG_RDSAR_HI, (self.rx_ring_phys >> 32) as u32);
        self.write32(REG_TNPDS_LO, (self.tx_ring_phys & 0xFFFF_FFFF) as u32);
        self.write32(REG_TNPDS_HI, (self.tx_ring_phys >> 32) as u32);

        self.write32(REG_TCR, TCR_IFG_STD | TCR_MXDMA_UNLIMITED);
        self.write32(
            REG_RCR,
            RCR_APM | RCR_AM | RCR_AB | RCR_MXDMA_UNLIMITED | RCR_RXFTH_NONE | RCR_AAP,
        );

        self.write8(REG_CMD, CMD_RX_ENABLE | CMD_TX_ENABLE);
        self.write8(REG_9346CR, CFG9346_LOCK);

        self.ready = true;
        Ok(())
    }

    fn receive(&mut self, buf: &mut [u8]) -> usize {
        if !self.ready {
            return 0;
        }
        loop {
            let idx = self.rx_idx;
            let desc = unsafe { self.rx_descs.add(idx).read_volatile() };
            if desc.opts1 & DESC_OWN != 0 {
                return 0;
            }
            fence(Ordering::Acquire);

            let eor = if idx == NUM_RX - 1 { DESC_EOR } else { 0 };
            let mut copied = 0usize;
            let valid = (desc.opts1 & DESC_RES_ERR == 0)
                && (desc.opts1 & (DESC_FS | DESC_LS) == (DESC_FS | DESC_LS));

            if valid {
                let raw_len = (desc.opts1 & DESC_LEN_MASK) as usize;
                let frame_len = raw_len.saturating_sub(4); // Strip 4-byte FCS
                if frame_len >= ETH_HEADER_LEN && frame_len <= buf.len() && frame_len <= BUF_SIZE {
                    unsafe {
                        core::ptr::copy_nonoverlapping(self.rx_bufs[idx], buf.as_mut_ptr(), frame_len);
                    }
                    copied = frame_len;
                }
            }

            // Re-arm descriptor for hardware.
            unsafe {
                core::ptr::addr_of_mut!((*self.rx_descs.add(idx)).opts1)
                    .write_volatile(DESC_OWN | eor | (BUF_SIZE as u32 & DESC_LEN_MASK));
            }
            fence(Ordering::Release);
            self.rx_idx = (idx + 1) % NUM_RX;

            if copied > 0 {
                return copied;
            }
        }
    }

    fn transmit(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        if !self.ready {
            return Err("r8169 not initialized");
        }
        if frame.len() < ETH_HEADER_LEN || frame.len() > BUF_SIZE {
            return Err("r8169 invalid frame length");
        }
        let idx = self.tx_idx;
        let desc_ptr = unsafe { self.tx_descs.add(idx) };

        let mut free = false;
        for _ in 0..TX_POLL_LIMIT {
            let opts1 = unsafe { core::ptr::addr_of!((*desc_ptr).opts1).read_volatile() };
            if opts1 & DESC_OWN == 0 {
                free = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !free {
            return Err("r8169 TX ring full");
        }

        let tx_len = frame.len().max(ETH_MIN_FRAME);
        unsafe {
            let dst = self.tx_bufs[idx];
            core::ptr::copy_nonoverlapping(frame.as_ptr(), dst, frame.len());
            if tx_len > frame.len() {
                core::ptr::write_bytes(dst.add(frame.len()), 0, tx_len - frame.len());
            }
        }

        let eor = if idx == NUM_TX - 1 { DESC_EOR } else { 0 };
        fence(Ordering::Release);
        unsafe {
            core::ptr::addr_of_mut!((*desc_ptr).opts2).write_volatile(0);
            core::ptr::addr_of_mut!((*desc_ptr).opts1)
                .write_volatile(DESC_OWN | eor | DESC_FS | DESC_LS | (tx_len as u32 & DESC_LEN_MASK));
        }
        fence(Ordering::Release);
        self.write8(REG_TPPOLL, TPPOLL_NPQ);
        self.tx_idx = (idx + 1) % NUM_TX;
        Ok(())
    }
}

static R8169: Spinlock<R8169Device> = Spinlock::new(R8169Device::new());

fn valid_mac(mac: [u8; 6]) -> bool {
    mac != [0u8; 6] && mac != [0xFFu8; 6] && mac[0] & 0x01 == 0
}

fn find_supported() -> Option<(PciDevice, &'static str)> {
    for &(id, name) in SUPPORTED_DEVICES {
        if let Some(dev) = find_device(REALTEK_VENDOR, id) {
            return Some((dev, name));
        }
    }
    None
}

fn pick_mmio_bar(pci: &PciDevice) -> u64 {
    // RTL8111/8168/8125 typically expose MMIO at BAR2 (sometimes BAR0).
    let bar2 = pci.bar_addr_64(2);
    if bar2 != 0 && (pci.bar2 & 1 == 0) {
        return bar2;
    }
    let bar0 = pci.bar_addr_64(0);
    if bar0 != 0 && (pci.bar0 & 1 == 0) {
        return bar0;
    }
    0
}

fn log_mac(name: &str, mac: [u8; 6], link_up: bool) {
    serial::print("r8169: ");
    serial::print(name);
    serial::print(" online, MAC ");
    for (i, b) in mac.iter().enumerate() {
        if i != 0 {
            serial::print(":");
        }
        if *b < 0x10 {
            serial::print("0");
        }
        serial::print_hex(u64::from(*b));
    }
    serial::println(if link_up { " (link up)" } else { " (link down)" });
}

pub fn init() {
    let Some((pci, name)) = find_supported() else {
        return;
    };
    let mmio_phys = pick_mmio_bar(&pci);
    if mmio_phys == 0 {
        serial::println("r8169: no valid MMIO BAR found");
        return;
    }
    enable_bus_mastering(pci.bus, pci.slot, pci.func);
    if vmm::map_mmio_range(mmio_phys, MMIO_SIZE).is_err() {
        serial::println("r8169: failed to map MMIO aperture");
        return;
    }

    let mut dev = R8169.lock();
    if dev.ready {
        return;
    }
    match dev.init_hw(mmio_phys as usize, pci.device_id) {
        Ok(()) => {
            let mac = dev.mac;
            let link = dev.link_up();
            drop(dev);
            log_mac(name, mac, link);
            let _ = purple_detect::register(
                DeviceCategory::Network,
                "r8169",
                "Realtek",
                name,
                "PCI",
                mmio_phys,
                pci.irq_line,
                DeviceState::Active,
            );
        }
        Err(err) => {
            drop(dev);
            serial::print("r8169: init failed: ");
            serial::println(err);
        }
    }
}

pub fn is_ready() -> bool {
    R8169.lock().ready
}

pub fn get_mac() -> [u8; 6] {
    R8169.lock().mac
}

pub fn send(frame: &[u8]) -> Result<(), &'static str> {
    R8169.lock().transmit(frame)
}

pub fn recv(buf: &mut [u8]) -> usize {
    R8169.lock().receive(buf)
}
