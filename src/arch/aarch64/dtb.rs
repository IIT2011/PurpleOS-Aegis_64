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

pub fn uart_base() -> Option<usize> {
    match UART_BASE.load(Ordering::Relaxed) {
        0 => None,
        value => Some(value),
    }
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
    let mut node_reg: Option<(usize, usize)> = None;
    let mut node_is_memory = false;
    let mut node_is_uart = false;
    let mut node_is_gic = false;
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
                depth += 1;
                node_reg = None;
                node_is_memory = name == b"memory" || name.starts_with(b"memory@");
                node_is_uart = false;
                node_is_gic = false;
            }
            FDT_END_NODE => {
                if depth == 0 {
                    return false;
                }
                if let Some((base, size)) = node_reg {
                    if node_is_memory && MEMORY_BASE.load(Ordering::Relaxed) == 0 {
                        MEMORY_BASE.store(base, Ordering::Relaxed);
                        MEMORY_SIZE.store(size, Ordering::Relaxed);
                    }
                    if node_is_uart && UART_BASE.load(Ordering::Relaxed) == 0 {
                        UART_BASE.store(base, Ordering::Relaxed);
                    }
                    if node_is_gic && GIC_BASE.load(Ordering::Relaxed) == 0 {
                        GIC_BASE.store(base, Ordering::Relaxed);
                    }
                }
                depth -= 1;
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
                    b"compatible" => {
                        if compatible_has(value, b"arm,pl011") {
                            node_is_uart = true;
                        }
                        if compatible_has(value, b"memory") {
                            node_is_memory = true;
                        }
                        if compatible_has(value, b"arm,cortex-a15-gic")
                            || compatible_has(value, b"arm,gic-400")
                        {
                            node_is_gic = true;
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
                            node_reg = Some((base, size));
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
