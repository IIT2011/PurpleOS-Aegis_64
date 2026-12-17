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
    /// Bumped on every push: a peek→consume pair is only honoured when
    /// nothing was pushed in between (otherwise entries are kept; a
    /// duplicate on the next read is acceptable, loss is not).
    seq: u64,
}

impl Default for LogRing {
    fn default() -> Self {
        Self { entries: [None; MAX_LOG], head: 0, count: 0, seq: 0 }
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
        self.seq = self.seq.wrapping_add(1);
    }

    /// Ring generation for the peek/consume race guard.
    pub fn generation(&self) -> u64 {
        self.seq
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

    /// Oldest-first view without removing entries (D.7 consume-on-copy:
    /// entries leave the ring only after the kernel copy-out succeeded).
    pub fn peek(&self, max: usize) -> alloc::vec::Vec<LogEntry> {
        let n = max.min(self.count);
        let mut out = alloc::vec::Vec::with_capacity(n);
        for i in 0..n {
            let idx = (self.head + MAX_LOG - self.count + i) % MAX_LOG;
            if let Some(e) = self.entries[idx] {
                out.push(e);
            }
        }
        out
    }

    /// Remove the oldest `n` entries after a successful copy-out.
    pub fn consume(&mut self, n: usize) {
        let n = n.min(self.count);
        for _ in 0..n {
            let idx = (self.head + MAX_LOG - self.count) % MAX_LOG;
            self.entries[idx] = None;
            self.count -= 1;
        }
    }

    /// Drain up to `max` entries oldest-first. Used by host-side callers;
    /// the syscall path uses `peek` + `consume` (D.7).
    pub fn drain(&mut self, max: usize) -> alloc::vec::Vec<LogEntry> {
        let out = self.peek(max);
        self.consume(out.len());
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
