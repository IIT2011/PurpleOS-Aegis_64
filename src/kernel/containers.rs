//! Lightweight Container Isolation: Namespaces & Control Groups (`cgroups`)

use crate::sync::Spinlock;

pub const MAX_CGROUPS: usize = 16;

#[derive(Copy, Clone)]
pub struct Cgroup {
    pub active: bool,
    pub name: [u8; 24],
    pub name_len: usize,
    pub mem_limit_bytes: u64,
    pub mem_used_bytes: u64,
    pub cpu_shares: u32,
    pub max_tasks: u16,
    pub active_tasks: u16,
    pub uts_hostname: [u8; 32],
    pub uts_len: usize,
    pub net_isolated: bool,
}

impl Cgroup {
    const EMPTY: Self = Self {
        active: false,
        name: [0; 24],
        name_len: 0,
        mem_limit_bytes: 0,
        mem_used_bytes: 0,
        cpu_shares: 1024,
        max_tasks: 32,
        active_tasks: 0,
        uts_hostname: [0; 32],
        uts_len: 0,
        net_isolated: false,
    };
}

static CGROUPS: Spinlock<[Cgroup; MAX_CGROUPS]> = Spinlock::new({
    let mut arr = [Cgroup::EMPTY; MAX_CGROUPS];
    arr[0].active = true;
    arr[0].name[0] = b'r';
    arr[0].name[1] = b'o';
    arr[0].name[2] = b'o';
    arr[0].name[3] = b't';
    arr[0].name_len = 4;
    arr[0].mem_limit_bytes = u64::MAX;
    arr
});

pub fn create(
    name: &str,
    mem_limit_bytes: u64,
    cpu_shares: u32,
    max_tasks: u16,
    net_isolated: bool,
) -> Result<u16, &'static str> {
    let mut cg = CGROUPS.lock();
    let idx = cg
        .iter()
        .position(|c| !c.active)
        .ok_or("Cgroup table full")?;
    let mut entry = Cgroup::EMPTY;
    entry.active = true;
    let b = name.as_bytes();
    let len = b.len().min(entry.name.len());
    entry.name[..len].copy_from_slice(&b[..len]);
    entry.name_len = len;
    entry.mem_limit_bytes = mem_limit_bytes;
    entry.cpu_shares = cpu_shares.max(1);
    entry.max_tasks = max_tasks.max(1);
    entry.net_isolated = net_isolated;
    cg[idx] = entry;
    Ok(idx as u16)
}

pub fn charge_memory(cgroup_id: u16, bytes: u64) -> Result<(), &'static str> {
    let mut cg = CGROUPS.lock();
    let idx = cgroup_id as usize;
    if idx >= MAX_CGROUPS || !cg[idx].active {
        return Err("Invalid cgroup ID");
    }
    let next = cg[idx].mem_used_bytes.saturating_add(bytes);
    if cg[idx].mem_limit_bytes != u64::MAX && next > cg[idx].mem_limit_bytes {
        return Err("Cgroup memory limit exceeded");
    }
    cg[idx].mem_used_bytes = next;
    Ok(())
}

/// Best-effort release used from teardown paths that cannot fail: an
/// invalid or already-destroyed cgroup has nothing left to uncharge.
pub fn uncharge_memory(cgroup_id: u16, bytes: u64) {
    let mut cg = CGROUPS.lock();
    let idx = cgroup_id as usize;
    if idx < MAX_CGROUPS && cg[idx].active {
        cg[idx].mem_used_bytes = cg[idx].mem_used_bytes.saturating_sub(bytes);
    }
}

pub fn register_task(cgroup_id: u16) -> Result<(), &'static str> {
    let mut cg = CGROUPS.lock();
    let idx = cgroup_id as usize;
    if idx >= MAX_CGROUPS || !cg[idx].active {
        return Err("Invalid cgroup ID");
    }
    if cg[idx].active_tasks >= cg[idx].max_tasks {
        return Err("Cgroup task limit exceeded");
    }
    cg[idx].active_tasks += 1;
    Ok(())
}

/// Deactivate a cgroup. There was no teardown path at all before this:
/// a cgroup could only ever be reused by `create()` after its slot was
/// freed, which never happened. Callers must have unregistered every task
/// and uncharged every byte first; the root cgroup cannot be destroyed.
pub fn destroy(cgroup_id: u16) -> Result<(), &'static str> {
    let mut cg = CGROUPS.lock();
    let idx = cgroup_id as usize;
    if idx == 0 || idx >= MAX_CGROUPS || !cg[idx].active {
        return Err("Invalid cgroup ID");
    }
    if cg[idx].active_tasks != 0 {
        return Err("Cgroup still has active tasks");
    }
    if cg[idx].mem_used_bytes != 0 {
        return Err("Cgroup still has charged memory");
    }
    cg[idx] = Cgroup::EMPTY;
    Ok(())
}

/// Best-effort counterpart to `register_task` for task teardown, which
/// cannot report an error; an invalid id simply decrements nothing.
pub fn unregister_task(cgroup_id: u16) {
    let mut cg = CGROUPS.lock();
    let idx = cgroup_id as usize;
    if idx < MAX_CGROUPS && cg[idx].active {
        cg[idx].active_tasks = cg[idx].active_tasks.saturating_sub(1);
    }
}
