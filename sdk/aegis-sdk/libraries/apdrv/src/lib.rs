//! APDRV100 v3 module package parsing and structural validation.
//!
//! Format source of truth: `docs/APDRV_FORMAT_SPECIFICATION.md` and
//! `src/kernel/apdrv.rs` (`load_binary`) in PurpleOS-Aegis_64. This crate
//! mirrors the loader's *structural* checks (header, ABI major/caps,
//! CRC-32, section bounds/overlap, entrypoint ranges, W^X flag) so modules
//! can be inspected and pre-validated on a development host.
//!
//! It deliberately does **not** verify the RSA-2048 signature trailer
//! against the Creator key: authenticity is AegisDetect's job in-kernel
//! (`verify_driver`). A module that passes these checks can still be
//! rejected by the loader, and a structurally valid unsigned fixture
//! (512 zero hex chars) is *not* loadable. GPU category bundles
//! (`APDRVGPU`, two member images) are handled by [`GpuBundle`].

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::vec::Vec;

pub const MAGIC: &[u8; 8] = b"APDRV100";
pub const GPU_MAGIC: &[u8; 8] = b"APDRVGPU";
pub const FORMAT_VERSION: u32 = 3;
pub const HEADER_SIZE: usize = 240;
pub const MOD_TYPE: &[u8; 8] = b"AEGISMOD";
pub const SIGNATURE_HEX_SIZE: usize = 512;
pub const GPU_BUNDLE_MAX: usize = 256 * 1024;
pub const CHECKSUM_OFFSET: usize = 232;
pub const SYM_SIZE: usize = 40;
pub const RELOC_SIZE: usize = 20;

pub const ENTRY_ABSENT: u32 = u32::MAX;
pub const FLAG_ENFORCE_WX: u32 = 0x0001;
pub const FLAG_AUTO_PROBE: u32 = 0x0002;

/// Driver ABI major versions accepted by the loader (`header.reserved`
/// low 16 bits): 0 = legacy fixture ABI, 2 = current.
pub const ABI_MAJOR_LEGACY: u32 = 0;
pub const ABI_MAJOR_CURRENT: u32 = 2;

pub const CAP_DMA_COHERENT: u32 = 1 << 0;
pub const CAP_PCI: u32 = 1 << 1;
pub const CAP_MMIO: u32 = 1 << 2;
pub const CAP_NET_EXPORTS: u32 = 1 << 3;
pub const CAPS_SUPPORTED: u32 = CAP_DMA_COHERENT | CAP_PCI | CAP_MMIO | CAP_NET_EXPORTS;

pub const RELOC_NONE: u32 = 0;
pub const RELOC_64: u32 = 1;
pub const RELOC_PC32: u32 = 2;
pub const RELOC_PLT32: u32 = 4;
pub const RELOC_32: u32 = 10;
pub const SEC_TEXT: u32 = 0xFFF0;
pub const SEC_RODATA: u32 = 0xFFF1;
pub const SEC_DATA: u32 = 0xFFF2;
pub const SEC_BSS: u32 = 0xFFF3;
pub const SEC_MODULE: u32 = 0xFFF4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    TooSmall,
    BadMagic,
    UnsupportedVersion,
    BadModuleType,
    BadHeaderSize,
    IncompatibleAbi,
    UnsupportedCaps,
    SignatureTrailerMalformed,
    CrcMismatch,
    SectionOutsidePayload,
    TableOutsidePayload,
    OverlappingRegions,
    EntryOutsideText,
    MissingWxFlag,
    NoText,
    GpuBundleTooLarge,
    GpuMemberInvalid,
    AssemblyOverflow,
}

impl Error {
    pub fn as_str(&self) -> &'static str {
        match self {
            Error::TooSmall => "file smaller than APDRV header (+ signature trailer)",
            Error::BadMagic => "invalid APDRV magic",
            Error::UnsupportedVersion => "unsupported APDRV version (loader requires 3)",
            Error::BadModuleType => "invalid module type (expected AEGISMOD)",
            Error::BadHeaderSize => "invalid APDRV header size (expected 240)",
            Error::IncompatibleAbi => "incompatible driver ABI major (loader accepts 0 or 2)",
            Error::UnsupportedCaps => "unsupported driver capability bits",
            Error::SignatureTrailerMalformed => "signature trailer is not 512 ASCII hex bytes",
            Error::CrcMismatch => "CRC-32 checksum mismatch",
            Error::SectionOutsidePayload => "section lies outside signed payload",
            Error::TableOutsidePayload => "metadata table lies outside signed payload",
            Error::OverlappingRegions => "sections or metadata tables overlap",
            Error::EntryOutsideText => "entry point lies outside text section",
            Error::MissingWxFlag => "APDRV_FLAG_ENFORCE_WX not set (loader requires W^X)",
            Error::NoText => "empty .text section",
            Error::GpuBundleTooLarge => "GPU bundle exceeds 256 KiB limit",
            Error::GpuMemberInvalid => "GPU bundle member failed APDRV validation",
            Error::AssemblyOverflow => "assembly size overflow",
        }
    }
}

/// CRC-32/ISO-HDLC (IEEE) helper, same bitwise form the kernel uses.
pub fn crc32_ieee(data: &[u8]) -> u32 {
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

/// CRC-32 over an APDRV payload with the checksum field (offset 232)
/// treated as zero, matching `apdrv_crc32` in the kernel loader.
pub fn apdrv_crc32(payload: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for (index, &byte) in payload.iter().enumerate() {
        let value = if (CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4).contains(&index) {
            0
        } else {
            byte
        };
        crc ^= value as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn text(bytes: &[u8]) -> &str {
    // Kernel trims NULs around the UTF-8 view and tolerates invalid UTF-8
    // by falling back to "module". For tooling, a replacement char is safer
    // than failing the whole inspection; strict loaders decide on-target.
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    core::str::from_utf8(&bytes[..end]).unwrap_or("\u{fffd}")
}

/// A structurally valid APDRV module borrowing from the input bytes.
pub struct Module<'a> {
    pub bytes: &'a [u8],
    pub payload_len: usize,
    pub name: &'a str,
    pub description: &'a str,
    pub author: &'a str,
    pub mod_version: u32,
    pub text_offset: u32,
    pub text_size: u32,
    pub rodata_offset: u32,
    pub rodata_size: u32,
    pub data_offset: u32,
    pub data_size: u32,
    pub bss_size: u32,
    pub reloc_offset: u32,
    pub reloc_count: u32,
    pub import_offset: u32,
    pub import_count: u32,
    pub export_offset: u32,
    pub export_count: u32,
    pub entry_init: u32,
    pub entry_fini: u32,
    pub entry_probe: u32,
    pub entry_ioctl: u32,
    pub target_vendor: u16,
    pub target_device: u16,
    pub flags: u32,
    /// ABI major from `reserved` low 16 bits (0 legacy, 2 current).
    pub abi_major: u32,
    /// Required capability mask from `reserved` high 16 bits.
    pub abi_caps: u32,
}

impl<'a> Module<'a> {
    pub fn text(&self) -> &'a [u8] {
        &self.bytes[self.text_offset as usize..(self.text_offset + self.text_size) as usize]
    }
    pub fn rodata(&self) -> &'a [u8] {
        if self.rodata_size == 0 {
            &[][..]
        } else {
            &self.bytes
                [self.rodata_offset as usize..(self.rodata_offset + self.rodata_size) as usize]
        }
    }
    pub fn data(&self) -> &'a [u8] {
        if self.data_size == 0 {
            &[][..]
        } else {
            &self.bytes[self.data_offset as usize..(self.data_offset + self.data_size) as usize]
        }
    }
    /// Imported symbol names (40-byte entries: 32-byte name + u64 address).
    pub fn imports(&self) -> Vec<(&'a str, u64)> {
        let mut out = Vec::new();
        for i in 0..self.import_count as usize {
            let start = self.import_offset as usize + i * SYM_SIZE;
            let entry = &self.bytes[start..start + SYM_SIZE];
            let addr = u64::from_le_bytes(entry[32..40].try_into().unwrap());
            out.push((text(&entry[..32]), addr));
        }
        out
    }
    /// Relocations as (offset, type, sym_index, addend).
    pub fn relocs(&self) -> Vec<(u32, u32, u32, i64)> {
        let mut out = Vec::new();
        for i in 0..self.reloc_count as usize {
            let start = self.reloc_offset as usize + i * RELOC_SIZE;
            let e = &self.bytes[start..start + RELOC_SIZE];
            out.push((
                word(e, 0),
                word(e, 4),
                word(e, 8),
                i64::from_le_bytes(e[12..20].try_into().unwrap()),
            ));
        }
        out
    }
    /// True when a 512-byte ASCII-hex signature trailer is present.
    /// Presence only — authenticity is kernel/AegisDetect-side.
    pub fn has_signature_trailer(&self) -> bool {
        let trailer = &self.bytes[self.payload_len..];
        trailer.len() == SIGNATURE_HEX_SIZE && trailer.iter().all(|b| b.is_ascii_hexdigit())
    }
    pub fn is_unsigned_fixture(&self) -> bool {
        self.has_signature_trailer() && self.bytes[self.payload_len..].iter().all(|&b| b == b'0')
    }
}

fn region_valid(offset: u32, size: usize, payload_len: usize) -> bool {
    if size == 0 {
        return offset == 0 || (offset as usize) <= payload_len;
    }
    let start = offset as usize;
    start >= HEADER_SIZE
        && start
            .checked_add(size)
            .is_some_and(|end| end <= payload_len)
}

/// Parse and structurally validate a single APDRV image, mirroring the
/// kernel loader's checks order (header → ABI → trailer shape → CRC →
/// regions → overlap → entries → W^X flag). Signature *authenticity* is
/// not checked here.
pub fn parse(bytes: &[u8]) -> Result<Module<'_>, Error> {
    if bytes.len() < HEADER_SIZE {
        return Err(Error::TooSmall);
    }
    if &bytes[0..8] != MAGIC {
        return Err(Error::BadMagic);
    }
    if word(bytes, 0x08) != FORMAT_VERSION {
        return Err(Error::UnsupportedVersion);
    }
    if &bytes[0x10..0x18] != MOD_TYPE {
        return Err(Error::BadModuleType);
    }
    if word(bytes, 0x0C) as usize != HEADER_SIZE {
        return Err(Error::BadHeaderSize);
    }
    let reserved = word(bytes, 0xEC);
    let abi_major = reserved & 0xFFFF;
    let abi_caps = reserved >> 16;
    if abi_major != ABI_MAJOR_LEGACY && abi_major != ABI_MAJOR_CURRENT {
        return Err(Error::IncompatibleAbi);
    }
    if abi_caps & !CAPS_SUPPORTED != 0 {
        return Err(Error::UnsupportedCaps);
    }
    if bytes.len() < HEADER_SIZE + SIGNATURE_HEX_SIZE {
        return Err(Error::TooSmall);
    }
    let payload_len = bytes.len() - SIGNATURE_HEX_SIZE;
    let trailer = &bytes[payload_len..];
    if !trailer.iter().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::SignatureTrailerMalformed);
    }
    let module = Module {
        bytes,
        payload_len,
        name: text(&bytes[0x18..0x38]),
        description: text(&bytes[0x38..0x78]),
        author: text(&bytes[0x78..0x98]),
        mod_version: word(bytes, 0x98),
        text_offset: word(bytes, 0x9C),
        text_size: word(bytes, 0xA0),
        rodata_offset: word(bytes, 0xA4),
        rodata_size: word(bytes, 0xA8),
        data_offset: word(bytes, 0xAC),
        data_size: word(bytes, 0xB0),
        bss_size: word(bytes, 0xB4),
        reloc_offset: word(bytes, 0xB8),
        reloc_count: word(bytes, 0xBC),
        import_offset: word(bytes, 0xC0),
        import_count: word(bytes, 0xC4),
        export_offset: word(bytes, 0xC8),
        export_count: word(bytes, 0xCC),
        entry_init: word(bytes, 0xD0),
        entry_fini: word(bytes, 0xD4),
        entry_probe: word(bytes, 0xD8),
        entry_ioctl: word(bytes, 0xDC),
        target_vendor: u16::from_le_bytes(bytes[0xE0..0xE2].try_into().unwrap()),
        target_device: u16::from_le_bytes(bytes[0xE2..0xE4].try_into().unwrap()),
        flags: word(bytes, 0xE4),
        abi_major,
        abi_caps,
    };
    if apdrv_crc32(&bytes[..payload_len]) != word(bytes, CHECKSUM_OFFSET) {
        return Err(Error::CrcMismatch);
    }
    if module.text_size == 0 {
        return Err(Error::NoText);
    }
    for &(off, size) in [
        (module.text_offset, module.text_size),
        (module.rodata_offset, module.rodata_size),
        (module.data_offset, module.data_size),
    ]
    .iter()
    {
        if !region_valid(off, size as usize, payload_len) {
            return Err(Error::SectionOutsidePayload);
        }
    }
    let reloc_size = (module.reloc_count as usize)
        .checked_mul(RELOC_SIZE)
        .ok_or(Error::AssemblyOverflow)?;
    let import_size = (module.import_count as usize)
        .checked_mul(SYM_SIZE)
        .ok_or(Error::AssemblyOverflow)?;
    let export_size = (module.export_count as usize)
        .checked_mul(SYM_SIZE)
        .ok_or(Error::AssemblyOverflow)?;
    for &(off, size) in [
        (module.reloc_offset, reloc_size),
        (module.import_offset, import_size),
        (module.export_offset, export_size),
    ]
    .iter()
    {
        if !region_valid(off, size, payload_len) {
            return Err(Error::TableOutsidePayload);
        }
    }
    let regions: [(usize, usize); 6] = [
        (module.text_offset as usize, module.text_size as usize),
        (module.rodata_offset as usize, module.rodata_size as usize),
        (module.data_offset as usize, module.data_size as usize),
        (module.reloc_offset as usize, reloc_size),
        (module.import_offset as usize, import_size),
        (module.export_offset as usize, export_size),
    ];
    for i in 0..regions.len() {
        let (start, size) = regions[i];
        if size == 0 {
            continue;
        }
        let end = start + size;
        for &(other_start, other_size) in &regions[i + 1..] {
            if other_size > 0 && start < other_start + other_size && other_start < end {
                return Err(Error::OverlappingRegions);
            }
        }
    }
    for entry in [
        module.entry_init,
        module.entry_fini,
        module.entry_probe,
        module.entry_ioctl,
    ] {
        if entry != ENTRY_ABSENT && entry >= module.text_size {
            return Err(Error::EntryOutsideText);
        }
    }
    if module.flags & FLAG_ENFORCE_WX == 0 {
        return Err(Error::MissingWxFlag);
    }
    Ok(module)
}

/// A validated two-member GPU category bundle (`APDRVGPU` header:
/// magic + Intel length u32 + AMD length u32, then the two images).
pub struct GpuBundle<'a> {
    pub intel: Module<'a>,
    pub amd: Module<'a>,
}

pub fn parse_gpu_bundle(bytes: &[u8]) -> Result<GpuBundle<'_>, Error> {
    if bytes.len() > GPU_BUNDLE_MAX {
        return Err(Error::GpuBundleTooLarge);
    }
    if bytes.len() < 16 || &bytes[0..8] != GPU_MAGIC {
        return Err(Error::BadMagic);
    }
    let intel_len = word(bytes, 8) as usize;
    let amd_len = word(bytes, 12) as usize;
    let total = 16usize
        .checked_add(intel_len)
        .and_then(|v| v.checked_add(amd_len))
        .ok_or(Error::AssemblyOverflow)?;
    if total != bytes.len() {
        return Err(Error::GpuMemberInvalid);
    }
    let intel = parse(&bytes[16..16 + intel_len]).map_err(|_| Error::GpuMemberInvalid)?;
    let amd = parse(&bytes[16 + intel_len..]).map_err(|_| Error::GpuMemberInvalid)?;
    Ok(GpuBundle { intel, amd })
}

/// Fields for [`assemble`]. Text is truncated to field capacity minus the
/// NUL terminator by the assembler (matching builder behaviour); callers
/// wanting strictness should check lengths themselves.
#[derive(Clone, Debug)]
pub struct AssembleFields<'a> {
    pub name: &'a str,
    pub description: &'a str,
    pub author: &'a str,
    pub mod_version: u32,
    pub target_vendor: u16,
    pub target_device: u16,
    pub flags: u32,
    pub abi_major: u32,
    pub abi_caps: u32,
    pub entry_init: u32,
    pub entry_fini: u32,
    pub entry_probe: u32,
    pub entry_ioctl: u32,
}

fn put_text(dst: &mut [u8], value: &str) {
    let raw = value.as_bytes();
    let n = raw.len().min(dst.len() - 1);
    dst[..n].copy_from_slice(&raw[..n]);
}

fn align4k(value: usize) -> usize {
    value.div_ceil(4096) * 4096
}

/// Assemble a complete APDRV image (header layout follows the kernel
/// builder: imports, relocs, then page-aligned text/rodata/data), compute
/// the CRC-32, and append a signature trailer. Pass
/// `signature_hex512 = None` for an unsigned fixture trailer of `'0'`
/// bytes — structurally complete but **not loadable** by the kernel,
/// which requires a valid Creator RSA signature. With `Some`, the bytes
/// are trusted as the caller-supplied hex signature (length-checked).
#[allow(clippy::too_many_arguments)]
pub fn assemble(
    fields: &AssembleFields,
    text: &[u8],
    rodata: &[u8],
    data: &[u8],
    bss_size: u32,
    imports: &[&str],
    relocs: &[(u32, u32, u32, i64)],
    signature_hex512: Option<&[u8]>,
) -> Result<Vec<u8>, Error> {
    if text.is_empty() {
        return Err(Error::NoText);
    }
    // Layout: header | imports | relocs | text(4K-aligned) | rodata | data
    let import_offset = HEADER_SIZE as u32;
    let reloc_offset = import_offset + (imports.len() * SYM_SIZE) as u32;
    let after_tables = (reloc_offset as usize) + relocs.len() * RELOC_SIZE;
    let text_offset = align4k(after_tables) as u32;
    let rodata_offset = text_offset + text.len() as u32;
    let data_offset = rodata_offset + rodata.len() as u32;
    let payload_len = data_offset as usize + data.len();
    let mut out = alloc::vec![0u8; payload_len];
    out[0..8].copy_from_slice(MAGIC);
    out[0x08..0x0C].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
    out[0x0C..0x10].copy_from_slice(&(HEADER_SIZE as u32).to_le_bytes());
    out[0x10..0x18].copy_from_slice(MOD_TYPE);
    put_text(&mut out[0x18..0x38], fields.name);
    put_text(&mut out[0x38..0x78], fields.description);
    put_text(&mut out[0x78..0x98], fields.author);
    out[0x98..0x9C].copy_from_slice(&fields.mod_version.to_le_bytes());
    out[0x9C..0xA0].copy_from_slice(&text_offset.to_le_bytes());
    out[0xA0..0xA4].copy_from_slice(&(text.len() as u32).to_le_bytes());
    out[0xA4..0xA8].copy_from_slice(&rodata_offset.to_le_bytes());
    out[0xA8..0xAC].copy_from_slice(&(rodata.len() as u32).to_le_bytes());
    out[0xAC..0xB0].copy_from_slice(&data_offset.to_le_bytes());
    out[0xB0..0xB4].copy_from_slice(&(data.len() as u32).to_le_bytes());
    out[0xB4..0xB8].copy_from_slice(&bss_size.to_le_bytes());
    out[0xB8..0xBC].copy_from_slice(&reloc_offset.to_le_bytes());
    out[0xBC..0xC0].copy_from_slice(&(relocs.len() as u32).to_le_bytes());
    out[0xC0..0xC4].copy_from_slice(&import_offset.to_le_bytes());
    out[0xC4..0xC8].copy_from_slice(&(imports.len() as u32).to_le_bytes());
    out[0xC8..0xCC].copy_from_slice(&0u32.to_le_bytes()); // export_offset: none
    out[0xCC..0xD0].copy_from_slice(&0u32.to_le_bytes());
    out[0xD0..0xD4].copy_from_slice(&fields.entry_init.to_le_bytes());
    out[0xD4..0xD8].copy_from_slice(&fields.entry_fini.to_le_bytes());
    out[0xD8..0xDC].copy_from_slice(&fields.entry_probe.to_le_bytes());
    out[0xDC..0xE0].copy_from_slice(&fields.entry_ioctl.to_le_bytes());
    out[0xE0..0xE2].copy_from_slice(&fields.target_vendor.to_le_bytes());
    out[0xE2..0xE4].copy_from_slice(&fields.target_device.to_le_bytes());
    out[0xE4..0xE8].copy_from_slice(&fields.flags.to_le_bytes());
    let reserved = (fields.abi_caps << 16) | (fields.abi_major & 0xFFFF);
    out[0xEC..0xF0].copy_from_slice(&reserved.to_le_bytes());
    for (i, name) in imports.iter().enumerate() {
        let start = import_offset as usize + i * SYM_SIZE;
        put_text(&mut out[start..start + 32], name);
    }
    for (i, (offset, ty, sym, addend)) in relocs.iter().enumerate() {
        let start = reloc_offset as usize + i * RELOC_SIZE;
        out[start..start + 4].copy_from_slice(&offset.to_le_bytes());
        out[start + 4..start + 8].copy_from_slice(&ty.to_le_bytes());
        out[start + 8..start + 12].copy_from_slice(&sym.to_le_bytes());
        out[start + 12..start + 20].copy_from_slice(&addend.to_le_bytes());
    }
    out[text_offset as usize..text_offset as usize + text.len()].copy_from_slice(text);
    if !rodata.is_empty() {
        out[rodata_offset as usize..rodata_offset as usize + rodata.len()].copy_from_slice(rodata);
    }
    if !data.is_empty() {
        out[data_offset as usize..data_offset as usize + data.len()].copy_from_slice(data);
    }
    let crc = apdrv_crc32(&out.clone());
    out[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4].copy_from_slice(&crc.to_le_bytes());
    match signature_hex512 {
        Some(sig) => {
            if sig.len() != SIGNATURE_HEX_SIZE || !sig.iter().all(|b| b.is_ascii_hexdigit()) {
                return Err(Error::SignatureTrailerMalformed);
            }
            out.extend_from_slice(sig);
        }
        None => out.extend_from_slice(&[b'0'; SIGNATURE_HEX_SIZE]),
    }
    Ok(out)
}

/// Assemble a GPU category bundle from two complete APDRV images.
pub fn assemble_gpu_bundle(intel: &[u8], amd: &[u8]) -> Result<Vec<u8>, Error> {
    let total = 16 + intel.len() + amd.len();
    if total > GPU_BUNDLE_MAX {
        return Err(Error::GpuBundleTooLarge);
    }
    // Validate members first so a bundle is never built from bad images.
    parse(intel)?;
    parse(amd)?;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(GPU_MAGIC);
    out.extend_from_slice(&(intel.len() as u32).to_le_bytes());
    out.extend_from_slice(&(amd.len() as u32).to_le_bytes());
    out.extend_from_slice(intel);
    out.extend_from_slice(amd);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields() -> AssembleFields<'static> {
        AssembleFields {
            name: "sample",
            description: "Sample test module",
            author: "Purple OS",
            mod_version: 0x0001_0000,
            target_vendor: 0x8086,
            target_device: 0x100E,
            flags: FLAG_ENFORCE_WX | FLAG_AUTO_PROBE,
            abi_major: ABI_MAJOR_CURRENT,
            abi_caps: CAP_PCI,
            entry_init: 0,
            entry_fini: 4,
            entry_probe: 8,
            entry_ioctl: 32,
        }
    }

    fn sample() -> Vec<u8> {
        // init(0): xor eax,eax; ret | fini(4): same | probe(8): ret 0
        let mut text = [0x90u8; 128];
        text[0..4].copy_from_slice(&[0x31, 0xC0, 0xC3, 0x90]);
        text[4..8].copy_from_slice(&[0x31, 0xC0, 0xC3, 0x90]);
        text[8..12].copy_from_slice(&[0x31, 0xC0, 0xC3, 0x90]);
        assemble(
            &fields(),
            &text,
            b"rodata-bytes",
            b"data-bytes",
            16,
            &["kinfo"],
            &[(8, RELOC_PC32, 0, 0)],
            None,
        )
        .unwrap()
    }

    #[test]
    fn crc_known_vectors() {
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32_ieee(b""), 0);
    }

    #[test]
    fn parses_assembled_module() {
        let bytes = sample();
        let m = parse(&bytes).unwrap();
        assert_eq!(m.name, "sample");
        assert_eq!(m.description, "Sample test module");
        assert_eq!(m.target_vendor, 0x8086);
        assert_eq!(m.abi_major, ABI_MAJOR_CURRENT);
        assert_eq!(m.abi_caps, CAP_PCI);
        assert_eq!(m.imports(), vec![("kinfo", 0)]);
        assert_eq!(m.relocs(), vec![(8, RELOC_PC32, 0, 0)]);
        assert_eq!(m.rodata(), b"rodata-bytes");
        assert!(m.has_signature_trailer());
        assert!(m.is_unsigned_fixture());
    }

    #[test]
    fn rejects_bad_magic_version_and_type() {
        let mut b = sample();
        b[0] = b'X';
        assert_eq!(parse(&b).err(), Some(Error::BadMagic));
        let mut b = sample();
        b[0x08] = 2;
        assert_eq!(parse(&b).err(), Some(Error::UnsupportedVersion));
        let mut b = sample();
        b[0x10] = b'X';
        assert_eq!(parse(&b).err(), Some(Error::BadModuleType));
    }

    #[test]
    fn rejects_crc_tamper() {
        let mut b = sample();
        let pos = b.len() - SIGNATURE_HEX_SIZE - 1;
        b[pos] ^= 0xFF;
        assert_eq!(parse(&b).err(), Some(Error::CrcMismatch));
    }

    #[test]
    fn rejects_incompatible_abi_and_caps() {
        let mut f = fields();
        f.abi_major = 1;
        let bytes = assemble(&f, &[0xC3; 16], b"", b"", 0, &[], &[], None).unwrap();
        assert_eq!(parse(&bytes).err(), Some(Error::IncompatibleAbi));
        let mut f = fields();
        f.abi_major = 0; // legacy accepted
        f.abi_caps = 1 << 9;
        let bytes = assemble(&f, &[0xC3; 16], b"", b"", 0, &[], &[], None).unwrap();
        assert_eq!(parse(&bytes).err(), Some(Error::UnsupportedCaps));
    }

    #[test]
    fn rejects_missing_wx_and_bad_entry() {
        let mut f = fields();
        f.flags = FLAG_AUTO_PROBE;
        let bytes = assemble(&f, &[0xC3; 64], b"", b"", 0, &[], &[], None).unwrap();
        assert_eq!(parse(&bytes).err(), Some(Error::MissingWxFlag));
        let mut f = fields();
        f.entry_init = 9999;
        let bytes = assemble(&f, &[0xC3; 16], b"", b"", 0, &[], &[], None).unwrap();
        assert_eq!(parse(&bytes).err(), Some(Error::EntryOutsideText));
    }

    #[test]
    fn rejects_truncated_and_bad_trailer() {
        assert_eq!(parse(&[0u8; 100]).err(), Some(Error::TooSmall));
        let mut b = sample();
        let last = b.len() - 1;
        b[last] = b'z';
        assert_eq!(parse(&b).err(), Some(Error::SignatureTrailerMalformed));
    }

    #[test]
    fn gpu_bundle_roundtrip() {
        let intel = sample();
        let amd = sample();
        let bundle = assemble_gpu_bundle(&intel, &amd).unwrap();
        let parsed = parse_gpu_bundle(&bundle).unwrap();
        assert_eq!(parsed.intel.name, "sample");
        assert_eq!(parsed.amd.name, "sample");
    }
}
