//! IA-PC High Precision Event Timer (HPET) driver.
//!
//! The HPET register block is located through the ACPI HPET table (signature
//! `HPET`). Its Generic Address Structure supplies the memory-mapped base
//! address; this module validates the RSDP/RSDT/XSDT chain itself because the
//! kernel ACPI helper only publishes MADT information.
//!
//! This driver deliberately does not take over the scheduler tick source.
//! It exposes the free-running main counter and a small comparator allocator
//! so the timer subsystem can decide whether and how to use HPET.

use crate::mm::vmm::map_mmio_range;
use crate::sync::Spinlock;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

// HPET register block layout (Intel HPET specification, revision 1.0a).
// The block is 1 KiB; all registers are little-endian.
const HPET_MMIO_SIZE: usize = 0x400;
const HPET_GCAP_ID: usize = 0x000;
const HPET_GEN_CONF: usize = 0x010;
const HPET_GEN_INT_STATUS: usize = 0x020;
const HPET_MAIN_COUNTER: usize = 0x0F0;
const HPET_TIMER_BASE: usize = 0x100;
const HPET_TIMER_STRIDE: usize = 0x020;
const HPET_TIMER_CONF_CAP: usize = 0x000;
const HPET_TIMER_COMPARATOR: usize = 0x008;

// General Capabilities and ID register fields.
const GCAP_NUM_TIMERS_MASK: u64 = 0x1F << 8;
const GCAP_NUM_TIMERS_SHIFT: u32 = 8;
const GCAP_COUNTER_64: u64 = 1 << 13;

// General Configuration register fields.
const GEN_CONF_ENABLE: u64 = 1 << 0;

// Timer n Configuration and Capability register fields.
const TN_INT_ENABLE: u64 = 1 << 2;
const TN_TYPE_PERIODIC: u64 = 1 << 3;
const TN_SIZE_CAP: u64 = 1 << 5;
const TN_VAL_SET: u64 = 1 << 6;
const TN_32BIT_MODE: u64 = 1 << 8;

const FS_PER_SECOND: u64 = 1_000_000_000_000_000;
const FS_PER_NS: u128 = 1_000_000;
/// A 1 KiB register window holds 24 comparator blocks (0x100..0x400).
const MAX_TIMERS_IN_BLOCK: u32 = ((HPET_MMIO_SIZE - HPET_TIMER_BASE) / HPET_TIMER_STRIDE) as u32;

static INIT_LOCK: Spinlock<()> = Spinlock::new(());
static HPET_BASE: AtomicU64 = AtomicU64::new(0);
static HPET_PERIOD_FS: AtomicU32 = AtomicU32::new(0);
static HPET_TIMER_COUNT: AtomicU32 = AtomicU32::new(0);
static HPET_COUNTER_64: AtomicBool = AtomicBool::new(false);
static HPET_EPOCH_NS: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy)]
struct ComparatorState {
    /// One bit per timer comparator currently handed out by `one_shot`.
    used: u32,
}

static COMPARATORS: Spinlock<ComparatorState> = Spinlock::new(ComparatorState { used: 0 });

#[inline]
unsafe fn read32(address: usize) -> u32 {
    core::ptr::read_volatile(address as *const u32)
}

#[inline]
unsafe fn write32(address: usize, value: u32) {
    core::ptr::write_volatile(address as *mut u32, value);
}

#[inline]
unsafe fn read64(address: usize) -> u64 {
    core::ptr::read_volatile(address as *const u64)
}

#[inline]
unsafe fn write64(address: usize, value: u64) {
    core::ptr::write_volatile(address as *mut u64, value);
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
        if let Some(hpet) = validated_table(address, b"HPET") {
            return Some(hpet);
        }
    }
    None
}

/// Parse RSDP -> XSDT/RSDT -> HPET table. ACPI tables live below 4 GiB, which
/// the early identity map covers.
unsafe fn find_hpet_table() -> Option<&'static [u8]> {
    let rsdp = find_rsdp()?;
    let revision = *((rsdp + 15) as *const u8);
    if revision >= 2 {
        let xsdt_address = core::ptr::read_unaligned((rsdp + 24) as *const u64);
        if let Some(xsdt) = validated_table(xsdt_address as usize, b"XSDT") {
            if let Some(hpet) = scan_root_table(xsdt, 8) {
                return Some(hpet);
            }
        }
    }
    let rsdt_address = core::ptr::read_unaligned((rsdp + 16) as *const u32);
    let rsdt = validated_table(rsdt_address as usize, b"RSDT")?;
    scan_root_table(rsdt, 4)
}

/// Extract the HPET memory-mapped base from the ACPI table's Generic Address
/// Structure (offset 40, address at offset 44 for a 12-byte GAS).
unsafe fn discover_base() -> Option<u64> {
    const HPET_TABLE_MIN_LEN: usize = 56;
    const GAS_ADDRESS_SPACE: usize = 40;
    const GAS_BIT_OFFSET: usize = 42;
    const GAS_ADDRESS: usize = 44;

    let table = find_hpet_table()?;
    if table.len() < HPET_TABLE_MIN_LEN {
        return None;
    }
    // Only system-memory address space is supported; bit offset must be zero
    // because the GAS address then names the first HPET register directly.
    if *table.get(GAS_ADDRESS_SPACE)? != 0 || *table.get(GAS_BIT_OFFSET)? != 0 {
        return None;
    }
    let base = u64::from_le_bytes(table.get(GAS_ADDRESS..GAS_ADDRESS + 8)?.try_into().ok()?);
    // 8-byte alignment is required for the 32/64-bit register accesses.
    if base == 0 || base & 0x7 != 0 || base.checked_add(HPET_MMIO_SIZE as u64).is_none() {
        return None;
    }
    Some(base)
}

#[inline]
fn counter_64() -> bool {
    HPET_COUNTER_64.load(Ordering::Relaxed)
}

/// Discover, map and start the HPET main counter. Returns false when no usable
/// HPET is present (the caller keeps whatever tick source it already had).
pub fn init() -> bool {
    let _guard = INIT_LOCK.lock();
    if HPET_BASE.load(Ordering::Acquire) != 0 {
        return true;
    }

    let base = match unsafe { discover_base() } {
        Some(base) => base,
        None => {
            crate::drivers::serial::println("HPET: ACPI HPET table not found");
            return false;
        }
    };

    if let Err(reason) = map_mmio_range(base, HPET_MMIO_SIZE) {
        crate::drivers::serial::print("HPET: cannot map MMIO: ");
        crate::drivers::serial::println(reason);
        return false;
    }

    let gcap = unsafe { read64(base as usize + HPET_GCAP_ID) };
    let period_fs = (gcap >> 32) as u32;
    let timers = ((((gcap & GCAP_NUM_TIMERS_MASK) >> GCAP_NUM_TIMERS_SHIFT) as u32) + 1)
        .min(MAX_TIMERS_IN_BLOCK);
    let wide = (gcap & GCAP_COUNTER_64) != 0;
    if period_fs == 0 {
        crate::drivers::serial::println("HPET: invalid zero clock period");
        return false;
    }

    unsafe {
        let config = read64(base as usize + HPET_GEN_CONF);
        // Stop the counter before resetting it; preserve legacy routing so we
        // never silently disable the PIT that may still be the tick source.
        write64(base as usize + HPET_GEN_CONF, config & !GEN_CONF_ENABLE);
        if wide {
            write64(base as usize + HPET_MAIN_COUNTER, 0);
        } else {
            write32(base as usize + HPET_MAIN_COUNTER, 0);
        }
        // Quiesce every comparator before the counter starts so firmware-left
        // interrupt enables cannot fire a stale legacy IRQ.
        for timer in 0..timers {
            let register = base as usize + HPET_TIMER_BASE + timer as usize * HPET_TIMER_STRIDE;
            let timer_config = read64(register + HPET_TIMER_CONF_CAP);
            write64(
                register + HPET_TIMER_CONF_CAP,
                timer_config & !(TN_INT_ENABLE | TN_TYPE_PERIODIC),
            );
        }
        // `timers` is clamped to 1..=24, so the shift is always defined.
        write64(base as usize + HPET_GEN_INT_STATUS, (1u64 << timers) - 1);
        write64(base as usize + HPET_GEN_CONF, config | GEN_CONF_ENABLE);
    }

    HPET_PERIOD_FS.store(period_fs, Ordering::Relaxed);
    HPET_TIMER_COUNT.store(timers, Ordering::Relaxed);
    HPET_COUNTER_64.store(wide, Ordering::Relaxed);
    HPET_EPOCH_NS.store(crate::drivers::pit::monotonic_nanos(), Ordering::Relaxed);
    HPET_BASE.store(base, Ordering::Release);

    crate::drivers::serial::print("HPET: initialized at 0x");
    crate::drivers::serial::print_hex_u64(base);
    crate::drivers::serial::print(", period=");
    crate::drivers::serial::print_u64(period_fs as u64);
    crate::drivers::serial::print(" fs, ");
    crate::drivers::serial::print_u64(timers as u64);
    crate::drivers::serial::print(" comparators, ");
    crate::drivers::serial::print_u64(counter_hz());
    crate::drivers::serial::print(" Hz, ");
    crate::drivers::serial::println(if wide { "64-bit" } else { "32-bit" });
    true
}

pub fn is_available() -> bool {
    HPET_BASE.load(Ordering::Acquire) != 0
}

/// Main counter frequency in Hz (0 when the HPET is unavailable).
pub fn counter_hz() -> u64 {
    let period_fs = HPET_PERIOD_FS.load(Ordering::Relaxed) as u64;
    if period_fs == 0 {
        0
    } else {
        FS_PER_SECOND / period_fs
    }
}

/// Current main counter value (0 when the HPET is unavailable).
pub fn read_counter() -> u64 {
    let base = HPET_BASE.load(Ordering::Acquire);
    if base == 0 {
        return 0;
    }
    unsafe {
        if counter_64() {
            read64(base as usize + HPET_MAIN_COUNTER)
        } else {
            read32(base as usize + HPET_MAIN_COUNTER) as u64
        }
    }
}

/// Nanoseconds since boot, aligned with the PIT monotonic clock at the moment
/// HPET was started. On a 32-bit counter this wraps with the hardware counter.
pub fn ns_since_boot() -> u64 {
    let period_fs = HPET_PERIOD_FS.load(Ordering::Relaxed) as u128;
    let epoch = HPET_EPOCH_NS.load(Ordering::Relaxed);
    if period_fs == 0 {
        return epoch;
    }
    let elapsed = (read_counter() as u128).saturating_mul(period_fs) / FS_PER_NS;
    let elapsed = elapsed.min(u64::MAX as u128) as u64;
    epoch.saturating_add(elapsed)
}

/// Program a free one-shot comparator for `delay_ns` from now and return its
/// index. The comparator is armed for polling: its interrupt-enable bit is
/// left clear so this driver never steals a legacy IRQ from the PIT. Callers
/// that want an interrupt configure routing and enable it themselves, then
/// release the comparator with `release_comparator`.
pub fn one_shot(delay_ns: u64) -> Option<u8> {
    let base = HPET_BASE.load(Ordering::Acquire);
    let period_fs = HPET_PERIOD_FS.load(Ordering::Relaxed) as u128;
    if base == 0 || period_fs == 0 {
        return None;
    }
    let timer_count = HPET_TIMER_COUNT
        .load(Ordering::Relaxed)
        .min(MAX_TIMERS_IN_BLOCK);
    if timer_count == 0 {
        return None;
    }

    let index = {
        let mut state = COMPARATORS.lock();
        let index = (0..timer_count).find(|&index| state.used & (1u32 << index) == 0)?;
        state.used |= 1u32 << index;
        index
    };

    let register = base as usize + HPET_TIMER_BASE + index as usize * HPET_TIMER_STRIDE;
    let ticks = ((delay_ns as u128).saturating_mul(FS_PER_NS) / period_fs)
        .max(1)
        .min(u64::MAX as u128) as u64;

    unsafe {
        let config = read64(register + HPET_TIMER_CONF_CAP);
        // Quiesce the comparator, force one-shot mode and clear the stale
        // status bit before changing the comparator value.
        let mut updated = config & !(TN_INT_ENABLE | TN_TYPE_PERIODIC | TN_VAL_SET);
        if (config & TN_SIZE_CAP) != 0 {
            updated &= !TN_32BIT_MODE;
        }
        write64(register + HPET_TIMER_CONF_CAP, updated);
        write64(base as usize + HPET_GEN_INT_STATUS, 1u64 << index);

        let mut target = read_counter().wrapping_add(ticks);
        if !counter_64() {
            // The main counter only drives the low 32 comparator bits.
            target &= u32::MAX as u64;
        }
        if (config & TN_SIZE_CAP) != 0 {
            write64(register + HPET_TIMER_COMPARATOR, target);
        } else {
            write32(register + HPET_TIMER_COMPARATOR, target as u32);
        }
    }

    Some(index as u8)
}

/// Return a comparator previously handed out by `one_shot`.
pub fn release_comparator(index: u8) {
    let index = index as u32;
    let timer_count = HPET_TIMER_COUNT
        .load(Ordering::Relaxed)
        .min(MAX_TIMERS_IN_BLOCK);
    if index >= timer_count {
        return;
    }
    let base = HPET_BASE.load(Ordering::Acquire);
    if base != 0 {
        let register = base as usize + HPET_TIMER_BASE + index as usize * HPET_TIMER_STRIDE;
        unsafe {
            let config = read64(register + HPET_TIMER_CONF_CAP);
            write64(
                register + HPET_TIMER_CONF_CAP,
                config & !(TN_INT_ENABLE | TN_TYPE_PERIODIC),
            );
            write64(base as usize + HPET_GEN_INT_STATUS, 1u64 << index);
        }
    }
    let mut state = COMPARATORS.lock();
    state.used &= !(1u32 << index);
}

/// Pending comparator interrupt bits (one bit per timer).
pub fn irq_status() -> u32 {
    let base = HPET_BASE.load(Ordering::Acquire);
    if base == 0 {
        return 0;
    }
    unsafe { read32(base as usize + HPET_GEN_INT_STATUS) }
}

/// Acknowledge every pending comparator interrupt bit.
pub fn clear_irq() {
    let base = HPET_BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let pending = irq_status();
    if pending != 0 {
        unsafe { write32(base as usize + HPET_GEN_INT_STATUS, pending) };
    }
}
