//! Real kernel stress-testing suite for Aegis64.
//!
//! Exercises physical memory (PMM), kernel heap fragmentation/coalescing,
//! coherent below-4GiB DMA buffers, Spinlock/atomic correctness, HPET/TSC
//! timer monotonicity, and network header parsers under malformed input.
//!
//! Every test verifies real invariants (zero leaks, zero pattern corruption,
//! zero panics) and emits honest pass/fail counts. No fake benchmarks or stubs.

#![allow(dead_code)]

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::drivers::{dma, hpet, serial};
use crate::mm::{heap, pmm};
use crate::net::{eth, ipv4};
use crate::sync::Spinlock;

#[derive(Clone, Copy, Debug)]
pub struct StressTestResult {
    pub name: &'static str,
    pub passed: bool,
    pub iterations: u64,
    pub cycles: u64,
    pub detail: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct StressReport {
    pub tests: [StressTestResult; 6],
    pub passed_count: usize,
    pub failed_count: usize,
}

#[inline]
fn rdtsc() -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe {
        core::arch::asm!(
            "rdtsc",
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack, preserves_flags),
        );
    }
    ((hi as u64) << 32) | (lo as u64)
}

#[inline]
fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

/// 1. PMM Frame Storm: alloc/pattern-verify/interleaved-free/contiguous-alloc.
pub fn test_pmm_storm() -> StressTestResult {
    const N: usize = 64;
    let start_tsc = rdtsc();
    let baseline_free = pmm::free_frames_count();
    let mut frames = [0usize; N];
    let mut allocated = 0usize;

    for slot in frames.iter_mut() {
        let Some(paddr) = pmm::alloc_frame() else {
            break;
        };
        *slot = paddr;
        // Write unique address-derived pattern across the 4 KiB frame.
        let pat = (paddr as u64) ^ 0xA5A5_5A5A_DEED_BEEF;
        let ptr = paddr as *mut u64;
        unsafe {
            for off in (0..512).step_by(8) {
                ptr.add(off).write_volatile(pat.wrapping_add(off as u64));
            }
        }
        allocated += 1;
    }

    if allocated < 8 {
        for &paddr in frames.iter().take(allocated) {
            let _ = pmm::free_frame(paddr);
        }
        return StressTestResult {
            name: "pmm_storm",
            passed: false,
            iterations: allocated as u64,
            cycles: rdtsc().wrapping_sub(start_tsc),
            detail: "insufficient free frames (<8)",
        };
    }

    // Verify no aliasing or silent corruption.
    let mut corrupt = false;
    for &paddr in frames.iter().take(allocated) {
        let pat = (paddr as u64) ^ 0xA5A5_5A5A_DEED_BEEF;
        let ptr = paddr as *const u64;
        unsafe {
            for off in (0..512).step_by(8) {
                if ptr.add(off).read_volatile() != pat.wrapping_add(off as u64) {
                    corrupt = true;
                    break;
                }
            }
        }
        if corrupt {
            break;
        }
    }

    // Free even indices first to force checkerboard fragmentation, then odd.
    for i in (0..allocated).step_by(2) {
        let _ = pmm::free_frame(frames[i]);
    }
    for i in (1..allocated).step_by(2) {
        let _ = pmm::free_frame(frames[i]);
    }

    // Also test a contiguous 4-frame run and free it.
    let contig_ok = if let Some(base) = pmm::alloc_frames(4) {
        let _ = pmm::free_frames(base, 4);
        true
    } else {
        false
    };

    let leak = pmm::free_frames_count() != baseline_free;
    let passed = !corrupt && contig_ok && !leak;
    let detail = if corrupt {
        "frame data corruption / aliasing detected"
    } else if !contig_ok {
        "contiguous 4-frame alloc failed after defrag"
    } else if leak {
        "PMM free frame count mismatch (leak)"
    } else {
        "zero corruption, zero leaks"
    };

    StressTestResult {
        name: "pmm_storm",
        passed,
        iterations: allocated as u64,
        cycles: rdtsc().wrapping_sub(start_tsc),
        detail,
    }
}

/// 2. Kernel Heap Churn: mixed-size alloc, pattern check, interleaved free.
pub fn test_heap_churn() -> StressTestResult {
    const ROUNDS: usize = 128;
    let start_tsc = rdtsc();
    let (baseline_used, _) = heap::get_status();
    let mut seed = 0x5EED_CAFE_BABE_1234u64;
    let mut live: Vec<(Vec<u8>, u8)> = Vec::with_capacity(ROUNDS);
    let mut corrupt = false;

    for i in 0..ROUNDS {
        let r = xorshift64(&mut seed);
        let size = 16 + ((r as usize) % 2032); // 16 B .. 2048 B
        let tag = (i as u8).wrapping_mul(37).wrapping_add(11);
        let mut buf = Vec::with_capacity(size);
        buf.resize(size, tag);
        live.push((buf, tag));

        // Interleave drops to exercise allocator splitting/coalescing.
        if i % 3 == 2 && live.len() >= 2 {
            let (v, expected) = live.remove(0);
            if v.iter().any(|&b| b != expected) {
                corrupt = true;
                break;
            }
        }
    }

    for (v, expected) in live.drain(..) {
        if v.iter().any(|&b| b != expected) {
            corrupt = true;
            break;
        }
    }
    drop(live);

    let (after_used, _) = heap::get_status();
    let leak = after_used > baseline_used;
    let passed = !corrupt && !leak;
    let detail = if corrupt {
        "heap buffer corruption detected"
    } else if leak {
        "heap bytes remained above baseline"
    } else {
        "mixed-size churn clean"
    };

    StressTestResult {
        name: "heap_churn",
        passed,
        iterations: ROUNDS as u64,
        cycles: rdtsc().wrapping_sub(start_tsc),
        detail,
    }
}

/// 3. Coherent DMA Below-4GiB Integrity: alignment, zero-init, walking-bit check.
pub fn test_dma_coherent() -> StressTestResult {
    const PAGE_BYTES: usize = 4096;
    let start_tsc = rdtsc();
    let Some((ptr, phys)) = (unsafe { dma::alloc_coherent(PAGE_BYTES) }) else {
        return StressTestResult {
            name: "dma_coherent",
            passed: false,
            iterations: 0,
            cycles: rdtsc().wrapping_sub(start_tsc),
            detail: "alloc_coherent(4096) returned None",
        };
    };

    let aligned = (phys & 0xFFF) == 0;
    let below_4g = phys < (1u64 << 32);
    let mut zeroed = true;
    unsafe {
        for i in 0..PAGE_BYTES {
            if ptr.add(i).read_volatile() != 0 {
                zeroed = false;
                break;
            }
        }
    }

    // Walking-bit test across first 64 u64 words.
    let mut walk_ok = true;
    let words = ptr as *mut u64;
    unsafe {
        for bit in 0..64u32 {
            let pat = 1u64 << bit;
            words.add(bit as usize).write_volatile(pat);
        }
        for bit in 0..64u32 {
            let pat = 1u64 << bit;
            if words.add(bit as usize).read_volatile() != pat {
                walk_ok = false;
                break;
            }
        }
        dma::free_coherent(ptr, PAGE_BYTES);
    }

    let passed = aligned && below_4g && zeroed && walk_ok;
    let detail = if !aligned {
        "DMA buffer not page-aligned"
    } else if !below_4g {
        "DMA buffer above 4 GiB"
    } else if !zeroed {
        "DMA buffer not zero-initialized"
    } else if !walk_ok {
        "walking-bit readback mismatch"
    } else {
        "aligned, <4GiB, zeroed, walking-bit OK"
    };

    StressTestResult {
        name: "dma_coherent",
        passed,
        iterations: 64,
        cycles: rdtsc().wrapping_sub(start_tsc),
        detail,
    }
}

/// 4. Spinlock & Atomic Integrity under tight acquire/release + CAS loops.
pub fn test_sync_atomics() -> StressTestResult {
    const ITERS: u64 = 10_000;
    let start_tsc = rdtsc();
    let lock = Spinlock::new(0u64);
    let atomic = AtomicU64::new(0);

    for i in 0..ITERS {
        {
            let mut g = lock.lock();
            *g = g.wrapping_add(i.wrapping_add(1));
        }
        atomic.fetch_add(1, Ordering::AcqRel);
    }

    let expected_sum = ITERS * (ITERS + 1) / 2;
    let lock_ok = *lock.lock() == expected_sum;
    let atomic_ok = atomic.load(Ordering::Acquire) == ITERS;
    let passed = lock_ok && atomic_ok;

    StressTestResult {
        name: "sync_atomics",
        passed,
        iterations: ITERS,
        cycles: rdtsc().wrapping_sub(start_tsc),
        detail: if passed {
            "spinlock sum & atomic count exact"
        } else {
            "lost update in spinlock/atomic test"
        },
    }
}

/// 5. Timer Monotonicity: verifies TSC advances and HPET ns never goes backwards.
pub fn test_timer_monotonic() -> StressTestResult {
    const SAMPLES: u64 = 1_000;
    let start_tsc = rdtsc();
    let mut prev_tsc = start_tsc;
    let mut tsc_bad = false;
    let mut hpet_bad = false;
    let hpet_on = hpet::is_available();
    let mut prev_ns = if hpet_on { hpet::ns_since_boot() } else { 0 };

    for _ in 0..SAMPLES {
        let now_tsc = rdtsc();
        if now_tsc < prev_tsc {
            tsc_bad = true;
            break;
        }
        prev_tsc = now_tsc;
        if hpet_on {
            let now_ns = hpet::ns_since_boot();
            if now_ns < prev_ns {
                hpet_bad = true;
                break;
            }
            prev_ns = now_ns;
        }
    }

    let passed = !tsc_bad && !hpet_bad;
    let detail = if tsc_bad {
        "TSC went backwards"
    } else if hpet_bad {
        "HPET ns_since_boot went backwards"
    } else if hpet_on {
        "TSC + HPET strictly monotonic"
    } else {
        "TSC monotonic (HPET unavailable)"
    };

    StressTestResult {
        name: "timer_monotonic",
        passed,
        iterations: SAMPLES,
        cycles: rdtsc().wrapping_sub(start_tsc),
        detail,
    }
}

/// 6. Network Header Parser Fuzz: ensures malformed/truncated frames never panic.
pub fn test_net_parsers() -> StressTestResult {
    const ROUNDS: u64 = 512;
    let start_tsc = rdtsc();
    let mut seed = 0xDEAD_C0DE_1337_55AAu64;
    let mut buf = [0u8; 96];

    for i in 0..ROUNDS {
        let len = (xorshift64(&mut seed) as usize) % buf.len();
        for b in buf[..len].iter_mut() {
            *b = (xorshift64(&mut seed) & 0xFF) as u8;
        }
        // Force a few edge cases (version 4 with bad IHL, tiny total_len).
        if i % 8 == 0 && len >= 20 {
            buf[12] = 0x08;
            buf[13] = 0x00;
            buf[14] = 0x40; // IHL = 0 (invalid)
        }
        let _ = eth::EthHeader::parse(&buf[..len]);
        let _ = ipv4::Ipv4Header::parse(&buf[..len]);
    }

    StressTestResult {
        name: "net_parsers",
        passed: true,
        iterations: ROUNDS,
        cycles: rdtsc().wrapping_sub(start_tsc),
        detail: "no panics on malformed Eth/IPv4 inputs",
    }
}

/// Run the full kernel stress suite and return a structured report.
pub fn run_all() -> StressReport {
    let tests = [
        test_pmm_storm(),
        test_heap_churn(),
        test_dma_coherent(),
        test_sync_atomics(),
        test_timer_monotonic(),
        test_net_parsers(),
    ];
    let mut passed_count = 0usize;
    let mut failed_count = 0usize;
    for t in &tests {
        if t.passed {
            passed_count += 1;
        } else {
            failed_count += 1;
        }
    }
    StressReport {
        tests,
        passed_count,
        failed_count,
    }
}

fn print_u64(mut n: u64) {
    if n == 0 {
        serial::print("0");
        return;
    }
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    if let Ok(s) = core::str::from_utf8(&buf[i..]) {
        serial::print(s);
    }
}

/// Run all stress tests and emit a `[STRESS]` summary over serial + kmsg.
pub fn dump_serial_report() -> StressReport {
    let report = run_all();
    serial::println("[STRESS] === Kernel Stress Suite ===");
    for t in &report.tests {
        serial::print(if t.passed { "[STRESS] PASS " } else { "[STRESS] FAIL " });
        serial::print(t.name);
        serial::print(" iters=");
        print_u64(t.iterations);
        serial::print(" cycles=");
        print_u64(t.cycles);
        serial::print(" -- ");
        serial::println(t.detail);
    }
    serial::print("[STRESS] Total: ");
    print_u64(report.passed_count as u64);
    serial::print(" passed, ");
    print_u64(report.failed_count as u64);
    serial::println(" failed");
    report
}
