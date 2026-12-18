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
///
/// Refused today: a safe live patch needs to stop every other CPU (or IPI
/// them into a rendezvous), disable interrupts on the patching CPU, verify
/// the target is kernel text, and flush the instruction cache. None of
/// those facilities exist here, so a plain memcpy could leave another CPU
/// executing a torn instruction. There are no callers; fail closed instead
/// of corrupting the kernel.
pub unsafe fn apply_patch(_target_addr: u64, _replacement_addr: u64) -> Result<usize, &'static str> {
    Err("Live patching is unsupported without stop_machine, text validation and icache flush")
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
    // This runs in the fault/panic path: never spin on a lock another CPU
    // (or this one, if it faulted while holding it) may never release.
    // Losing a dump is preferable to hanging the panic.
    if let Some(mut last) = LAST_KDUMP.try_lock() {
        *last = dump;
    }
}

pub fn last_kdump() -> CrashDump {
    *LAST_KDUMP.lock()
}
