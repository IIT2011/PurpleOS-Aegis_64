#[cfg(target_arch = "x86_64")]
pub mod rcu;
pub mod spinlock;

#[cfg(target_arch = "x86_64")]
pub use rcu::{rcu_quiescent_state, rcu_read_lock, rcu_read_unlock, synchronize_rcu, RcuGuard, RcuPtr};
pub use spinlock::{Spinlock, SpinlockGuard};
