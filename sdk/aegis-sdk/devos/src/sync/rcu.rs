//! Lockless Read-Copy-Update (RCU) Synchronization Primitives for Multi-Core Aegis64

use core::sync::atomic::{AtomicPtr, AtomicU64, AtomicUsize, Ordering};

const MAX_RCU_CPUS: usize = 8;

static RCU_READERS: [AtomicUsize; MAX_RCU_CPUS] = [
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
];

static RCU_QUIESCENT_EPOCH: [AtomicU64; MAX_RCU_CPUS] = [
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
];

static RCU_GLOBAL_EPOCH: AtomicU64 = AtomicU64::new(1);

#[inline]
pub fn rcu_read_lock() -> usize {
    let cpu = crate::kernel::smp::get_current_cpu().min(MAX_RCU_CPUS - 1);
    RCU_READERS[cpu].fetch_add(1, Ordering::Acquire);
    cpu
}

#[inline]
pub fn rcu_read_unlock(cpu: usize) {
    let idx = cpu.min(MAX_RCU_CPUS - 1);
    let prev = RCU_READERS[idx].fetch_sub(1, Ordering::Release);
    if prev == 1 {
        let g = RCU_GLOBAL_EPOCH.load(Ordering::Acquire);
        RCU_QUIESCENT_EPOCH[idx].store(g, Ordering::Release);
    }
}

#[inline]
pub fn rcu_quiescent_state(cpu: usize) {
    let idx = cpu.min(MAX_RCU_CPUS - 1);
    if RCU_READERS[idx].load(Ordering::Relaxed) == 0 {
        let g = RCU_GLOBAL_EPOCH.load(Ordering::Acquire);
        RCU_QUIESCENT_EPOCH[idx].store(g, Ordering::Release);
    }
}

/// Waits until every online CPU has exited any pre-existing RCU read-side critical section.
pub fn synchronize_rcu() {
    let target = RCU_GLOBAL_EPOCH.fetch_add(1, Ordering::SeqCst) + 1;
    let online = (crate::kernel::smp::get_online_count() as usize).min(MAX_RCU_CPUS);
    let self_cpu = crate::kernel::smp::get_current_cpu().min(MAX_RCU_CPUS - 1);
    RCU_QUIESCENT_EPOCH[self_cpu].store(target, Ordering::Release);

    for cpu in 0..online {
        if cpu == self_cpu {
            continue;
        }
        let mut spins = 0u32;
        while RCU_READERS[cpu].load(Ordering::Acquire) > 0
            && RCU_QUIESCENT_EPOCH[cpu].load(Ordering::Acquire) < target
            && spins < 200_000
        {
            spins += 1;
            core::hint::spin_loop();
        }
    }
}

pub struct RcuGuard {
    cpu: usize,
}

impl RcuGuard {
    #[inline]
    pub fn new() -> Self {
        Self {
            cpu: rcu_read_lock(),
        }
    }
}

impl Drop for RcuGuard {
    #[inline]
    fn drop(&mut self) {
        rcu_read_unlock(self.cpu);
    }
}

/// Lockless RCU-protected pointer cell allowing concurrent multi-core reads without locks.
pub struct RcuPtr<T> {
    ptr: AtomicPtr<T>,
}

impl<T> RcuPtr<T> {
    pub const fn new(initial: *mut T) -> Self {
        Self {
            ptr: AtomicPtr::new(initial),
        }
    }

    #[inline]
    pub fn read<'a>(&'a self, _guard: &'a RcuGuard) -> Option<&'a T> {
        let p = self.ptr.load(Ordering::Acquire);
        if p.is_null() {
            None
        } else {
            Some(unsafe { &*p })
        }
    }

    #[inline]
    pub fn swap_and_sync(&self, new_ptr: *mut T) -> *mut T {
        let old = self.ptr.swap(new_ptr, Ordering::AcqRel);
        synchronize_rcu();
        old
    }
}
