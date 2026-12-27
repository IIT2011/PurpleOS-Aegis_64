//! Intel 82574L (e1000e) Gigabit Ethernet driver for Aegis64.
//!
//! Register map and programming sequence follow the Intel 82574 GbE
//! Controller Family datasheet and the Linux `e1000e` driver
//! (`drivers/net/ethernet/intel/e1000e/`). Note that the e1000e NVM read
//! register differs from the older 8254x e1000: the EEPROM word address
//! lives in bits 15:2 and the completion bit is bit 1 (`EERD` layout used
//! by `e1000e_read_nvm_eerd`), not the 8254x shift-8/bit-4 layout.
//!
//! The driver is polled: interrupts stay masked and `recv` drains completed
//! receive descriptors. `init` maps BAR0, allocates coherent DMA rings,
//! reads the MAC from the EEPROM (falling back to RAR0), and registers the
//! controller with PurpleDetect as a network device. `send`/`recv`/`mac`/
//! `is_ready` are the integration surface; the kernel network stack only
//! knows APDRV `net_*` modules and the compiled-in RTL8139, so hooking this
//! driver into `crate::net` is an integrator step (see `src/net/mod.rs`).

use core::sync::atomic::{fence, Ordering};

use crate::drivers::dma::{alloc_coherent, free_coherent};
use crate::drivers::pci::{enable_bus_mastering, find_device, PciDevice};
use crate::drivers::purple_detect::{self, DeviceCategory, DeviceState};
use crate::drivers::serial;
use crate::mm::vmm;
use crate::sync::Spinlock;

// ---- Device identification ----

pub const E1000E_VENDOR: u16 = 0x8086;
/// Intel 82574L, the QEMU `-device e1000e` model.
pub const E1000E_DEV_ID_82574L: u16 = 0x10D3;
/// 82574LA.
pub const E1000E_DEV_ID_82574LA: u16 = 0x10F6;
/// 82583V.
pub const E1000E_DEV_ID_82583V: u16 = 0x150C;

/// IDs Linux `e1000e` serves with the `board_82574` hardware profile.
/// 82578/82579 are deliberately absent: they are ICH8-family parts whose
/// NVM is reached through the flash access registers, not EERD, so they
/// would need a different driver core.
const SUPPORTED_DEVICE_IDS: &[(u16, &str)] = &[
    // Discrete PCIe (EERD NVM)
    (E1000E_DEV_ID_82574L, "Intel 82574L GbE"),
    (E1000E_DEV_ID_82574LA, "Intel 82574LA GbE"),
    (E1000E_DEV_ID_82583V, "Intel 82583V GbE"),
    // Intel PCH LOM I217 / I218 / I219 (uses RAR0 fallback when EERD is absent)
    (0x153A, "Intel I217-LM GbE"),
    (0x153B, "Intel I217-V GbE"),
    (0x1559, "Intel I218-V GbE"),
    (0x155A, "Intel I218-LM GbE"),
    (0x156F, "Intel I219-LM (Skylake)"),
    (0x1570, "Intel I219-V (Skylake)"),
    (0x15B7, "Intel I219-LM (2)"),
    (0x15B8, "Intel I219-V (2)"),
    (0x15B9, "Intel I219-LM (3)"),
    (0x15BB, "Intel I219-LM (7)"),
    (0x15BC, "Intel I219-V (7)"),
    (0x15BD, "Intel I219-LM (6)"),
    (0x15BE, "Intel I219-V (6)"),
    (0x15D6, "Intel I219-V (4)"),
    (0x15D7, "Intel I219-LM (4)"),
    (0x15D8, "Intel I219-V (5)"),
    (0x15E3, "Intel I219-LM (5)"),
    (0x0D4C, "Intel I219-LM (10)"),
    (0x0D4D, "Intel I219-V (10)"),
    (0x0D4E, "Intel I219-LM (11)"),
    (0x0D4F, "Intel I219-V (11)"),
    (0x0D53, "Intel I219-LM (12)"),
    (0x0D55, "Intel I219-V (12)"),
    (0x1A1C, "Intel I219-LM (17)"),
    (0x1A1D, "Intel I219-V (17)"),
    (0x1A1E, "Intel I219-LM (16)"),
    (0x1A1F, "Intel I219-V (16)"),
    (0x550A, "Intel I219-LM (18)"),
    (0x550B, "Intel I219-V (18)"),
];

// ---- Register map (82574 datasheet, offsets from BAR0) ----

const REG_CTRL: usize = 0x0000;
const REG_STATUS: usize = 0x0008;
const REG_EECD: usize = 0x0010;
const REG_EERD: usize = 0x0014;
const REG_ICR: usize = 0x00C0;
const REG_IMC: usize = 0x00D8;
const REG_RCTL: usize = 0x0100;
const REG_TCTL: usize = 0x0400;
const REG_MTA: usize = 0x5200;
const REG_RAL0: usize = 0x5400;
const REG_RAH0: usize = 0x5404;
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

/// BAR0 is 128 KiB on the 82574 and on QEMU's e1000e model.
const MMIO_SIZE: u64 = 128 * 1024;

// ---- Register bits ----

const CTRL_GIO_MASTER_DISABLE: u32 = 0x0000_0004;
const CTRL_LRST: u32 = 0x0000_0008;
const CTRL_SLU: u32 = 0x0000_0040;
const CTRL_RST: u32 = 0x0400_0000;

const STATUS_LU: u32 = 0x0000_0002;
const STATUS_GIO_MASTER_ENABLE: u32 = 0x0008_0000;

/// `EECD.AUTO_RD`: NVM auto-read completed.
const EECD_AUTO_RD: u32 = 0x0000_0200;

/// e1000e EERD layout (`E1000_EERW_*` in Linux/QEMU): start bit 0,
/// done bit 1, word address bits 15:2, data bits 31:16.
const EERD_START: u32 = 0x0000_0001;
const EERD_DONE: u32 = 0x0000_0002;
const EERD_ADDR_SHIFT: u32 = 2;
const EERD_DATA_SHIFT: u32 = 16;

const RCTL_EN: u32 = 0x0000_0002;
const RCTL_BAM: u32 = 0x0000_8000;
const RCTL_SECRC: u32 = 0x0400_0000;

const TCTL_EN: u32 = 0x0000_0002;
const TCTL_PSP: u32 = 0x0000_0008;
const TCTL_RTLC: u32 = 0x0100_0000;
const TCTL_CT: u32 = 15 << 4;
const TCTL_COLD: u32 = 63 << 12;

const RAH_AV: u32 = 0x8000_0000;

// ---- Descriptor bits ----

const RXD_STAT_DD: u8 = 0x01;
const RXD_STAT_EOP: u8 = 0x02;

const TXD_CMD_EOP: u8 = 0x01;
const TXD_CMD_IFCS: u8 = 0x02;
const TXD_CMD_RS: u8 = 0x08;
const TXD_STAT_DD: u8 = 0x01;

// ---- Ring geometry ----

const NUM_RX: usize = 32;
const NUM_TX: usize = 16;
const BUF_SIZE: usize = 2048;
const ETH_HEADER_LEN: usize = 14;
/// Minimum Ethernet frame without the FCS.
const ETH_MIN_FRAME: usize = 60;

const MASTER_POLL_LIMIT: u32 = 1_000;
const RESET_POLL_LIMIT: u32 = 100_000;
const AUTO_READ_POLL_LIMIT: u32 = 100_000;
const EEPROM_POLL_LIMIT: u32 = 100_000;
const TX_POLL_LIMIT: u32 = 100_000;

// ---- Descriptors (legacy format, exactly as the 82574 uses by default) ----

/// Receive descriptor, 16 bytes: address, length, checksum, status, errors,
/// special. Only the fields the driver consumes are named; the rest keep
/// the hardware layout.
#[repr(C, packed)]
#[allow(dead_code)] // csum/special are hardware-defined layout, not read here
struct RxDesc {
    buffer_addr: u64,
    length: u16,
    csum: u16,
    status: u8,
    errors: u8,
    special: u16,
}

/// Transmit descriptor, 16 bytes: address, length, checksum offset, command,
/// status, checksum start, special.
#[repr(C, packed)]
#[allow(dead_code)] // cso/css/special are hardware-defined layout, not used here
struct TxDesc {
    buffer_addr: u64,
    length: u16,
    cso: u8,
    cmd: u8,
    status: u8,
    css: u8,
    special: u16,
}

// Reject accidental layout drift at compile time.
const _: [(); 16] = [(); core::mem::size_of::<RxDesc>()];
const _: [(); 16] = [(); core::mem::size_of::<TxDesc>()];

const RX_RING_BYTES: usize = NUM_RX * core::mem::size_of::<RxDesc>();
const TX_RING_BYTES: usize = NUM_TX * core::mem::size_of::<TxDesc>();

// ---- Driver state ----

struct E1000eDevice {
    mmio: usize,
    mac: [u8; 6],
    ready: bool,
    rx_descs: *mut RxDesc,
    rx_ring_phys: u64,
    rx_bufs: [*mut u8; NUM_RX],
    /// Next descriptor software will clean; also the exclusive RX tail.
    rx_clean: usize,
    /// A multi-descriptor frame is being dropped.
    rx_discarding: bool,
    tx_descs: *mut TxDesc,
    tx_ring_phys: u64,
    tx_bufs: [*mut u8; NUM_TX],
    /// Next TX descriptor to hand to hardware (TDT).
    tx_tail: usize,
}

// The device (and its raw DMA pointers) is only reachable through the
// `E1000E` spinlock below, which serializes every access.
unsafe impl Send for E1000eDevice {}

impl E1000eDevice {
    const fn new() -> Self {
        Self {
            mmio: 0,
            mac: [0; 6],
            ready: false,
            rx_descs: core::ptr::null_mut(),
            rx_ring_phys: 0,
            rx_bufs: [core::ptr::null_mut(); NUM_RX],
            rx_clean: 0,
            rx_discarding: false,
            tx_descs: core::ptr::null_mut(),
            tx_ring_phys: 0,
            tx_bufs: [core::ptr::null_mut(); NUM_TX],
            tx_tail: 0,
        }
    }

    #[inline]
    fn read_reg(&self, reg: usize) -> u32 {
        if self.mmio == 0 {
            return 0;
        }
        // SAFETY: `mmio` is the identity-mapped BAR0 base installed by
        // `init_hw`, and every caller passes a 4-byte aligned register.
        unsafe { core::ptr::read_volatile((self.mmio + reg) as *const u32) }
    }

    #[inline]
    fn write_reg(&self, reg: usize, value: u32) {
        if self.mmio == 0 {
            return;
        }
        // SAFETY: see `read_reg`.
        unsafe { core::ptr::write_volatile((self.mmio + reg) as *mut u32, value) }
    }

    fn link_up(&self) -> bool {
        self.read_reg(REG_STATUS) & STATUS_LU != 0
    }

    /// Free every coherent DMA allocation. Safe to call repeatedly.
    fn release_dma(&mut self) {
        if !self.rx_descs.is_null() {
            // SAFETY: allocated by `alloc_coherent(RX_RING_BYTES)`.
            unsafe { free_coherent(self.rx_descs as *mut u8, RX_RING_BYTES) };
            self.rx_descs = core::ptr::null_mut();
        }
        for i in 0..NUM_RX {
            let buf = self.rx_bufs[i];
            if !buf.is_null() {
                // SAFETY: allocated by `alloc_coherent(BUF_SIZE)`.
                unsafe { free_coherent(buf, BUF_SIZE) };
                self.rx_bufs[i] = core::ptr::null_mut();
            }
        }
        if !self.tx_descs.is_null() {
            // SAFETY: allocated by `alloc_coherent(TX_RING_BYTES)`.
            unsafe { free_coherent(self.tx_descs as *mut u8, TX_RING_BYTES) };
            self.tx_descs = core::ptr::null_mut();
        }
        for i in 0..NUM_TX {
            let buf = self.tx_bufs[i];
            if !buf.is_null() {
                // SAFETY: allocated by `alloc_coherent(BUF_SIZE)`.
                unsafe { free_coherent(buf, BUF_SIZE) };
                self.tx_bufs[i] = core::ptr::null_mut();
            }
        }
        self.rx_ring_phys = 0;
        self.tx_ring_phys = 0;
        self.rx_clean = 0;
        self.rx_discarding = false;
        self.tx_tail = 0;
    }

    /// Ask the PCIe master to stop so the MAC reset cannot hang on an
    /// in-flight transaction (Linux `e1000e_disable_pcie_master`).
    /// Best effort: reset is still attempted if the poll times out.
    fn quiesce_pcie_master(&self) {
        let ctrl = self.read_reg(REG_CTRL);
        self.write_reg(REG_CTRL, ctrl | CTRL_GIO_MASTER_DISABLE);
        for _ in 0..MASTER_POLL_LIMIT {
            if self.read_reg(REG_STATUS) & STATUS_GIO_MASTER_ENABLE == 0 {
                return;
            }
            core::hint::spin_loop();
        }
    }

    /// Mask interrupts, quiesce the queues and issue a MAC reset.
    fn reset_mac(&mut self) -> Result<(), &'static str> {
        self.quiesce_pcie_master();
        self.write_reg(REG_IMC, 0xFFFF_FFFF);
        let _ = self.read_reg(REG_ICR);
        self.write_reg(REG_RCTL, 0);
        let tctl = self.read_reg(REG_TCTL);
        self.write_reg(REG_TCTL, tctl & !TCTL_EN);

        let ctrl = self.read_reg(REG_CTRL);
        self.write_reg(REG_CTRL, ctrl | CTRL_RST);

        for _ in 0..RESET_POLL_LIMIT {
            if self.read_reg(REG_CTRL) & CTRL_RST == 0 {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("e1000e: MAC reset timed out")
    }

    /// Wait for the NVM auto-read that follows reset. Best effort: some
    /// firmware never sets the bit but the EEPROM is still readable.
    fn wait_for_auto_read(&self) {
        for _ in 0..AUTO_READ_POLL_LIMIT {
            if self.read_reg(REG_EECD) & EECD_AUTO_RD != 0 {
                return;
            }
            core::hint::spin_loop();
        }
    }

    fn read_eeprom_word(&self, addr: u16) -> Option<u16> {
        let cmd = (u32::from(addr) << EERD_ADDR_SHIFT) | EERD_START;
        self.write_reg(REG_EERD, cmd);
        for _ in 0..EEPROM_POLL_LIMIT {
            let value = self.read_reg(REG_EERD);
            if value & EERD_DONE != 0 {
                return Some((value >> EERD_DATA_SHIFT) as u16);
            }
            core::hint::spin_loop();
        }
        None
    }

    fn mac_from_eeprom(&self) -> Option<[u8; 6]> {
        let mut mac = [0u8; 6];
        for (index, pair) in mac.chunks_exact_mut(2).enumerate() {
            let word = self.read_eeprom_word(index as u16)?;
            pair[0] = word as u8;
            pair[1] = (word >> 8) as u8;
        }
        if valid_mac(mac) {
            Some(mac)
        } else {
            None
        }
    }

    /// RAR0 is loaded from the EEPROM by hardware at reset, so it is a safe
    /// fallback when the NVM interface is unavailable.
    fn mac_from_rar(&self) -> Option<[u8; 6]> {
        let ral = self.read_reg(REG_RAL0);
        let rah = self.read_reg(REG_RAH0);
        let mac = [
            ral as u8,
            (ral >> 8) as u8,
            (ral >> 16) as u8,
            (ral >> 24) as u8,
            rah as u8,
            (rah >> 8) as u8,
        ];
        if valid_mac(mac) {
            Some(mac)
        } else {
            None
        }
    }

    fn read_mac(&self) -> Option<[u8; 6]> {
        self.mac_from_eeprom().or_else(|| self.mac_from_rar())
    }

    /// Allocate and fill the RX/TX descriptor rings and their packet buffers.
    /// On failure the caller frees whatever was already allocated.
    fn setup_rings(&mut self) -> Result<(), &'static str> {
        let (rx_ring, rx_ring_phys) = unsafe { alloc_coherent(RX_RING_BYTES) }
            .ok_or("e1000e: RX descriptor ring allocation failed")?;
        self.rx_descs = rx_ring as *mut RxDesc;
        self.rx_ring_phys = rx_ring_phys;

        for i in 0..NUM_RX {
            let (buffer, buffer_phys) =
                unsafe { alloc_coherent(BUF_SIZE) }.ok_or("e1000e: RX buffer allocation failed")?;
            self.rx_bufs[i] = buffer;
            let desc = unsafe { self.rx_descs.add(i) };
            // SAFETY: `i < NUM_RX`, and the ring is a valid DMA allocation.
            unsafe {
                core::ptr::addr_of_mut!((*desc).buffer_addr).write_unaligned(buffer_phys);
                core::ptr::addr_of_mut!((*desc).status).write_volatile(0);
            }
        }

        let (tx_ring, tx_ring_phys) = unsafe { alloc_coherent(TX_RING_BYTES) }
            .ok_or("e1000e: TX descriptor ring allocation failed")?;
        self.tx_descs = tx_ring as *mut TxDesc;
        self.tx_ring_phys = tx_ring_phys;

        for i in 0..NUM_TX {
            let (buffer, buffer_phys) =
                unsafe { alloc_coherent(BUF_SIZE) }.ok_or("e1000e: TX buffer allocation failed")?;
            self.tx_bufs[i] = buffer;
            let desc = unsafe { self.tx_descs.add(i) };
            // SAFETY: `i < NUM_TX`, and the ring is a valid DMA allocation.
            unsafe {
                core::ptr::addr_of_mut!((*desc).buffer_addr).write_unaligned(buffer_phys);
                // DD set marks the descriptor as owned by software.
                core::ptr::addr_of_mut!((*desc).status).write_volatile(TXD_STAT_DD);
            }
        }
        Ok(())
    }

    /// Program the MAC, rings and control registers once DMA is in place.
    fn program_hw(&mut self) {
        let mac = self.mac;

        // Clear the multicast table (128 entries on the 82574).
        for i in 0..128 {
            self.write_reg(REG_MTA + i * 4, 0);
        }

        self.write_reg(
            REG_RAL0,
            u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]),
        );
        self.write_reg(
            REG_RAH0,
            u32::from_le_bytes([mac[4], mac[5], 0, 0]) | RAH_AV,
        );

        // RX ring. RDT is the exclusive tail: leaving RDH == RDT would stop
        // reception, so hold one descriptor back initially.
        self.write_reg(REG_RDBAL, self.rx_ring_phys as u32);
        self.write_reg(REG_RDBAH, (self.rx_ring_phys >> 32) as u32);
        self.write_reg(REG_RDLEN, RX_RING_BYTES as u32);
        self.write_reg(REG_RDH, 0);
        self.rx_clean = 0;
        self.write_reg(REG_RDT, (NUM_RX - 1) as u32);

        // TX ring.
        self.write_reg(REG_TDBAL, self.tx_ring_phys as u32);
        self.write_reg(REG_TDBAH, (self.tx_ring_phys >> 32) as u32);
        self.write_reg(REG_TDLEN, TX_RING_BYTES as u32);
        self.write_reg(REG_TDH, 0);
        self.write_reg(REG_TDT, 0);
        self.tx_tail = 0;

        // Bring the link up before enabling the queues.
        let ctrl = self.read_reg(REG_CTRL);
        self.write_reg(REG_CTRL, (ctrl & !CTRL_LRST) | CTRL_SLU);

        // 2048-byte buffers, broadcast accepted, CRC stripped (BSIZE = 0).
        self.write_reg(REG_RCTL, RCTL_EN | RCTL_BAM | RCTL_SECRC);
        self.write_reg(
            REG_TCTL,
            TCTL_EN | TCTL_PSP | TCTL_RTLC | TCTL_CT | TCTL_COLD,
        );

        // Keep interrupts masked; completion is polled.
        let _ = self.read_reg(REG_ICR);
        self.write_reg(REG_IMC, 0xFFFF_FFFF);
        // Flush the posted register writes.
        let _ = self.read_reg(REG_STATUS);
    }

    fn init_hw(&mut self, mmio: usize) -> Result<(), &'static str> {
        self.mmio = mmio;
        self.reset_mac()?;
        self.wait_for_auto_read();
        self.mac = self.read_mac().ok_or("e1000e: no valid MAC address")?;
        if let Err(err) = self.setup_rings() {
            self.release_dma();
            return Err(err);
        }
        self.program_hw();
        self.ready = true;
        Ok(())
    }

    /// Hand a cleaned RX descriptor back to hardware as the exclusive tail.
    fn publish_rx_tail(&mut self) {
        let mut tail = self.rx_clean;
        let head = (self.read_reg(REG_RDH) as usize) % NUM_RX;
        if tail == head {
            // RDT == RDH would look like an empty ring and stall RX. All
            // buffers stay armed, so giving back one more is safe.
            tail = (tail + 1) % NUM_RX;
        }
        self.write_reg(REG_RDT, tail as u32);
        // Flush the write before the next descriptor is inspected.
        let _ = self.read_reg(REG_RDT);
    }

    fn receive(&mut self, buf: &mut [u8]) -> Option<usize> {
        if !self.ready || self.rx_descs.is_null() || buf.len() < ETH_HEADER_LEN {
            return None;
        }
        for _ in 0..NUM_RX {
            let index = self.rx_clean;
            let desc = unsafe { self.rx_descs.add(index) };
            let status = unsafe { core::ptr::addr_of!((*desc).status).read_volatile() };
            if status & RXD_STAT_DD == 0 {
                return None;
            }
            fence(Ordering::Acquire);
            // SAFETY: descriptor fields are DMA-written; the ring is 16-byte
            // aligned so the u16 field is aligned, but read it as unaligned
            // to stay correct under the packed layout.
            let length =
                usize::from(unsafe { core::ptr::addr_of!((*desc).length).read_unaligned() });
            let errors = unsafe { core::ptr::addr_of!((*desc).errors).read_volatile() };
            let end_of_packet = status & RXD_STAT_EOP != 0;

            let discard = self.rx_discarding || !end_of_packet;
            self.rx_discarding = !end_of_packet;

            let src = self.rx_bufs[index];
            let deliver = !discard
                && errors == 0
                && !src.is_null()
                && (ETH_HEADER_LEN..=buf.len().min(BUF_SIZE)).contains(&length);
            if deliver {
                // SAFETY: the descriptor's buffer is a BUF_SIZE allocation
                // owned by us until RDT is republished below, and
                // `length <= buf.len()` was checked.
                unsafe { core::ptr::copy_nonoverlapping(src, buf.as_mut_ptr(), length) };
            }

            // Give the descriptor back only after the buffer is no longer
            // read (or the frame was dropped).
            unsafe { core::ptr::addr_of_mut!((*desc).status).write_volatile(0) };
            fence(Ordering::Release);
            self.rx_clean = (index + 1) % NUM_RX;
            self.publish_rx_tail();

            if deliver {
                return Some(length);
            }
        }
        None
    }

    fn transmit(&mut self, frame: &[u8]) -> bool {
        if !self.ready
            || self.tx_descs.is_null()
            || !(ETH_HEADER_LEN..=BUF_SIZE).contains(&frame.len())
        {
            return false;
        }
        let wire_len = frame.len().max(ETH_MIN_FRAME);
        let tail = self.tx_tail;
        let desc = unsafe { self.tx_descs.add(tail) };
        // SAFETY: `tail < NUM_TX` and the ring is a valid DMA allocation;
        // taking the field address does not read through the pointer.
        let status = unsafe { core::ptr::addr_of!((*desc).status) };

        // Wait (bounded) until the hardware has released this descriptor.
        let mut free = false;
        for _ in 0..TX_POLL_LIMIT {
            if unsafe { status.read_volatile() } & TXD_STAT_DD != 0 {
                free = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !free {
            return false;
        }

        let dst = self.tx_bufs[tail];
        if dst.is_null() {
            return false;
        }
        // SAFETY: `dst` is a BUF_SIZE DMA buffer, `wire_len <= BUF_SIZE` and
        // the descriptor is owned by software at this point.
        unsafe {
            core::ptr::copy_nonoverlapping(frame.as_ptr(), dst, frame.len());
            if wire_len > frame.len() {
                // Pad short frames; the hardware appends the FCS (IFCS).
                core::ptr::write_bytes(dst.add(frame.len()), 0, wire_len - frame.len());
            }
        }
        fence(Ordering::Release);
        // SAFETY: same descriptor; the fields are part of the packed layout.
        unsafe {
            core::ptr::addr_of_mut!((*desc).length).write_unaligned(wire_len as u16);
            core::ptr::addr_of_mut!((*desc).cmd)
                .write_volatile(TXD_CMD_EOP | TXD_CMD_IFCS | TXD_CMD_RS);
            core::ptr::addr_of_mut!((*desc).status).write_volatile(0);
        }
        fence(Ordering::Release);
        self.tx_tail = (tail + 1) % NUM_TX;
        self.write_reg(REG_TDT, self.tx_tail as u32);
        // Flush the tail write so the device sees the new descriptor.
        let _ = self.read_reg(REG_TDT);
        true
    }
}

static E1000E: Spinlock<E1000eDevice> = Spinlock::new(E1000eDevice::new());

fn valid_mac(mac: [u8; 6]) -> bool {
    // Reject empty/erased EEPROM contents and group addresses.
    mac != [0u8; 6] && mac != [0xFFu8; 6] && mac[0] & 0x01 == 0
}

fn supported_device() -> Option<(PciDevice, &'static str)> {
    for &(id, name) in SUPPORTED_DEVICE_IDS {
        if let Some(dev) = find_device(E1000E_VENDOR, id) {
            return Some((dev, name));
        }
    }
    None
}

fn log_mac(model: &str, mac: [u8; 6], link_up: bool) {
    serial::print("e1000e: ");
    serial::print(model);
    serial::print(" online, MAC ");
    for (index, byte) in mac.iter().enumerate() {
        if index != 0 {
            serial::print(":");
        }
        if *byte < 0x10 {
            serial::print("0");
        }
        serial::print_hex(u64::from(*byte));
    }
    serial::println(if link_up {
        " (link up)"
    } else {
        " (link down)"
    });
}

/// Probe for a supported Intel e1000e controller and bring it up.
///
/// Does nothing when no supported device is present. Safe to call once at
/// boot; a second call is a no-op once the device is ready.
pub fn init() {
    let Some((pci, model)) = supported_device() else {
        return;
    };
    if pci.bar0 & 1 != 0 {
        serial::println("e1000e: BAR0 is not a memory BAR");
        return;
    }
    let bar0 = pci.bar_addr_64(0);
    if bar0 == 0 {
        serial::println("e1000e: BAR0 is not assigned");
        return;
    }
    enable_bus_mastering(pci.bus, pci.slot, pci.func);
    if vmm::map_mmio_range(bar0, MMIO_SIZE as usize).is_err() {
        serial::println("e1000e: failed to map BAR0 MMIO aperture");
        return;
    }

    let mut dev = E1000E.lock();
    if dev.ready {
        return;
    }
    match dev.init_hw(bar0 as usize) {
        Ok(()) => {
            let mac = dev.mac;
            let link_up = dev.link_up();
            drop(dev);
            log_mac(model, mac, link_up);
            let _ = purple_detect::register(
                DeviceCategory::Network,
                "e1000e",
                "Intel",
                model,
                "PCI",
                bar0,
                pci.irq_line,
                DeviceState::Active,
            );
        }
        Err(err) => {
            drop(dev);
            serial::print("e1000e: initialization failed: ");
            serial::println(err);
        }
    }
}

/// Whether the controller was initialized and its rings are live.
pub fn is_ready() -> bool {
    E1000E.lock().ready
}

/// The controller's station address (zeroed until `init` succeeds).
pub fn mac() -> [u8; 6] {
    E1000E.lock().mac
}

/// Transmit one Ethernet frame. Returns `false` if the driver is not ready,
/// the frame length is invalid, or no TX descriptor became free (bounded
/// poll: the descriptor may still be owned by hardware).
pub fn send(frame: &[u8]) -> bool {
    E1000E.lock().transmit(frame)
}

/// Poll for one received Ethernet frame (without the FCS). Returns the frame
/// length copied into `buf`, or `None` when nothing is pending. Oversized or
/// errored frames are dropped and the ring keeps draining.
pub fn recv(buf: &mut [u8]) -> Option<usize> {
    E1000E.lock().receive(buf)
}
