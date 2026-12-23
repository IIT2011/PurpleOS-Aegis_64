pub mod audit;
pub mod creator;
pub mod rsa;
pub mod sha256;

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static RNG_COUNTER: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);

/// Retries per word before a hardware RNG is considered unavailable. Some AMD
/// CPUs have shipped RDRAND bugs that report success (CF=1) while returning 0,
/// so a zero result is treated as a failure and retried.
const HW_RNG_RETRIES: usize = 10;

// ============================================================================
// x86-64 hardware entropy: RDSEED, falling back to RDRAND.
// ============================================================================

#[cfg(target_arch = "x86_64")]
#[inline]
fn has_rdrand() -> bool {
    crate::arch::x86_64::cpu::cpuid(0, 0).eax >= 1
        && (crate::arch::x86_64::cpu::cpuid(1, 0).ecx & (1 << 30)) != 0
}

#[cfg(target_arch = "x86_64")]
#[inline]
fn has_rdseed() -> bool {
    crate::arch::x86_64::cpu::cpuid(0, 0).eax >= 7
        && (crate::arch::x86_64::cpu::cpuid(7, 0).ebx & (1 << 18)) != 0
}

/// One RDSEED word, rejecting an all-zero result even when CF=1.
#[cfg(target_arch = "x86_64")]
#[inline]
fn rdseed_word() -> Option<u32> {
    let mut value = 0u32;
    let mut ok = 0u8;
    unsafe {
        core::arch::asm!(
            "rdseed {v:e}",
            "setc {ok}",
            v = out(reg) value,
            ok = out(reg_byte) ok,
            options(nostack, nomem)
        );
    }
    if ok != 0 && value != 0 { Some(value) } else { None }
}

/// One RDRAND word, rejecting an all-zero result even when CF=1.
#[cfg(target_arch = "x86_64")]
#[inline]
fn rdrand_word() -> Option<u32> {
    let mut value = 0u32;
    let mut ok = 0u8;
    unsafe {
        core::arch::asm!(
            "rdrand {v:e}",
            "setc {ok}",
            v = out(reg) value,
            ok = out(reg_byte) ok,
            options(nostack, nomem)
        );
    }
    if ok != 0 && value != 0 { Some(value) } else { None }
}

// ============================================================================
// AArch64 hardware entropy: RNDR/RNDRRS (FEAT_RNG), when the CPU reports it.
// ============================================================================

#[cfg(target_arch = "aarch64")]
#[inline]
fn has_rndr() -> bool {
    let isar0: u64;
    unsafe {
        core::arch::asm!("mrs {}, id_aa64isar0_el1", out(reg) isar0, options(nomem, nostack));
    }
    // ID_AA64ISAR0_EL1.RNDR, bits [63:60]: 0b0001 = RNDR/RNDRRS implemented.
    (isar0 >> 60) & 0xF >= 1
}

/// One RNDR word. The instruction sets PSTATE.Z on failure; a zero word is
/// also rejected (it can be returned by buggy implementations).
#[cfg(target_arch = "aarch64")]
#[inline]
fn rndr_word() -> Option<u64> {
    let mut value: u64 = 0;
    let mut ok: u64 = 0;
    unsafe {
        core::arch::asm!(
            // RNDR (encoded form; the mnemonic needs the +rand target feature)
            "mrs {v}, s3_3_c2_c4_0",
            "cset {ok}, ne",
            v = out(reg) value,
            ok = out(reg) ok,
            options(nostack, nomem)
        );
    }
    if ok != 0 && value != 0 { Some(value) } else { None }
}

/// Fill `out` purely from CPU hardware entropy. Returns `false` if no
/// hardware source is present or it keeps failing; `out` may then be
/// partially written and must not be used.
fn fill_random_hw(out: &mut [u8]) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        let rdseed = has_rdseed();
        let rdrand = has_rdrand();
        if !rdseed && !rdrand {
            return false;
        }
        let mut offset = 0usize;
        while offset < out.len() {
            let mut word = None;
            for _ in 0..HW_RNG_RETRIES {
                word = if rdseed { rdseed_word() } else { rdrand_word() };
                if word.is_some() {
                    break;
                }
            }
            if word.is_none() && rdseed && rdrand {
                for _ in 0..HW_RNG_RETRIES {
                    word = rdrand_word();
                    if word.is_some() {
                        break;
                    }
                }
            }
            let value = match word {
                Some(v) => v,
                None => return false,
            };
            let bytes = value.to_le_bytes();
            let take = (out.len() - offset).min(4);
            out[offset..offset + take].copy_from_slice(&bytes[..take]);
            offset += take;
        }
        true
    }
    #[cfg(target_arch = "aarch64")]
    {
        if !has_rndr() {
            return false;
        }
        let mut offset = 0usize;
        while offset < out.len() {
            let mut word = None;
            for _ in 0..HW_RNG_RETRIES {
                word = rndr_word();
                if word.is_some() {
                    break;
                }
            }
            let value = match word {
                Some(v) => v,
                None => return false,
            };
            let bytes = value.to_le_bytes();
            let take = (out.len() - offset).min(8);
            out[offset..offset + take].copy_from_slice(&bytes[..take]);
            offset += take;
        }
        true
    }
}

/// Non-cryptographic fallback: SHA-256 over a counter, a monotonic clock and
/// the wall clock. This has *no secret entropy*; it only provides per-boot
/// uniqueness and must never be used for keys, ASLR, ISNs, DNS/DHCP ids, etc.
fn fill_random_weak(out: &mut [u8]) {
    static WARNED: AtomicBool = AtomicBool::new(false);
    if !WARNED.swap(true, Ordering::Relaxed) {
        crate::drivers::serial::println(
            "[crypto] WARNING: no usable hardware RNG; using a NON-CRYPTOGRAPHIC time/counter stream",
        );
    }
    let mut offset = 0usize;
    while offset < out.len() {
        let ctr = RNG_COUNTER.fetch_add(1, Ordering::Relaxed);
        let ticks = crate::drivers::pit::get_ticks();
        let mut seed = [0u8; 32];
        seed[..8].copy_from_slice(&ctr.to_le_bytes());
        seed[8..16].copy_from_slice(&ticks.to_le_bytes());

        #[cfg(target_arch = "x86_64")]
        {
            let wall = crate::drivers::rtc::get_time();
            let low: u32;
            let high: u32;
            unsafe {
                core::arch::asm!(
                    "rdtsc",
                    out("eax") low,
                    out("edx") high,
                    options(nostack, nomem, preserves_flags),
                );
            }
            seed[16..20].copy_from_slice(&low.to_le_bytes());
            seed[20..24].copy_from_slice(&high.to_le_bytes());
            seed[24..26].copy_from_slice(&wall.year.to_le_bytes());
            seed[26..32].copy_from_slice(&[
                wall.month,
                wall.day,
                wall.hour,
                wall.minute,
                wall.second,
                0xA5,
            ]);
        }
        #[cfg(target_arch = "aarch64")]
        {
            let virtual_count = crate::arch::aarch64::read_cntvct_el0();
            let frequency = crate::arch::aarch64::read_cntfrq_el0();
            seed[16..24].copy_from_slice(&virtual_count.to_le_bytes());
            seed[24..32].copy_from_slice(&frequency.to_le_bytes());
        }

        let digest = sha256::hash(&seed);
        let take = (out.len() - offset).min(32);
        out[offset..offset + take].copy_from_slice(&digest[..take]);
        offset += take;
    }
}

/// Best-effort random fill. Uses hardware entropy when available, otherwise
/// the weak, non-cryptographic fallback (with a one-time warning).
///
/// Security-sensitive callers (TLS ephemeral keys, ASLR, TCP ISNs, ...) must
/// use [`fill_random_crypto`] and fail closed when it returns `false`.
pub fn fill_random(out: &mut [u8]) {
    if out.is_empty() {
        return;
    }
    if fill_random_hw(out) {
        return;
    }
    fill_random_weak(out);
}

/// Cryptographically strong random fill: succeeds only when the CPU provides
/// hardware entropy. On `false`, `out` must not be used.
pub fn fill_random_crypto(out: &mut [u8]) -> bool {
    out.is_empty() || fill_random_hw(out)
}

/// Whether the CPU exposes a hardware entropy source usable by
/// [`fill_random_crypto`].
pub fn hardware_rng_available() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        has_rdseed() || has_rdrand()
    }
    #[cfg(target_arch = "aarch64")]
    {
        has_rndr()
    }
}
