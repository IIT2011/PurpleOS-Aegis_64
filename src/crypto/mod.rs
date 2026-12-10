#[cfg(target_os = "none")]
pub mod audit;
pub mod creator;
pub mod rsa;
pub mod sha256;

#[cfg(target_os = "none")]
use core::sync::atomic::{AtomicU64, Ordering};

#[cfg(target_os = "none")]
static RNG_COUNTER: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);

/// Fill `out` with hardware RDRAND bytes when available, or a SHA-256
/// RDTSC/PIT/counter-mixed stream on CPUs without RDRAND.
#[cfg(target_os = "none")]
pub fn fill_random(out: &mut [u8]) {
    if out.is_empty() {
        return;
    }
    let has_rdrand = crate::arch::x86_64::cpu::cpuid(0, 0).eax >= 1
        && (crate::arch::x86_64::cpu::cpuid(1, 0).ecx & (1 << 30)) != 0;

    if has_rdrand {
        let mut offset = 0usize;
        let mut ok = true;
        while offset < out.len() {
            let mut success = 0u8;
            let mut val = 0u32;
            for _ in 0..10 {
                unsafe {
                    core::arch::asm!(
                        "rdrand {v:e}",
                        "setc {ok}",
                        v = out(reg) val,
                        ok = out(reg_byte) success,
                        options(nostack, nomem)
                    );
                }
                let _ = val;
                if success != 0 {
                    break;
                }
            }
            if success == 0 {
                ok = false;
                break;
            }
            let bytes = val.to_le_bytes();
            let take = (out.len() - offset).min(4);
            out[offset..offset + take].copy_from_slice(&bytes[..take]);
            offset += take;
        }
        if ok {
            return;
        }
    }

    let mut offset = 0usize;
    let wall = crate::drivers::rtc::get_time();
    while offset < out.len() {
        let ctr = RNG_COUNTER.fetch_add(1, Ordering::Relaxed);
        let ticks = crate::drivers::pit::get_ticks();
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
        let mut seed = [0u8; 32];
        seed[..8].copy_from_slice(&ctr.to_le_bytes());
        seed[8..16].copy_from_slice(&ticks.to_le_bytes());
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
        let digest = sha256::hash(&seed);
        let take = (out.len() - offset).min(32);
        out[offset..offset + take].copy_from_slice(&digest[..take]);
        offset += take;
    }
}
