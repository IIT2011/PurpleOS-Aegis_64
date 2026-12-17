//! Sampled drop/allow log ring (design §28.4): 64 entries, RAM-only,
//! oldest overwritten. Sampling is the caller's job (`vg-ratelimit`).

#![cfg_attr(not(test), no_std)]

use voidgate_abi::PacketCtx;

pub const MAX_LOG: usize = 64;
pub const RULE_DEFAULT: u64 = 0;
pub const RULE_IMPLICIT: u64 = u64::MAX;

#[derive(Clone, Copy, Debug, Default)]
pub struct LogEntry {
    pub tick: u64,
    pub hook: u32,
    pub verdict: u32,
    pub rule_id: u64,
    pub proto: u8,
    pub src_ip: [u8; 4],
    pub dst_ip: [u8; 4],
    pub src_port: u16,
    pub dst_port: u16,
    pub icmp_type: u8,
    pub owner_uid: u16,
    pub owner_app_hash: u64,
    pub classification: u8, // vg-policy PktClass as u8 (0 new,1 est,2 rel,3 inv)
}

#[derive(Clone)]
pub struct LogRing {
    entries: [Option<LogEntry>; MAX_LOG],
    head: usize,
    count: usize,
}

impl Default for LogRing {
    fn default() -> Self {
        Self { entries: [None; MAX_LOG], head: 0, count: 0 }
    }
}

impl LogRing {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, entry: LogEntry) {
        self.entries[self.head] = Some(entry);
        self.head = (self.head + 1) % MAX_LOG;
        if self.count < MAX_LOG {
            self.count += 1;
        }
    }

    pub fn from_ctx(ctx: &PacketCtx, verdict: u32, rule_id: u64, classification: u8) -> LogEntry {
        LogEntry {
            tick: ctx.tick,
            hook: ctx.hook,
            verdict,
            rule_id,
            proto: ctx.proto,
            src_ip: ctx.src_ip,
            dst_ip: ctx.dst_ip,
            src_port: ctx.src_port,
            dst_port: ctx.dst_port,
            icmp_type: ctx.icmp_type,
            owner_uid: ctx.owner_uid,
            owner_app_hash: ctx.owner_app_hash,
            classification,
        }
    }

    /// Drain up to `max` entries oldest-first (consume-on-copy is the
    /// caller's contract at the syscall boundary, design D.7: entries
    /// here are removed by `drain` only after the caller has copied).
    pub fn drain(&mut self, max: usize) -> alloc::vec::Vec<LogEntry> {
        let n = max.min(self.count);
        let mut out = alloc::vec::Vec::with_capacity(n);
        for _ in 0..n {
            let idx = (self.head + MAX_LOG - self.count) % MAX_LOG;
            if let Some(e) = self.entries[idx].take() {
                out.push(e);
            }
            self.count -= 1;
        }
        out
    }

    pub fn len(&self) -> usize {
        self.count
    }
}

extern crate alloc;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_overwrites_oldest_and_drains_in_order() {
        let mut ring = LogRing::new();
        for i in 0..70u64 {
            ring.push(LogEntry { tick: i, ..Default::default() });
        }
        assert_eq!(ring.len(), MAX_LOG);
        let drained = ring.drain(3);
        assert_eq!(drained.len(), 3);
        assert_eq!(drained[0].tick, 6, "oldest retained is tick 6 after 70 pushes into 64 ring");
        assert_eq!(ring.len(), MAX_LOG - 3);
    }
}
