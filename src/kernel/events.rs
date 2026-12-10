//! Unified Kernel Event & File/Process Watch Bus.
//!
//! Provides a bounded, lock-protected ring buffer of kernel events across
//! process lifecycle, VFS mutations, networking, memory pressure, and security.

use crate::sync::Spinlock;

pub const EVENT_PROC_SPAWN: u32 = 1 << 0;
pub const EVENT_PROC_EXIT: u32 = 1 << 1;
pub const EVENT_FS_CREATE: u32 = 1 << 2;
pub const EVENT_FS_WRITE: u32 = 1 << 3;
pub const EVENT_FS_DELETE: u32 = 1 << 4;
pub const EVENT_NET_LINK: u32 = 1 << 5;
pub const EVENT_MEM_PRESSURE: u32 = 1 << 6;
pub const EVENT_SEC_AUDIT: u32 = 1 << 7;
pub const EVENT_ALL: u32 = 0xFF;

pub const MAX_EVENTS: usize = 64;
pub const MAX_SUBSCRIBERS: usize = 32;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct KernelEvent {
    pub seq: u64,
    pub tick: u64,
    pub kind: u32,
    pub pid: u32,
    pub arg0: u64,
    pub arg1: u64,
    pub label: [u8; 32],
    pub label_len: u8,
}

impl KernelEvent {
    pub const EMPTY: Self = Self {
        seq: 0,
        tick: 0,
        kind: 0,
        pid: 0,
        arg0: 0,
        arg1: 0,
        label: [0; 32],
        label_len: 0,
    };

    pub fn label_str(&self) -> &str {
        let len = (self.label_len as usize).min(self.label.len());
        core::str::from_utf8(&self.label[..len]).unwrap_or("")
    }
}

struct EventBus {
    ring: [KernelEvent; MAX_EVENTS],
    next_seq: u64,
    subs: [(u32, u32); MAX_SUBSCRIBERS],
}

impl EventBus {
    const fn new() -> Self {
        Self {
            ring: [KernelEvent::EMPTY; MAX_EVENTS],
            next_seq: 1,
            subs: [(0, EVENT_ALL); MAX_SUBSCRIBERS],
        }
    }
}

static BUS: Spinlock<EventBus> = Spinlock::new(EventBus::new());

pub fn kind_name(kind: u32) -> &'static str {
    match kind {
        EVENT_PROC_SPAWN => "PROC_SPAWN",
        EVENT_PROC_EXIT => "PROC_EXIT",
        EVENT_FS_CREATE => "FS_CREATE",
        EVENT_FS_WRITE => "FS_WRITE",
        EVENT_FS_DELETE => "FS_DELETE",
        EVENT_NET_LINK => "NET_LINK",
        EVENT_MEM_PRESSURE => "MEM_PRESSURE",
        EVENT_SEC_AUDIT => "SEC_AUDIT",
        _ => "UNKNOWN",
    }
}

pub fn emit(kind: u32, pid: u32, arg0: u64, arg1: u64, label: &str) {
    let tick = crate::drivers::pit::get_ticks();
    let mut bus = BUS.lock();
    let seq = bus.next_seq;
    bus.next_seq = bus.next_seq.saturating_add(1);
    let idx = ((seq - 1) as usize) % MAX_EVENTS;
    let mut ev = KernelEvent::EMPTY;
    ev.seq = seq;
    ev.tick = tick;
    ev.kind = kind;
    ev.pid = pid;
    ev.arg0 = arg0;
    ev.arg1 = arg1;
    let bytes = label.as_bytes();
    let copy_len = bytes.len().min(ev.label.len());
    ev.label[..copy_len].copy_from_slice(&bytes[..copy_len]);
    ev.label_len = copy_len as u8;
    bus.ring[idx] = ev;
}

pub fn subscribe(pid: u32, mask: u32) -> Result<(), i64> {
    if pid == 0 {
        return Err(-22); // -EINVAL
    }
    let mut bus = BUS.lock();
    let mut free_idx = None;
    for (idx, slot) in bus.subs.iter_mut().enumerate() {
        if slot.0 == pid {
            slot.1 = mask;
            return Ok(());
        }
        if slot.0 == 0 && free_idx.is_none() {
            free_idx = Some(idx);
        }
    }
    match free_idx {
        Some(idx) => {
            bus.subs[idx] = (pid, mask);
            Ok(())
        }
        None => Err(-28), // -ENOSPC
    }
}

pub fn unsubscribe(pid: u32) {
    if pid == 0 {
        return;
    }
    let mut bus = BUS.lock();
    for slot in bus.subs.iter_mut() {
        if slot.0 == pid {
            *slot = (0, EVENT_ALL);
        }
    }
}

pub fn mask_for(pid: u32) -> u32 {
    let bus = BUS.lock();
    for &(sub_pid, mask) in bus.subs.iter() {
        if sub_pid == pid && pid != 0 {
            return mask;
        }
    }
    EVENT_ALL
}

pub fn poll_since(last_seq: u64, mask: u32, out: &mut [KernelEvent]) -> usize {
    poll_since_for(last_seq, mask, 0, true, out)
}

pub fn poll_since_for(
    last_seq: u64,
    mask: u32,
    caller_pid: u32,
    is_admin: bool,
    out: &mut [KernelEvent],
) -> usize {
    if out.is_empty() {
        return 0;
    }
    let bus = BUS.lock();
    let total = bus.next_seq.saturating_sub(1);
    if total == 0 || last_seq >= total {
        return 0;
    }
    let oldest = total.saturating_sub(MAX_EVENTS as u64 - 1).max(1);
    let start = (last_seq + 1).max(oldest);
    let mut count = 0usize;
    for seq in start..=total {
        if count >= out.len() {
            break;
        }
        let ev = bus.ring[((seq - 1) as usize) % MAX_EVENTS];
        if ev.seq == seq && (ev.kind & mask) != 0 {
            if !is_admin && (ev.pid != caller_pid || (ev.kind & EVENT_SEC_AUDIT) != 0) {
                continue;
            }
            out[count] = ev;
            count += 1;
        }
    }
    count
}

pub fn latest_seq() -> u64 {
    BUS.lock().next_seq.saturating_sub(1)
}
