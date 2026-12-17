//! Token-bucket rate limiters (design §17). Integer math in milli-tokens;
//! ticks are kernel PIT units at 100 Hz.

#![cfg_attr(not(test), no_std)]

#[derive(Clone, Copy, Debug)]
pub struct Bucket {
    rate_per_sec: u32,
    burst: u32,
    tokens_milli: u64,
    last_tick: u64,
    initialized: bool,
}

impl Bucket {
    pub const fn new(rate_per_sec: u32, burst: u32) -> Self {
        Self { rate_per_sec, burst, tokens_milli: 0, last_tick: 0, initialized: false }
    }

    fn refill(&mut self, tick: u64) {
        if !self.initialized {
            self.tokens_milli = self.burst as u64 * 1000;
            self.last_tick = tick;
            self.initialized = true;
            return;
        }
        let elapsed = tick.wrapping_sub(self.last_tick);
        self.last_tick = tick;
        // 100 ticks = 1 second; saturating so a wrap/huge elapsed can
        // never overflow into a small token count.
        let add = (elapsed as u64)
            .saturating_mul(self.rate_per_sec as u64)
            .saturating_mul(10);
        let cap = self.burst as u64 * 1000;
        self.tokens_milli = self.tokens_milli.saturating_add(add).min(cap);
    }

    /// Take one token if available.
    pub fn allow(&mut self, tick: u64) -> bool {
        if self.rate_per_sec == 0 {
            return true; // limiter disabled by configuration
        }
        self.refill(tick);
        if self.tokens_milli >= 1000 {
            self.tokens_milli -= 1000;
            true
        } else {
            false
        }
    }
}

/// The standard bucket set (design §17 table).
#[derive(Clone, Copy)]
pub struct RateLimiters {
    pub global_log: Bucket,
    pub icmp_to_us: Bucket,
    pub icmp_errors: Bucket,
    pub reject_gen: Bucket,
    pub arp_requests: Bucket,
    pub inbound_new: Bucket,
}

impl RateLimiters {
    pub fn new() -> Self {
        Self {
            global_log: Bucket::new(10, 60),
            icmp_to_us: Bucket::new(1, 4),
            icmp_errors: Bucket::new(10, 20),
            reject_gen: Bucket::new(10, 20),
            arp_requests: Bucket::new(10, 20),
            inbound_new: Bucket::new(50, 100),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket_burst_then_refill() {
        let mut b = Bucket::new(10, 3);
        assert!(b.allow(0));
        assert!(b.allow(0));
        assert!(b.allow(0));
        assert!(!b.allow(0), "burst exhausted");
        // +300ms at 10/s = 3 tokens.
        assert!(b.allow(30));
        assert!(b.allow(30));
        assert!(b.allow(30));
        assert!(!b.allow(30));
    }

    #[test]
    fn disabled_bucket_always_allows() {
        let mut b = Bucket::new(0, 0);
        for _ in 0..100 {
            assert!(b.allow(1000));
        }
    }

    #[test]
    fn inbound_new_limiter_caps_at_burst() {
        let mut rl = RateLimiters::new();
        let mut allowed = 0;
        for _ in 0..150 {
            if rl.inbound_new.allow(500) {
                allowed += 1;
            }
        }
        assert_eq!(allowed, 100);
    }
}
