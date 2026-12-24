use crate::arch::x86_64::io::{inl, outl};
use crate::mm::vmm::map_mmio_range;
use crate::sync::Spinlock;
use core::sync::atomic::{AtomicBool, Ordering};

const PCI_CONFIG_ADDRESS: u16 = 0xCF8;
const PCI_CONFIG_DATA: u16 = 0xCFC;

/// Serializes the CF8 address write with the CF8/CFC data access pair.
/// Without it two CPUs can interleave address/data and read or write the
/// wrong device's configuration space.
static PORT_CONFIG_LOCK: Spinlock<()> = Spinlock::new(());

/// Number of MCFG allocation entries tracked. Firmware normally publishes one
/// per PCI segment; a handful covers real machines.
const MAX_ECAM_WINDOWS: usize = 8;
/// ECAM reserves 1 MiB of configuration space per bus
/// (32 devices * 8 functions * 4 KiB).
const ECAM_BYTES_PER_BUS: u64 = 1 << 20;
/// Physical addresses at or above this cannot be represented by a 4-level PTE.
const ECAM_MAX_PHYS: u64 = 1 << 52;

#[derive(Copy, Clone)]
struct EcamWindow {
    active: bool,
    base: u64,
    segment: u16,
    start_bus: u8,
    end_bus: u8,
}

impl EcamWindow {
    const EMPTY: Self = Self {
        active: false,
        base: 0,
        segment: 0,
        start_bus: 0,
        end_bus: 0,
    };

    fn size(&self) -> u64 {
        (u64::from(self.end_bus) - u64::from(self.start_bus) + 1) * ECAM_BYTES_PER_BUS
    }
}

struct EcamState {
    windows: [EcamWindow; MAX_ECAM_WINDOWS],
    count: usize,
}

impl EcamState {
    const EMPTY: Self = Self {
        windows: [EcamWindow::EMPTY; MAX_ECAM_WINDOWS],
        count: 0,
    };
}

static ECAM_STATE: Spinlock<EcamState> = Spinlock::new(EcamState::EMPTY);
static ECAM_DISCOVERED: AtomicBool = AtomicBool::new(false);

#[derive(Copy, Clone, Default)]
pub struct PciDevice {
    pub bus: u8,
    pub slot: u8,
    pub func: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class_id: u8,
    pub subclass_id: u8,
    pub prog_if: u8,
    pub bar0: u32,
    pub bar1: u32,
    pub bar2: u32,
    pub bar3: u32,
    pub bar4: u32,
    pub bar5: u32,
    pub irq_line: u8,
}

impl PciDevice {
    pub fn vendor_name(&self) -> &'static str {
        match self.vendor_id {
            0x1002 => "AMD",
            0x10de => "NVIDIA",
            0x10ec => "Realtek",
            0x1234 | 0x1b36 => "QEMU",
            0x8086 => "Intel",
            _ => "",
        }
    }

    pub fn model_name(&self) -> &'static str {
        match (self.vendor_id, self.device_id) {
            (0x8086, 0x100e) => "82540EM Gigabit Ethernet",
            (0x8086, 0x1237) => "440FX Host Bridge",
            (0x8086, 0x2668) => "ICH6 High Definition Audio",
            (0x8086, 0x2918) => "ICH9 LPC Bridge",
            (0x8086, 0x2922) => "ICH9 SATA AHCI Controller",
            (0x8086, 0x2930) => "ICH9 SMBus Controller",
            (0x8086, 0x29c0) => "Q35 Host Bridge",
            (0x8086, 0x46a6) => "Alder Lake-P Iris Xe Graphics",
            (0x8086, 0x7000) => "PIIX3 PCI-to-ISA Bridge",
            (0x8086, 0x7010) => "PIIX3 IDE Controller",
            (0x8086, 0x7113) => "PIIX4 ACPI Controller",
            (0x10ec, 0x8139) => "RTL8139 Fast Ethernet",
            (0x1234, 0x1111) => "Standard VGA (Bochs VBE)",
            (0x1b36, 0x000d) => "xHCI USB Controller",
            _ => self.class_name(),
        }
    }

    fn class_name(&self) -> &'static str {
        match (self.class_id, self.subclass_id, self.prog_if) {
            (0x01, 0x01, _) => "IDE Controller",
            (0x01, 0x06, 0x01) => "SATA AHCI Controller",
            (0x01, 0x08, 0x02) => "NVMe Controller",
            (0x01, _, _) => "Mass Storage Controller",
            (0x02, 0x00, _) => "Ethernet Controller",
            (0x02, _, _) => "Network Controller",
            (0x03, 0x00, _) => "VGA Controller",
            (0x03, _, _) => "Display Controller",
            (0x04, 0x03, _) => "High Definition Audio",
            (0x04, _, _) => "Multimedia Controller",
            (0x06, 0x00, _) => "Host Bridge",
            (0x06, 0x01, _) => "ISA Bridge",
            (0x06, 0x04, _) => "PCI Bridge",
            (0x06, _, _) => "Bridge Device",
            (0x0c, 0x03, 0x30) => "xHCI USB Controller",
            (0x0c, 0x03, _) => "USB Controller",
            (0x0c, 0x05, _) => "SMBus Controller",
            (0x0c, _, _) => "Serial Bus Controller",
            _ => "PCI Device",
        }
    }

    pub fn print_inventory_line(&self) {
        let vendor = self.vendor_name();
        crate::kprintln!(
            "  {:02x}:{:02x}.{}  {}{}{} [{:04x}:{:04x}]",
            self.bus,
            self.slot,
            self.func,
            vendor,
            if vendor.is_empty() { "" } else { " " },
            self.model_name(),
            self.vendor_id,
            self.device_id
        );
    }

    /// Returns the full 64-bit physical address for memory BAR `index` (`0..=5`),
    /// combining BAR[index + 1] when the BAR encodes a 64-bit MMIO type (`0x04`).
    pub fn bar_addr_64(&self, index: usize) -> u64 {
        let bars = [
            self.bar0, self.bar1, self.bar2, self.bar3, self.bar4, self.bar5,
        ];
        if index >= bars.len() {
            return 0;
        }
        let low = bars[index];
        if (low & 0x01) != 0 {
            return u64::from(low & !0x03);
        }
        let base = u64::from(low & !0x0F);
        if (low & 0x06) == 0x04 && index + 1 < bars.len() {
            base | (u64::from(bars[index + 1]) << 32)
        } else {
            base
        }
    }
}

struct PciState {
    devices: [PciDevice; 32],
    count: usize,
}

static PCI_STATE: Spinlock<PciState> = Spinlock::new(PciState {
    devices: [PciDevice {
        bus: 0,
        slot: 0,
        func: 0,
        vendor_id: 0,
        device_id: 0,
        class_id: 0,
        subclass_id: 0,
        prog_if: 0,
        bar0: 0,
        bar1: 0,
        bar2: 0,
        bar3: 0,
        bar4: 0,
        bar5: 0,
        irq_line: 0,
    }; 32],
    count: 0,
});

/// Resolves a configuration-space access to its ECAM (MMCONFIG) address.
///
/// Only PCI segment 0 is reachable through the public API, which mirrors the
/// legacy CF8/CFC interface. Returns `None` when no ECAM window covers `bus`,
/// in which case the caller falls back to port configuration.
fn ecam_address(bus: u8, slot: u8, func: u8, offset: u8) -> Option<u64> {
    if slot >= 32 || func >= 8 {
        return None;
    }
    let state = ECAM_STATE.lock();
    for i in 0..state.count {
        let window = state.windows[i];
        if !window.active || window.segment != 0 {
            continue;
        }
        if bus < window.start_bus || bus > window.end_bus {
            continue;
        }
        let target = (u64::from(slot) << 15) | (u64::from(func) << 12) | u64::from(offset & 0xFC);
        let Some(address) = window
            .base
            .checked_add(u64::from(bus - window.start_bus) * ECAM_BYTES_PER_BUS)
            .and_then(|base| base.checked_add(target))
        else {
            continue;
        };
        let Some(window_end) = window.base.checked_add(window.size()) else {
            continue;
        };
        // Never dereference outside the window mapped at discovery time.
        if address.checked_add(4)? <= window_end {
            return Some(address);
        }
    }
    None
}

#[inline]
fn ecam_read_u32(address: u64) -> u32 {
    // SAFETY: `address` was validated against a mapped ECAM window and is
    // 4-byte aligned (offset is masked to 0xFC).
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

#[inline]
fn ecam_write_u32(address: u64, value: u32) {
    // SAFETY: same invariants as `ecam_read_u32`.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

pub fn read_config_u32(bus: u8, slot: u8, func: u8, offset: u8) -> u32 {
    if let Some(address) = ecam_address(bus, slot, func, offset) {
        return ecam_read_u32(address);
    }
    let address = ((bus as u32) << 16)
        | ((slot as u32) << 11)
        | ((func as u32) << 8)
        | ((offset as u32) & 0xFC)
        | 0x80000000;
    let _guard = PORT_CONFIG_LOCK.lock();
    unsafe {
        outl(PCI_CONFIG_ADDRESS, address);
        inl(PCI_CONFIG_DATA)
    }
}

pub fn write_config_u32(bus: u8, slot: u8, func: u8, offset: u8, val: u32) {
    if let Some(address) = ecam_address(bus, slot, func, offset) {
        ecam_write_u32(address, val);
        return;
    }
    let address = ((bus as u32) << 16)
        | ((slot as u32) << 11)
        | ((func as u32) << 8)
        | ((offset as u32) & 0xFC)
        | 0x80000000;
    let _guard = PORT_CONFIG_LOCK.lock();
    unsafe {
        outl(PCI_CONFIG_ADDRESS, address);
        outl(PCI_CONFIG_DATA, val);
    }
}

pub fn enable_bus_mastering(bus: u8, slot: u8, func: u8) {
    let cmd = read_config_u32(bus, slot, func, 0x04);
    write_config_u32(bus, slot, func, 0x04, (cmd & 0xffff) | 0x07);
}

fn checksum_ok(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte)) == 0
}

/// Scan a 16-byte aligned firmware region for a checksummed RSDP.
unsafe fn scan_rsdp(start: usize, end: usize) -> Option<usize> {
    let mut address = start & !0xF;
    while address.saturating_add(20) <= end {
        let signature = core::slice::from_raw_parts(address as *const u8, 8);
        if signature == &b"RSD PTR "[..] {
            let base = core::slice::from_raw_parts(address as *const u8, 20);
            if checksum_ok(base) {
                let revision = *((address + 15) as *const u8);
                if revision >= 2 {
                    if address.saturating_add(24) <= end {
                        let length =
                            core::ptr::read_unaligned((address + 20) as *const u32) as usize;
                        if (36..=4096).contains(&length) && address.saturating_add(length) <= end {
                            let extended =
                                core::slice::from_raw_parts(address as *const u8, length);
                            if checksum_ok(extended) {
                                return Some(address);
                            }
                        }
                    }
                } else {
                    return Some(address);
                }
            }
        }
        address = address.saturating_add(16);
    }
    None
}

/// Locate the RSDP: Extended BIOS Data Area first, then the BIOS ROM window.
///
/// The UEFI-provided RSDP is only visible to `kernel::acpi::init` through the
/// multiboot info, which this module does not receive, so a UEFI system whose
/// RSDP is not in these legacy locations falls back to port configuration.
unsafe fn find_rsdp() -> Option<usize> {
    let ebda = (core::ptr::read_unaligned(0x40E as *const u16) as usize) << 4;
    if (0x80000..0xA0000).contains(&ebda) {
        if let Some(rsdp) = scan_rsdp(ebda, ebda.saturating_add(1024)) {
            return Some(rsdp);
        }
    }
    scan_rsdp(0xE0000, 0x100000)
}

/// Validate an ACPI table header and checksum before trusting its payload.
/// Only addresses covered by the early identity map are dereferenced.
unsafe fn validated_table(address: usize, signature: &[u8; 4]) -> Option<&'static [u8]> {
    const MIN_ADDRESS: usize = 0x1000;
    const MAX_ADDRESS: usize = 0x1_0000_0000;
    const HEADER_SIZE: usize = 36;
    const MAX_TABLE_SIZE: usize = 64 * 1024;

    if address < MIN_ADDRESS || address.checked_add(HEADER_SIZE)? > MAX_ADDRESS {
        return None;
    }
    let header = core::slice::from_raw_parts(address as *const u8, HEADER_SIZE);
    if header.get(..4)? != signature {
        return None;
    }
    let length = u32::from_le_bytes(header.get(4..8)?.try_into().ok()?) as usize;
    if !(HEADER_SIZE..=MAX_TABLE_SIZE).contains(&length)
        || address.checked_add(length)? > MAX_ADDRESS
    {
        return None;
    }
    let table = core::slice::from_raw_parts(address as *const u8, length);
    if !checksum_ok(table) {
        return None;
    }
    Some(table)
}

unsafe fn scan_root_table(table: &[u8], entry_size: usize) -> Option<&'static [u8]> {
    const HEADER_SIZE: usize = 36;
    let payload = table.get(HEADER_SIZE..)?;
    for entry in payload.chunks_exact(entry_size) {
        let address = if entry_size == 8 {
            u64::from_le_bytes(entry.try_into().ok()?) as usize
        } else {
            u32::from_le_bytes(entry.try_into().ok()?) as usize
        };
        if let Some(mcfg) = validated_table(address, b"MCFG") {
            return Some(mcfg);
        }
    }
    None
}

/// Parse RSDP -> XSDT/RSDT -> MCFG table. ACPI tables live below 4 GiB, which
/// the early identity map covers.
unsafe fn find_mcfg_table() -> Option<&'static [u8]> {
    let rsdp = find_rsdp()?;
    let revision = *((rsdp + 15) as *const u8);
    if revision >= 2 {
        let xsdt_address = core::ptr::read_unaligned((rsdp + 24) as *const u64);
        if let Some(xsdt) = validated_table(xsdt_address as usize, b"XSDT") {
            if let Some(mcfg) = scan_root_table(xsdt, 8) {
                return Some(mcfg);
            }
        }
    }
    let rsdt_address = core::ptr::read_unaligned((rsdp + 16) as *const u32);
    let rsdt = validated_table(rsdt_address as usize, b"RSDT")?;
    scan_root_table(rsdt, 4)
}

/// Decode and validate one MCFG allocation entry (16 bytes):
/// base address (u64), PCI segment group (u16), start bus, end bus.
fn parse_ecam_entry(entry: &[u8]) -> Option<EcamWindow> {
    let base = u64::from_le_bytes(entry.get(0..8)?.try_into().ok()?);
    let segment = u16::from_le_bytes(entry.get(8..10)?.try_into().ok()?);
    let start_bus = *entry.get(10)?;
    let end_bus = *entry.get(11)?;

    // The ECAM base must be non-zero and 4 KiB aligned, and the bus range
    // must be ordered. A full bus range is at most 256 MiB.
    if base == 0 || base & 0xFFF != 0 || end_bus < start_bus {
        return None;
    }
    let size = (u64::from(end_bus) - u64::from(start_bus) + 1) * ECAM_BYTES_PER_BUS;
    let window_end = base.checked_add(size)?;
    if window_end > ECAM_MAX_PHYS {
        return None;
    }
    Some(EcamWindow {
        active: true,
        base,
        segment,
        start_bus,
        end_bus,
    })
}

/// Discover MCFG windows and map their ECAM apertures. Runs once from
/// [`init`]; configuration access before this falls back to CF8/CFC.
fn init_ecam() {
    if ECAM_DISCOVERED.load(Ordering::Acquire) {
        return;
    }

    let mut discovered = EcamState::EMPTY;
    if let Some(table) = unsafe { find_mcfg_table() } {
        const MCFG_HEADER_AND_RESERVED: usize = 36 + 8;
        if table.len() >= MCFG_HEADER_AND_RESERVED {
            for entry in table[MCFG_HEADER_AND_RESERVED..].chunks_exact(16) {
                if discovered.count >= MAX_ECAM_WINDOWS {
                    break;
                }
                let Some(window) = parse_ecam_entry(entry) else {
                    continue;
                };
                let Ok(size) = usize::try_from(window.size()) else {
                    continue;
                };
                if map_mmio_range(window.base, size).is_err() {
                    continue;
                }
                discovered.windows[discovered.count] = window;
                discovered.count += 1;
            }
        }
    }

    let count = discovered.count;
    for i in 0..count {
        let window = discovered.windows[i];
        crate::drivers::serial::print("PCI: ECAM window base=0x");
        crate::drivers::serial::print_hex_u64(window.base);
        crate::drivers::serial::print(" segment=");
        crate::drivers::serial::print_u64(u64::from(window.segment));
        crate::drivers::serial::print(" buses=");
        crate::drivers::serial::print_u64(u64::from(window.start_bus));
        crate::drivers::serial::print("-");
        crate::drivers::serial::print_u64(u64::from(window.end_bus));
        crate::drivers::serial::println("");
    }
    if count == 0 {
        crate::drivers::serial::println("PCI: using legacy CF8/CFC port configuration");
    } else {
        crate::drivers::serial::println("PCI: using ECAM (MMCONFIG) configuration");
    }
    *ECAM_STATE.lock() = discovered;
    ECAM_DISCOVERED.store(true, Ordering::Release);
}

pub fn init() {
    init_ecam();
    let mut state = PCI_STATE.lock();
    state.count = 0;

    crate::drivers::serial::println("PCI: Scanning PCI Bus hierarchy...");

    for bus in 0..=8 {
        for slot in 0..32 {
            let first_id = read_config_u32(bus, slot, 0, 0);
            if matches!(first_id as u16, 0 | 0xffff) {
                continue;
            }
            let header = read_config_u32(bus, slot, 0, 0x0c);
            let functions = if header & (1 << 23) != 0 { 8 } else { 1 };
            for func in 0..functions {
                let id = if func == 0 {
                    first_id
                } else {
                    read_config_u32(bus, slot, func, 0)
                };
                let vendor = id as u16;
                if vendor == 0xffff || vendor == 0 {
                    continue;
                }
                let device = (id >> 16) as u16;
                let reg8 = read_config_u32(bus, slot, func, 8);
                let class_id = ((reg8 >> 24) & 0xFF) as u8;
                let subclass_id = ((reg8 >> 16) & 0xFF) as u8;
                let prog_if = ((reg8 >> 8) & 0xFF) as u8;

                let bar0 = read_config_u32(bus, slot, func, 0x10);
                let bar1 = read_config_u32(bus, slot, func, 0x14);
                let bar2 = read_config_u32(bus, slot, func, 0x18);
                let bar3 = read_config_u32(bus, slot, func, 0x1C);
                let bar4 = read_config_u32(bus, slot, func, 0x20);
                let bar5 = read_config_u32(bus, slot, func, 0x24);
                let reg3c = read_config_u32(bus, slot, func, 0x3C);
                let irq_line = (reg3c & 0xFF) as u8;

                let detected = PciDevice {
                    bus,
                    slot,
                    func,
                    vendor_id: vendor,
                    device_id: device,
                    class_id,
                    subclass_id,
                    prog_if,
                    bar0,
                    bar1,
                    bar2,
                    bar3,
                    bar4,
                    bar5,
                    irq_line,
                };
                if state.count < state.devices.len() {
                    let idx = state.count;
                    state.devices[idx] = detected;
                    state.count += 1;
                }

                detected.print_inventory_line();
            }
        }
    }
}

pub fn for_each_device<F: FnMut(&PciDevice)>(mut f: F) {
    // Snapshot under lock, invoke callback unlocked: callbacks may
    // probe loadable drivers that call find_device (PCI_STATE) —
    // holding the lock across the callback self-deadlocks.
    let (snapshot, count) = {
        let state = PCI_STATE.lock();
        (state.devices, state.count)
    };
    for i in 0..count {
        f(&snapshot[i]);
    }
}

pub fn find_device(vendor: u16, device: u16) -> Option<PciDevice> {
    let state = PCI_STATE.lock();
    for i in 0..state.count {
        if state.devices[i].vendor_id == vendor && state.devices[i].device_id == device {
            return Some(state.devices[i]);
        }
    }
    None
}

/// Transitions a PCI device between D0 (active) and D3hot (low-power sleep)
/// using the PCI Power Management Capability (Capability ID 0x01).
pub fn set_power_state(bus: u8, slot: u8, func: u8, d_state: u8) -> Result<(), &'static str> {
    if d_state > 3 || d_state == 1 || d_state == 2 {
        return Err("Unsupported PCI power state (use D0=0 or D3hot=3)");
    }
    let id_dword = read_config_u32(bus, slot, func, 0x00);
    if (id_dword & 0xFFFF) == 0xFFFF {
        return Err("PCI device not present");
    }
    let status = (read_config_u32(bus, slot, func, 0x04) >> 16) as u16;
    if (status & (1 << 4)) == 0 {
        return Err("PCI device does not expose Capabilities List");
    }
    let mut cap_ptr = (read_config_u32(bus, slot, func, 0x34) & 0xFC) as u8;
    for _ in 0..48 {
        if cap_ptr < 0x40 || cap_ptr > 0xF8 {
            break;
        }
        let cap_dword = read_config_u32(bus, slot, func, cap_ptr);
        let cap_id = (cap_dword & 0xFF) as u8;
        if cap_id == 0x01 {
            let pmcsr_off = cap_ptr + 4;
            let pmcsr = read_config_u32(bus, slot, func, pmcsr_off);
            let next = (pmcsr & !0x0003) | u32::from(d_state & 0x03);
            write_config_u32(bus, slot, func, pmcsr_off, next);
            let readback = (read_config_u32(bus, slot, func, pmcsr_off) & 0x03) as u8;
            if readback != (d_state & 0x03) {
                write_config_u32(bus, slot, func, pmcsr_off, pmcsr);
                return Err("PCI device failed power-state transition");
            }
            return Ok(());
        }
        let next_ptr = ((cap_dword >> 8) & 0xFC) as u8;
        if next_ptr == cap_ptr {
            break;
        }
        cap_ptr = next_ptr;
    }
    Err("PCI Power Management capability not found")
}
