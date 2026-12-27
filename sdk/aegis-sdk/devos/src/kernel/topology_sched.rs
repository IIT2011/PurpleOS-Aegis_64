//! Topology-Aware & Pluggable Scheduling (`sched-ext` style)
//!
//! Discovers hybrid P-core / E-core types (`CPUID.1AH`), SMT/Core/LLC topology (`CPUID.0BH`),
//! preserves cache affinity, and supports live-swappable scheduling policies.

use crate::arch::x86_64::cpu::cpuid;
use crate::kernel::task::TaskPriority;
use crate::sync::Spinlock;
use core::sync::atomic::{AtomicU8, Ordering};

pub const MAX_TOPO_CPUS: usize = crate::kernel::task::MAX_CPUS;

#[repr(u8)]
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum CoreKind {
    Unknown = 0,
    Efficiency = 1,  // Intel Atom / E-core (0x20)
    Performance = 2, // Intel Core / P-core (0x40)
}

#[repr(u8)]
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum SchedPolicy {
    Balanced = 0,
    GamingLowLatency = 1,
    ThroughputBatch = 2,
    PowerSave = 3,
}

impl SchedPolicy {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::GamingLowLatency,
            2 => Self::ThroughputBatch,
            3 => Self::PowerSave,
            _ => Self::Balanced,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Balanced => "Balanced",
            Self::GamingLowLatency => "GamingLowLatency",
            Self::ThroughputBatch => "ThroughputBatch",
            Self::PowerSave => "PowerSave",
        }
    }
}

#[derive(Copy, Clone)]
pub struct CpuTopologyNode {
    pub detected: bool,
    pub apic_id: u32,
    pub package_id: u32,
    pub core_id: u32,
    pub smt_id: u32,
    pub llc_domain: u32,
    pub core_kind: CoreKind,
}

impl CpuTopologyNode {
    const EMPTY: Self = Self {
        detected: false,
        apic_id: 0,
        package_id: 0,
        core_id: 0,
        smt_id: 0,
        llc_domain: 0,
        core_kind: CoreKind::Unknown,
    };
}

static TOPOLOGY: Spinlock<[CpuTopologyNode; MAX_TOPO_CPUS]> =
    Spinlock::new([CpuTopologyNode::EMPTY; MAX_TOPO_CPUS]);
static ACTIVE_POLICY: AtomicU8 = AtomicU8::new(SchedPolicy::Balanced as u8);

pub fn probe_current_cpu(cpu_idx: usize) {
    if cpu_idx >= MAX_TOPO_CPUS {
        return;
    }
    let max_leaf = cpuid(0, 0).eax;
    let mut node = CpuTopologyNode::EMPTY;
    node.detected = true;

    if max_leaf >= 0x0B {
        let smt = cpuid(0x0B, 0);
        let core = cpuid(0x0B, 1);
        let smt_shift = smt.eax & 0x1F;
        let core_shift = core.eax & 0x1F;
        let x2apic_id = core.edx;
        node.apic_id = x2apic_id;
        node.smt_id = x2apic_id & ((1u32 << smt_shift.min(16)) - 1);
        node.core_id = (x2apic_id >> smt_shift.min(16)) & ((1u32 << core_shift.saturating_sub(smt_shift).min(16)) - 1);
        node.package_id = x2apic_id >> core_shift.min(31);
        node.llc_domain = node.package_id;
    } else {
        let info = cpuid(1, 0);
        node.apic_id = (info.ebx >> 24) & 0xFF;
        node.core_id = cpu_idx as u32;
    }

    if max_leaf >= 0x1A {
        let hybrid = cpuid(0x1A, 0);
        let core_type = (hybrid.eax >> 24) & 0xFF;
        node.core_kind = match core_type {
            0x20 => CoreKind::Efficiency,
            0x40 => CoreKind::Performance,
            _ => CoreKind::Unknown,
        };
    }

    TOPOLOGY.lock()[cpu_idx] = node;
}

pub fn set_policy(policy: SchedPolicy) {
    ACTIVE_POLICY.store(policy as u8, Ordering::Release);
}

pub fn current_policy() -> SchedPolicy {
    SchedPolicy::from_u8(ACTIVE_POLICY.load(Ordering::Acquire))
}

pub fn time_slice_for(prio: TaskPriority) -> u64 {
    match current_policy() {
        SchedPolicy::Balanced => match prio {
            TaskPriority::High => 20,
            TaskPriority::Normal => 10,
            TaskPriority::Low => 5,
            TaskPriority::Idle => 1,
        },
        SchedPolicy::GamingLowLatency => match prio {
            TaskPriority::High => 8,
            TaskPriority::Normal => 4,
            TaskPriority::Low => 2,
            TaskPriority::Idle => 1,
        },
        SchedPolicy::ThroughputBatch => match prio {
            TaskPriority::High => 32,
            TaskPriority::Normal => 20,
            TaskPriority::Low => 10,
            TaskPriority::Idle => 1,
        },
        SchedPolicy::PowerSave => match prio {
            TaskPriority::High => 12,
            TaskPriority::Normal => 8,
            TaskPriority::Low => 6,
            TaskPriority::Idle => 1,
        },
    }
}

/// Scores candidate CPUs based on affinity mask, cache-domain stickiness,
/// and hybrid P-core / E-core preference under the active `SchedPolicy`.
pub fn select_best_cpu(
    affinity: u64,
    last_cpu: usize,
    prio: TaskPriority,
    online_cpus: usize,
    loads: &[usize; MAX_TOPO_CPUS],
) -> usize {
    let topo = TOPOLOGY.lock();
    let policy = current_policy();
    let limit = online_cpus.clamp(1, MAX_TOPO_CPUS);
    let last_llc = topo.get(last_cpu).map_or(0, |n| n.llc_domain);

    let mut best_cpu = last_cpu.min(limit - 1);
    let mut best_score = i64::MIN;

    for cpu in 0..limit {
        if affinity != 0 && (affinity & (1u64 << cpu)) == 0 {
            continue;
        }
        let mut score = -(loads[cpu] as i64) * 100;
        if cpu == last_cpu {
            score += match policy {
                SchedPolicy::ThroughputBatch => 45,
                SchedPolicy::Balanced => 25,
                SchedPolicy::GamingLowLatency => 15,
                SchedPolicy::PowerSave => 20,
            };
        } else if topo[cpu].llc_domain == last_llc {
            score += 10;
        }

        match (policy, prio, topo[cpu].core_kind) {
            (SchedPolicy::GamingLowLatency, TaskPriority::High | TaskPriority::Normal, CoreKind::Performance) => {
                score += 60;
            }
            (SchedPolicy::PowerSave, _, CoreKind::Efficiency) => score += 50,
            (_, TaskPriority::Low | TaskPriority::Idle, CoreKind::Efficiency) => score += 30,
            (_, TaskPriority::High, CoreKind::Performance) => score += 30,
            _ => {}
        }

        if score > best_score {
            best_score = score;
            best_cpu = cpu;
        }
    }
    best_cpu
}

pub fn snapshot() -> ([CpuTopologyNode; MAX_TOPO_CPUS], SchedPolicy) {
    (*TOPOLOGY.lock(), current_policy())
}
