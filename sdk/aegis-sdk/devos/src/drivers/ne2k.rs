//! NE2000 (DP8390) Ethernet NIC driver for Aegis64.
//!
//! Drives the NE2000-compatible PCI card (`ne2k_pci`, Realtek RTL-8029,
//! PCI 10EC:8029) following the National Semiconductor DP8390 programming
//! model:
//!
//! - A 16-byte register window at the I/O base, a 16-bit remote-DMA data
//!   port at offset 0x10 and the reset port at 0x1f.
//! - 16 KiB of packet memory split into a transmit area (pages 0x40..0x4b)
//!   and a receive ring (pages 0x4c..0x7f).
//! - Packets move between host memory and the NIC through the remote DMA
//!   channel; the receive ring is drained by comparing the boundary
//!   (`BNRY`) and current (`CURR`) page pointers.
//!
//! The driver is polled: interrupts stay masked in the 8390 (`IMR = 0`) and
//! every hardware wait loop is bounded. Register offsets, bit definitions
//! and the initialization sequence follow the DP8390 datasheet and the
//! Linux reference drivers (`8390.h`, `lib8390.c`, `ne2k-pci.c`).
//!
//! ISA variants (for example `ne2k_isa` at I/O 0x300) require an explicit
//! I/O base; this kernel exposes no ISA PnP configuration mechanism, so
//! only the PCI variant is probed here.

use crate::arch::x86_64::io::{inb, inw, outb, outw};
use crate::drivers::pci::find_device;
use crate::drivers::purple_detect::{self, DeviceCategory, DeviceState};
use crate::sync::Spinlock;

/// Realtek RTL-8029(AS), the NE2000-compatible PCI NIC.
pub const NE2K_VENDOR_ID: u16 = 0x10EC;
pub const NE2K_DEVICE_ID: u16 = 0x8029;

// Page 0 register offsets (8390.h).
const NE_CMD: u16 = 0x00; // Command register (all pages).
const NE_PSTART: u16 = 0x01; // Receive ring start page (write).
const NE_PSTOP: u16 = 0x02; // Receive ring stop page (write).
const NE_BNRY: u16 = 0x03; // Boundary pointer.
const NE_TSR: u16 = 0x04; // Transmit status (read).
const NE_TPSR: u16 = 0x04; // Transmit page start (write).
const NE_TBCR0: u16 = 0x05; // Transmit byte count low (write).
const NE_TBCR1: u16 = 0x06; // Transmit byte count high (write).
const NE_ISR: u16 = 0x07; // Interrupt status.
const NE_RSAR0: u16 = 0x08; // Remote DMA start address low.
const NE_RSAR1: u16 = 0x09; // Remote DMA start address high.
const NE_RBCR0: u16 = 0x0A; // Remote DMA byte count low.
const NE_RBCR1: u16 = 0x0B; // Remote DMA byte count high.
const NE_RCR: u16 = 0x0C; // Receive configuration (write).
const NE_TCR: u16 = 0x0D; // Transmit configuration (write).
const NE_DCR: u16 = 0x0E; // Data configuration.
const NE_IMR: u16 = 0x0F; // Interrupt mask.
const NE_DATA: u16 = 0x10; // 16-bit remote DMA data port.
const NE_RESET: u16 = 0x1F; // Read to reset, write the value back to clear.

// Page 1 register offsets.
const NE_PAR0: u16 = 0x01; // Station address registers 0..5.
const NE_CURR: u16 = 0x07; // Current receive page.
const NE_MAR0: u16 = 0x08; // Multicast address filter 0..7.

// Command register bits.
const CR_STOP: u8 = 0x01;
const CR_START: u8 = 0x02;
const CR_TRANS: u8 = 0x04;
const CR_RREAD: u8 = 0x08;
const CR_RWRITE: u8 = 0x10;
const CR_NODMA: u8 = 0x20;
const CR_PAGE0: u8 = 0x00;
const CR_PAGE1: u8 = 0x40;

// Interrupt status bits (EN0_ISR).
const ISR_RX: u8 = 0x01;
const ISR_TX: u8 = 0x02;
const ISR_RX_ERR: u8 = 0x04;
const ISR_TX_ERR: u8 = 0x08;
const ISR_OVER: u8 = 0x10;
const ISR_RDC: u8 = 0x40;
const ISR_RESET: u8 = 0x80;

// Receive status (EN0_RSR) and transmit status (EN0_TSR) bits.
const RSR_RXOK: u8 = 0x01;
const TSR_PTX: u8 = 0x01;

// Data configuration register: 0x48 from `__NS8390_init` plus the word
// transfer select bit for the 16-bit NE2000 data path.
const DCR_WORD: u8 = 0x49;

// Receive/transmit configuration values (8390.h).
const RCR_OFF: u8 = 0x20; // Monitor mode, receiver off.
const RCR_CONFIG: u8 = 0x04 | 0x08; // Accept broadcast and multicast.
const TCR_LOOPBACK: u8 = 0x02;
const TCR_NORMAL: u8 = 0x00;

// Packet buffer layout, one page is 256 bytes.
const TX_PAGE_START: u8 = 0x40;
const TX_PAGE_COUNT: u8 = 12;
const RX_PAGE_START: u8 = TX_PAGE_START + TX_PAGE_COUNT; // 0x4C
const RX_PAGE_STOP: u8 = 0x80;

// Frame limits. The 8390 packet header counts four bytes that are not
// part of the Ethernet frame.
const MAX_FRAME: usize = 1518;
const MIN_FRAME: usize = crate::net::eth::ETH_HEADER_LEN;
const ETH_ZLEN: usize = 60;

// Bound for every hardware poll loop (reset, remote DMA, transmit).
const POLL_LIMIT: usize = 2_000_000;

pub struct Ne2kDevice {
    io_base: u16,
    mac: [u8; 6],
    ready: bool,
}

impl Ne2kDevice {
    pub const fn new() -> Self {
        Self {
            io_base: 0,
            mac: [0; 6],
            ready: false,
        }
    }

    fn read_reg(&self, reg: u16) -> u8 {
        unsafe { inb(self.io_base + reg) }
    }

    fn write_reg(&self, reg: u16, value: u8) {
        unsafe { outb(self.io_base + reg, value) }
    }

    fn read_data(&self) -> u16 {
        unsafe { inw(self.io_base + NE_DATA) }
    }

    fn write_data(&self, value: u16) {
        unsafe { outw(self.io_base + NE_DATA, value) }
    }

    /// Hard-reset the 8390 and wait for its reset acknowledgement.
    fn reset(&mut self) -> bool {
        self.write_reg(NE_CMD, CR_NODMA | CR_PAGE0 | CR_STOP);
        let value = self.read_reg(NE_RESET);
        self.write_reg(NE_RESET, value);

        for _ in 0..POLL_LIMIT {
            if self.read_reg(NE_ISR) & ISR_RESET != 0 {
                self.write_reg(NE_ISR, 0xFF);
                return true;
            }
            core::hint::spin_loop();
        }
        false
    }

    /// Read the 32-byte station address PROM through the remote DMA
    /// (programming sequence from `ne2k_pci_init_one`).
    fn read_prom(&mut self) -> [u8; 32] {
        self.write_reg(NE_CMD, CR_NODMA | CR_PAGE0 | CR_STOP);
        self.write_reg(NE_DCR, DCR_WORD);
        self.write_reg(NE_RBCR0, 0);
        self.write_reg(NE_RBCR1, 0);
        self.write_reg(NE_IMR, 0);
        self.write_reg(NE_ISR, 0xFF);
        self.write_reg(NE_RCR, RCR_OFF);
        self.write_reg(NE_TCR, TCR_LOOPBACK);
        self.write_reg(NE_RBCR0, 32);
        self.write_reg(NE_RBCR1, 0);
        self.write_reg(NE_RSAR0, 0);
        self.write_reg(NE_RSAR1, 0);
        self.write_reg(NE_CMD, CR_RREAD | CR_START);

        // Like ne2k-pci: 32 byte-wide reads of the data port. In word mode
        // each access consumes a 16-bit word and returns its low byte, which
        // is how the byte-wide station address PROM is exposed.
        let mut prom = [0u8; 32];
        for byte in prom.iter_mut() {
            *byte = unsafe { inb(self.io_base + NE_DATA) };
        }
        self.write_reg(NE_CMD, CR_NODMA | CR_PAGE0);
        self.write_reg(NE_ISR, ISR_RDC);
        prom
    }

    /// Program the 8390 and start the receiver (`__NS8390_init` with
    /// `startp = 1`, interrupts masked for polled operation).
    fn init_8390(&mut self) {
        self.write_reg(NE_CMD, CR_NODMA | CR_PAGE0 | CR_STOP);
        self.write_reg(NE_DCR, DCR_WORD);
        self.write_reg(NE_RBCR0, 0);
        self.write_reg(NE_RBCR1, 0);
        self.write_reg(NE_RCR, RCR_OFF);
        self.write_reg(NE_TCR, TCR_LOOPBACK);
        self.write_reg(NE_TPSR, TX_PAGE_START);
        self.write_reg(NE_PSTART, RX_PAGE_START);
        self.write_reg(NE_BNRY, RX_PAGE_STOP - 1);
        self.write_reg(NE_PSTOP, RX_PAGE_STOP);
        self.write_reg(NE_ISR, 0xFF);
        self.write_reg(NE_IMR, 0x00);

        // Page 1: station address, current receive page, multicast hash.
        self.write_reg(NE_CMD, CR_NODMA | CR_PAGE1 | CR_STOP);
        for (index, byte) in self.mac.iter().enumerate() {
            self.write_reg(NE_PAR0 + index as u16, *byte);
        }
        self.write_reg(NE_CURR, RX_PAGE_START);
        for index in 0..8 {
            self.write_reg(NE_MAR0 + index, 0xFF);
        }

        self.write_reg(NE_CMD, CR_NODMA | CR_PAGE0 | CR_STOP);
        self.write_reg(NE_ISR, 0xFF);
        self.write_reg(NE_IMR, 0x00);
        self.write_reg(NE_CMD, CR_NODMA | CR_PAGE0 | CR_START);
        self.write_reg(NE_TCR, TCR_NORMAL);
        self.write_reg(NE_RCR, RCR_CONFIG);
    }

    pub fn init_hw(&mut self, io_base: u16) -> Result<(), &'static str> {
        if io_base == 0 || io_base > u16::MAX - NE_RESET {
            return Err("invalid I/O base address");
        }
        self.io_base = io_base;
        self.ready = false;

        if !self.reset() {
            return Err("NE2000 reset timed out");
        }

        let prom = self.read_prom();
        let mut mac = [0u8; 6];
        mac.copy_from_slice(&prom[..6]);
        if !valid_mac(mac) {
            return Err("invalid station address in the NE2000 PROM");
        }
        self.mac = mac;
        self.init_8390();
        self.ready = true;
        Ok(())
    }

    /// Read the current receive page (page 1 register), returning to page 0.
    fn current_page(&mut self) -> u8 {
        self.write_reg(NE_CMD, CR_NODMA | CR_PAGE1);
        let page = self.read_reg(NE_CURR);
        self.write_reg(NE_CMD, CR_NODMA | CR_PAGE0);
        page
    }

    /// Re-synchronize the boundary pointer with the current receive page,
    /// discarding anything queued in the ring.
    fn resync_rx(&mut self, current: u8) {
        let boundary = if current > RX_PAGE_START && current <= RX_PAGE_STOP {
            current - 1
        } else {
            RX_PAGE_STOP - 1
        };
        self.write_reg(NE_BNRY, boundary);
    }

    /// Remote DMA read of `out.len()` bytes from NIC memory at `offset`.
    /// The 8390's remote DMA address wraps at PSTOP, so reads of packets
    /// that straddle the end of the receive ring stay contiguous.
    fn dma_read(&mut self, offset: u16, out: &mut [u8]) -> bool {
        if out.is_empty() || out.len() > u16::MAX as usize {
            return false;
        }
        let count = out.len() as u16;
        self.write_reg(NE_CMD, CR_NODMA | CR_PAGE0 | CR_START);
        self.write_reg(NE_ISR, ISR_RDC);
        self.write_reg(NE_RBCR0, count as u8);
        self.write_reg(NE_RBCR1, (count >> 8) as u8);
        self.write_reg(NE_RSAR0, offset as u8);
        self.write_reg(NE_RSAR1, (offset >> 8) as u8);
        self.write_reg(NE_CMD, CR_RREAD | CR_START);

        let mut index = 0;
        while index + 1 < out.len() {
            let word = self.read_data();
            out[index] = word as u8;
            out[index + 1] = (word >> 8) as u8;
            index += 2;
        }
        if index < out.len() {
            out[index] = unsafe { inb(self.io_base + NE_DATA) };
        }

        self.write_reg(NE_CMD, CR_NODMA | CR_PAGE0);
        self.write_reg(NE_ISR, ISR_RDC);
        true
    }

    /// Remote DMA write of an even-length block to NIC memory at `offset`.
    fn dma_write(&mut self, offset: u16, data: &[u8]) -> bool {
        if data.is_empty() || data.len() > u16::MAX as usize || data.len() & 1 != 0 {
            return false;
        }
        let count = data.len() as u16;
        self.write_reg(NE_CMD, CR_NODMA | CR_PAGE0 | CR_START);
        self.write_reg(NE_ISR, ISR_RDC);
        self.write_reg(NE_RBCR0, count as u8);
        self.write_reg(NE_RBCR1, (count >> 8) as u8);
        self.write_reg(NE_RSAR0, offset as u8);
        self.write_reg(NE_RSAR1, (offset >> 8) as u8);
        self.write_reg(NE_CMD, CR_RWRITE | CR_START);

        for pair in data.chunks_exact(2) {
            self.write_data(u16::from_le_bytes([pair[0], pair[1]]));
        }

        for _ in 0..POLL_LIMIT {
            if self.read_reg(NE_ISR) & ISR_RDC != 0 {
                self.write_reg(NE_CMD, CR_NODMA | CR_PAGE0);
                self.write_reg(NE_ISR, ISR_RDC);
                return true;
            }
            core::hint::spin_loop();
        }
        false
    }

    /// Recover from a receive-ring overrun: stop the NIC, clear the remote
    /// byte count, restart the receiver and resynchronize the ring pointers.
    fn recover_rx_overrun(&mut self) {
        self.write_reg(NE_CMD, CR_NODMA | CR_PAGE0 | CR_STOP);
        self.write_reg(NE_RBCR0, 0);
        self.write_reg(NE_RBCR1, 0);
        self.write_reg(NE_ISR, ISR_OVER);
        self.write_reg(NE_TCR, TCR_LOOPBACK);
        for _ in 0..10_000 {
            core::hint::spin_loop();
        }
        self.write_reg(NE_CMD, CR_NODMA | CR_PAGE0 | CR_START);
        let current = self.current_page();
        self.resync_rx(current);
        self.write_reg(NE_TCR, TCR_NORMAL);
        self.write_reg(NE_ISR, ISR_OVER);
    }

    /// Poll one packet out of the receive ring into `buf`.
    fn poll_receive(&mut self, buf: &mut [u8]) -> Option<usize> {
        if !self.ready {
            return None;
        }

        let irq = self.read_reg(NE_ISR);
        if irq & ISR_OVER != 0 {
            self.recover_rx_overrun();
            return None;
        }

        let current = self.current_page();
        let mut this_page = self.read_reg(NE_BNRY).wrapping_add(1);
        if this_page >= RX_PAGE_STOP {
            this_page = RX_PAGE_START;
        }
        if this_page == current {
            self.write_reg(NE_ISR, ISR_RX | ISR_RX_ERR);
            return None;
        }
        if this_page < RX_PAGE_START || this_page >= RX_PAGE_STOP {
            self.resync_rx(current);
            return None;
        }

        // 4-byte 8390 ring header: status, next page, byte count (header
        // included, CRC excluded).
        let mut header = [0u8; 4];
        if !self.dma_read(u16::from(this_page) << 8, &mut header) {
            self.resync_rx(current);
            return None;
        }

        let pkt_status = header[0];
        let next_page = header[1];
        let count = usize::from(u16::from_le_bytes([header[2], header[3]]));
        let payload_len = count.saturating_sub(4);
        let next_ok = (RX_PAGE_START..RX_PAGE_STOP).contains(&next_page) && next_page != this_page;
        let length_ok = (MIN_FRAME..=MAX_FRAME).contains(&payload_len) && payload_len <= buf.len();
        let status_ok = pkt_status & 0x0F == RSR_RXOK;

        let received = if status_ok && length_ok && next_ok {
            let offset = (u16::from(this_page) << 8) + 4;
            if self.dma_read(offset, &mut buf[..payload_len]) {
                Some(payload_len)
            } else {
                None
            }
        } else {
            None
        };

        if next_ok {
            let boundary = if next_page == RX_PAGE_START {
                RX_PAGE_STOP - 1
            } else {
                next_page - 1
            };
            self.write_reg(NE_BNRY, boundary);
        } else {
            self.resync_rx(current);
        }
        self.write_reg(NE_ISR, ISR_RX | ISR_RX_ERR);
        received
    }

    /// Wait until a previous transmission has left the 8390.
    fn wait_tx_idle(&mut self) -> bool {
        for _ in 0..POLL_LIMIT {
            if self.read_reg(NE_CMD) & CR_TRANS == 0 {
                return true;
            }
            let status = self.read_reg(NE_ISR);
            if status & (ISR_TX | ISR_TX_ERR) != 0 {
                self.write_reg(NE_ISR, status & (ISR_TX | ISR_TX_ERR));
            }
            core::hint::spin_loop();
        }
        false
    }

    /// Wait for the transmit-complete interrupt and report success.
    fn wait_tx_done(&mut self) -> bool {
        for _ in 0..POLL_LIMIT {
            let status = self.read_reg(NE_ISR);
            if status & (ISR_TX | ISR_TX_ERR) != 0 {
                let tsr = self.read_reg(NE_TSR);
                self.write_reg(NE_ISR, ISR_TX | ISR_TX_ERR);
                return status & ISR_TX != 0 && tsr & TSR_PTX != 0;
            }
            if status & ISR_RDC != 0 {
                self.write_reg(NE_ISR, ISR_RDC);
            }
            core::hint::spin_loop();
        }
        self.write_reg(NE_ISR, ISR_TX | ISR_TX_ERR);
        false
    }

    /// Transmit one Ethernet frame (padded to the 60-byte minimum).
    fn transmit(&mut self, frame: &[u8]) -> bool {
        if !self.ready || !(MIN_FRAME..=MAX_FRAME).contains(&frame.len()) {
            return false;
        }
        if !self.wait_tx_idle() {
            return false;
        }

        let mut tx_buf = [0u8; MAX_FRAME];
        tx_buf[..frame.len()].copy_from_slice(frame);
        let mut len = frame.len().max(ETH_ZLEN);
        if len & 1 != 0 {
            len += 1; // The 8390 data path transfers whole words.
        }
        if len > MAX_FRAME {
            return false;
        }

        if !self.dma_write(u16::from(TX_PAGE_START) << 8, &tx_buf[..len]) {
            return false;
        }

        // Drop any stale transmit status before starting a new one.
        self.write_reg(NE_ISR, ISR_TX | ISR_TX_ERR);
        self.write_reg(NE_CMD, CR_NODMA | CR_PAGE0);
        self.write_reg(NE_TPSR, TX_PAGE_START);
        self.write_reg(NE_TBCR0, len as u8);
        self.write_reg(NE_TBCR1, (len >> 8) as u8);
        self.write_reg(NE_CMD, CR_NODMA | CR_TRANS | CR_START);

        self.wait_tx_done()
    }
}

fn valid_mac(mac: [u8; 6]) -> bool {
    mac != [0x00; 6] && mac != [0xFF; 6] && mac[0] & 0x01 == 0
}

static NE2K: Spinlock<Ne2kDevice> = Spinlock::new(Ne2kDevice::new());

/// Probe the NE2000-compatible PCI NIC and bring it online.
pub fn init() {
    let Some(dev) = find_device(NE2K_VENDOR_ID, NE2K_DEVICE_ID) else {
        return;
    };
    let address = dev.bar0 & !0x3;
    if dev.bar0 & 1 == 0 || address == 0 || address > u32::from(u16::MAX - NE_RESET) {
        crate::drivers::serial::println("NE2000: invalid PCI I/O aperture");
        return;
    }
    crate::drivers::pci::enable_bus_mastering(dev.bus, dev.slot, dev.func);

    let io_base = address as u16;
    let mut mac = [0u8; 6];
    let result = {
        let mut nic = NE2K.lock();
        match nic.init_hw(io_base) {
            Ok(()) => {
                mac = nic.mac;
                Ok(())
            }
            Err(error) => Err(error),
        }
    };

    match result {
        Ok(()) => {
            let _ = purple_detect::register(
                DeviceCategory::Network,
                "NE2K",
                "Realtek",
                "RTL8029 NE2000",
                "PCI",
                u64::from(io_base),
                dev.irq_line,
                DeviceState::Active,
            );
            crate::kprintln!(
                "NE2000: RTL8029 online at I/O 0x{:x}, IRQ {}, MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                io_base,
                dev.irq_line,
                mac[0],
                mac[1],
                mac[2],
                mac[3],
                mac[4],
                mac[5]
            );
        }
        Err(error) => {
            crate::drivers::serial::print("NE2000: ");
            crate::drivers::serial::println(error);
        }
    }
}

pub fn is_ready() -> bool {
    NE2K.lock().ready
}

pub fn mac() -> [u8; 6] {
    NE2K.lock().mac
}

/// Transmit one Ethernet frame; returns `false` when the NIC is down, the
/// frame length is invalid, or the hardware did not complete in time.
pub fn send(frame: &[u8]) -> bool {
    NE2K.lock().transmit(frame)
}

/// Poll one received Ethernet frame into `buf`, returning its length.
pub fn recv(buf: &mut [u8]) -> Option<usize> {
    NE2K.lock().poll_receive(buf)
}
