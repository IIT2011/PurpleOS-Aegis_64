//! Host harness for the kernel's Glassy Engine.
//!
//! The engine sources are included verbatim from `src/glassy/`; the only
//! kernel facility they use outside their own module tree is the monotonic
//! clock, which is stubbed here.  This lets the pure clock/spring/math logic
//! be unit-tested on the host without booting the kernel.

extern crate alloc;

pub mod drivers {
    pub mod pit {
        /// Host stand-in for the kernel monotonic clock.
        pub fn monotonic_nanos() -> u64 {
            0
        }
    }

    pub mod serial {
        // The engine's profiling lines are irrelevant on the host.
        pub fn print(_text: &str) {}
        pub fn print_u64(_value: u64) {}
        pub fn println(_text: &str) {}
    }
}

#[path = "../../../src/glassy/mod.rs"]
pub mod glassy;

#[cfg(test)]
mod tests;
