//! Self-Healing: Live Kernel Patching, Hardware Watchdog, and Crash Dump (`kdump`)

use crate::arch::x86_64::cpu::{read_cr0, write_cr0};
use crate::sync::Spinlock;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub const MAX_LIVE_PATCHES: usize = 16;

#[derive(Copy, Clone)]
pub struct LivePatch {
    pub active: bool,
    pub target_addr: u64,
    pub replacement_addr: u64,
    pub saved_bytes: [u8; 12],
}

impl LivePatch {
    const EMPTY: Self = Self {
        active: false,
        target_addr: 0,
        replacement_addr: 0,
        saved_bytes: [0; 12],
    };
}

static PATCHES: Spinlock<[LivePatch; MAX_LIVE_PATCHES]> =
    Spinlock::new([LivePatch::EMPTY; MAX_LIVE_PATCHES]);

/// Applies an atomic 12-byte `movabs rax, replacement; jmp rax` live patch in kernel memory.
pub unsafe fn apply_patch(target_addr: u64, replacement_addr: u64) -> Result<usize, &'static str> {
    if target_addr < 0x100000 || replacement_addr < 0x100000 {
        return Err("Invalid kernel patch address");
    }
    let mut patches = PATCHES.lock();
    let idx = patches
        .iter()
        .position(|p| !p.active)
        .ok_or("Live patch table full")?;

    let target = target_addr as *mut u8;
    let mut saved = [0u8; 12];
    core::ptr::copy_nonoverlapping(target, saved.as_mut_ptr(), 12);

    let mut tramp = [0u8; 12];
    tramp[0] = 0x48; // movabs rax, imm64
    tramp[1] = 0xB8;
    tramp[2..10].copy_from_slice(&replacement_addr.to_le_bytes());
    tramp[10] = 0xFF; // jmp rax
    tramp[11] = 0xE0;

    let cr0 = read_cr0();
    write_cr0(cr0 & !(1 << 16)); // Temporarily clear CR0.WP
    core::ptr::copy_nonoverlapping(tramp.as_ptr(), target, 12);
    write_cr0(cr0);

    patches[idx] = LivePatch {
        active: true,
        target_addr,
        replacement_addr,
        saved_bytes: saved,
    };
    Ok(idx)
}

pub unsafe fn rollback_patch(id: usize) -> Result<(), &'static str> {
    let mut patches = PATCHES.lock();
    if id >= MAX_LIVE_PATCHES || !patches[id].active {
        return Err("Invalid live patch ID");
    }
    let p = patches[id];
    let cr0 = read_cr0();
    write_cr0(cr0 & !(1 << 16));
    core::ptr::copy_nonoverlapping(p.saved_bytes.as_ptr(), p.target_addr as *mut u8, 12);
    write_cr0(cr0);
    patches[id] = LivePatch::EMPTY;
    Ok(())
}

// ============================================================================
// Watchdog & Crash Dump (`kdump`)
// ============================================================================

static WATCHDOG_ENABLED: AtomicBool = AtomicBool::new(false);
static WATCHDOG_LAST_PET_TICK: AtomicU64 = AtomicU64::new(0);
static WATCHDOG_TIMEOUT_TICKS: AtomicU64 = AtomicU64::new(3000); // 30s at 100 Hz
static WATCHDOG_TRIPS: AtomicU64 = AtomicU64::new(0);

pub fn watchdog_configure(enabled: bool, timeout_ticks: u64) {
    WATCHDOG_TIMEOUT_TICKS.store(timeout_ticks.max(100), Ordering::Release);
    WATCHDOG_LAST_PET_TICK.store(crate::drivers::pit::get_ticks(), Ordering::Release);
    WATCHDOG_ENABLED.store(enabled, Ordering::Release);
}

#[inline]
pub fn watchdog_pet() {
    WATCHDOG_LAST_PET_TICK.store(crate::drivers::pit::get_ticks(), Ordering::Release);
}

pub fn watchdog_check(now_ticks: u64) -> bool {
    if !WATCHDOG_ENABLED.load(Ordering::Acquire) {
        return false;
    }
    let last = WATCHDOG_LAST_PET_TICK.load(Ordering::Acquire);
    let limit = WATCHDOG_TIMEOUT_TICKS.load(Ordering::Acquire);
    if now_ticks.saturating_sub(last) > limit {
        WATCHDOG_TRIPS.fetch_add(1, Ordering::Relaxed);
        WATCHDOG_LAST_PET_TICK.store(now_ticks, Ordering::Release);
        true
    } else {
        false
    }
}

#[derive(Copy, Clone)]
pub struct CrashDump {
    pub valid: bool,
    pub tick: u64,
    pub cpu_id: u32,
    pub vector: u64,
    pub err_code: u64,
    pub rip: u64,
    pub rsp: u64,
    pub cr2: u64,
    pub kmsg_tail: [u8; 512],
    pub kmsg_len: usize,
}

impl CrashDump {
    const EMPTY: Self = Self {
        valid: false,
        tick: 0,
        cpu_id: 0,
        vector: 0,
        err_code: 0,
        rip: 0,
        rsp: 0,
        cr2: 0,
        kmsg_tail: [0; 512],
        kmsg_len: 0,
    };
}

static LAST_KDUMP: Spinlock<CrashDump> = Spinlock::new(CrashDump::EMPTY);

pub fn record_kdump(cpu_id: u32, vector: u64, err_code: u64, rip: u64, rsp: u64, cr2: u64) {
    let mut dump = CrashDump::EMPTY;
    dump.valid = true;
    dump.tick = crate::drivers::pit::get_ticks();
    dump.cpu_id = cpu_id;
    dump.vector = vector;
    dump.err_code = err_code;
    dump.rip = rip;
    dump.rsp = rsp;
    dump.cr2 = cr2;
    let total = crate::drivers::serial::kmsg_len();
    let start = total.saturating_sub(dump.kmsg_tail.len());
    dump.kmsg_len = crate::drivers::serial::read_kmsg(start, &mut dump.kmsg_tail);
    *LAST_KDUMP.lock() = dump;
}

pub fn last_kdump() -> CrashDump {
    *LAST_KDUMP.lock()
}
