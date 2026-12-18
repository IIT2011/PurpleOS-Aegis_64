//! Aegis Security Event Audit Ring Buffer.
//!
//! Records capability denials, capability drops, signature/trust failures,
//! and authentication/lock failures with monotonic sequence numbers.

use crate::sync::Spinlock;

pub const MAX_AUDIT_ENTRIES: usize = 128;

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AuditKind {
    CapDenied = 1,
    CapDrop = 2,
    SigFail = 3,
    AuthFail = 4,
    PolicyCheck = 5,
    UserSepDenied = 6,
    FwPolicy = 7,
    FwDrop = 8,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct AuditEntry {
    pub seq: u64,
    pub tick: u64,
    pub kind: u8,
    pub pid: u32,
    pub code: u64,
    pub detail: [u8; 32],
    pub detail_len: u8,
}

impl AuditEntry {
    pub const EMPTY: Self = Self {
        seq: 0,
        tick: 0,
        kind: 0,
        pid: 0,
        code: 0,
        detail: [0; 32],
        detail_len: 0,
    };

    pub fn kind_str(&self) -> &'static str {
        match self.kind {
            1 => "CAP_DENIED",
            2 => "CAP_DROP",
            3 => "SIG_FAIL",
            4 => "AUTH_FAIL",
            5 => "POLICY_CHK",
            6 => "USER_DENIED",
            7 => "FW_POLICY",
            8 => "FW_DROP",
            _ => "UNKNOWN",
        }
    }

    pub fn detail_str(&self) -> &str {
        let len = (self.detail_len as usize).min(self.detail.len());
        core::str::from_utf8(&self.detail[..len]).unwrap_or("")
    }
}

struct AuditLog {
    entries: [AuditEntry; MAX_AUDIT_ENTRIES],
    next_seq: u64,
    denial_count: u64,
}

impl AuditLog {
    const fn new() -> Self {
        Self {
            entries: [AuditEntry::EMPTY; MAX_AUDIT_ENTRIES],
            next_seq: 1,
            denial_count: 0,
        }
    }
}

static AUDIT_LOG: Spinlock<AuditLog> = Spinlock::new(AuditLog::new());

pub fn record(kind: AuditKind, pid: u32, code: u64, detail: &str) {
    let tick = crate::drivers::pit::get_ticks();
    {
        let mut log = AUDIT_LOG.lock();
        let seq = log.next_seq;
        log.next_seq = log.next_seq.saturating_add(1);
        if matches!(kind, AuditKind::CapDenied | AuditKind::SigFail | AuditKind::AuthFail | AuditKind::UserSepDenied) {
            log.denial_count = log.denial_count.saturating_add(1);
        }
        let idx = ((seq - 1) as usize) % MAX_AUDIT_ENTRIES;
        let mut e = AuditEntry::EMPTY;
        e.seq = seq;
        e.tick = tick;
        e.kind = kind as u8;
        e.pid = pid;
        e.code = code;
        let bytes = detail.as_bytes();
        let mut copy_len = bytes.len().min(e.detail.len());
        while copy_len > 0 && !detail.is_char_boundary(copy_len) {
            copy_len -= 1;
        }
        e.detail[..copy_len].copy_from_slice(&bytes[..copy_len]);
        e.detail_len = copy_len as u8;
        log.entries[idx] = e;
    }
    crate::kernel::events::emit(
        crate::kernel::events::EVENT_SEC_AUDIT,
        pid,
        kind as u64,
        code,
        detail,
    );
}

pub fn read_recent(out: &mut [AuditEntry]) -> usize {
    if out.is_empty() {
        return 0;
    }
    let log = AUDIT_LOG.lock();
    let total = log.next_seq.saturating_sub(1);
    if total == 0 {
        return 0;
    }
    let oldest = total.saturating_sub(MAX_AUDIT_ENTRIES as u64 - 1).max(1);
    let count = (total - oldest + 1) as usize;
    let take = count.min(out.len());
    let start = total - (take as u64) + 1;
    let mut written = 0usize;
    for seq in start..=total {
        out[written] = log.entries[((seq - 1) as usize) % MAX_AUDIT_ENTRIES];
        written += 1;
    }
    written
}

pub fn stats() -> (u64, u64) {
    let log = AUDIT_LOG.lock();
    (log.next_seq.saturating_sub(1), log.denial_count)
}
