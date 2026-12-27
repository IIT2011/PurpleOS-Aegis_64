//! Intel HWP power policy & CPU C-state/MWAIT capability reporting.
//! Policies are hints to hardware and remain subject to firmware/thermal limits.
use core::sync::atomic::{AtomicU64, AtomicU8, Ordering};

const IA32_PM_ENABLE: u32 = 0x770;
const IA32_HWP_CAPABILITIES: u32 = 0x771;
const IA32_HWP_REQUEST: u32 = 0x774;
const HWP_EPP_MASK: u64 = 0xFF << 24;
const HWP_DESIRED_MASK: u64 = 0xFF << 16;
static REQUESTED_PROFILE: AtomicU8 = AtomicU8::new(1);
static PROFILE_GENERATION: AtomicU64 = AtomicU64::new(1);
static APPLIED_GENERATION: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];

fn supported() -> bool {
    let max = crate::arch::x86_64::cpu::cpuid(0, 0);
    if max.eax < 6 { return false; }
    let mut vendor = [0u8; 12];
    vendor[..4].copy_from_slice(&max.ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&max.edx.to_le_bytes());
    vendor[8..].copy_from_slice(&max.ecx.to_le_bytes());
    if &vendor != b"GenuineIntel" { return false; }
    crate::arch::x86_64::cpu::cpuid(6, 0).eax & (1 << 7) != 0
}

/// Request a profile on every online CPU (`0 = PowerSaver`, `1 = Balanced`, `2 = Performance`).
pub fn apply(profile: u8) -> bool {
    if !supported() || profile > 2 { return false; }
    REQUESTED_PROFILE.store(profile, Ordering::Release);
    PROFILE_GENERATION.fetch_add(1, Ordering::AcqRel);
    apply_current();
    crate::kernel::smp::broadcast_resched();
    true
}

/// Apply the requested profile to the logical CPU currently running this code.
pub fn apply_current() {
    let cpu = crate::kernel::smp::get_cpu_id();
    if cpu >= APPLIED_GENERATION.len() { return; }
    let generation = PROFILE_GENERATION.load(Ordering::Acquire);
    if APPLIED_GENERATION[cpu].load(Ordering::Relaxed) == generation { return; }
    let profile = REQUESTED_PROFILE.load(Ordering::Acquire);
    if !supported() || profile > 2 { return; }
    let enable = crate::arch::x86_64::cpu::rdmsr(IA32_PM_ENABLE);
    if enable & 1 == 0 { crate::arch::x86_64::cpu::wrmsr(IA32_PM_ENABLE, enable | 1); }
    let features = crate::arch::x86_64::cpu::cpuid(6, 0).eax;
    let capabilities = crate::arch::x86_64::cpu::rdmsr(IA32_HWP_CAPABILITIES);
    let highest = capabilities as u8 as u64;
    let efficient = (capabilities >> 16) as u8 as u64;
    let desired = match profile { 0 => efficient, 1 => 0, _ => highest };
    let request = crate::arch::x86_64::cpu::rdmsr(IA32_HWP_REQUEST);
    let mut updated = (request & !HWP_DESIRED_MASK) | (desired << 16);
    if features & (1 << 10) != 0 {
        let epp = match profile { 0 => 0xC0u64, 1 => 0x80, _ => 0x00 };
        updated = (updated & !HWP_EPP_MASK) | (epp << 24);
    }
    crate::arch::x86_64::cpu::wrmsr(IA32_HWP_REQUEST, updated);
    APPLIED_GENERATION[cpu].store(generation, Ordering::Release);
}

pub fn available() -> bool { supported() }

pub fn current_profile() -> u8 {
    REQUESTED_PROFILE.load(Ordering::Acquire)
}

pub fn current_profile_name() -> &'static str {
    match current_profile() {
        0 => "Power Saver",
        1 => "Balanced",
        _ => "Performance",
    }
}

/// Returns true if CPU advertises MONITOR/MWAIT deep C-state instructions (CPUID.01H:ECX[3]).
pub fn mwait_supported() -> bool {
    (crate::arch::x86_64::cpu::cpuid(1, 0).ecx & (1 << 3)) != 0
}
