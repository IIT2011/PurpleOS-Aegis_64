//! Platform services the networking engine needs from its host.
//!
//! In a Ring-3 Aegis64 process these are implemented over native
//! syscalls (secure random, monotonic/wall clock, authenticated root
//! store fetched once at service start). On a host they are implemented
//! with `std` for tests. Nothing here reaches into the kernel.

use alloc::vec::Vec;

/// Entropy, time, and trust roots.
pub trait Platform {
    /// Fill `out` with cryptographically secure random bytes.
    /// Implementations must fail closed (panic or trap) rather than
    /// return weak randomness: TLS handshake security depends on it.
    fn random(&mut self, out: &mut [u8]);

    /// Wall-clock time in seconds since the Unix epoch (SNTP-disciplined
    /// in Aegis64). Used only for certificate validity windows.
    fn unix_now(&mut self) -> i64;

    /// Monotonic milliseconds for I/O deadlines.
    fn now_ms(&mut self) -> u64;

    /// The authenticated PEM CA bundle (AegisDetect-verified before it
    /// reaches the networking engine). `None` means trust is
    /// unavailable and HTTPS must fail closed.
    fn roots_pem(&mut self) -> Option<Vec<u8>>;
}
