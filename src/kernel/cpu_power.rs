//! Intel HWP power policy where the CPU explicitly advertises the interface.
//! Policies are hints to hardware and remain subject to firmware/thermal limits.
const IA32_PM_ENABLE: u32 = 0x770;
const IA32_HWP_CAPABILITIES: u32 = 0x771;
const IA32_HWP_REQUEST: u32 = 0x774;
const HWP_EPP_MASK: u64 = 0xFF << 24;
const HWP_DESIRED_MASK: u64 = 0xFF << 16;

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

/// Initialize HWP and apply a profile to the current logical processor.
pub fn apply(profile: u8) -> bool {
    if !supported() || profile > 2 { return false; }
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
    true
}

pub fn available() -> bool { supported() }
