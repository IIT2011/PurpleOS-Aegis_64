//! AMD PCnet32 (Am79C970A / Am79C973) Ethernet NIC driver for Aegis64.
//!
//! Register, initialization-block and descriptor programming follows the
//! AMD Am79C970A PCnet-PCI II datasheet (publication 19436) and the Linux
//! `pcnet32` driver (`drivers/net/ethernet/amd/pcnet32.c`); the layouts are
//! cross-checked against QEMU's `hw/net/pcnet.c`.
//!
//! The controller is driven with 16-bit register I/O (the reset default)
//! while the initialization block and the RX/TX descriptor rings use
//! software style 2 (`SWSTYLE=2`): 32-bit, little-endian, ordered. All DMA
//! memory is allocated below 4 GiB through [`crate::drivers::dma`].

use crate::arch::x86_64::io::{inb, inw, outw};
use crate::drivers::dma::{alloc_coherent, free_coherent};
use crate::drivers::pci::find_device;
use crate::drivers::purple_detect::{self, DeviceCategory, DeviceState};
use crate::sync::Spinlock;

/// PCI identity of the AMD PCnet-PCI family (QEMU `-device pcnet`).
pub const PCNET32_VENDOR: u16 = 0x1022;
pub const PCNET32_DEVICE: u16 = 0x2000;
pub const PCNET32_DEVICE_HOME: u16 = 0x2001;

/* Register offsets inside the 32-byte I/O BAR (16-bit register access). */
const WIO_RDP: u16 = 0x10;
const WIO_RAP: u16 = 0x12;
const WIO_RESET: u16 = 0x14;
const WIO_BDP: u16 = 0x16;
const IO_APERTURE: u16 = 0x20;

/* CSR indices. */
const CSR0: u32 = 0;
const CSR1: u32 = 1;
const CSR2: u32 = 2;
const CSR3: u32 = 3;
const CSR4: u32 = 4;
const CSR12: u32 = 12;

/* CSR0 command/status bits. */
const CSR0_INIT: u16 = 0x0001;
const CSR0_STRT: u16 = 0x0002;
const CSR0_STOP: u16 = 0x0004;
const CSR0_TDMD: u16 = 0x0008;
const CSR0_TXON: u16 = 0x0010;
const CSR0_RXON: u16 = 0x0020;
const CSR0_IDON: u16 = 0x0100;
const CSR0_ERR: u16 = 0x8000;

/// CSR4: auto-pad short transmit frames (same value as the Linux driver).
const CSR4_CONFIG: u16 = 0x0915;

/* BCR20 selects the software style; only writable while stopped. */
const BCR20: u32 = 20;
const SWSTYLE_32BIT_ORDERED: u16 = 2;

/* Descriptor status bits (SWSTYLE=2). */
const DESC_OWN: u16 = 0x8000;
const TX_DESC_STP: u16 = 0x0200;
const TX_DESC_ENP: u16 = 0x0100;
const TX_DESC_READY: u16 = DESC_OWN | TX_DESC_STP | TX_DESC_ENP;
/// A complete, error-free received frame: STP and ENP set, no error bits.
const RX_DESC_OK: u16 = 0x0300;
const RX_STATUS_MASK: u16 = 0x7f00;

/* Ring geometry: sizes are powers of two, log2 values go in the init block. */
const RX_RING_SIZE: usize = 32;
const TX_RING_SIZE: usize = 8;
const RX_RING_LOG2: u16 = RX_RING_SIZE.trailing_zeros() as u16;
const TX_RING_LOG2: u16 = TX_RING_SIZE.trailing_zeros() as u16;
/// Packet buffers must be a multiple of 4 and below 4096 bytes.
const RX_BUF_SIZE: usize = 1544;
const TX_BUF_SIZE: usize = 1544;
const ETH_MIN_FRAME: usize = 60;

/* Bounded polling budgets (no unbounded waits anywhere). */
const RESET_SPINS: usize = 100_000;
const INIT_SPINS: usize = 1_000_000;
const TX_COMPLETION_SPINS: usize = 1_000_000;

/// 32-byte initialization block, SWSTYLE=2 (32-bit ordered).
///
/// Field order is from the Am79C970A datasheet. Every value is
/// little-endian and the CPU is little-endian, so the struct is written to
/// DMA memory verbatim.
#[repr(C)]
struct InitBlock {
    mode: u16,
    tlen_rlen: u16,
    phys_addr: [u8; 6],
    reserved: u16,
    filter: [u32; 2],
    rx_ring: u32,
    tx_ring: u32,
    reserved2: u32,
}

/// 16-byte receive descriptor (SWSTYLE=2).
#[repr(C)]
struct RxDesc {
    base: u32,
    buf_length: u16,
    status: u16,
    msg_length: u32,
    reserved: u32,
}

/// 16-byte transmit descriptor (SWSTYLE=2).
#[repr(C)]
struct TxDesc {
    base: u32,
    length: u16,
    status: u16,
    misc: u32,
    reserved: u32,
}

pub struct Pcnet32Device {
    io_base: u16,
    mac: [u8; 6],
    ready: bool,
    init_block: *mut u8,
    init_phys: u32,
    rx_ring: *mut u8,
    rx_ring_phys: u32,
    tx_ring: *mut u8,
    tx_ring_phys: u32,
    rx_bufs: *mut u8,
    rx_bufs_phys: u32,
    tx_bufs: *mut u8,
    tx_bufs_phys: u32,
    rx_cur: usize,
    tx_cur: usize,
}

// The device is only ever touched through the `PCNET32` spinlock.
unsafe impl Send for Pcnet32Device {}
unsafe impl Sync for Pcnet32Device {}

impl Pcnet32Device {
    pub const fn new() -> Self {
        Self {
            io_base: 0,
            mac: [0; 6],
            ready: false,
            init_block: core::ptr::null_mut(),
            init_phys: 0,
            rx_ring: core::ptr::null_mut(),
            rx_ring_phys: 0,
            tx_ring: core::ptr::null_mut(),
            tx_ring_phys: 0,
            rx_bufs: core::ptr::null_mut(),
            rx_bufs_phys: 0,
            tx_bufs: core::ptr::null_mut(),
            tx_bufs_phys: 0,
            rx_cur: 0,
            tx_cur: 0,
        }
    }

    #[inline]
    fn port(&self, offset: u16) -> u16 {
        self.io_base.wrapping_add(offset)
    }

    unsafe fn read_csr(&self, index: u32) -> u16 {
        outw(self.port(WIO_RAP), index as u16);
        inw(self.port(WIO_RDP))
    }

    unsafe fn write_csr(&self, index: u32, value: u16) {
        outw(self.port(WIO_RAP), index as u16);
        outw(self.port(WIO_RDP), value);
    }

    unsafe fn read_bcr(&self, index: u32) -> u16 {
        outw(self.port(WIO_RAP), index as u16);
        inw(self.port(WIO_BDP))
    }

    unsafe fn write_bcr(&self, index: u32, value: u16) {
        outw(self.port(WIO_RAP), index as u16);
        outw(self.port(WIO_BDP), value);
    }

    /// Probe and initialize the controller. `io_base` is BAR0 (I/O space).
    pub fn init_hw(&mut self, io_base: u16) -> Result<(), &'static str> {
        if self.ready {
            return Ok(());
        }
        self.io_base = io_base;
        match self.bring_up() {
            Ok(()) => {
                self.ready = true;
                Ok(())
            }
            Err(error) => {
                self.shutdown();
                Err(error)
            }
        }
    }

    fn bring_up(&mut self) -> Result<(), &'static str> {
        unsafe {
            // Soft reset: the controller returns to 16-bit register access
            // with STOP set and reloads the station address from the APROM.
            let _ = inw(self.port(WIO_RESET));
            let mut csr0 = 0u16;
            let mut spins = 0usize;
            while spins < RESET_SPINS {
                csr0 = self.read_csr(CSR0);
                if (csr0 & CSR0_STOP) != 0 {
                    break;
                }
                core::hint::spin_loop();
                spins += 1;
            }
            if (csr0 & CSR0_STOP) == 0 {
                return Err("PCNET32: controller did not stop after reset");
            }

            // SWSTYLE=2: 32-bit ordered init block and descriptor layout.
            // BCR20 is only writable while the controller is stopped.
            self.write_bcr(BCR20, SWSTYLE_32BIT_ORDERED);
            if (self.read_bcr(BCR20) & 0x00ff) != SWSTYLE_32BIT_ORDERED {
                return Err("PCNET32: cannot select 32-bit software style");
            }

            // Station address: APROM bytes first, the physical address
            // registers CSR12-14 as the fallback.
            let mut prom = [0u8; 6];
            for (index, byte) in prom.iter_mut().enumerate() {
                *byte = inb(self.port(index as u16));
            }
            let mut csr_mac = [0u8; 6];
            for word in 0..3u32 {
                let value = self.read_csr(CSR12 + word);
                csr_mac[word as usize * 2] = value as u8;
                csr_mac[word as usize * 2 + 1] = (value >> 8) as u8;
            }
            self.mac = if valid_mac(&prom) {
                prom
            } else if valid_mac(&csr_mac) {
                csr_mac
            } else {
                return Err("PCNET32: no valid station address");
            };

            // Coherent DMA: init block, descriptor rings and packet buffers.
            let (init_block, init_phys) = alloc_dma(core::mem::size_of::<InitBlock>())?;
            self.init_block = init_block;
            self.init_phys = init_phys;
            let (rx_ring, rx_ring_phys) = alloc_dma(RX_RING_SIZE * core::mem::size_of::<RxDesc>())?;
            self.rx_ring = rx_ring;
            self.rx_ring_phys = rx_ring_phys;
            let (tx_ring, tx_ring_phys) = alloc_dma(TX_RING_SIZE * core::mem::size_of::<TxDesc>())?;
            self.tx_ring = tx_ring;
            self.tx_ring_phys = tx_ring_phys;
            let (rx_bufs, rx_bufs_phys) = alloc_dma(RX_RING_SIZE * RX_BUF_SIZE)?;
            self.rx_bufs = rx_bufs;
            self.rx_bufs_phys = rx_bufs_phys;
            let (tx_bufs, tx_bufs_phys) = alloc_dma(TX_RING_SIZE * TX_BUF_SIZE)?;
            self.tx_bufs = tx_bufs;
            self.tx_bufs_phys = tx_bufs_phys;

            core::ptr::write(
                self.init_block as *mut InitBlock,
                InitBlock {
                    // Normal operation: accept our address and broadcast.
                    mode: 0x0000,
                    tlen_rlen: (TX_RING_LOG2 << 12) | (RX_RING_LOG2 << 4),
                    phys_addr: self.mac,
                    reserved: 0,
                    filter: [0, 0],
                    rx_ring: self.rx_ring_phys,
                    tx_ring: self.tx_ring_phys,
                    reserved2: 0,
                },
            );

            // Receive descriptors: hand every buffer to the controller.
            for index in 0..RX_RING_SIZE {
                core::ptr::write(
                    (self.rx_ring as *mut RxDesc).add(index),
                    RxDesc {
                        base: self.rx_bufs_phys.wrapping_add((index * RX_BUF_SIZE) as u32),
                        // Two's complement of the buffer size.
                        buf_length: (RX_BUF_SIZE as u16).wrapping_neg(),
                        status: DESC_OWN,
                        msg_length: 0,
                        reserved: 0,
                    },
                );
            }

            // Transmit descriptors start owned by the CPU.
            for index in 0..TX_RING_SIZE {
                core::ptr::write(
                    (self.tx_ring as *mut TxDesc).add(index),
                    TxDesc {
                        base: 0,
                        length: 0,
                        status: 0,
                        misc: 0,
                        reserved: 0,
                    },
                );
            }

            // Point the controller at the init block and start it.
            self.write_csr(CSR1, self.init_phys as u16);
            self.write_csr(CSR2, (self.init_phys >> 16) as u16);
            self.write_csr(CSR3, 0); // Mask every interrupt: polled mode.
            self.write_csr(CSR4, CSR4_CONFIG); // Auto-pad short frames.
            self.write_csr(CSR0, CSR0_INIT);

            let mut initialized = false;
            for _ in 0..INIT_SPINS {
                let status = self.read_csr(CSR0);
                if (status & CSR0_ERR) != 0 {
                    return Err("PCNET32: initialization error");
                }
                if (status & CSR0_IDON) != 0 {
                    initialized = true;
                    break;
                }
                core::hint::spin_loop();
            }
            if !initialized {
                return Err("PCNET32: initialization timed out");
            }

            self.write_csr(CSR0, CSR0_STRT);
            let mut started = false;
            for _ in 0..INIT_SPINS {
                let status = self.read_csr(CSR0);
                if (status & (CSR0_TXON | CSR0_RXON)) == (CSR0_TXON | CSR0_RXON) {
                    started = true;
                    break;
                }
                core::hint::spin_loop();
            }
            if !started {
                return Err("PCNET32: transmitter/receiver did not start");
            }
        }
        Ok(())
    }

    fn shutdown(&mut self) {
        if self.io_base != 0 {
            unsafe {
                self.write_csr(CSR0, CSR0_STOP);
            }
        }
        self.ready = false;
        self.release_dma();
    }

    fn release_dma(&mut self) {
        unsafe {
            if !self.init_block.is_null() {
                free_coherent(self.init_block, core::mem::size_of::<InitBlock>());
                self.init_block = core::ptr::null_mut();
                self.init_phys = 0;
            }
            if !self.rx_ring.is_null() {
                free_coherent(self.rx_ring, RX_RING_SIZE * core::mem::size_of::<RxDesc>());
                self.rx_ring = core::ptr::null_mut();
                self.rx_ring_phys = 0;
            }
            if !self.tx_ring.is_null() {
                free_coherent(self.tx_ring, TX_RING_SIZE * core::mem::size_of::<TxDesc>());
                self.tx_ring = core::ptr::null_mut();
                self.tx_ring_phys = 0;
            }
            if !self.rx_bufs.is_null() {
                free_coherent(self.rx_bufs, RX_RING_SIZE * RX_BUF_SIZE);
                self.rx_bufs = core::ptr::null_mut();
                self.rx_bufs_phys = 0;
            }
            if !self.tx_bufs.is_null() {
                free_coherent(self.tx_bufs, TX_RING_SIZE * TX_BUF_SIZE);
                self.tx_bufs = core::ptr::null_mut();
                self.tx_bufs_phys = 0;
            }
        }
    }

    /// Transmit one Ethernet frame. Returns `false` when the frame is
    /// invalid or the TX ring stays busy.
    pub fn transmit(&mut self, frame: &[u8]) -> bool {
        if !self.ready || !(crate::net::eth::ETH_HEADER_LEN..=TX_BUF_SIZE).contains(&frame.len()) {
            return false;
        }

        let entry = self.tx_cur & (TX_RING_SIZE - 1);
        unsafe {
            let desc = (self.tx_ring as *mut TxDesc).add(entry);
            let mut status = core::ptr::read_volatile(core::ptr::addr_of!((*desc).status));
            let mut spins = 0usize;
            while (status & DESC_OWN) != 0 && spins < TX_COMPLETION_SPINS {
                core::hint::spin_loop();
                status = core::ptr::read_volatile(core::ptr::addr_of!((*desc).status));
                spins += 1;
            }
            if (status & DESC_OWN) != 0 {
                return false;
            }

            // Pad short frames to the Ethernet minimum.
            let length = frame.len().max(ETH_MIN_FRAME);
            let buffer = self.tx_bufs.add(entry * TX_BUF_SIZE);
            core::ptr::copy_nonoverlapping(frame.as_ptr(), buffer, frame.len());
            if length > frame.len() {
                core::ptr::write_bytes(buffer.add(frame.len()), 0, length - frame.len());
            }

            core::ptr::write_volatile(
                core::ptr::addr_of_mut!((*desc).base),
                self.tx_bufs_phys.wrapping_add((entry * TX_BUF_SIZE) as u32),
            );
            // The length field is the two's complement of the byte count.
            core::ptr::write_volatile(
                core::ptr::addr_of_mut!((*desc).length),
                (length as u16).wrapping_neg(),
            );
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc).misc), 0u32);
            core::sync::atomic::fence(core::sync::atomic::Ordering::Release);
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc).status), TX_DESC_READY);

            self.tx_cur = self.tx_cur.wrapping_add(1);
            // Trigger an immediate transmit poll.
            self.write_csr(CSR0, CSR0_TDMD);
        }
        true
    }

    /// Poll one received frame into `buf`. Returns the frame length
    /// (without FCS) or `None` when nothing is pending or the frame failed
    /// validation.
    pub fn poll_receive(&mut self, buf: &mut [u8]) -> Option<usize> {
        if !self.ready {
            return None;
        }

        let entry = self.rx_cur & (RX_RING_SIZE - 1);
        let mut received = None;
        unsafe {
            let desc = (self.rx_ring as *mut RxDesc).add(entry);
            let status = core::ptr::read_volatile(core::ptr::addr_of!((*desc).status));
            if (status & DESC_OWN) != 0 {
                return None; // Controller still owns this descriptor.
            }

            let msg_length = core::ptr::read_volatile(core::ptr::addr_of!((*desc).msg_length));
            // A good frame has STP and ENP set and no error bit. The
            // message length includes the 4-byte FCS.
            let good = (status & RX_STATUS_MASK) == RX_DESC_OK;
            let wire_len = (msg_length & 0x0fff) as usize;
            if good
                && wire_len > 4
                && wire_len - 4 >= crate::net::eth::ETH_HEADER_LEN
                && wire_len - 4 <= RX_BUF_SIZE
                && wire_len - 4 <= buf.len()
            {
                let length = wire_len - 4;
                core::sync::atomic::fence(core::sync::atomic::Ordering::Acquire);
                core::ptr::copy_nonoverlapping(
                    self.rx_bufs.add(entry * RX_BUF_SIZE),
                    buf.as_mut_ptr(),
                    length,
                );
                received = Some(length);
            }

            // Hand the descriptor back to the controller.
            core::ptr::write_volatile(
                core::ptr::addr_of_mut!((*desc).buf_length),
                (RX_BUF_SIZE as u16).wrapping_neg(),
            );
            core::sync::atomic::fence(core::sync::atomic::Ordering::Release);
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc).status), DESC_OWN);
            self.rx_cur = self.rx_cur.wrapping_add(1);
        }
        received
    }
}

pub static PCNET32: Spinlock<Pcnet32Device> = Spinlock::new(Pcnet32Device::new());

/// Probe the PCI bus and initialize the PCnet32 controller, if present.
pub fn init() {
    if PCNET32.lock().ready {
        return;
    }
    let Some(dev) = find_device(PCNET32_VENDOR, PCNET32_DEVICE)
        .or_else(|| find_device(PCNET32_VENDOR, PCNET32_DEVICE_HOME))
    else {
        return;
    };

    let address = dev.bar0 & !0x3;
    if (dev.bar0 & 1) == 0 || address == 0 || address > u32::from(u16::MAX) - u32::from(IO_APERTURE)
    {
        crate::drivers::serial::println("PCNET32: invalid PCI I/O aperture");
        return;
    }
    crate::drivers::pci::enable_bus_mastering(dev.bus, dev.slot, dev.func);
    let io_base = address as u16;

    let mut nic = PCNET32.lock();
    match nic.init_hw(io_base) {
        Ok(()) => {
            crate::drivers::serial::print(
                "PCNET32: AMD PCnet-PCI II Ethernet NIC initialized (MAC: ",
            );
            log_mac(nic.mac);
            crate::drivers::serial::println(")");
            let _ = purple_detect::register(
                DeviceCategory::Network,
                "PCNET32",
                "AMD",
                "Am79C970A PCnet-PCI II",
                "PCI",
                u64::from(io_base),
                dev.irq_line,
                DeviceState::Active,
            );
        }
        Err(error) => {
            crate::drivers::serial::print("PCNET32: initialization failed: ");
            crate::drivers::serial::println(error);
        }
    }
}

pub fn is_ready() -> bool {
    PCNET32.lock().ready
}

pub fn mac() -> [u8; 6] {
    PCNET32.lock().mac
}

pub fn send(frame: &[u8]) -> bool {
    PCNET32.lock().transmit(frame)
}

pub fn recv(buf: &mut [u8]) -> Option<usize> {
    PCNET32.lock().poll_receive(buf)
}

fn valid_mac(mac: &[u8; 6]) -> bool {
    *mac != [0x00; 6] && *mac != [0xff; 6] && (mac[0] & 0x01) == 0
}

fn alloc_dma(bytes: usize) -> Result<(*mut u8, u32), &'static str> {
    let (pointer, physical) =
        unsafe { alloc_coherent(bytes) }.ok_or("PCNET32: coherent DMA allocation failed")?;
    if physical > u64::from(u32::MAX) {
        unsafe {
            free_coherent(pointer, bytes);
        }
        return Err("PCNET32: DMA buffer above 4 GiB");
    }
    Ok((pointer, physical as u32))
}

fn log_mac(mac: [u8; 6]) {
    for (index, byte) in mac.iter().enumerate() {
        crate::drivers::serial::print_hex(u64::from(*byte));
        if index + 1 < mac.len() {
            crate::drivers::serial::print(":");
        }
    }
}
