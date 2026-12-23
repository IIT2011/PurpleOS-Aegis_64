//! Boot Phase Timing & System-Wide Health Watchdog.

use core::sync::atomic::{AtomicU64, Ordering};

#[repr(usize)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BootPhase {
    CoreInit = 0,
    MemoryInit = 1,
    DriversInit = 2,
    StorageMount = 3,
    NetworkInit = 4,
    CompositorInit = 5,
    ShellReady = 6,
}

pub const BOOT_PHASE_NAMES: [&str; 7] = [
    "CoreInit",
    "MemoryInit",
    "DriversInit",
    "StorageMount",
    "NetworkInit",
    "CompositorInit",
    "ShellReady",
];

static BOOT_PHASE_MS: [AtomicU64; 7] = [
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
];

pub fn mark_boot_phase(phase: BootPhase) {
    let ms = crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks());
    BOOT_PHASE_MS[phase as usize].store(ms, Ordering::Relaxed);
}

pub fn boot_timings_ms() -> [u64; 7] {
    [
        BOOT_PHASE_MS[0].load(Ordering::Relaxed),
        BOOT_PHASE_MS[1].load(Ordering::Relaxed),
        BOOT_PHASE_MS[2].load(Ordering::Relaxed),
        BOOT_PHASE_MS[3].load(Ordering::Relaxed),
        BOOT_PHASE_MS[4].load(Ordering::Relaxed),
        BOOT_PHASE_MS[5].load(Ordering::Relaxed),
        BOOT_PHASE_MS[6].load(Ordering::Relaxed),
    ]
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct SystemHealthReport {
    pub uptime_ms: u64,
    pub heap_allocated: u64,
    pub heap_total: u64,
    pub heap_frag_pct: u8,
    pub heap_pressure: u8,
    pub pmm_free_bytes: u64,
    pub pmm_total_bytes: u64,
    pub active_tasks: u32,
    pub net_rx_packets: u64,
    pub net_tx_packets: u64,
    pub loopback_packets: u64,
    pub sec_audit_total: u64,
    pub sec_denials: u64,
    pub event_seq: u64,
    pub overall_status: u8,
    pub boot_phases_ms: [u64; 7],
}

pub fn collect_report() -> SystemHealthReport {
    let heap = crate::mm::heap::diagnostics();
    let pmm_free_bytes = (crate::mm::pmm::free_frames_count() as u64) * 4096;
    let pmm_total_bytes = (crate::mm::pmm::total_frames_count() as u64) * 4096;
    #[cfg(target_arch = "x86_64")]
    let net_stats = crate::net::get_stats();
    #[cfg(target_arch = "aarch64")]
    let net_stats = (0u64, 0u64);
    let (sec_audit_total, sec_denials) = crate::crypto::audit::stats();
    let active_tasks = crate::kernel::task::active_task_count() as u32;
    let overall_status = if heap.pressure >= 2 || pmm_free_bytes < 512 * 1024 {
        2
    } else if heap.pressure == 1 || sec_denials > 0 {
        1
    } else {
        0
    };

    SystemHealthReport {
        uptime_ms: crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks()),
        heap_allocated: heap.allocated_bytes as u64,
        heap_total: heap.total_bytes as u64,
        heap_frag_pct: heap.fragmentation_pct,
        heap_pressure: heap.pressure,
        pmm_free_bytes,
        pmm_total_bytes,
        active_tasks,
        net_rx_packets: {
            #[cfg(target_arch = "x86_64")]
            {
                net_stats.rx_packets
            }
            #[cfg(target_arch = "aarch64")]
            {
                net_stats.0
            }
        },
        net_tx_packets: {
            #[cfg(target_arch = "x86_64")]
            {
                net_stats.tx_packets
            }
            #[cfg(target_arch = "aarch64")]
            {
                net_stats.1
            }
        },
        loopback_packets: {
            #[cfg(target_arch = "x86_64")]
            {
                crate::net::loopback_packet_count()
            }
            #[cfg(target_arch = "aarch64")]
            {
                0
            }
        },
        sec_audit_total,
        sec_denials,
        event_seq: crate::kernel::events::latest_seq(),
        overall_status,
        boot_phases_ms: boot_timings_ms(),
    }
}

#[derive(Copy, Clone, Default, Debug)]
pub struct ExtendedDiagnostics {
    pub block_cache_hits: u64,
    pub block_cache_misses: u64,
    pub block_cache_used: usize,
    pub block_cache_total: usize,
    pub fw_enabled: bool,
    pub fw_rules: usize,
    pub fw_dropped_in: u64,
    pub fw_dropped_out: u64,
    pub cpu_temp_c: Option<i32>,
    pub aslr_enabled: bool,
}

pub fn extended_diagnostics() -> ExtendedDiagnostics {
    let (hits, misses, used, total) = crate::drivers::block_dev::cache_stats();
    #[cfg(target_arch = "x86_64")]
    let (fw_enabled, fw_rules, fw_dropped_in, fw_dropped_out) = crate::kernel::sys_services::stats();
    #[cfg(target_arch = "aarch64")]
    let (fw_enabled, fw_rules, fw_dropped_in, fw_dropped_out) = (false, 0, 0, 0);
    ExtendedDiagnostics {
        block_cache_hits: hits,
        block_cache_misses: misses,
        block_cache_used: used,
        block_cache_total: total,
        fw_enabled,
        fw_rules,
        fw_dropped_in,
        fw_dropped_out,
        cpu_temp_c: {
            #[cfg(target_arch = "x86_64")]
            {
                crate::kernel::power::cpu_thermal_celsius()
            }
            #[cfg(target_arch = "aarch64")]
            {
                None
            }
        },
        aslr_enabled: true,
    }
}
