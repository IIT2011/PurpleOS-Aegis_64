use core::arch::asm;

#[inline]
pub fn cli() {
    unsafe { asm!("cli", options(nomem, nostack, preserves_flags)) };
}

#[inline]
pub fn sti() {
    unsafe { asm!("sti", options(nomem, nostack, preserves_flags)) };
}

#[inline]
pub fn hlt() {
    unsafe { asm!("hlt", options(nomem, nostack, preserves_flags)) };
}

#[inline]
pub fn pause() {
    unsafe { asm!("pause", options(nomem, nostack, preserves_flags)) };
}

#[inline]
pub fn read_rflags() -> u64 {
    let rflags: u64;
    unsafe {
        asm!("pushfq; pop {}", out(reg) rflags, options(nomem, preserves_flags));
    }
    rflags
}

#[inline]
pub fn read_and_disable_interrupts() -> u64 {
    let flags = read_rflags();
    cli();
    flags
}

#[inline]
pub fn restore_interrupts(flags: u64) {
    if (flags & 0x200) != 0 {
        sti();
    }
}

#[inline]
pub fn read_cr0() -> u64 {
    let cr0: u64;
    unsafe { asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack, preserves_flags)) };
    cr0
}

#[inline]
pub fn write_cr0(val: u64) {
    unsafe { asm!("mov cr0, {}", in(reg) val, options(nomem, nostack, preserves_flags)) };
}

#[inline]
pub fn read_cr2() -> u64 {
    let cr2: u64;
    unsafe { asm!("mov {}, cr2", out(reg) cr2, options(nomem, nostack, preserves_flags)) };
    cr2
}

#[inline]
pub fn read_cr3() -> u64 {
    let cr3: u64;
    unsafe { asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags)) };
    cr3
}

#[inline]
pub fn write_cr3(val: u64) {
    unsafe { asm!("mov cr3, {}", in(reg) val, options(nomem, nostack, preserves_flags)) };
}

/// Set AC flag: supervisor may access user pages (required under SMAP
/// for the duration of a validated uaccess copy only).
#[inline]
pub fn stac() {
    // STAC/CLAC fault (#UD) on CPUs without SMAP: no-op there.
    if (read_cr4() & (1 << 21)) != 0 {
        unsafe { asm!("stac", options(nomem, nostack, preserves_flags)) };
    }
}

/// Clear AC flag: supervisor must never access user pages.
#[inline]
pub fn clac() {
    if (read_cr4() & (1 << 21)) != 0 {
        unsafe { asm!("clac", options(nomem, nostack, preserves_flags)) };
    }
}

/// Clear TF in the live flags (caller then calls clac()). Used on interrupt/exception entry:
/// a user task preempted at the #DB boundary must not leak TF (or AC,
/// which would silently disable SMAP) into ring 0. The saved hardware
/// frame is untouched, so iretq still restores the user's own flags.
#[inline]
pub fn sanitize_kernel_flags() {
    unsafe {
        asm!(
            "pushfq",
            "mov {tmp:r}, QWORD PTR [rsp]",
            "and {tmp:r}, {mask:r}",
            "mov QWORD PTR [rsp], {tmp:r}",
            "popfq",
            tmp = inout(reg) 0u64 => _,
            mask = in(reg) !(1u64 << 8),
            options(nomem, nostack)
        );
    }
}

/// CR4.SMEP (bit 20) / CR4.SMAP (bit 21) presence via CPUID leaf 7.
/// Re-detected on the local CPU so every AP checks its own hardware.
pub fn local_smep_smap() -> (bool, bool) {
    let max = cpuid(0, 0).eax;
    if max < 7 {
        return (false, false);
    }
    let r = cpuid(7, 0);
    ((r.ebx & (1 << 7)) != 0, (r.ebx & (1 << 20)) != 0)
}

/// Enable CR0.WP plus SMEP/SMAP when detected (K-01). Idempotent.
/// Must run on the BSP at VMM init and on every AP before sti().
/// Callers must ensure uaccess uses STAC/CLAC (see kernel::uaccess).
/// Speculation-serializing barrier (Spectre v1 / SWAPGS mitigation).
#[inline]
pub fn lfence() {
    unsafe { asm!("lfence", options(nomem, nostack, preserves_flags)) };
}

/// Read the 64-bit hardware timestamp counter.
#[inline]
pub fn rdtsc() -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe {
        asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags));
    }
    ((hi as u64) << 32) | (lo as u64)
}

/// Read 64 bits of hardware entropy via RDRAND if supported by CPUID.
pub fn rdrand64() -> Option<u64> {
    if (cpuid(1, 0).ecx & (1 << 30)) == 0 {
        return None;
    }
    for _ in 0..8 {
        let val: u64;
        let ok: u8;
        unsafe {
            asm!(
                "rdrand {val}",
                "setc {ok}",
                val = out(reg) val,
                ok = out(reg_byte) ok,
                options(nomem, nostack)
            );
        }
        if ok != 0 {
            return Some(val);
        }
    }
    None
}

/// Detected hardware speculation & isolation features on the local CPU.
#[derive(Copy, Clone, Default)]
pub struct SpecFeatures {
    pub ibrs_ibpb: bool,
    pub stibp: bool,
    pub pcid: bool,
    pub rdrand: bool,
    pub nx: bool,
}

pub const MSR_IA32_EFER: u32 = 0xC000_0080;
pub const MSR_IA32_SPEC_CTRL: u32 = 0x0000_0048;
pub const MSR_IA32_PRED_CMD: u32 = 0x0000_0049;
const SPEC_CTRL_IBRS: u64 = 1 << 0;
const SPEC_CTRL_STIBP: u64 = 1 << 1;

/// Query hardware speculation control & isolation bits on the local CPU.
pub fn local_spec_features() -> SpecFeatures {
    let mut f = SpecFeatures::default();
    let r1 = cpuid(1, 0);
    f.pcid = (r1.ecx & (1 << 17)) != 0;
    f.rdrand = (r1.ecx & (1 << 30)) != 0;
    if cpuid(0, 0).eax >= 7 {
        let r7 = cpuid(7, 0);
        f.ibrs_ibpb = (r7.edx & (1 << 26)) != 0;
        f.stibp = (r7.edx & (1 << 27)) != 0;
    }
    if cpuid(0x8000_0000, 0).eax >= 0x8000_0001 {
        let rext = cpuid(0x8000_0001, 0);
        f.nx = (rext.edx & (1 << 20)) != 0;
    }
    f
}

/// Issue an Indirect Branch Prediction Barrier (IBPB) across privilege/address-space boundaries.
#[inline]
pub fn issue_ibpb() {
    if local_spec_features().ibrs_ibpb {
        wrmsr(MSR_IA32_PRED_CMD, 1);
    }
    lfence();
}

static KASLR_SLIDE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static STACK_CANARY: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Initialize boot-time hardware entropy for KASLR slide and kernel stack canaries.
pub fn init_hardening_entropy() {
    use core::sync::atomic::Ordering;
    let hw = rdrand64().unwrap_or(0) ^ rdtsc().rotate_left(17) ^ 0xA361_5E64_9F1C_2B7Du64;
    // Mix via SplitMix64 finalizer
    let mut z = hw.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    let mixed = z ^ (z >> 31);
    // Page-aligned slide up to 512 MiB (131,072 pages)
    let slide = ((mixed & 0x1_FFFF) << 12).max(0x1000);
    KASLR_SLIDE.store(slide, Ordering::Release);
    // Stack canary always embeds a zero terminator byte in LSB to stop C-string overflows
    let canary = (mixed.rotate_left(23) ^ rdtsc()) & !0xFFu64;
    STACK_CANARY.store(canary, Ordering::Release);
}

#[inline]
pub fn kaslr_boot_slide() -> u64 {
    KASLR_SLIDE.load(core::sync::atomic::Ordering::Acquire)
}

#[inline]
pub fn kernel_stack_canary() -> u64 {
    STACK_CANARY.load(core::sync::atomic::Ordering::Acquire)
}

/// Enable CR0.WP, EFER.NXE, CR4.SMEP/SMAP, and hardware Spectre mitigations (IBRS/STIBP).
/// Idempotent: runs on BSP at VMM init and on every SMP AP before sti().
pub fn init_cpu_protections() {
    write_cr0(read_cr0() | (1 << 16)); // CR0.WP
    let (smep, smap) = local_smep_smap();
    let mut cr4 = read_cr4();
    if smep {
        cr4 |= 1 << 20;
    }
    if smap {
        cr4 |= 1 << 21;
    }
    write_cr4(cr4);

    let spec = local_spec_features();
    if spec.nx {
        let efer = rdmsr(MSR_IA32_EFER);
        if (efer & (1 << 11)) == 0 {
            wrmsr(MSR_IA32_EFER, efer | (1 << 11));
        }
    }
    if spec.ibrs_ibpb || spec.stibp {
        let mut val = 0u64;
        if spec.ibrs_ibpb {
            val |= SPEC_CTRL_IBRS;
        }
        if spec.stibp {
            val |= SPEC_CTRL_STIBP;
        }
        wrmsr(MSR_IA32_SPEC_CTRL, val);
    }
    if STACK_CANARY.load(core::sync::atomic::Ordering::Acquire) == 0 {
        init_hardening_entropy();
    }
    lfence();
}

#[inline]
pub fn read_cr4() -> u64 {
    let cr4: u64;
    unsafe { asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags)) };
    cr4
}

#[inline]
pub fn write_cr4(val: u64) {
    unsafe { asm!("mov cr4, {}", in(reg) val, options(nomem, nostack, preserves_flags)) };
}

#[inline]
pub fn invlpg(vaddr: u64) {
    unsafe { asm!("invlpg [{}]", in(reg) vaddr, options(nostack, preserves_flags)) };
}

#[inline]
pub fn rdmsr(msr: u32) -> u64 {
    let low: u32;
    let high: u32;
    unsafe {
        asm!("rdmsr", in("ecx") msr, out("eax") low, out("edx") high, options(nomem, nostack, preserves_flags));
    }
    ((high as u64) << 32) | (low as u64)
}

#[inline]
pub fn wrmsr(msr: u32, val: u64) {
    let low = val as u32;
    let high = (val >> 32) as u32;
    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") low, in("edx") high, options(nomem, nostack, preserves_flags));
    }
}

pub struct CpuIdResult {
    pub eax: u32,
    pub ebx: u32,
    pub ecx: u32,
    pub edx: u32,
}

pub fn cpuid(leaf: u32, subleaf: u32) -> CpuIdResult {
    let eax: u32;
    let ebx: u32;
    let ecx: u32;
    let edx: u32;
    unsafe {
        asm!(
            "mov {tmp:r}, rbx",
            "cpuid",
            "xchg {tmp:r}, rbx",
            tmp = out(reg) ebx,
            inout("eax") leaf => eax,
            inout("ecx") subleaf => ecx,
            out("edx") edx,
            options(nomem, nostack, preserves_flags)
        );
    }
    CpuIdResult { eax, ebx, ecx, edx }
}

#[derive(Copy, Clone)]
pub struct CpuInfo {
    pub vendor: [u8; 13],
    pub brand: [u8; 49],
    pub has_sse: bool,
    pub has_sse2: bool,
    pub has_avx: bool,
    pub has_apic: bool,
    /// CPUID leaf 7 EBX bit 7 (SMEP).
    pub has_smep: bool,
    /// CPUID leaf 7 EBX bit 20 (SMAP).
    pub has_smap: bool,
    pub apic_id: u8,
}

impl CpuInfo {
    pub fn vendor_str(&self) -> &str {
        let len = self
            .vendor
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(self.vendor.len());
        core::str::from_utf8(&self.vendor[..len])
            .unwrap_or("Unknown")
            .trim()
    }

    pub fn brand_str(&self) -> &str {
        let len = self
            .brand
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(self.brand.len());
        core::str::from_utf8(&self.brand[..len])
            .unwrap_or("Generic x86-64")
            .trim()
    }
}

impl Default for CpuInfo {
    fn default() -> Self {
        Self {
            vendor: [0; 13],
            brand: [0; 49],
            has_sse: false,
            has_sse2: false,
            has_avx: false,
            has_apic: false,
            has_smep: false,
            has_smap: false,
            apic_id: 0,
        }
    }
}

static mut BSP_INFO: CpuInfo = CpuInfo {
    vendor: [0; 13],
    brand: [0; 49],
    has_sse: false,
    has_sse2: false,
    has_avx: false,
    has_apic: false,
    has_smep: false,
    has_smap: false,
    apic_id: 0,
};

pub fn init_bsp() {
    let res0 = cpuid(0, 0);
    let mut vendor = [0u8; 13];
    vendor[0..4].copy_from_slice(&res0.ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&res0.edx.to_le_bytes());
    vendor[8..12].copy_from_slice(&res0.ecx.to_le_bytes());

    let res1 = cpuid(1, 0);
    let has_sse = (res1.edx & (1 << 25)) != 0;
    let has_sse2 = (res1.edx & (1 << 26)) != 0;
    let has_apic = (res1.edx & (1 << 9)) != 0;
    let has_avx = (res1.ecx & (1 << 28)) != 0;
    let apic_id = ((res1.ebx >> 24) & 0xFF) as u8;
    let (has_smep, has_smap) = local_smep_smap();

    let mut brand = [0u8; 49];
    let ext_max = cpuid(0x80000000, 0).eax;
    if ext_max >= 0x80000004 {
        let b1 = cpuid(0x80000002, 0);
        let b2 = cpuid(0x80000003, 0);
        let b3 = cpuid(0x80000004, 0);
        brand[0..4].copy_from_slice(&b1.eax.to_le_bytes());
        brand[4..8].copy_from_slice(&b1.ebx.to_le_bytes());
        brand[8..12].copy_from_slice(&b1.ecx.to_le_bytes());
        brand[12..16].copy_from_slice(&b1.edx.to_le_bytes());
        brand[16..20].copy_from_slice(&b2.eax.to_le_bytes());
        brand[20..24].copy_from_slice(&b2.ebx.to_le_bytes());
        brand[24..28].copy_from_slice(&b2.ecx.to_le_bytes());
        brand[28..32].copy_from_slice(&b2.edx.to_le_bytes());
        brand[32..36].copy_from_slice(&b3.eax.to_le_bytes());
        brand[36..40].copy_from_slice(&b3.ebx.to_le_bytes());
        brand[40..44].copy_from_slice(&b3.ecx.to_le_bytes());
        brand[44..48].copy_from_slice(&b3.edx.to_le_bytes());
    }

    unsafe {
        BSP_INFO = CpuInfo {
            vendor,
            brand,
            has_sse,
            has_sse2,
            has_avx,
            has_apic,
            has_smep,
            has_smap,
            apic_id,
        };
    }
}

pub fn get_bsp_info() -> &'static CpuInfo {
    unsafe { &*core::ptr::addr_of!(BSP_INFO) }
}
