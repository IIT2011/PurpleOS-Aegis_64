//! ELF64 → APEXEC conversion (ABI v1), a faithful Rust port of
//! `executable()` in the kernel's `scripts/package_gui_app.py`.
//! The Python implementation remains canonical for production packaging;
//! this port exists so `aegis compile` works without a kernel checkout,
//! and is kept byte-compatible (verified against the Python converter).

const PAGE: u64 = 4096;
const USER_MIN: u64 = 1 << 39;
const STACK_TOP: u64 = 0x7fff_f000_0000;
const MAX_STACK: u64 = 1024 * 1024;
const MAX_BUNDLE: u64 = 32 * 1024 * 1024;
const HEAP_SIZE: u64 = 256 * 1024 * 1024;
const IMAGE_LIMIT: u64 = STACK_TOP - MAX_STACK - MAX_BUNDLE - HEAP_SIZE - 5 * PAGE;

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn u16le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(b[off..off + 2].try_into().unwrap())
}
fn u32le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}
fn u64le(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(b[off..off + 8].try_into().unwrap())
}

/// Convert a static x86-64 ELF64 executable to an ABI-v1 APEXEC image.
/// Errors mirror the Python converter's rejection messages.
pub fn elf_to_apexec_v1(elf: &[u8], stack_size: u32) -> Result<Vec<u8>, String> {
    if elf.len() < 64 || &elf[..7] != b"\x7fELF\x02\x01\x01" {
        return Err("expected a little-endian ELF64 executable".into());
    }
    let kind = u16le(elf, 16);
    let arch = u16le(elf, 18);
    let entry = u64le(elf, 24);
    let phoff = u64le(elf, 32) as usize;
    let stride = u16le(elf, 54) as usize;
    let count = u16le(elf, 56) as usize;
    if kind != 2 || arch != 62 || stride != 56 || phoff < 64 || phoff + stride * count > elf.len() {
        return Err("expected a statically linked x86-64 ELF with a valid program table".into());
    }
    struct Load {
        kind: u32,
        flags: u32,
        addr: u64,
        mem: u64,
        data: Vec<u8>,
    }
    let mut loads: Vec<Load> = Vec::new();
    let mut executable_entry = false;
    let mut ranges: Vec<(u64, u64)> = Vec::new();
    for i in 0..count {
        let base = phoff + i * stride;
        let p_type = u32le(elf, base);
        let flags = u32le(elf, base + 4);
        let off = u64le(elf, base + 8) as usize;
        let address = u64le(elf, base + 16);
        let size = u64le(elf, base + 32) as usize;
        let mem = u64le(elf, base + 40);
        if p_type == 2 || p_type == 3 {
            return Err("dynamic linking and interpreters are unavailable".into());
        }
        if p_type == 7 {
            return Err("ELF TLS is unavailable in ABI v1 images (use the kernel packer with a Linux-ABI image)".into());
        }
        if p_type != 1 || mem == 0 {
            continue;
        }
        if !matches!(flags, 4 | 5 | 6) || (size == 0 && flags != 6) {
            return Err("unsupported load permissions".into());
        }
        let end = address + mem.div_ceil(PAGE) * PAGE;
        if !(USER_MIN <= address && address < end && end <= IMAGE_LIMIT)
            || address % PAGE != 0
            || (size as u64) > mem
            || off + size > elf.len()
        {
            return Err("invalid segment bounds".into());
        }
        if ranges.iter().any(|&(b, e)| address < e && b < end) {
            return Err("overlapping load pages".into());
        }
        ranges.push((address, end));
        executable_entry |= flags == 5 && address <= entry && entry < address + size as u64;
        let ape_flags = 1 | if flags == 6 {
            2
        } else if flags == 5 {
            4
        } else {
            0
        };
        let ape_kind = if size == 0 {
            4
        } else {
            match flags {
                4 => 2,
                5 => 1,
                _ => 3,
            }
        };
        loads.push(Load {
            kind: ape_kind,
            flags: ape_flags,
            addr: address,
            mem,
            data: elf[off..off + size].to_vec(),
        });
    }
    if !executable_entry || !(1..=16).contains(&loads.len()) {
        return Err("ELF must contain up to 16 load segments and a file-backed entry point".into());
    }
    if ranges.iter().map(|(b, e)| e - b).sum::<u64>() > 64 * 1024 * 1024 {
        return Err("executable exceeds the image memory budget".into());
    }
    let start = 64 + 40 * loads.len();
    let mut descriptors = Vec::new();
    let mut payload = Vec::new();
    for load in &loads {
        descriptors.extend_from_slice(&load.kind.to_le_bytes());
        descriptors.extend_from_slice(&load.flags.to_le_bytes());
        let data_off = if load.data.is_empty() {
            0
        } else {
            (start + payload.len()) as u64
        };
        descriptors.extend_from_slice(&data_off.to_le_bytes());
        descriptors.extend_from_slice(&(load.data.len() as u64).to_le_bytes());
        descriptors.extend_from_slice(&load.addr.to_le_bytes());
        descriptors.extend_from_slice(&load.mem.to_le_bytes());
        payload.extend_from_slice(&load.data);
    }
    // Header layout "<4sBBHIQQQHHII4I" (64 B), field-for-field as Python.
    let mut out = Vec::new();
    out.extend_from_slice(b"\x7fAPE");
    out.push(1); // APEXEC self version
    out.push(1); // ABI v1
    out.extend_from_slice(&0x8664u16.to_le_bytes());
    out.extend_from_slice(&64u32.to_le_bytes());
    out.extend_from_slice(&entry.to_le_bytes());
    out.extend_from_slice(&ranges.iter().map(|r| r.0).min().unwrap().to_le_bytes());
    out.extend_from_slice(&((start + payload.len()) as u64).to_le_bytes());
    out.extend_from_slice(&(loads.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&stack_size.to_le_bytes());
    out.extend_from_slice(&crc32_ieee(&payload).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]); // ABI v1 reserved slots (4×u32)
    out.extend_from_slice(&descriptors);
    out.extend_from_slice(&payload);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_elf() -> Vec<u8> {
        // Minimal ELF64: header + 1 executable PT_LOAD at USER_MIN, entry inside.
        let mut elf = vec![0u8; 8192];
        elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        elf[16..18].copy_from_slice(&2u16.to_le_bytes());
        elf[18..20].copy_from_slice(&62u16.to_le_bytes());
        let entry = USER_MIN;
        elf[24..32].copy_from_slice(&entry.to_le_bytes());
        elf[32..40].copy_from_slice(&64u64.to_le_bytes()); // phoff
        elf[52..54].copy_from_slice(&64u16.to_le_bytes()); // ehsize
        elf[54..56].copy_from_slice(&56u16.to_le_bytes()); // phentsize
        elf[56..58].copy_from_slice(&1u16.to_le_bytes()); // phnum
                                                          // Program header at 64: type=1 flags=5 offset=0x1000 vaddr=USER_MIN filesz=16 memsz=16
        let b = 64;
        elf[b..b + 4].copy_from_slice(&1u32.to_le_bytes());
        elf[b + 4..b + 8].copy_from_slice(&5u32.to_le_bytes());
        elf[b + 8..b + 16].copy_from_slice(&0x1000u64.to_le_bytes());
        elf[b + 16..b + 24].copy_from_slice(&USER_MIN.to_le_bytes());
        elf[b + 24..b + 32].copy_from_slice(&USER_MIN.to_le_bytes());
        elf[b + 32..b + 40].copy_from_slice(&16u64.to_le_bytes());
        elf[b + 40..b + 48].copy_from_slice(&16u64.to_le_bytes());
        elf[b + 48..b + 56].copy_from_slice(&0x1000u64.to_le_bytes());
        elf[0x1000..0x1010]
            .copy_from_slice(&[0x31, 0xC0, 0xC3, 0x90, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        elf
    }

    #[test]
    fn converts_synthetic_elf() {
        let elf = synthetic_elf();
        let out = elf_to_apexec_v1(&elf, 262144).unwrap();
        assert_eq!(&out[0..4], b"\x7fAPE");
        assert_eq!(out[4], 1);
        assert_eq!(out[5], 1); // ABI v1
        assert_eq!(u16le(&out, 6), 0x8664);
        assert_eq!(u64le(&out, 12), USER_MIN); // entry (Q at offset 12)
        assert_eq!(u16le(&out, 36), 1); // load count (H at offset 36)
        assert_eq!(u32le(&out, 40), 262144); // stack size (I at offset 40)
                                             // payload is the original 16 code bytes
        assert_eq!(
            &out[out.len() - 16..],
            &[0x31, 0xC0, 0xC3, 0x90, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn rejects_dynamic_and_bad_elf() {
        assert!(elf_to_apexec_v1(b"not an elf", 0).is_err());
        let mut elf = synthetic_elf();
        elf[64..68].copy_from_slice(&3u32.to_le_bytes()); // PT_INTERP
        assert!(elf_to_apexec_v1(&elf, 0).is_err());
    }
}
