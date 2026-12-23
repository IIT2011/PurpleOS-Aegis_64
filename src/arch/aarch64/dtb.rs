//! Minimal flattened device tree (FDT/DTB) reader for early aarch64 boot.
//!
//! Only what the kernel needs before memory management exists: RAM base and
//! size, and the PL011 UART base.  Every access is bounds-checked against the
//! header's total size; a malformed tree disables discovery instead of
//! faulting.

use core::sync::atomic::{AtomicUsize, Ordering};

const FDT_MAGIC: u32 = 0xd00d_feed;
const FDT_BEGIN_NODE: u32 = 1;
const FDT_END_NODE: u32 = 2;
const FDT_PROP: u32 = 3;
const FDT_NOP: u32 = 4;
const FDT_END: u32 = 9;
const MAX_DEPTH: usize = 32;

static UART_BASE: AtomicUsize = AtomicUsize::new(0);
static MEMORY_BASE: AtomicUsize = AtomicUsize::new(0);
static MEMORY_SIZE: AtomicUsize = AtomicUsize::new(0);
static GIC_BASE: AtomicUsize = AtomicUsize::new(0);
const MAX_CPUS: usize = 8;
static CPU_IDS: [AtomicUsize; MAX_CPUS] = [const { AtomicUsize::new(0) }; MAX_CPUS];
static CPU_COUNT: AtomicUsize = AtomicUsize::new(0);
static PSCI_METHOD: AtomicUsize = AtomicUsize::new(0); // 0 none, 1 hvc, 2 smc

pub fn uart_base() -> Option<usize> {
    match UART_BASE.load(Ordering::Relaxed) {
        0 => None,
        value => Some(value),
    }
}

pub fn cpu_count() -> usize {
    CPU_COUNT.load(Ordering::Relaxed)
}

pub fn cpu_mpidr(index: usize) -> Option<usize> {
    (index < cpu_count()).then(|| CPU_IDS[index].load(Ordering::Relaxed))
}

/// 0 = no PSCI, 1 = HVC conduit, 2 = SMC conduit.
pub fn psci_method() -> usize {
    PSCI_METHOD.load(Ordering::Relaxed)
}

pub fn gic_base() -> Option<usize> {
    match GIC_BASE.load(Ordering::Relaxed) {
        0 => None,
        value => Some(value),
    }
}

pub fn memory() -> Option<(usize, usize)> {
    let base = MEMORY_BASE.load(Ordering::Relaxed);
    let size = MEMORY_SIZE.load(Ordering::Relaxed);
    (base != 0 && size != 0).then_some((base, size))
}

fn be32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset + 4)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn align4(value: usize) -> usize {
    (value + 3) & !3
}

fn cstr(data: &[u8], offset: usize) -> Option<&[u8]> {
    let rest = data.get(offset..)?;
    let end = rest.iter().position(|&byte| byte == 0)?;
    Some(&rest[..end])
}

fn compatible_has(value: &[u8], wanted: &[u8]) -> bool {
    value
        .split(|&byte| byte == 0)
        .any(|entry| entry == wanted)
}

/// Parse the DTB at `address`.  Returns false when it is absent or invalid.
pub fn init(address: usize) -> bool {
    if address == 0 {
        return false;
    }
    let header = unsafe { core::slice::from_raw_parts(address as *const u8, 40) };
    if be32(header, 0) != Some(FDT_MAGIC) {
        return false;
    }
    let Some(total) = be32(header, 4).map(|value| value as usize) else {
        return false;
    };
    if total < 40 {
        return false;
    }
    let data = unsafe { core::slice::from_raw_parts(address as *const u8, total) };
    let Some(struct_off) = be32(data, 8).map(|value| value as usize) else {
        return false;
    };
    let Some(strings_off) = be32(data, 12).map(|value| value as usize) else {
        return false;
    };

    let mut offset = struct_off;
    let mut depth = 0usize;
    let mut address_cells = 2usize;
    let mut size_cells = 2usize;
    // Per-depth node state: property order is not fixed and nodes nest, so a
    // child must never discard its parent's pending reg/compatible flags.
    let mut node_regs = [None::<(usize, usize)>; MAX_DEPTH];
    let mut node_flags = [0u8; MAX_DEPTH]; // bit 0 memory, bit 1 uart, bit 2 gic
    loop {
        let Some(token) = be32(data, offset) else {
            return false;
        };
        offset += 4;
        match token {
            FDT_BEGIN_NODE => {
                if depth >= MAX_DEPTH {
                    return false;
                }
                let Some(name) = cstr(data, offset) else {
                    return false;
                };
                offset = align4(offset + name.len() + 1);
                node_regs[depth] = None;
                let mut flags = 0u8;
                if name == b"memory" || name.starts_with(b"memory@") {
                    flags |= 1;
                }
                if name.starts_with(b"cpu@") {
                    flags |= 8;
                }
                if name == b"psci" {
                    flags |= 16;
                }
                node_flags[depth] = flags;
                depth += 1;
            }
            FDT_END_NODE => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
                if let Some((base, size)) = node_regs[depth] {
                    let flags = node_flags[depth];
                    if flags & 1 != 0 && MEMORY_BASE.load(Ordering::Relaxed) == 0 {
                        MEMORY_BASE.store(base, Ordering::Relaxed);
                        MEMORY_SIZE.store(size, Ordering::Relaxed);
                    }
                    if flags & 2 != 0 && UART_BASE.load(Ordering::Relaxed) == 0 {
                        UART_BASE.store(base, Ordering::Relaxed);
                    }
                    if flags & 4 != 0 && GIC_BASE.load(Ordering::Relaxed) == 0 {
                        GIC_BASE.store(base, Ordering::Relaxed);
                    }
                }
            }
            FDT_PROP => {
                let Some(len) = be32(data, offset).map(|value| value as usize) else {
                    return false;
                };
                let Some(name_off) = be32(data, offset + 4).map(|value| value as usize) else {
                    return false;
                };
                offset += 8;
                let Some(value) = data.get(offset..offset + len) else {
                    return false;
                };
                offset = align4(offset + len);
                let Some(prop) = cstr(data, strings_off + name_off) else {
                    return false;
                };
                match prop {
                    // Only the root's cell counts apply to the nodes we
                    // consume (memory, UART, GIC); nested buses must not leak
                    // their own layout into later siblings.
                    b"#address-cells" if depth == 1 => {
                        address_cells = be32(value, 0).unwrap_or(2) as usize;
                    }
                    b"#size-cells" if depth == 1 => {
                        size_cells = be32(value, 0).unwrap_or(2) as usize;
                    }
                    b"method" if node_flags[depth - 1] & 16 != 0 => {
                        // String properties are NUL-terminated.
                        let conduit = value.split(|&byte| byte == 0).next().unwrap_or(value);
                        PSCI_METHOD.store(
                            match conduit {
                                b"hvc" => 1,
                                b"smc" => 2,
                                _ => 0,
                            },
                            Ordering::Relaxed,
                        );
                    }
                    b"compatible" => {
                        if compatible_has(value, b"arm,pl011") {
                            node_flags[depth - 1] |= 2;
                        }
                        if compatible_has(value, b"memory") {
                            node_flags[depth - 1] |= 1;
                        }
                        if compatible_has(value, b"arm,cortex-a15-gic")
                            || compatible_has(value, b"arm,gic-400")
                        {
                            node_flags[depth - 1] |= 4;
                        }
                    }
                    b"reg" if node_flags[depth - 1] & 8 != 0 && value.len() == 4 => {
                        let count = CPU_COUNT.load(Ordering::Relaxed);
                        if count < MAX_CPUS {
                            CPU_IDS[count].store(be32(value, 0).unwrap_or(0) as usize, Ordering::Relaxed);
                            CPU_COUNT.store(count + 1, Ordering::Relaxed);
                        }
                    }
                    b"reg" => {
                        let base = match address_cells {
                            1 => be32(value, 0).map(|v| v as usize),
                            2 => match (be32(value, 0), be32(value, 4)) {
                                (Some(hi), Some(lo)) => Some(((hi as usize) << 32) | lo as usize),
                                _ => None,
                            },
                            _ => None,
                        };
                        let size_off = address_cells * 4;
                        let size = match size_cells {
                            1 => be32(value, size_off).map(|v| v as usize),
                            2 => match (be32(value, size_off), be32(value, size_off + 4)) {
                                (Some(hi), Some(lo)) => Some(((hi as usize) << 32) | lo as usize),
                                _ => None,
                            },
                            _ => None,
                        };
                        if let (Some(base), Some(size)) = (base, size) {
                            node_regs[depth - 1] = Some((base, size));
                        }
                    }
                    _ => {}
                }
            }
            FDT_NOP => {}
            FDT_END => return depth == 0,
            _ => return false,
        }
    }
}
