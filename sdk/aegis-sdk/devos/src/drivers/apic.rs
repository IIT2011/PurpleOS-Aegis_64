use crate::arch::x86_64::cpu::{rdmsr, wrmsr};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

const IA32_APIC_BASE_MSR: u32 = 0x1B;
const LAPIC_DEFAULT_PHYS: u64 = 0xFEE00000;

pub const LAPIC_ID: u32 = 0x020;
pub const LAPIC_VER: u32 = 0x030;
pub const LAPIC_TPR: u32 = 0x080;
pub const LAPIC_EOI: u32 = 0x0B0;
pub const LAPIC_SVR: u32 = 0x0F0;
pub const LAPIC_ESR: u32 = 0x280;
pub const LAPIC_ICR_LOW: u32 = 0x300;
pub const LAPIC_ICR_HIGH: u32 = 0x310;
pub const LAPIC_LVT_TIMER: u32 = 0x320;
pub const LAPIC_LVT_LINT0: u32 = 0x350;
pub const LAPIC_LVT_LINT1: u32 = 0x360;
pub const LAPIC_TIMER_INIT: u32 = 0x380;
pub const LAPIC_TIMER_CURR: u32 = 0x390;
pub const LAPIC_TIMER_DIV: u32 = 0x3E0;

pub const ICR_DELIV_FIXED: u32 = 0 << 8;
pub const ICR_DELIV_INIT: u32 = 5 << 8;
pub const ICR_DELIV_STARTUP: u32 = 6 << 8;
pub const ICR_TRIGGER_EDGE: u32 = 0 << 15;
pub const ICR_LEVEL_ASSERT: u32 = 1 << 14;
pub const ICR_DEST_PHYSICAL: u32 = 0 << 11;
pub const ICR_DEST_ALL_EXC_SELF: u32 = 3 << 18;

static LAPIC_BASE: AtomicU64 = AtomicU64::new(LAPIC_DEFAULT_PHYS);

#[inline]
pub unsafe fn read_reg(reg: u32) -> u32 {
    let base = LAPIC_BASE.load(Ordering::Relaxed);
    let ptr = (base + reg as u64) as *const u32;
    core::ptr::read_volatile(ptr)
}

#[inline]
pub unsafe fn write_reg(reg: u32, val: u32) {
    let base = LAPIC_BASE.load(Ordering::Relaxed);
    let ptr = (base + reg as u64) as *mut u32;
    core::ptr::write_volatile(ptr, val);
}

pub fn init(base_phys: u64) -> Result<(), &'static str> {
    unsafe {
        let base = if base_phys != 0 {
            base_phys
        } else {
            LAPIC_DEFAULT_PHYS
        };
        // The LAPIC MMIO window is accessed raw: it must be a non-zero,
        // 4 KiB-aligned physical address with room for the register page.
        if base == 0 || (base & 0xFFF) != 0 || base.checked_add(0x400).is_none() {
            return Err("Invalid LAPIC MMIO base");
        }
        LAPIC_BASE.store(base, Ordering::SeqCst);

        // Enable APIC via MSR (bit 11). Bits 12+ are the base address field:
        // strip the old base and preserve the low flag bits (e.g. BSP bit 8).
        let msr = rdmsr(IA32_APIC_BASE_MSR);
        let new_msr = (msr & 0xFFF) | (base & 0x000F_FFFF_F000) | (1 << 11);
        wrmsr(IA32_APIC_BASE_MSR, new_msr);

        // Enable spurious interrupt vector (Spurious vector = 0xFF, APIC Software Enable = bit 8)
        write_reg(LAPIC_SVR, 0x1FF);

        // Clear task priority register to accept all interrupts
        write_reg(LAPIC_TPR, 0);

        // Configure LVT LINT0 to ExtINT mode (0x700): Routes legacy 8259 PIC interrupts to the CPU
        write_reg(LAPIC_LVT_LINT0, 0x00000700);

        // Configure LVT LINT1 to NMI mode (0x400)
        write_reg(LAPIC_LVT_LINT1, 0x00000400);

        crate::drivers::serial::print("Local APIC Initialized: Base=0x");
        crate::drivers::serial::print_hex(base);
        crate::drivers::serial::println("");

        // Calibrate APIC timer against PIT Channel 2
        calibrate_timer();
    }
    Ok(())
}

static APIC_TICKS_PER_10MS: AtomicU32 = AtomicU32::new(100000);

fn on_apic_timer(_frame: &mut crate::arch::x86_64::idt::InterruptFrame) {
    // Feed the same tick counter the PIT used, so get_ticks()/timekeeping
    // remain monotonic across the switch to the LAPIC timer.
    crate::drivers::pit::notify_tick();
}

pub fn calibrate_timer() -> u32 {
    unsafe {
        // Divide by 16 (0x03)
        write_reg(LAPIC_TIMER_DIV, 0x03);

        // Mask timer during calibration (bit 16 = 1)
        write_reg(LAPIC_LVT_TIMER, (1 << 16) | 48);

        // Load maximum count
        write_reg(LAPIC_TIMER_INIT, 0xFFFFFFFF);

        // Prefer HPET for the 10 ms gate on real hardware; fall back to PIT Channel 2.
        let used_hpet = if crate::drivers::hpet::is_available() {
            let start_ns = crate::drivers::hpet::ns_since_boot();
            let mut spins = 0u64;
            while crate::drivers::hpet::ns_since_boot().saturating_sub(start_ns) < 10_000_000 {
                core::hint::spin_loop();
                spins += 1;
                if spins > 200_000_000 {
                    break;
                }
            }
            crate::drivers::hpet::ns_since_boot().saturating_sub(start_ns) >= 10_000_000
        } else {
            false
        };
        if !used_hpet {
            write_reg(LAPIC_TIMER_INIT, 0xFFFFFFFF);
            crate::drivers::pit::delay_ms(10);
        }

        let curr = read_reg(LAPIC_TIMER_CURR);
        let ticks_10ms = 0xFFFFFFFFu32.saturating_sub(curr);
        let calibrated = ticks_10ms > 1000;

        let ticks = if calibrated { ticks_10ms } else { 100000 };
        APIC_TICKS_PER_10MS.store(ticks, Ordering::SeqCst);

        // Register IDT handler for vector 48
        crate::arch::x86_64::idt::register_handler(48, on_apic_timer);

        if calibrated {
            // Set Periodic mode (bit 17 = 1) on Vector 48
            write_reg(LAPIC_LVT_TIMER, (1 << 17) | 48);
            write_reg(LAPIC_TIMER_INIT, ticks);

            // The BSP LAPIC timer is now the single tick source: mask PIT
            // IRQ0 so it no longer double-counts ticks. delay_us()/calibration
            // use PIT channel 2 directly and are unaffected.
            crate::arch::x86_64::pic::set_mask(0);
        } else {
            // Calibration failed: keep the PIT as the authoritative tick
            // source and leave this LAPIC timer masked.
            write_reg(LAPIC_LVT_TIMER, (1 << 16) | 48);
        }

        if used_hpet {
            crate::drivers::serial::print("Local APIC Timer: Calibrated via HPET (");
        } else {
            crate::drivers::serial::print("Local APIC Timer: Calibrated via PIT (");
        }
        crate::drivers::serial::print_u64((ticks as u64) * 100);
        if calibrated {
            crate::drivers::serial::println(" Hz base, 100 Hz periodic tick active)");
        } else {
            crate::drivers::serial::println(" Hz base, calibration failed; PIT tick retained)");
        }

        ticks
    }
}

pub fn init_ap() {
    unsafe {
        let base = LAPIC_BASE.load(Ordering::Relaxed);

        // Enable APIC via MSR (bit 11). Keep the address field intact and
        // preserve the low flag bits (e.g. BSP bit 8).
        let msr = rdmsr(IA32_APIC_BASE_MSR);
        let new_msr = (msr & 0xFFF) | (base & 0x000F_FFFF_F000) | (1 << 11);
        wrmsr(IA32_APIC_BASE_MSR, new_msr);

        write_reg(LAPIC_SVR, 0x1FF);
        write_reg(LAPIC_TPR, 0);

        // Secondary AP cores: Mask LINT0 and LINT1 to avoid conflicting ExtINT delivery
        write_reg(LAPIC_LVT_LINT0, 0x00010000);
        write_reg(LAPIC_LVT_LINT1, 0x00010000);

        // Only the BSP drives the periodic system tick. Keep the AP local
        // timer masked so timer_tick() is not run once per CPU.
        write_reg(LAPIC_TIMER_DIV, 0x03);
        write_reg(LAPIC_LVT_TIMER, (1 << 16) | 48);
    }
}

pub fn get_id() -> u32 {
    unsafe { read_reg(LAPIC_ID) >> 24 }
}

pub fn send_eoi() {
    unsafe {
        write_reg(LAPIC_EOI, 0);
    }
}

pub fn send_ipi(dest_apic_id: u32, flags: u32) {
    unsafe {
        write_reg(LAPIC_ICR_HIGH, dest_apic_id << 24);
        write_reg(LAPIC_ICR_LOW, flags);

        // Wait until delivery status (bit 12) is idle
        let mut timeout = 100000;
        while (read_reg(LAPIC_ICR_LOW) & (1 << 12)) != 0 && timeout > 0 {
            core::hint::spin_loop();
            timeout -= 1;
        }
    }
}
