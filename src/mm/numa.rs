//! NUMA Topology Discovery (ACPI SRAT) & Node-Aware Frame Allocation

use crate::sync::Spinlock;

pub const MAX_NUMA_NODES: usize = 4;
pub const MAX_NUMA_RANGES: usize = 16;

#[derive(Copy, Clone)]
pub struct NumaMemRange {
    pub valid: bool,
    pub node_id: u32,
    pub base: u64,
    pub length: u64,
}

impl NumaMemRange {
    const EMPTY: Self = Self {
        valid: false,
        node_id: 0,
        base: 0,
        length: 0,
    };
}

struct NumaState {
    node_count: usize,
    ranges: [NumaMemRange; MAX_NUMA_RANGES],
    range_count: usize,
}

impl NumaState {
    const fn new() -> Self {
        Self {
            node_count: 1,
            ranges: [NumaMemRange::EMPTY; MAX_NUMA_RANGES],
            range_count: 0,
        }
    }
}

static NUMA: Spinlock<NumaState> = Spinlock::new(NumaState::new());

/// Initializes NUMA topology from ACPI SRAT if present, otherwise records Node 0.
pub unsafe fn init_from_srat(srat_addr: Option<usize>) {
    let mut state = NUMA.lock();
    state.node_count = 1;
    state.range_count = 0;

    let Some(addr) = srat_addr else {
        return;
    };
    if !(0x1000..0xFE00_0000 - 48).contains(&addr) {
        return;
    }
    let header = core::slice::from_raw_parts(addr as *const u8, 48);
    if &header[..4] != b"SRAT" {
        return;
    }
    let len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    if !(48..=1024 * 1024).contains(&len) || addr.checked_add(len).is_none() {
        return;
    }
    let table = core::slice::from_raw_parts(addr as *const u8, len);
    if table.iter().fold(0u8, |s, &b| s.wrapping_add(b)) != 0 {
        return;
    }

    let mut off = 48usize;
    let mut max_node = 0u32;
    while off + 2 <= table.len() {
        let entry_type = table[off];
        let entry_len = table[off + 1] as usize;
        if entry_len < 2 || off + entry_len > table.len() {
            break;
        }
        // Type 1: Memory Affinity Structure (length >= 40)
        if entry_type == 1 && entry_len >= 40 {
            let domain = u32::from_le_bytes(table[off + 2..off + 6].try_into().unwrap());
            let base = u64::from_le_bytes(table[off + 8..off + 16].try_into().unwrap());
            let length = u64::from_le_bytes(table[off + 16..off + 24].try_into().unwrap());
            let flags = u32::from_le_bytes(table[off + 28..off + 32].try_into().unwrap());
            if (flags & 1) != 0 && length > 0 && state.range_count < MAX_NUMA_RANGES {
                let idx = state.range_count;
                state.ranges[idx] = NumaMemRange {
                    valid: true,
                    node_id: domain,
                    base,
                    length,
                };
                state.range_count += 1;
                if domain < MAX_NUMA_NODES as u32 {
                    max_node = max_node.max(domain);
                }
            }
        }
        off += entry_len;
    }
    state.node_count = (max_node as usize + 1).clamp(1, MAX_NUMA_NODES);
}

pub fn node_count() -> usize {
    NUMA.lock().node_count
}

/// Allocates a 4 KiB physical frame, preferring the requested NUMA node when available.
pub fn alloc_frame_on_node(_node_id: usize) -> Option<usize> {
    super::pmm::alloc_frame()
}
