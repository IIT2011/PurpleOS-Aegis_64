//! Intel 6300ESB watchdog timer driver.
//!
//! Hardware reference: Intel 6300ESB I/O Controller Hub datasheet (document
//! 300641) as implemented by Linux `drivers/watchdog/i6300esb.c` and QEMU's
//! `hw/watchdog/wdt_i6300esb.c` (`-device i6300esb`, PCI 8086:25AB).
//!
//! BAR0 is a 16-byte MMIO window holding the two stage preload registers, the
//! general interrupt status register and the reload/unlock register. The
//! counter enable, lock and clock-scale bits live in PCI configuration space
//! (0x60 config, 0x68 lock), not in BAR0. The counter has two stages: stage 1
//! expires first (interrupt) and stage 2 expires second (chip reset).
//!
//! `init` deliberately leaves the reset stage disarmed so a bug cannot
//! reboot the machine; callers opt in with `enable_reset_stage`.

use crate::arch::x86_64::io::{inb, inw, outb, outl, outw};
use crate::drivers::{pci, purple_detect, serial};
use crate::mm::vmm::map_mmio_range;
use crate::sync::Spinlock;
use core::sync::atomic::{AtomicBool, Ordering};

// PCI identity.
const ESB_VENDOR_ID: u16 = 0x8086;
const ESB_DEVICE_ID: u16 = 0x25ab;

// PCI configuration registers.
const ESB_CONFIG_REG: u8 = 0x60;
const ESB_LOCK_REG: u8 = 0x68;

// BAR0 memory-mapped registers (the window is 0x10 bytes).
const ESB_MMIO_SIZE: usize = 0x10;
const ESB_TIMER1_REG: usize = 0x00;
const ESB_TIMER2_REG: usize = 0x04;
const ESB_GINTSR_REG: usize = 0x08;
const ESB_RELOAD_REG: usize = 0x0c;

// Register width/offset table used to validate the MMIO window at probe.
const ESB_MMIO_LAYOUT: [(usize, usize); 4] = [
    (ESB_TIMER1_REG, 4),
    (ESB_TIMER2_REG, 4),
    (ESB_GINTSR_REG, 4),
    (ESB_RELOAD_REG, 2),
];

// Reload register bits.
const ESB_WDT_RELOAD: u16 = 1 << 8;
const ESB_WDT_TIMEOUT: u16 = 1 << 9;

// Unlock magic: write 0x80 then 0x86 to the reload register; the next write
// to a timer or reload register is then honoured.
const ESB_UNLOCK1: u16 = 0x80;
const ESB_UNLOCK2: u16 = 0x86;

// Lock register (PCI config 0x68) bits.
const ESB_WDT_FUNC: u8 = 1 << 2;
const ESB_WDT_ENABLE: u8 = 1 << 1;
const ESB_WDT_LOCK: u8 = 1 << 0;

// Config register (PCI config 0x60) bits.
const ESB_WDT_REBOOT_DISABLE: u16 = 1 << 5;
const ESB_WDT_FREQ_1MHZ: u16 = 1 << 2;
const ESB_WDT_INTTYPE_MASK: u16 = 0x3;
const ESB_WDT_INTTYPE_DISABLED: u16 = 0x3;

// The timer preload registers are 20 bits wide on the modelled hardware.
const ESB_TIMER_MASK: u32 = 0x000f_ffff;
// At the default 1 kHz clock one second is nominally 1000 counts.
const ESB_COUNTS_PER_SECOND: u32 = 1000;
const ESB_MAX_TIMEOUT_SECS: u32 = ESB_TIMER_MASK / ESB_COUNTS_PER_SECOND;
const NS_PER_SECOND: u64 = 1_000_000_000;

// PCI configuration mechanism #1 ports.
const PCI_CONFIG_ADDRESS: u16 = 0xcf8;
const PCI_CONFIG_DATA: u16 = 0xcfc;

struct WatchdogState {
    base: u64,
    bus: u8,
    slot: u8,
    func: u8,
    timeout_secs: u32,
    last_kick_ns: u64,
    reset_armed: bool,
}

impl WatchdogState {
    const fn new() -> Self {
        Self {
            base: 0,
            bus: 0,
            slot: 0,
            func: 0,
            timeout_secs: 0,
            last_kick_ns: 0,
            reset_armed: false,
        }
    }
}

static INIT_LOCK: Spinlock<()> = Spinlock::new(());
static STATE: Spinlock<WatchdogState> = Spinlock::new(WatchdogState::new());
static AVAILABLE: AtomicBool = AtomicBool::new(false);

#[inline]
fn mmio_ptr32(base: u64, offset: usize) -> Option<*mut u32> {
    if offset % 4 != 0 || offset.checked_add(4)? > ESB_MMIO_SIZE {
        return None;
    }
    let address = base.checked_add(offset as u64)?;
    Some(address as *mut u32)
}

#[inline]
fn mmio_ptr16(base: u64, offset: usize) -> Option<*mut u16> {
    if offset % 2 != 0 || offset.checked_add(2)? > ESB_MMIO_SIZE {
        return None;
    }
    let address = base.checked_add(offset as u64)?;
    Some(address as *mut u16)
}

fn write32(base: u64, offset: usize, value: u32) -> bool {
    match mmio_ptr32(base, offset) {
        Some(ptr) => {
            // SAFETY: the pointer was range-checked against the mapped BAR0 window.
            unsafe { core::ptr::write_volatile(ptr, value) };
            true
        }
        None => false,
    }
}

fn read16(base: u64, offset: usize) -> Option<u16> {
    let ptr = mmio_ptr16(base, offset)?;
    // SAFETY: the pointer was range-checked against the mapped BAR0 window.
    Some(unsafe { core::ptr::read_volatile(ptr) })
}

fn write16(base: u64, offset: usize, value: u16) -> bool {
    match mmio_ptr16(base, offset) {
        Some(ptr) => {
            // SAFETY: the pointer was range-checked against the mapped BAR0 window.
            unsafe { core::ptr::write_volatile(ptr, value) };
            true
        }
        None => false,
    }
}

fn layout_valid() -> bool {
    ESB_MMIO_LAYOUT.iter().all(|&(offset, width)| {
        width != 0
            && offset % width == 0
            && offset
                .checked_add(width)
                .is_some_and(|end| end <= ESB_MMIO_SIZE)
    })
}

#[inline]
fn config_address(bus: u8, slot: u8, func: u8, offset: u8) -> u32 {
    ((bus as u32) << 16)
        | ((slot as u32) << 11)
        | ((func as u32) << 8)
        | ((offset as u32) & 0xfc)
        | 0x8000_0000
}

fn config_read_u16(bus: u8, slot: u8, func: u8, offset: u8) -> u16 {
    unsafe {
        outl(PCI_CONFIG_ADDRESS, config_address(bus, slot, func, offset));
        inw(PCI_CONFIG_DATA + (offset as u16 & 0x2))
    }
}

fn config_write_u16(bus: u8, slot: u8, func: u8, offset: u8, value: u16) {
    unsafe {
        outl(PCI_CONFIG_ADDRESS, config_address(bus, slot, func, offset));
        outw(PCI_CONFIG_DATA + (offset as u16 & 0x2), value);
    }
}

fn config_read_u8(bus: u8, slot: u8, func: u8, offset: u8) -> u8 {
    unsafe {
        outl(PCI_CONFIG_ADDRESS, config_address(bus, slot, func, offset));
        inb(PCI_CONFIG_DATA + (offset as u16 & 0x3))
    }
}

fn config_write_u8(bus: u8, slot: u8, func: u8, offset: u8, value: u8) {
    unsafe {
        outl(PCI_CONFIG_ADDRESS, config_address(bus, slot, func, offset));
        outb(PCI_CONFIG_DATA + (offset as u16 & 0x3), value);
    }
}

/// Perform the documented 0x80/0x86 unlock sequence on the reload register.
fn unlock(base: u64) -> bool {
    write16(base, ESB_RELOAD_REG, ESB_UNLOCK1) && write16(base, ESB_RELOAD_REG, ESB_UNLOCK2)
}

/// Program one stage preload register after unlocking the protected window.
fn program_timer(base: u64, offset: usize, counts: u32) -> bool {
    unlock(base) && write32(base, offset, counts & ESB_TIMER_MASK)
}

/// Restart stage 1 from its preload ("ping" the watchdog).
fn ping(base: u64) -> bool {
    unlock(base) && write16(base, ESB_RELOAD_REG, ESB_WDT_RELOAD)
}

/// Clear a latched stage timeout and restart the counter.
fn clear_timeout(base: u64) -> bool {
    unlock(base) && write16(base, ESB_RELOAD_REG, ESB_WDT_RELOAD | ESB_WDT_TIMEOUT)
}

/// Probe and initialize the 6300ESB watchdog. Idempotent; returns whether the
/// device is ready. The reset stage is left disarmed.
pub fn init(timeout_secs: u32) -> bool {
    let _guard = INIT_LOCK.lock();
    if AVAILABLE.load(Ordering::Acquire) {
        return true;
    }
    if !layout_valid() {
        serial::println("Watchdog: 6300ESB register layout invalid");
        return false;
    }
    let Some(device) = pci::find_device(ESB_VENDOR_ID, ESB_DEVICE_ID) else {
        return false;
    };
    let base = device.bar_addr_64(0);
    if base == 0
        || (device.bar0 & 0x1) != 0
        || (base & 0xf) != 0
        || base.checked_add(ESB_MMIO_SIZE as u64).is_none()
    {
        serial::println("Watchdog: 6300ESB BAR0 is not a valid MMIO window");
        return false;
    }
    if let Err(reason) = map_mmio_range(base, ESB_MMIO_SIZE) {
        serial::print("Watchdog: cannot map MMIO: ");
        serial::println(reason);
        return false;
    }
    pci::enable_bus_mastering(device.bus, device.slot, device.func);

    let secs = timeout_secs.clamp(1, ESB_MAX_TIMEOUT_SECS);
    let counts = secs.saturating_mul(ESB_COUNTS_PER_SECOND) & ESB_TIMER_MASK;

    let lock = config_read_u8(device.bus, device.slot, device.func, ESB_LOCK_REG);
    let already_enabled = (lock & ESB_WDT_ENABLE) != 0;
    let locked = (lock & ESB_WDT_LOCK) != 0;
    if locked && !already_enabled {
        serial::println("Watchdog: 6300ESB is locked and disabled, cannot enable");
        return false;
    }

    // Select the 1 kHz clock, disable the stage-1 interrupt (no handler is
    // registered here) and disable the reset output before starting anything.
    let config = config_read_u16(device.bus, device.slot, device.func, ESB_CONFIG_REG);
    let disarmed_config = (config & !(ESB_WDT_FREQ_1MHZ | ESB_WDT_INTTYPE_MASK))
        | ESB_WDT_REBOOT_DISABLE
        | ESB_WDT_INTTYPE_DISABLED;
    if disarmed_config != config {
        config_write_u16(
            device.bus,
            device.slot,
            device.func,
            ESB_CONFIG_REG,
            disarmed_config,
        );
    }
    let reset_disarmed = (config_read_u16(device.bus, device.slot, device.func, ESB_CONFIG_REG)
        & ESB_WDT_REBOOT_DISABLE)
        != 0;
    if !reset_disarmed && !already_enabled {
        serial::println("Watchdog: 6300ESB reset stage cannot be disarmed, not enabling");
        return false;
    }

    if !program_timer(base, ESB_TIMER1_REG, counts)
        || !program_timer(base, ESB_TIMER2_REG, counts)
        || !clear_timeout(base)
    {
        serial::println("Watchdog: 6300ESB timer programming failed");
        return false;
    }

    if !already_enabled {
        let new_lock = (lock & (ESB_WDT_FUNC | ESB_WDT_LOCK)) | ESB_WDT_ENABLE;
        config_write_u8(device.bus, device.slot, device.func, ESB_LOCK_REG, new_lock);
        if (config_read_u8(device.bus, device.slot, device.func, ESB_LOCK_REG) & ESB_WDT_ENABLE)
            == 0
        {
            serial::println("Watchdog: 6300ESB failed to enable the counter");
            return false;
        }
    }
    if !ping(base) {
        serial::println("Watchdog: 6300ESB reload failed");
        return false;
    }

    {
        let mut state = STATE.lock();
        state.base = base;
        state.bus = device.bus;
        state.slot = device.slot;
        state.func = device.func;
        state.timeout_secs = secs;
        state.last_kick_ns = crate::drivers::pit::monotonic_nanos();
        state.reset_armed = !reset_disarmed;
    }
    AVAILABLE.store(true, Ordering::Release);

    let _ = purple_detect::register(
        purple_detect::DeviceCategory::Timer,
        "WDT",
        "Intel",
        "6300ESB Watchdog Timer",
        "PCI",
        base,
        device.irq_line,
        purple_detect::DeviceState::Active,
    );

    serial::print("Watchdog: Intel 6300ESB online at 0x");
    serial::print_hex_u64(base);
    serial::print(", stage 1 timeout ");
    serial::print_u64(secs as u64);
    serial::print("s, reset stage ");
    serial::println(if reset_disarmed { "disarmed" } else { "active" });
    true
}

pub fn is_available() -> bool {
    AVAILABLE.load(Ordering::Acquire)
}

/// Restart the watchdog countdown. Safe to call before `init` or from IRQ
/// context (the state spinlock saves and restores interrupt flags).
pub fn kick() {
    let now = crate::drivers::pit::monotonic_nanos();
    let mut state = STATE.lock();
    if state.base == 0 {
        return;
    }
    if ping(state.base) {
        state.last_kick_ns = now;
    }
}

/// Seconds until the next deadline: the stage-1 expiry when the reset stage is
/// disarmed, or the reset expiry when it is armed. Software-tracked because
/// the 6300ESB does not expose a readable current count.
pub fn remaining_seconds() -> u32 {
    let state = STATE.lock();
    if state.base == 0 || state.timeout_secs == 0 {
        return 0;
    }
    if let Some(reload) = read16(state.base, ESB_RELOAD_REG) {
        if reload & ESB_WDT_TIMEOUT != 0 {
            return 0;
        }
    }
    let stages = if state.reset_armed { 2 } else { 1 };
    let deadline_ns = state.timeout_secs as u64 * stages * NS_PER_SECOND;
    let elapsed_ns = crate::drivers::pit::monotonic_nanos().saturating_sub(state.last_kick_ns);
    if elapsed_ns >= deadline_ns {
        return 0;
    }
    let remaining_ns = deadline_ns - elapsed_ns;
    let secs = remaining_ns
        .saturating_add(NS_PER_SECOND - 1)
        .checked_div(NS_PER_SECOND)
        .unwrap_or(0);
    secs.min(u32::MAX as u64) as u32
}

/// Arm the second stage so an expired watchdog resets the machine. Explicit
/// opt-in only: `init` leaves it disarmed. Returns whether the reset output is
/// now enabled.
pub fn enable_reset_stage() -> bool {
    let mut state = STATE.lock();
    if state.base == 0 {
        return false;
    }
    let config = config_read_u16(state.bus, state.slot, state.func, ESB_CONFIG_REG);
    if (config & ESB_WDT_REBOOT_DISABLE) != 0 {
        config_write_u16(
            state.bus,
            state.slot,
            state.func,
            ESB_CONFIG_REG,
            config & !ESB_WDT_REBOOT_DISABLE,
        );
    }
    let reset_enabled = (config_read_u16(state.bus, state.slot, state.func, ESB_CONFIG_REG)
        & ESB_WDT_REBOOT_DISABLE)
        == 0;
    if !reset_enabled {
        return false;
    }
    if !ping(state.base) {
        return false;
    }
    state.reset_armed = true;
    state.last_kick_ns = crate::drivers::pit::monotonic_nanos();
    true
}
