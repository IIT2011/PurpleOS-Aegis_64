//! Aegis64 Runtime Kernel Integrity & Hardening Posture Authority
//!
//! - Captures a SHA-256 baseline of the kernel's `.text` / read-only image at boot
//!   and detects any runtime code patching / rootkit tampering (LKRG-class self-check).
//! - Aggregates live hardware & software security telemetry across CPU, VMM, Heap,
//!   SeccompAegis, and VoidgateNetFilter.

use crate::crypto::sha256::Sha256;
use crate::sync::Spinlock;

#[derive(Copy, Clone, Default)]
pub struct KernelIntegrityBaseline {
    pub initialized: bool,
    pub start_addr: usize,
    pub sample_len: usize,
    pub digest: [u8; 32],
    pub verify_passes: u64,
    pub tamper_alerts: u64,
}

static BASELINE: Spinlock<KernelIntegrityBaseline> = Spinlock::new(KernelIntegrityBaseline {
    initialized: false,
    start_addr: 0,
    sample_len: 0,
    digest: [0; 32],
    verify_passes: 0,
    tamper_alerts: 0,
});

/// Hash up to the first 256 KiB of the kernel image at boot as an immutable baseline.
pub fn capture_boot_baseline(kstart: usize, kend: usize) {
    if kstart == 0 || kend <= kstart {
        return;
    }
    let len = (kend - kstart).min(256 * 1024);
    let mut hasher = Sha256::new();
    let bytes = unsafe { core::slice::from_raw_parts(kstart as *const u8, len) };
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut b = BASELINE.lock();
    b.initialized = true;
    b.start_addr = kstart;
    b.sample_len = len;
    b.digest = digest;
}

/// Re-hash the kernel image region and verify it matches the boot baseline bit-for-bit.
pub fn verify_kernel_integrity() -> bool {
    let (init, start, len, expected) = {
        let b = BASELINE.lock();
        (b.initialized, b.start_addr, b.sample_len, b.digest)
    };
    if !init || start == 0 || len == 0 {
        return false;
    }
    let mut hasher = Sha256::new();
    let bytes = unsafe { core::slice::from_raw_parts(start as *const u8, len) };
    hasher.update(bytes);
    let actual = hasher.finalize();
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= actual[i] ^ expected[i];
    }
    let ok = diff == 0;
    let mut b = BASELINE.lock();
    if ok {
        b.verify_passes = b.verify_passes.saturating_add(1);
    } else {
        b.tamper_alerts = b.tamper_alerts.saturating_add(1);
    }
    ok
}

#[derive(Copy, Clone, Default)]
pub struct HardeningReport {
    pub wp_enforced: bool,
    pub smep_enforced: bool,
    pub smap_enforced: bool,
    pub nx_enforced: bool,
    pub ibrs_ibpb: bool,
    pub stibp: bool,
    pub pcid: bool,
    pub kaslr_slide: u64,
    pub stack_canary_active: bool,
    pub kpti_shadow_tables: u64,
    pub kernel_integrity_ok: bool,
    pub heap_double_free_blocked: u64,
    pub heap_corrupt_blocked: u64,
    pub fw_anomalies_dropped: u64,
    pub fw_synflood_dropped: u64,
    pub unsigned_drivers_loaded: usize,
    pub kernel_taint_mask: u32,
}

#[cfg(target_arch = "x86_64")]
pub fn audit_posture() -> HardeningReport {
    use crate::arch::x86_64::cpu;
    let cr0 = cpu::read_cr0();
    let cr4 = cpu::read_cr4();
    let spec = cpu::local_spec_features();
    let (df, cf, _) = crate::mm::heap::security_counters();
    let fw = crate::net::firewall::stats();
    HardeningReport {
        wp_enforced: (cr0 & (1 << 16)) != 0,
        smep_enforced: (cr4 & (1 << 20)) != 0,
        smap_enforced: (cr4 & (1 << 21)) != 0,
        nx_enforced: spec.nx,
        ibrs_ibpb: spec.ibrs_ibpb,
        stibp: spec.stibp,
        pcid: spec.pcid,
        kaslr_slide: cpu::kaslr_boot_slide(),
        stack_canary_active: cpu::kernel_stack_canary() != 0,
        kpti_shadow_tables: crate::mm::vmm::kpti_shadow_count(),
        kernel_integrity_ok: verify_kernel_integrity(),
        heap_double_free_blocked: df,
        heap_corrupt_blocked: cf,
        fw_anomalies_dropped: fw.dropped_anomaly,
        fw_synflood_dropped: fw.dropped_synflood,
        unsigned_drivers_loaded: crate::kernel::modloader::loaded_count(),
        kernel_taint_mask: crate::kernel::modloader::taint_mask(),
    }
}
