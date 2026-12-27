use crate::mm::pmm::{alloc_frames, PAGE_SIZE};
use crate::sync::Spinlock;

pub const APDRV_MAGIC: &[u8; 8] = b"APDRV100";
pub const APDRV_VERSION: u32 = 3;
pub const APDRV_TYPE_AEGISMOD: &[u8; 8] = b"AEGISMOD";

pub const APDRV_MAX_NAME: usize = 32;
pub const APDRV_MAX_DESC: usize = 64;
pub const APDRV_MAX_AUTHOR: usize = 32;
pub const APDRV_MAX_MODULES: usize = 64;

fn image_region_is_valid(offset: u32, size: usize, payload_len: usize) -> bool {
    if size == 0 {
        return offset == 0 || (offset as usize) <= payload_len;
    }
    let start = offset as usize;
    start >= core::mem::size_of::<ApdrvHeader>()
        && start
            .checked_add(size)
            .map_or(false, |end| end <= payload_len)
}

/* Relocation Types */
pub const APDRV_RELOC_NONE: u32 = 0;
pub const APDRV_RELOC_64: u32 = 1; // *(uint64_t*)target = sym + addend
pub const APDRV_RELOC_PC32: u32 = 2; // *(int32_t*)target = sym + addend - target
pub const APDRV_RELOC_PLT32: u32 = 4; // *(int32_t*)target = sym + addend - target
pub const APDRV_RELOC_32: u32 = 10; // *(uint32_t*)target = (uint32_t)(sym + addend)

/* Relocation Section Base Indices */
pub const APDRV_SEC_TEXT: u32 = 0xFFF0;
pub const APDRV_SEC_RODATA: u32 = 0xFFF1;
pub const APDRV_SEC_DATA: u32 = 0xFFF2;
pub const APDRV_SEC_BSS: u32 = 0xFFF3;
pub const APDRV_SEC_MODULE: u32 = 0xFFF4;

/* Flags */
pub const APDRV_FLAG_ENFORCE_WX: u32 = 0x0001;
pub const APDRV_FLAG_AUTO_PROBE: u32 = 0x0002;
pub const APDRV_ENTRY_ABSENT: u32 = u32::MAX;
pub const APDRV_CHECKSUM_OFFSET: usize = 232;

/* Driver ABI versioning (header.reserved: low 16 bits = major version,
 * high 16 bits = capability mask). Major 0 is the legacy fixture ABI
 * (init/probe/ioctl + ksym imports only). Major 2 adds capability
 * negotiation and named exports (net_send/net_recv/net_mac/net_ready).
 * The kernel rejects unknown majors and unsupported capability bits. */
pub const APDRV_ABI_MAJOR: u32 = 3;
pub const APDRV_CAP_DMA_COHERENT: u32 = 1 << 0;
pub const APDRV_CAP_PCI: u32 = 1 << 1;
pub const APDRV_CAP_MMIO: u32 = 1 << 2;
pub const APDRV_CAP_NET_EXPORTS: u32 = 1 << 3;
pub const APDRV_CAP_IRQ: u32 = 1 << 4;
pub const APDRV_CAP_DMA_MAP: u32 = 1 << 5;
pub const APDRV_CAP_FIRMWARE: u32 = 1 << 6;
pub const APDRV_CAP_BLOCK: u32 = 1 << 7;
pub const APDRV_CAP_FS: u32 = 1 << 8;
pub const APDRV_CAP_INPUT: u32 = 1 << 9;
pub const APDRV_CAP_AUDIO: u32 = 1 << 10;
pub const APDRV_CAP_DISPLAY: u32 = 1 << 11;
pub const APDRV_CAP_USB: u32 = 1 << 12;
pub const APDRV_CAP_POWER: u32 = 1 << 13;
pub const APDRV_CAP_WIRELESS: u32 = 1 << 14;
pub const APDRV_CAP_ACCEL: u32 = 1 << 15;
/// Capabilities with kernel import enforcement wired today.
pub const APDRV_CAPS_SUPPORTED: u32 = APDRV_CAP_DMA_COHERENT
    | APDRV_CAP_PCI
    | APDRV_CAP_MMIO
    | APDRV_CAP_NET_EXPORTS
    | APDRV_CAP_IRQ
    | APDRV_CAP_DMA_MAP
    | APDRV_CAP_FIRMWARE
    | APDRV_CAP_BLOCK
    | APDRV_CAP_AUDIO
    | APDRV_CAP_WIRELESS;

/// ABI v3 metadata descriptor, placed at `.rodata` offset 0 by the driver
/// SDK and the module packager (`drivers-modules/sdk`).
#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct ApdrvMetaV3 {
    pub magic: u32,
    pub version: u16,
    pub size: u16,
    pub caps_hi: u32,
    pub match_off: u32,
    pub match_count: u32,
    pub ops_remove: u32,
    pub ops_suspend: u32,
    pub ops_resume: u32,
    pub ops_shutdown: u32,
    pub ops_handoff: u32,
    pub flags: u32,
    pub reserved: [u32; 5],
}

pub const APDRV_META_MAGIC: u32 = 0x334D_5041; // "APM3" little-endian
pub const APDRV_META_VERSION: u16 = 3;
pub const APDRV_META_SIZE: usize = 64;
pub const APDRV_MATCH_SIZE: usize = 24;

pub const APDRV_MATCH_ANY: u32 = 1 << 0;
pub const APDRV_MATCH_VENDOR: u32 = 1 << 1;
pub const APDRV_MATCH_DEVICE: u32 = 1 << 2;
pub const APDRV_MATCH_CLASS: u32 = 1 << 3;
pub const APDRV_MATCH_SUBCLASS: u32 = 1 << 4;
pub const APDRV_MATCH_PROG_IF: u32 = 1 << 5;
pub const APDRV_MATCH_ACPI_HID: u32 = 1 << 6;
pub const APDRV_MATCH_FLAGS_ALL: u32 = APDRV_MATCH_ANY
    | APDRV_MATCH_VENDOR
    | APDRV_MATCH_DEVICE
    | APDRV_MATCH_CLASS
    | APDRV_MATCH_SUBCLASS
    | APDRV_MATCH_PROG_IF
    | APDRV_MATCH_ACPI_HID;

pub const APDRV_MATCH_BUS_PCI: u32 = 1;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct ApdrvMatchV3 {
    pub bus: u32,
    pub flags: u32,
    pub vendor: u16,
    pub device: u16,
    pub class: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub pad: u8,
    pub acpi_hid: u32,
    pub reserved: u32,
}

pub const APDRV_META_FLAG_HOTPLUG: u32 = 1 << 0;
pub const APDRV_META_FLAG_TAKEOVER: u32 = 1 << 1;

pub const APDRV_PROBE_OK: i32 = 0;
pub const APDRV_PROBE_NOMATCH: i32 = 1;
pub const APDRV_PROBE_TAKEOVER: i32 = 2;

fn apdrv_crc32_at(image: &[u8], crc_off: usize) -> u32 {
    let mut crc = u32::MAX;
    for (index, &byte) in image.iter().enumerate() {
        let value = if (crc_off..crc_off + 4).contains(&index) {
            0
        } else {
            byte
        };
        crc ^= value as u32;
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn apdrv_crc32(image: &[u8]) -> u32 {
    apdrv_crc32_at(image, APDRV_CHECKSUM_OFFSET)
}

#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct ApdrvHeader {
    pub magic: [u8; 8],
    pub version: u32,
    pub header_size: u32,
    pub mod_type: [u8; 8],
    pub name: [u8; APDRV_MAX_NAME],
    pub description: [u8; APDRV_MAX_DESC],
    pub author: [u8; APDRV_MAX_AUTHOR],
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
    pub checksum: u32,
    pub reserved: u32,
}

#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct ApdrvReloc {
    pub offset: u32,
    pub reloc_type: u32,
    pub sym_index: u32,
    pub addend: i64,
}

#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct ApdrvSymbol {
    pub name: [u8; APDRV_MAX_NAME],
    pub address: u64,
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum ModuleState {
    Unloaded,
    Loaded,
    Running,
    Error,
}

pub struct LoadedModule {
    pub name: [u8; APDRV_MAX_NAME],
    pub state: ModuleState,
    pub base_addr: usize,
    pub total_pages: usize,
    pub text_addr: usize,
    pub rodata_addr: usize,
    pub data_addr: usize,
    pub bss_addr: usize,
    pub fn_init: Option<extern "C" fn() -> i32>,
    pub fn_fini: Option<extern "C" fn() -> i32>,
    pub fn_probe: Option<extern "C" fn(u32, u32) -> i32>,
    pub fn_ioctl: Option<extern "C" fn(u32, *mut u8) -> i32>,
    // Optional network-device exports (ABI v2), resolved from the
    // module export table at load time.
    pub net_send: Option<extern "C" fn(*const u8, usize) -> i32>,
    pub net_recv: Option<extern "C" fn(*mut u8, usize) -> i32>,
    pub net_mac: Option<extern "C" fn(*mut u8) -> i32>,
    pub net_ready: Option<extern "C" fn() -> i32>,
    pub target_vendor: u16,
    pub target_device: u16,
    pub bound_devices: u32,
    pub wx_enforced: bool,
    /// K-04: declared ABI major/caps from the signed header, retained
    /// for import/export gating and audit (`lsmod`).
    pub abi_major: u32,
    pub abi_caps: u32,
    // ABI v3 metadata and lifecycle entry points (ABI v3 modules only).
    pub meta_addr: usize,
    pub match_count: u32,
    pub meta_flags: u32,
    pub fn_remove: Option<extern "C" fn(u32) -> i32>,
    pub fn_suspend: Option<extern "C" fn(u32, u32) -> i32>,
    pub fn_resume: Option<extern "C" fn(u32) -> i32>,
    pub fn_shutdown: Option<extern "C" fn(u32) -> i32>,
    pub fn_handoff: Option<extern "C" fn(u32) -> i32>,
    /// Number of kernel call paths currently executing module code
    /// without holding MODULE_REGISTRY. `unload_module` refuses while
    /// non-zero so module text cannot be freed under a live call.
    pub callers: u32,
}

impl LoadedModule {
    pub const fn empty() -> Self {
        Self {
            name: [0; APDRV_MAX_NAME],
            state: ModuleState::Unloaded,
            base_addr: 0,
            total_pages: 0,
            text_addr: 0,
            rodata_addr: 0,
            data_addr: 0,
            bss_addr: 0,
            fn_init: None,
            fn_fini: None,
            fn_probe: None,
            fn_ioctl: None,
            net_send: None,
            net_recv: None,
            net_mac: None,
            net_ready: None,
            target_vendor: 0,
            target_device: 0,
            bound_devices: 0,
            wx_enforced: false,
            abi_major: 0,
            abi_caps: 0,
            meta_addr: 0,
            match_count: 0,
            meta_flags: 0,
            fn_remove: None,
            fn_suspend: None,
            fn_resume: None,
            fn_shutdown: None,
            fn_handoff: None,
            callers: 0,
        }
    }
}

/// Pin a running module for the duration of a call into its text.
/// Returns false when the slot is not running (e.g. unloaded in the
/// meantime). `unload_module` observes the pin and refuses to free.
fn module_pin(idx: usize) -> bool {
    let mut mods = MODULE_REGISTRY.lock();
    if idx >= APDRV_MAX_MODULES || mods[idx].state != ModuleState::Running {
        return false;
    }
    mods[idx].callers = mods[idx].callers.saturating_add(1);
    true
}

fn module_unpin(idx: usize) {
    let mut mods = MODULE_REGISTRY.lock();
    if idx < APDRV_MAX_MODULES && mods[idx].callers > 0 {
        mods[idx].callers -= 1;
    }
}

const EMPTY_MODULE: LoadedModule = LoadedModule::empty();
static MODULE_REGISTRY: Spinlock<[LoadedModule; APDRV_MAX_MODULES]> =
    Spinlock::new([EMPTY_MODULE; APDRV_MAX_MODULES]);



pub fn load_matching_drivers() -> (usize, usize) {
    let mut loaded = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;

    crate::drivers::serial::println("APDRV: selecting boot driver packages");

    // Ensure the device model has enumerated PCI devices before bundle
    // loading filters members against present hardware.
    crate::kernel::driver_model::init();

    // Data-driven discovery: every staged *.apdrvb bundle and legacy
    // standalone *.apdrv member in /System/Drivers, in name order.
    // New categories/drivers need no kernel boot-table edit.
    let mut files: alloc::vec::Vec<alloc::string::String> = alloc::vec::Vec::new();
    match crate::fs::vfs::list_directory("/System/Drivers", |name, _size, is_dir| {
        if !is_dir && (name.ends_with(".apdrvb") || name.ends_with(".apdrv")) {
            files.push(alloc::format!("System/Drivers/{name}"));
        }
    }) {
        Ok(()) => {}
        Err(reason) => {
            crate::kprintln!("APDRV: driver discovery failed ({})", reason);
        }
    }
    files.sort();
    if files.is_empty() {
        crate::kprintln!("APDRV: no driver bundles found in /System/Drivers");
    }
    for source in &files {
        if source.ends_with(".apdrvb") {
            match load_bundle_streaming(source) {
                Ok(n) if n > 0 => loaded += 1,
                Ok(_) => skipped += 1,
                Err(reason) => {
                    failed += 1;
                    crate::kprintln!("APDRV: failed to load {} ({})", source, reason);
                }
            }
        } else {
            match read_driver_file(source) {
                Err(reason) => {
                    failed += 1;
                    crate::kprintln!("APDRV: failed to read {} ({})", source, reason);
                }
                Ok(image) => match load_driver_image(&image, Some(source)) {
                    Ok(n) if n > 0 => loaded += 1,
                    Ok(_) => skipped += 1,
                    Err(reason) => {
                        failed += 1;
                        crate::kprintln!("APDRV: failed to load {} ({})", source, reason);
                    }
                },
            }
        }
    }

    // Hardware Auto-Binding: probe every unbound device against running modules.
    probe_all_devices();

    crate::kprintln!(
        "APDRV: boot packages: {} loaded, {} skipped, {} failed",
        loaded,
        skipped,
        failed
    );

    (loaded, skipped + failed)
}

pub fn init() {
    crate::drivers::serial::print("APDRV: Subsystem v3 initialized (Max Modules: ");
    crate::drivers::serial::print_u64(APDRV_MAX_MODULES as u64);
    crate::drivers::serial::println(", W^X Enforced)");
    load_matching_drivers();
}


/* ---- APDRVB category bundle container (v1) ---- */
pub const APDRVB_MAGIC: &[u8; 8] = b"APDRVB01";
pub const APDRVB_VERSION: u32 = 1;
pub const APDRVB_HEADER_SIZE: usize = 48;
pub const APDRVB_ENTRY_SIZE: usize = 56;
pub const APDRVB_MAX_BUNDLE_SIZE: usize = 512 * 1024 * 1024;
pub const APDRVB_MAX_MANIFEST_SIZE: usize = 256 * 1024;
pub const APDRVB_MAX_MEMBERS: usize = 256;
pub const APDRVB_MAX_MEMBER_SIZE: usize = 64 * 1024 * 1024;
pub const APDRVB_BUNDLE_CRC_OFFSET: usize = 40;

#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct ApdrvbHeader {
    pub magic: [u8; 8],
    pub version: u32,
    pub header_size: u32,
    pub category_id: u32,
    pub member_count: u32,
    pub manifest_offset: u32,
    pub manifest_size: u32,
    pub total_size: u32,
    pub flags: u32,
    pub crc32: u32,
    pub reserved: u32,
}

#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct ApdrvbEntry {
    pub name: [u8; APDRV_MAX_NAME],
    pub offset: u32,
    pub size: u32,
    pub crc32: u32,
    pub packed_vendor_device: u32,
    pub abi_major: u32,
    pub reserved: u32,
}

/// Read a driver file with an extension-dependent size cap.
fn read_driver_file(source: &str) -> Result<alloc::vec::Vec<u8>, &'static str> {
    let max_size = if source.ends_with(".apdrvb") {
        APDRVB_MAX_BUNDLE_SIZE
    } else {
        APDRVB_MAX_MEMBER_SIZE
    };
    let size = crate::fs::vfs::file_size(source)?;
    if size == 0 || size > max_size {
        return Err("Driver file empty or exceeds size limit");
    }
    let mut image = alloc::vec![0u8; size];
    if crate::fs::vfs::read(source, &mut image)? != size {
        return Err("Could not read the complete driver file");
    }
    Ok(image)
}

/// Load a verified APDRVB bundle: bundle signature first, then each
/// member through the existing verified APDRV pipeline. Returns the
/// number of successfully loaded members. Bundle-level failures
/// (signature, CRC, manifest, limits) reject the whole bundle;
/// member-level failures reject only that member.
/// Streaming PurpleDetect + AegisDetect `.apdrvb` selective loader.
///
/// Never allocates the full bundle in memory:
/// 1. Reads only the 48-byte `ApdrvbHeader` via `vfs::read_at`.
/// 2. Streams the bundle through `aegis_detect::verify_bundle_file_streaming`
///    using a fixed 4 KiB chunk buffer (RSA-2048 + IEEE CRC-32).
/// 3. Reads only the compact manifest table (`count * 56` bytes).
/// 4. Pre-filters each member against PurpleDetect / `driver_model` hardware
///    using manifest PCI IDs (0 bytes read for ABI < 3) or only the tiny
///    `ApdrvHeader` + `ApdrvMetaV3` match table (for ABI v3).
/// 5. Reads and loads ONLY matching `.apdrv` member binaries via `vfs::read_at`.
fn load_bundle_streaming(source: &str) -> Result<usize, &'static str> {
    let sig_len = crate::security::aegis_detect::APDRV_SIGNATURE_HEX_SIZE;
    let total_file_size = crate::fs::vfs::file_size(source)?;
    if total_file_size < APDRVB_HEADER_SIZE + sig_len {
        return Err("Bundle smaller than header+signature");
    }
    let payload_len = total_file_size - sig_len;
    if payload_len > APDRVB_MAX_BUNDLE_SIZE {
        return Err("Bundle exceeds maximum size");
    }

    // 1. Read only the 48-byte header.
    let mut hdr_buf = [0u8; APDRVB_HEADER_SIZE];
    if crate::fs::vfs::read_at(source, 0, &mut hdr_buf)? != APDRVB_HEADER_SIZE {
        return Err("Failed to read bundle header");
    }
    let hdr = unsafe { core::ptr::read_unaligned(hdr_buf.as_ptr() as *const ApdrvbHeader) };
    if &hdr.magic != APDRVB_MAGIC {
        return Err("Invalid bundle magic");
    }
    if hdr.version != APDRVB_VERSION {
        return Err("Unsupported bundle format version");
    }
    if hdr.header_size as usize != APDRVB_HEADER_SIZE {
        return Err("Invalid bundle header size");
    }
    if hdr.category_id == 0 {
        return Err("Invalid bundle category (0)");
    }
    if hdr.total_size as usize != payload_len {
        return Err("Bundle size mismatch (truncated or trailing data)");
    }
    let count = hdr.member_count as usize;
    if count > APDRVB_MAX_MEMBERS {
        return Err("Bundle resource limit exceeded (member count)");
    }
    let man_off = hdr.manifest_offset as usize;
    let man_size = hdr.manifest_size as usize;
    if man_size > APDRVB_MAX_MANIFEST_SIZE {
        return Err("Bundle resource limit exceeded (manifest size)");
    }
    if man_off < APDRVB_HEADER_SIZE
        || man_off.checked_add(man_size).map_or(true, |end| end > payload_len)
    {
        return Err("Bundle manifest out of bounds");
    }
    if man_size != count * APDRVB_ENTRY_SIZE {
        return Err("Bundle manifest size mismatch");
    }

    // 2. Stream-verify Creator RSA-2048 signature + CRC-32 with a 4 KiB buffer.
    crate::security::aegis_detect::verify_bundle_file_streaming(
        source,
        payload_len,
        APDRVB_BUNDLE_CRC_OFFSET,
        hdr.crc32,
    )?;

    if count == 0 {
        let category_id = hdr.category_id;
        crate::kprintln!(
            "APDRV: empty category bundle {} (category {})",
            source,
            category_id
        );
        return Ok(0);
    }

    // 3. Read only the manifest table (`man_size` bytes).
    let mut man_buf = alloc::vec![0u8; man_size];
    if crate::fs::vfs::read_at(source, man_off, &mut man_buf)? != man_size {
        return Err("Failed to read bundle manifest");
    }

    let mut entries: alloc::vec::Vec<ApdrvbEntry> = alloc::vec::Vec::new();
    for i in 0..count {
        let e = unsafe {
            core::ptr::read_unaligned(
                man_buf.as_ptr().add(i * APDRVB_ENTRY_SIZE) as *const ApdrvbEntry,
            )
        };
        let name_len = e.name.iter().position(|&c| c == 0).unwrap_or(e.name.len());
        if name_len == 0 {
            return Err("Bundle manifest member with empty name");
        }
        let off = e.offset as usize;
        let size = e.size as usize;
        if size == 0 || size > APDRVB_MAX_MEMBER_SIZE {
            return Err("Bundle resource limit exceeded (member size)");
        }
        if off < man_off + man_size
            || off.checked_add(size).map_or(true, |end| end > payload_len)
        {
            return Err("Bundle member out of bounds");
        }
        for prev in &entries {
            if prev.name == e.name {
                return Err("Duplicate member in bundle manifest");
            }
            let (s1, e1) = (prev.offset as usize, prev.offset as usize + prev.size as usize);
            if off < e1 && s1 < off + size {
                return Err("Overlapping bundle members");
            }
        }
        entries.push(e);
    }

    // 4. Filter members against PurpleDetect / driver_model BEFORE reading member payloads.
    let mut loaded = 0usize;
    let mut skipped_hw = 0usize;
    let mut rejected = 0usize;
    let mut bytes_loaded = 0usize;

    for e in &entries {
        let off = e.offset as usize;
        let size = e.size as usize;
        let mname = core::str::from_utf8(
            &e.name[..e.name.iter().position(|&c| c == 0).unwrap_or(e.name.len())],
        )
        .unwrap_or("?");

        if !member_matches_present_hardware_streaming(source, e) {
            skipped_hw += 1;
            continue;
        }

        // 5. Read ONLY this single matching `.apdrv` member from disk.
        let mut member = alloc::vec![0u8; size];
        if crate::fs::vfs::read_at(source, off, &mut member)? != size {
            rejected += 1;
            crate::kprintln!("APDRV: bundle member {} truncated on ranged read", mname);
            continue;
        }
        bytes_loaded += size;
        match load_binary(&member, Some(source)) {
            Ok(_) => loaded += 1,
            Err(reason) => {
                rejected += 1;
                crate::kprintln!("APDRV: bundle member {} rejected ({})", mname, reason);
            }
        }
    }

    crate::kprintln!(
        "APDRV: stream-bundle {}: {} loaded ({}B read of {}B), {} skipped (no hardware), {} rejected",
        source,
        loaded,
        bytes_loaded,
        payload_len,
        skipped_hw,
        rejected
    );
    Ok(loaded)
}

/// Ranged-read hardware match check for a bundle member without reading its
/// full `.apdrv` binary from disk.
fn member_matches_present_hardware_streaming(source: &str, entry: &ApdrvbEntry) -> bool {
    let abi_major = entry.abi_major;
    if abi_major >= 3 {
        let hdr_size = core::mem::size_of::<ApdrvHeader>();
        let msize = entry.size as usize;
        if msize < hdr_size {
            return true;
        }
        let payload_len =
            msize.saturating_sub(crate::security::aegis_detect::APDRV_SIGNATURE_HEX_SIZE);
        let mut hdr_buf = [0u8; core::mem::size_of::<ApdrvHeader>()];
        if crate::fs::vfs::read_at(source, entry.offset as usize, &mut hdr_buf) != Ok(hdr_size) {
            return true;
        }
        let hdr = unsafe { core::ptr::read_unaligned(hdr_buf.as_ptr() as *const ApdrvHeader) };
        if &hdr.magic != APDRV_MAGIC
            || hdr.version != APDRV_VERSION
            || hdr.header_size as usize != hdr_size
        {
            return true;
        }
        let ro_off = hdr.rodata_offset as usize;
        let ro_size = hdr.rodata_size as usize;
        let Some(ro_end) = ro_off.checked_add(ro_size) else {
            return true;
        };
        if ro_end > payload_len || ro_size < APDRV_META_SIZE {
            return true;
        }
        let mut meta_buf = [0u8; APDRV_META_SIZE];
        if crate::fs::vfs::read_at(source, entry.offset as usize + ro_off, &mut meta_buf)
            != Ok(APDRV_META_SIZE)
        {
            return true;
        }
        let meta = unsafe { core::ptr::read_unaligned(meta_buf.as_ptr() as *const ApdrvMetaV3) };
        if meta.magic != APDRV_META_MAGIC
            || meta.version != APDRV_META_VERSION
            || meta.size as usize != APDRV_META_SIZE
        {
            return true;
        }
        let match_count = meta.match_count as usize;
        if match_count == 0 {
            return true;
        }
        let match_off = meta.match_off as usize;
        let Some(match_bytes) = match_count.checked_mul(APDRV_MATCH_SIZE) else {
            return true;
        };
        let Some(match_end) = match_off.checked_add(match_bytes) else {
            return true;
        };
        if match_off < APDRV_META_SIZE || match_count > 64 || match_end > ro_size {
            return true;
        }
        // Read only up to match_end of .rodata (typically <= 1.6 KiB).
        let mut ro_slice = alloc::vec![0u8; match_end];
        if crate::fs::vfs::read_at(source, entry.offset as usize + ro_off, &mut ro_slice)
            != Ok(match_end)
        {
            return true;
        }
        let mut matched = false;
        crate::kernel::driver_model::for_each(|_id, dev| {
            if !matched
                && v3_match_score_from_rodata(&ro_slice, match_off, match_count, &dev).is_some()
            {
                matched = true;
            }
        });
        return matched;
    }

    // Legacy member (< ABI v3): zero disk reads — inspect manifest PCI ID directly.
    let vendor = (entry.packed_vendor_device >> 16) as u16;
    let device = (entry.packed_vendor_device & 0xFFFF) as u16;
    if vendor == 0 && device == 0 {
        return true;
    }
    let mut matched = false;
    crate::kernel::driver_model::for_each(|_id, dev| {
        if !matched && header_vendor_device_matches(vendor, device, &dev) {
            matched = true;
        }
    });
    matched
}

fn load_bundle(image: &[u8], source: Option<&str>) -> Result<usize, &'static str> {
    if image.len() < APDRVB_HEADER_SIZE + crate::security::aegis_detect::APDRV_SIGNATURE_HEX_SIZE {
        return Err("Bundle smaller than header+signature");
    }
    if !crate::security::aegis_detect::verify_bundle_signature(image) {
        return Err("Bundle signature verification failed");
    }
    let payload_len = image.len() - crate::security::aegis_detect::APDRV_SIGNATURE_HEX_SIZE;
    if payload_len > APDRVB_MAX_BUNDLE_SIZE {
        return Err("Bundle exceeds maximum size");
    }
    let hdr = unsafe {
        core::ptr::read_unaligned(image.as_ptr() as *const ApdrvbHeader)
    };
    if &hdr.magic != APDRVB_MAGIC {
        return Err("Invalid bundle magic");
    }
    if hdr.version != APDRVB_VERSION {
        return Err("Unsupported bundle format version");
    }
    if hdr.header_size as usize != APDRVB_HEADER_SIZE {
        return Err("Invalid bundle header size");
    }
    if hdr.category_id == 0 {
        return Err("Invalid bundle category (0)");
    }
    if hdr.category_id > 0xEFFF {
        let category_id = hdr.category_id;
        crate::kprintln!(
            "APDRV: bundle category {} outside standard registry range (loading on member metadata)",
            category_id
        );
    }
    if hdr.total_size as usize != payload_len {
        return Err("Bundle size mismatch (truncated or trailing data)");
    }
    let count = hdr.member_count as usize;
    if count > APDRVB_MAX_MEMBERS {
        return Err("Bundle resource limit exceeded (member count)");
    }
    let man_off = hdr.manifest_offset as usize;
    let man_size = hdr.manifest_size as usize;
    if man_size > APDRVB_MAX_MANIFEST_SIZE {
        return Err("Bundle resource limit exceeded (manifest size)");
    }
    if man_off < APDRVB_HEADER_SIZE
        || man_off.checked_add(man_size).map_or(true, |end| end > payload_len)
    {
        return Err("Bundle manifest out of bounds");
    }
    if man_size != count * APDRVB_ENTRY_SIZE {
        return Err("Bundle manifest size mismatch");
    }
    if apdrv_crc32_at(&image[..payload_len], APDRVB_BUNDLE_CRC_OFFSET) != hdr.crc32 {
        return Err("Bundle integrity failure (CRC mismatch)");
    }
    if count == 0 {
        let category_id = hdr.category_id;
        crate::kprintln!(
            "APDRV: empty category bundle {} (category {})",
            source.unwrap_or("?"),
            category_id
        );
        return Ok(0);
    }
    // Parse + validate manifest before loading any member.
    let mut entries: alloc::vec::Vec<ApdrvbEntry> = alloc::vec::Vec::new();
    for i in 0..count {
        let e = unsafe {
            core::ptr::read_unaligned(
                image.as_ptr().add(man_off + i * APDRVB_ENTRY_SIZE) as *const ApdrvbEntry,
            )
        };
        let name_len = e.name.iter().position(|&c| c == 0).unwrap_or(e.name.len());
        if name_len == 0 {
            return Err("Bundle manifest member with empty name");
        }
        let off = e.offset as usize;
        let size = e.size as usize;
        if size == 0 || size > APDRVB_MAX_MEMBER_SIZE {
            return Err("Bundle resource limit exceeded (member size)");
        }
        if off < man_off + man_size
            || off.checked_add(size).map_or(true, |end| end > payload_len)
        {
            return Err("Bundle member out of bounds");
        }
        for prev in &entries {
            if prev.name == e.name {
                return Err("Duplicate member in bundle manifest");
            }
            let (s1, e1) = (prev.offset as usize, prev.offset as usize + prev.size as usize);
            if off < e1 && s1 < off + size {
                return Err("Overlapping bundle members");
            }
        }
        entries.push(e);
    }
    // Filter members against discovered hardware before calling load_binary(),
    // then run the existing APDRV load pipeline on matching members only.
    let mut loaded = 0usize;
    let mut skipped_hw = 0usize;
    let mut rejected = 0usize;
    for e in &entries {
        let off = e.offset as usize;
        let size = e.size as usize;
        let member = &image[off..off + size];
        let mname = core::str::from_utf8(&e.name[..e.name.iter().position(|&c| c == 0).unwrap_or(e.name.len())])
            .unwrap_or("?");
        if !member_matches_present_hardware(member, e) {
            skipped_hw += 1;
            continue;
        }
        match load_binary(member, source) {
            Ok(_) => loaded += 1,
            Err(reason) => {
                rejected += 1;
                crate::kprintln!("APDRV: bundle member {} rejected ({})", mname, reason);
            }
        }
    }
    crate::kprintln!(
        "APDRV: bundle {}: {} loaded, {} skipped (no matching hardware), {} rejected",
        source.unwrap_or("?"),
        loaded,
        skipped_hw,
        rejected
    );
    Ok(loaded)
}

/// Check whether a bundle member matches at least one discovered device in
/// `driver_model` without allocating PMM frames or mapping W^X pages.
///
/// Non-PCI/virtual/software members (legacy `0000:0000` or ABI v3 with
/// `match_count == 0`) are never skipped. Malformed headers/metadata return
/// `true` so `load_binary()` still executes and reports the validation error.
fn member_matches_present_hardware(member: &[u8], entry: &ApdrvbEntry) -> bool {
    let abi_major = entry.abi_major;
    if abi_major >= 3 {
        let hdr_size = core::mem::size_of::<ApdrvHeader>();
        if member.len() < hdr_size {
            return true;
        }
        let payload_len = member
            .len()
            .saturating_sub(crate::security::aegis_detect::APDRV_SIGNATURE_HEX_SIZE);
        let hdr = unsafe { core::ptr::read_unaligned(member.as_ptr() as *const ApdrvHeader) };
        if &hdr.magic != APDRV_MAGIC
            || hdr.version != APDRV_VERSION
            || hdr.header_size as usize != hdr_size
        {
            return true;
        }
        let ro_off = hdr.rodata_offset as usize;
        let ro_size = hdr.rodata_size as usize;
        let Some(ro_end) = ro_off.checked_add(ro_size) else {
            return true;
        };
        if ro_end > payload_len || ro_size < APDRV_META_SIZE {
            return true;
        }
        let rodata = &member[ro_off..ro_end];
        let meta = unsafe { core::ptr::read_unaligned(rodata.as_ptr() as *const ApdrvMetaV3) };
        if meta.magic != APDRV_META_MAGIC
            || meta.version != APDRV_META_VERSION
            || meta.size as usize != APDRV_META_SIZE
        {
            return true;
        }
        let match_count = meta.match_count as usize;
        if match_count == 0 {
            // No PCI match descriptors (e.g. USB/ISA/software/virtual driver).
            return true;
        }
        let match_off = meta.match_off as usize;
        let Some(match_bytes) = match_count.checked_mul(APDRV_MATCH_SIZE) else {
            return true;
        };
        let Some(match_end) = match_off.checked_add(match_bytes) else {
            return true;
        };
        if match_off < APDRV_META_SIZE || match_count > 64 || match_end > ro_size {
            return true;
        }
        let mut matched = false;
        crate::kernel::driver_model::for_each(|_id, dev| {
            if !matched && v3_match_score_from_rodata(rodata, match_off, match_count, &dev).is_some()
            {
                matched = true;
            }
        });
        return matched;
    }

    // Legacy member (< ABI v3): inspect packed (vendor << 16) | device.
    let vendor = (entry.packed_vendor_device >> 16) as u16;
    let device = (entry.packed_vendor_device & 0xFFFF) as u16;
    if vendor == 0 && device == 0 {
        // Non-PCI / virtual / filesystem / CPU / RAM / unconverted legacy member.
        return true;
    }
    let mut matched = false;
    crate::kernel::driver_model::for_each(|_id, dev| {
        if !matched && header_vendor_device_matches(vendor, device, &dev) {
            matched = true;
        }
    });
    matched
}

/// Dispatch by magic: APDRVB01 bundle, legacy APDRVGPU (retired), or
/// standalone APDRV100 member. Returns loaded member/module count.
fn load_driver_image(image: &[u8], source: Option<&str>) -> Result<usize, &'static str> {
    if image.starts_with(APDRVB_MAGIC) {
        return load_bundle(image, source);
    }
    if image.starts_with(b"APDRVGPU") {
        return Err("Legacy APDRVGPU bundle retired; use GPU.apdrvb");
    }
    load_binary(image, source).map(|_| 1)
}

/// Restore default RW permissions on a module's pages before its
/// frames are returned to the PMM. Freeing frames that keep their
/// module mappings (text RX) makes the next load fault when it
/// reuses the frames and copies sections in; unmapping instead
/// faults the copy (the copy phase relies on identity mappings).
/// Identity RW is the PMM frames' initial state, so restoring it
/// makes freed frames safely reusable.
fn restore_default_perms(pml4: *mut crate::mm::vmm::PageTable, base: u64, pages: usize) {
    let flags = crate::mm::vmm::PAGE_PRESENT
        | crate::mm::vmm::PAGE_WRITABLE
        | crate::mm::vmm::PAGE_NO_EXECUTE;
    for i in 0..pages {
        let _ = crate::mm::vmm::map_page(
            pml4,
            base + (i as u64) * (PAGE_SIZE as u64),
            base + (i as u64) * (PAGE_SIZE as u64),
            flags,
        );
    }
}

fn load_binary(image: &[u8], source: Option<&str>) -> Result<usize, &'static str> {
    load_binary_native(image, source)
}

#[cfg(target_arch = "x86_64")]
fn load_binary_native(image: &[u8], source: Option<&str>) -> Result<usize, &'static str> {
    if image.len() < core::mem::size_of::<ApdrvHeader>() {
        return Err("Image smaller than APDRV header");
    }

    let hdr = unsafe { core::ptr::read_unaligned(image.as_ptr() as *const ApdrvHeader) };

    if &hdr.magic != APDRV_MAGIC {
        return Err("Invalid APDRV magic");
    }
    if hdr.version != APDRV_VERSION {
        return Err("Unsupported APDRV version");
    }
    if &hdr.mod_type != APDRV_TYPE_AEGISMOD {
        return Err("Invalid module type");
    }

    if hdr.header_size as usize != core::mem::size_of::<ApdrvHeader>() {
        return Err("Invalid APDRV header size");
    }

    // Driver ABI compatibility (header.reserved: low 16 = major version,
    // high 16 = required capability mask). Major 0 is the legacy fixture
    // ABI and remains accepted; anything else must match exactly.
    let abi_major = hdr.reserved & 0xFFFF;
    if !matches!(abi_major, 0 | 2 | 3) {
        return Err("Incompatible driver ABI version");
    }
    let abi_caps = hdr.reserved >> 16;
    if abi_caps & !APDRV_CAPS_SUPPORTED != 0 {
        return Err("Unsupported driver capabilities");
    }

    let mod_name = core::str::from_utf8(&hdr.name)
        .unwrap_or("module")
        .trim_matches('\0');
    let driver_ok = if crate::security::aegis_detect::is_wifi_module_name(mod_name) {
        crate::security::aegis_detect::verify_wifi_module(mod_name, image)
    } else if crate::security::aegis_detect::is_bt_module_name(mod_name) {
        crate::security::aegis_detect::verify_bt_module(mod_name, image)
    } else {
        crate::security::aegis_detect::verify_driver(mod_name, image)
    };
    if !driver_ok {
        return Err("APDRV signature verification failed");
    }
    let payload_len = image.len() - crate::security::aegis_detect::APDRV_SIGNATURE_HEX_SIZE;
    if apdrv_crc32(&image[..payload_len]) != hdr.checksum {
        return Err("APDRV CRC-32 checksum mismatch");
    }

    if hdr.text_size == 0
        || !image_region_is_valid(hdr.text_offset, hdr.text_size as usize, payload_len)
        || !image_region_is_valid(hdr.rodata_offset, hdr.rodata_size as usize, payload_len)
        || !image_region_is_valid(hdr.data_offset, hdr.data_size as usize, payload_len)
    {
        return Err("APDRV section lies outside signed payload");
    }

    let reloc_size = (hdr.reloc_count as usize)
        .checked_mul(core::mem::size_of::<ApdrvReloc>())
        .ok_or("Relocation table size calculation overflow")?;
    let import_size = (hdr.import_count as usize)
        .checked_mul(core::mem::size_of::<ApdrvSymbol>())
        .ok_or("Import table size calculation overflow")?;
    let export_size = (hdr.export_count as usize)
        .checked_mul(core::mem::size_of::<ApdrvSymbol>())
        .ok_or("Export table size calculation overflow")?;
    if !image_region_is_valid(hdr.reloc_offset, reloc_size, payload_len)
        || !image_region_is_valid(hdr.import_offset, import_size, payload_len)
        || !image_region_is_valid(hdr.export_offset, export_size, payload_len)
    {
        return Err("APDRV metadata table lies outside signed payload");
    }
    let regions = [
        (hdr.text_offset as usize, hdr.text_size as usize),
        (hdr.rodata_offset as usize, hdr.rodata_size as usize),
        (hdr.data_offset as usize, hdr.data_size as usize),
        (hdr.reloc_offset as usize, reloc_size),
        (hdr.import_offset as usize, import_size),
        (hdr.export_offset as usize, export_size),
    ];
    for i in 0..regions.len() {
        let (start, size) = regions[i];
        if size == 0 {
            continue;
        }
        let end = start + size;
        for &(other_start, other_size) in &regions[i + 1..] {
            if other_size > 0 && start < other_start + other_size && other_start < end {
                return Err("APDRV sections or metadata tables overlap");
            }
        }
    }
    for entry in [
        hdr.entry_init,
        hdr.entry_fini,
        hdr.entry_probe,
        hdr.entry_ioctl,
    ] {
        if entry != APDRV_ENTRY_ABSENT && entry >= hdr.text_size {
            return Err("APDRV entry point lies outside text section");
        }
    }

    if (hdr.flags & APDRV_FLAG_ENFORCE_WX) == 0 {
        return Err("APDRV package does not require W^X protection");
    }

    // ABI v3: validate the `.rodata` metadata descriptor and match table
    // before any module memory is allocated. The metadata lives at
    // rodata offset 0 (the packager places `.apdrv_meta` first).
    let mut v3_meta: Option<ApdrvMetaV3> = None;
    if abi_major >= 3 {
        if (hdr.rodata_size as usize) < APDRV_META_SIZE {
            return Err("APDRV v3 module is missing its metadata descriptor");
        }
        let meta = unsafe {
            core::ptr::read_unaligned(
                image.as_ptr().add(hdr.rodata_offset as usize) as *const ApdrvMetaV3,
            )
        };
        let (magic, version, size, caps_hi, flags) = (
            meta.magic,
            meta.version,
            meta.size,
            meta.caps_hi,
            meta.flags,
        );
        if magic != APDRV_META_MAGIC
            || version != APDRV_META_VERSION
            || size as usize != APDRV_META_SIZE
        {
            return Err("Invalid APDRV v3 metadata descriptor");
        }
        if caps_hi != 0 {
            return Err("Unsupported extended driver capabilities");
        }
        if flags & !(APDRV_META_FLAG_HOTPLUG | APDRV_META_FLAG_TAKEOVER) != 0 {
            return Err("Unsupported APDRV v3 metadata flags");
        }
        for op in [
            meta.ops_remove,
            meta.ops_suspend,
            meta.ops_resume,
            meta.ops_shutdown,
            meta.ops_handoff,
        ] {
            if op != u32::MAX && op >= hdr.text_size {
                return Err("APDRV v3 lifecycle op lies outside text section");
            }
        }
        let match_count = meta.match_count;
        let match_off = meta.match_off;
        let match_bytes = (match_count as usize)
            .checked_mul(APDRV_MATCH_SIZE)
            .ok_or("APDRV match table size overflow")?;
        if match_count as usize > 64 {
            return Err("APDRV match table exceeds limit");
        }
        if match_bytes > 0 {
            let start = match_off as usize;
            if start < APDRV_META_SIZE
                || start
                    .checked_add(match_bytes)
                    .is_none_or(|end| end > hdr.rodata_size as usize)
            {
                return Err("APDRV match table lies outside rodata");
            }
            let rodata = unsafe { image.as_ptr().add(hdr.rodata_offset as usize) };
            for i in 0..match_count as usize {
                let entry = unsafe {
                    core::ptr::read_unaligned(
                        rodata.add(start + i * APDRV_MATCH_SIZE) as *const ApdrvMatchV3,
                    )
                };
                let (bus, eflags) = (entry.bus, entry.flags);
                if bus != APDRV_MATCH_BUS_PCI
                    || eflags == 0
                    || eflags & !APDRV_MATCH_FLAGS_ALL != 0
                {
                    return Err("Invalid APDRV v3 match table entry");
                }
            }
        }
        v3_meta = Some(meta);
    }
    let pml4 = crate::mm::vmm::get_kernel_pml4();
    if pml4.is_null() {
        return Err("Kernel page tables are unavailable for W^X mapping");
    }

    // Check if module is already loaded (idempotent reload protection)
    {
        let mods = MODULE_REGISTRY.lock();
        for (idx, slot) in mods.iter().enumerate() {
            if slot.state != ModuleState::Unloaded {
                let slot_name_len = slot
                    .name
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(slot.name.len());
                let slot_name = core::str::from_utf8(&slot.name[..slot_name_len]).unwrap_or("");
                if slot_name == mod_name {
                    return Ok(idx);
                }
            }
        }
    }

    // Calculate required memory pages (align each section to 4 KiB for W^X memory protection)
    let text_pages = (hdr.text_size as usize + PAGE_SIZE - 1) / PAGE_SIZE;
    let rodata_pages = (hdr.rodata_size as usize + PAGE_SIZE - 1) / PAGE_SIZE;
    let data_pages = (hdr.data_size as usize + PAGE_SIZE - 1) / PAGE_SIZE;
    let bss_pages = (hdr.bss_size as usize + PAGE_SIZE - 1) / PAGE_SIZE;

    let total_pages = text_pages + rodata_pages + data_pages + bss_pages;
    if total_pages == 0 {
        return Err("Empty module sections");
    }

    let base_phys =
        alloc_frames(total_pages).ok_or("Failed to allocate physical frames for module")?;
    let base_addr = base_phys;

    let text_addr = base_addr;
    let rodata_addr = text_addr + text_pages * PAGE_SIZE;
    let data_addr = rodata_addr + rodata_pages * PAGE_SIZE;
    let bss_addr = data_addr + data_pages * PAGE_SIZE;

    unsafe {
        // Copy .text
        if hdr.text_size > 0 && (hdr.text_offset as usize + hdr.text_size as usize) <= image.len() {
            let src = image.as_ptr().add(hdr.text_offset as usize);
            core::ptr::copy_nonoverlapping(src, text_addr as *mut u8, hdr.text_size as usize);
            if text_pages * PAGE_SIZE > hdr.text_size as usize {
                core::ptr::write_bytes(
                    (text_addr + hdr.text_size as usize) as *mut u8,
                    0,
                    text_pages * PAGE_SIZE - hdr.text_size as usize,
                );
            }
        }

        // Copy .rodata
        if hdr.rodata_size > 0
            && (hdr.rodata_offset as usize + hdr.rodata_size as usize) <= image.len()
        {
            let src = image.as_ptr().add(hdr.rodata_offset as usize);
            core::ptr::copy_nonoverlapping(src, rodata_addr as *mut u8, hdr.rodata_size as usize);
            if rodata_pages * PAGE_SIZE > hdr.rodata_size as usize {
                core::ptr::write_bytes(
                    (rodata_addr + hdr.rodata_size as usize) as *mut u8,
                    0,
                    rodata_pages * PAGE_SIZE - hdr.rodata_size as usize,
                );
            }
        }

        // Copy .data
        if hdr.data_size > 0 && (hdr.data_offset as usize + hdr.data_size as usize) <= image.len() {
            let src = image.as_ptr().add(hdr.data_offset as usize);
            core::ptr::copy_nonoverlapping(src, data_addr as *mut u8, hdr.data_size as usize);
            if data_pages * PAGE_SIZE > hdr.data_size as usize {
                core::ptr::write_bytes(
                    (data_addr + hdr.data_size as usize) as *mut u8,
                    0,
                    data_pages * PAGE_SIZE - hdr.data_size as usize,
                );
            }
        }

        // Zero .bss
        if bss_pages > 0 {
            core::ptr::write_bytes(bss_addr as *mut u8, 0, bss_pages * PAGE_SIZE);
        }

        // Apply only relocations whose targets, symbols, and arithmetic are valid.
        if hdr.reloc_count > 0 {
            let reloc_start = image.as_ptr().add(hdr.reloc_offset as usize) as *const ApdrvReloc;
            let import_count = hdr.import_count;
            for i in 0..hdr.reloc_count as usize {
                let r = core::ptr::read_unaligned(reloc_start.add(i));
                let width = match r.reloc_type {
                    APDRV_RELOC_NONE => continue,
                    APDRV_RELOC_64 => 8usize,
                    APDRV_RELOC_32 | APDRV_RELOC_PC32 | APDRV_RELOC_PLT32 => 4usize,
                    _ => {
                        let _ = crate::mm::pmm::free_frames(base_phys, total_pages);
                        return Err("Unsupported APDRV relocation type");
                    }
                };
                let offset = r.offset as usize;
                if offset
                    .checked_add(width)
                    .map_or(true, |end| end > total_pages * PAGE_SIZE)
                {
                    let _ = crate::mm::pmm::free_frames(base_phys, total_pages);
                    return Err("Relocation target exceeds module memory bounds");
                }
                let target_ptr = (base_addr + offset) as *mut u8;

                let sym_index = r.sym_index;
                let sym_val = match sym_index {
                    APDRV_SEC_TEXT if hdr.text_size > 0 => text_addr as u64,
                    APDRV_SEC_RODATA if hdr.rodata_size > 0 => rodata_addr as u64,
                    APDRV_SEC_DATA if hdr.data_size > 0 => data_addr as u64,
                    APDRV_SEC_BSS if hdr.bss_size > 0 => bss_addr as u64,
                    APDRV_SEC_MODULE => base_addr as u64,
                    idx if idx < import_count => {
                        let imp_ptr =
                            image.as_ptr().add(hdr.import_offset as usize) as *const ApdrvSymbol;
                        let sym = core::ptr::read_unaligned(imp_ptr.add(idx as usize));
                        let name_len = sym
                            .name
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(sym.name.len());
                        if name_len == 0 {
                            let _ = crate::mm::pmm::free_frames(base_phys, total_pages);
                            return Err("APDRV relocation references an empty import name");
                        }
                        let name = match core::str::from_utf8(&sym.name[..name_len]) {
                            Ok(name) => name,
                            Err(_) => {
                                let _ = crate::mm::pmm::free_frames(base_phys, total_pages);
                                return Err("APDRV import name is not valid UTF-8");
                            }
                        };
                        // K-04: kernel-side import gating. Service-pool
                        // symbols (svc_*/vg_*) are never APDRV imports;
                        // hardware classes require the matching declared
                        // capability (major >= 1; legacy major-0 fixtures
                        // predate negotiation and remain exempt).
                        if name.starts_with("svc_") || name.starts_with("vg_") {
                            let _ = crate::mm::pmm::free_frames(base_phys, total_pages);
                            return Err("APDRV import crosses into service symbol pool");
                        }
                        let required_cap = if name == "dma_alloc_coherent"
                            || name == "dma_free_coherent"
                        {
                            APDRV_CAP_DMA_COHERENT
                        } else if name == "dma_map" || name == "dma_unmap" {
                            APDRV_CAP_DMA_MAP
                        } else if name == "request_firmware" || name == "release_firmware" {
                            APDRV_CAP_FIRMWARE
                        } else if name.starts_with("irq_") {
                            APDRV_CAP_IRQ
                        } else if name.starts_with("blk_") {
                            APDRV_CAP_BLOCK
                        } else if name.starts_with("audio_") {
                            APDRV_CAP_AUDIO
                        } else if name.starts_with("wlan_") {
                            APDRV_CAP_WIRELESS
                        } else if name.starts_with("pci_")
                            || name.starts_with("dev_")
                            || name.starts_with("port_")
                        {
                            APDRV_CAP_PCI // PIO and device handles ride the PCI bit
                        } else if name.starts_with("mmio_") {
                            APDRV_CAP_MMIO
                        } else {
                            0
                        };
                        if abi_major >= 1 && required_cap != 0 && (abi_caps & required_cap) == 0 {
                            let _ = crate::mm::pmm::free_frames(base_phys, total_pages);
                            return Err("APDRV import exceeds declared driver capabilities");
                        }
                        match crate::kernel::ksym::lookup(name) {
                            Some(address) => address,
                            None => {
                                let _ = crate::mm::pmm::free_frames(base_phys, total_pages);
                                return Err("APDRV import symbol could not be resolved");
                            }
                        }
                    }
                    _ => {
                        let _ = crate::mm::pmm::free_frames(base_phys, total_pages);
                        return Err("APDRV relocation references an invalid symbol");
                    }
                };
                let value = sym_val as i128 + r.addend as i128;
                match r.reloc_type {
                    APDRV_RELOC_64 => match u64::try_from(value) {
                        Ok(value) => core::ptr::write_unaligned(target_ptr as *mut u64, value),
                        Err(_) => {
                            let _ = crate::mm::pmm::free_frames(base_phys, total_pages);
                            return Err("64-bit APDRV relocation overflow");
                        }
                    },
                    APDRV_RELOC_32 => match u32::try_from(value) {
                        Ok(value) => core::ptr::write_unaligned(target_ptr as *mut u32, value),
                        Err(_) => {
                            let _ = crate::mm::pmm::free_frames(base_phys, total_pages);
                            return Err("32-bit APDRV relocation overflow");
                        }
                    },
                    APDRV_RELOC_PC32 | APDRV_RELOC_PLT32 => {
                        let displacement = value - target_ptr as i128;
                        match i32::try_from(displacement) {
                            Ok(value) => core::ptr::write_unaligned(target_ptr as *mut i32, value),
                            Err(_) => {
                                let _ = crate::mm::pmm::free_frames(base_phys, total_pages);
                                return Err("PC-relative APDRV relocation overflow");
                            }
                        }
                    }
                    _ => unreachable!(),
                }
            }
        }
    }

    // Map code, constants, and writable data with separate permissions.
    let ranges = [
        (text_addr, text_pages, crate::mm::vmm::PAGE_PRESENT),
        (
            rodata_addr,
            rodata_pages,
            crate::mm::vmm::PAGE_PRESENT | crate::mm::vmm::PAGE_NO_EXECUTE,
        ),
        (
            data_addr,
            data_pages + bss_pages,
            crate::mm::vmm::PAGE_PRESENT
                | crate::mm::vmm::PAGE_WRITABLE
                | crate::mm::vmm::PAGE_NO_EXECUTE,
        ),
    ];
    let _mapped_pages = 0usize;
    for (start_addr, page_count, permissions) in ranges {
        for page in 0..page_count {
            let address = (start_addr + page * PAGE_SIZE) as u64;
            if crate::mm::vmm::map_page(pml4, address, address, permissions).is_err() {
                restore_default_perms(pml4, base_addr as u64, total_pages);
                let _ = crate::mm::pmm::free_frames(base_phys, total_pages);
                return Err("Failed to enforce APDRV W^X page permissions");
            }
            let _ = _mapped_pages;
        }
    }

    // Bounds-checked function pointers (must reside strictly inside mapped .text)
    let text_len = hdr.text_size as usize;
    let check_entry = |off: u32| -> Result<Option<usize>, &'static str> {
        if off == APDRV_ENTRY_ABSENT {
            return Ok(None);
        }
        let off_u = off as usize;
        if off_u >= text_len {
            return Err("APDRV entry offset outside .text section");
        }
        text_addr
            .checked_add(off_u)
            .map(Some)
            .ok_or("APDRV entry address overflow")
    };
    let fn_init: Option<extern "C" fn() -> i32> =
        check_entry(hdr.entry_init)?.map(|a| unsafe { core::mem::transmute(a) });
    let fn_fini: Option<extern "C" fn() -> i32> =
        check_entry(hdr.entry_fini)?.map(|a| unsafe { core::mem::transmute(a) });
    let fn_probe: Option<extern "C" fn(u32, u32) -> i32> =
        check_entry(hdr.entry_probe)?.map(|a| unsafe { core::mem::transmute(a) });
    let fn_ioctl: Option<extern "C" fn(u32, *mut u8) -> i32> =
        check_entry(hdr.entry_ioctl)?.map(|a| unsafe { core::mem::transmute(a) });

    // Resolve optional exports: addresses in the export table are offsets
    // within the text section. K-04: net exports are honored only under
    // APDRV_CAP_NET_EXPORTS; ABI v3 lifecycle exports are resolved for the
    // driver model (remove/suspend/resume/shutdown/handoff).
    let (mut net_send, mut net_recv, mut net_mac, mut net_ready) = (None, None, None, None);
    let mut fn_remove: Option<extern "C" fn(u32) -> i32> = None;
    let mut fn_suspend: Option<extern "C" fn(u32, u32) -> i32> = None;
    let mut fn_resume: Option<extern "C" fn(u32) -> i32> = None;
    let mut fn_shutdown: Option<extern "C" fn(u32) -> i32> = None;
    let mut fn_handoff: Option<extern "C" fn(u32) -> i32> = None;
    if hdr.export_count > 0 && hdr.text_size > 0 {
        let exp_ptr =
            unsafe { image.as_ptr().add(hdr.export_offset as usize) } as *const ApdrvSymbol;
        for i in 0..hdr.export_count as usize {
            let sym = unsafe { core::ptr::read_unaligned(exp_ptr.add(i)) };
            if sym.address as usize >= hdr.text_size as usize {
                continue;
            }
            let nlen = sym.name.iter().position(|&c| c == 0).unwrap_or(sym.name.len());
            let name = core::str::from_utf8(&sym.name[..nlen]).unwrap_or("");
            let addr = text_addr + sym.address as usize;
            if (abi_caps & APDRV_CAP_NET_EXPORTS) != 0 {
                match name {
                    "net_send" => {
                        net_send = Some(unsafe {
                            core::mem::transmute::<usize, extern "C" fn(*const u8, usize) -> i32>(
                                addr,
                            )
                        })
                    }
                    "net_recv" => {
                        net_recv = Some(unsafe {
                            core::mem::transmute::<usize, extern "C" fn(*mut u8, usize) -> i32>(
                                addr,
                            )
                        })
                    }
                    "net_mac" => {
                        net_mac = Some(unsafe {
                            core::mem::transmute::<usize, extern "C" fn(*mut u8) -> i32>(addr)
                        })
                    }
                    "net_ready" => {
                        net_ready = Some(unsafe {
                            core::mem::transmute::<usize, extern "C" fn() -> i32>(addr)
                        })
                    }
                    _ => {}
                }
            }
            if abi_major >= 3 {
                match name {
                    "apdrv_remove" => {
                        fn_remove = Some(unsafe {
                            core::mem::transmute::<usize, extern "C" fn(u32) -> i32>(addr)
                        })
                    }
                    "apdrv_suspend" => {
                        fn_suspend = Some(unsafe {
                            core::mem::transmute::<usize, extern "C" fn(u32, u32) -> i32>(addr)
                        })
                    }
                    "apdrv_resume" => {
                        fn_resume = Some(unsafe {
                            core::mem::transmute::<usize, extern "C" fn(u32) -> i32>(addr)
                        })
                    }
                    "apdrv_shutdown" => {
                        fn_shutdown = Some(unsafe {
                            core::mem::transmute::<usize, extern "C" fn(u32) -> i32>(addr)
                        })
                    }
                    "apdrv_handoff" => {
                        fn_handoff = Some(unsafe {
                            core::mem::transmute::<usize, extern "C" fn(u32) -> i32>(addr)
                        })
                    }
                    _ => {}
                }
            }
        }
    }

    // ABI v3 lifecycle entry points come from the metadata descriptor
    // (text offsets patched by the packager). u32::MAX means absent.
    if let Some(meta) = v3_meta {
        let resolve = |off: u32| -> Option<usize> {
            if off == u32::MAX || off >= hdr.text_size {
                None
            } else {
                Some(text_addr + off as usize)
            }
        };
        if let Some(addr) = resolve(meta.ops_remove) {
            fn_remove = Some(unsafe {
                core::mem::transmute::<usize, extern "C" fn(u32) -> i32>(addr)
            });
        }
        if let Some(addr) = resolve(meta.ops_suspend) {
            fn_suspend = Some(unsafe {
                core::mem::transmute::<usize, extern "C" fn(u32, u32) -> i32>(addr)
            });
        }
        if let Some(addr) = resolve(meta.ops_resume) {
            fn_resume = Some(unsafe {
                core::mem::transmute::<usize, extern "C" fn(u32) -> i32>(addr)
            });
        }
        if let Some(addr) = resolve(meta.ops_shutdown) {
            fn_shutdown = Some(unsafe {
                core::mem::transmute::<usize, extern "C" fn(u32) -> i32>(addr)
            });
        }
        if let Some(addr) = resolve(meta.ops_handoff) {
            fn_handoff = Some(unsafe {
                core::mem::transmute::<usize, extern "C" fn(u32) -> i32>(addr)
            });
        }
    }

    let (meta_addr, match_count, meta_flags) = match v3_meta {
        Some(meta) => (rodata_addr, meta.match_count, meta.flags),
        None => (0, 0, 0),
    };

    // Register in slot
    let mut chosen_idx = None;
    {
        let mut mods = MODULE_REGISTRY.lock();
        for (idx, slot) in mods.iter_mut().enumerate() {
            if slot.state == ModuleState::Unloaded {
                slot.name = hdr.name;
                slot.state = ModuleState::Loaded;
                slot.base_addr = base_addr;
                slot.total_pages = total_pages;
                slot.text_addr = text_addr;
                slot.rodata_addr = rodata_addr;
                slot.data_addr = data_addr;
                slot.bss_addr = bss_addr;
                slot.fn_init = fn_init;
                slot.fn_fini = fn_fini;
                slot.fn_probe = fn_probe;
                slot.fn_ioctl = fn_ioctl;
                slot.net_send = net_send;
                slot.net_recv = net_recv;
                slot.net_mac = net_mac;
                slot.net_ready = net_ready;
                slot.target_vendor = hdr.target_vendor;
                slot.target_device = hdr.target_device;
                slot.bound_devices = 0;
                slot.wx_enforced = (hdr.flags & APDRV_FLAG_ENFORCE_WX) != 0;
                slot.abi_major = abi_major;
                slot.abi_caps = abi_caps;
                slot.meta_addr = meta_addr;
                slot.match_count = match_count;
                slot.meta_flags = meta_flags;
                slot.fn_remove = fn_remove;
                slot.fn_suspend = fn_suspend;
                slot.fn_resume = fn_resume;
                slot.fn_shutdown = fn_shutdown;
                slot.fn_handoff = fn_handoff;
                // Pin across the init callback below, which runs after
                // the registry lock is released.
                slot.callers = 1;
                chosen_idx = Some(idx);
                break;
            }
        }
    }

    let Some(idx) = chosen_idx else {
        restore_default_perms(pml4, base_addr as u64, total_pages);
        let _ = crate::mm::pmm::free_frames(base_phys, total_pages);
        return Err("Module registry full");
    };

    // Invoke module init function outside MODULE_REGISTRY lock to prevent re-entrancy deadlocks.
    let init_succeeded = match fn_init {
        Some(init_fn) => init_fn() == 0,
        None => true,
    };

    let name_len = hdr
        .name
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(hdr.name.len());
    let name_str = core::str::from_utf8(&hdr.name[0..name_len]).unwrap_or("unknown");

    if init_succeeded {
        let mut mods = MODULE_REGISTRY.lock();
        mods[idx].state = ModuleState::Running;
        mods[idx].callers = 0;
        drop(mods);
        if let Some(source) = source {
            crate::kprintln!("APDRV: loaded module {} from {}", name_str, source);
        } else {
            crate::kprintln!("APDRV: loaded module {}", name_str);
        }
        Ok(idx)
    } else {
        let mut mods = MODULE_REGISTRY.lock();
        mods[idx] = LoadedModule::empty();
        drop(mods);
        restore_default_perms(pml4, base_addr as u64, total_pages);
        let _ = crate::mm::pmm::free_frames(base_phys, total_pages);
        Err("Module initialization failed")
    }
}

/// Network-device operations exported by a bound APDRV module
/// (ABI v2 net_* exports). The kernel network stack prefers these
/// over compiled-in NIC drivers when present.
#[derive(Copy, Clone)]
pub struct NetOps {
    pub send: extern "C" fn(*const u8, usize) -> i32,
    pub recv: extern "C" fn(*mut u8, usize) -> i32,
    pub mac: extern "C" fn(*mut u8) -> i32,
    pub ready: extern "C" fn() -> i32,
}

impl NetOps {
    pub fn is_ready(&self) -> bool {
        (self.ready)() != 0
    }

    pub fn get_mac(&self) -> [u8; 6] {
        let mut mac = [0u8; 6];
        if (self.mac)(mac.as_mut_ptr()) != 0 {
            return [0; 6];
        }
        mac
    }

    pub fn send(&self, packet: &[u8]) -> Result<(), &'static str> {
        if (self.send)(packet.as_ptr(), packet.len()) == 0 {
            Ok(())
        } else {
            Err("module net_send failed")
        }
    }

    pub fn recv(&self, buf: &mut [u8]) -> usize {
        let n = (self.recv)(buf.as_mut_ptr(), buf.len());
        if n > 0 {
            // Never trust a driver's count beyond the caller's buffer.
            (n as usize).min(buf.len())
        } else {
            0
        }
    }
}

/// Return the network operations of the first running, device-bound
/// module that exported the full net_* surface, if any.
pub fn net_ops() -> Option<NetOps> {
    let mods = MODULE_REGISTRY.lock();
    for slot in mods.iter() {
        if slot.state == ModuleState::Running && slot.bound_devices > 0 {
            if let (Some(send), Some(recv), Some(mac), Some(ready)) =
                (slot.net_send, slot.net_recv, slot.net_mac, slot.net_ready)
            {
                return Some(NetOps {
                    send,
                    recv,
                    mac,
                    ready,
                });
            }
        }
    }
    None
}

pub fn probe_pci_device(vendor: u16, device: u16) -> bool {
    // Probe in specificity order (exact > partial > wildcard) so a
    // generic/wildcard module cannot claim a device that a specific
    // driver implements. Registry order decides within a tier.
    // probe_fn is only called for modules in the highest matching
    // tier that would be tried, and we fall through tiers on failure.
    fn specificity(slot: &LoadedModule, vendor: u16, device: u16) -> Option<u8> {
        let v_exact = slot.target_vendor == vendor;
        let d_exact = slot.target_device == device;
        let v_wild = slot.target_vendor == 0xFFFF;
        let d_wild = slot.target_device == 0xFFFF;
        if !(v_exact || v_wild) || !(d_exact || d_wild) {
            return None;
        }
        Some((v_exact as u8) * 2 + (d_exact as u8))
    }
    // Snapshot candidates under the lock, then call module code with it
    // released (a probe callback may re-enter the driver registry).
    let mut candidates: alloc::vec::Vec<(u8, usize)> = alloc::vec::Vec::new();
    {
        let mods = MODULE_REGISTRY.lock();
        for (idx, slot) in mods.iter().enumerate() {
            if slot.state == ModuleState::Running && slot.fn_probe.is_some() {
                if let Some(tier) = specificity(slot, vendor, device) {
                    candidates.push((tier, idx));
                }
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    for (_, idx) in candidates {
        if !module_pin(idx) {
            continue;
        }
        let probe_fn = {
            let mods = MODULE_REGISTRY.lock();
            mods[idx].fn_probe
        };
        let ok = match probe_fn {
            Some(probe_fn) => probe_fn(vendor as u32, device as u32) == 0,
            None => false,
        };
        module_unpin(idx);
        if ok {
            let mut mods = MODULE_REGISTRY.lock();
            if mods[idx].state == ModuleState::Running {
                mods[idx].bound_devices += 1;
            }
            return true;
        }
    }
    false
}


/// Compute the match specificity of a v3 match table in `rodata` against a
/// device record without requiring the module to be loaded into PMM frames.
fn v3_match_score_from_rodata(
    rodata: &[u8],
    match_off: usize,
    match_count: usize,
    dev: &crate::kernel::driver_model::DeviceRecord,
) -> Option<u8> {
    if match_count == 0 || dev.bus != crate::kernel::driver_model::BUS_PCI {
        return None;
    }
    let match_bytes = match_count.checked_mul(APDRV_MATCH_SIZE)?;
    let match_end = match_off.checked_add(match_bytes)?;
    if match_end > rodata.len() {
        return None;
    }
    let mut best = 0u8;
    for i in 0..match_count {
        let entry = unsafe {
            core::ptr::read_unaligned(
                rodata.as_ptr().add(match_off + i * APDRV_MATCH_SIZE) as *const ApdrvMatchV3,
            )
        };
        if entry.bus != APDRV_MATCH_BUS_PCI {
            continue;
        }
        let flags = entry.flags;
        if flags & APDRV_MATCH_ANY != 0 {
            if best < 1 {
                best = 1;
            }
            continue;
        }
        let mut matched = true;
        let mut score = 4u8;
        if flags & APDRV_MATCH_VENDOR != 0 {
            if entry.vendor != dev.vendor {
                matched = false;
            } else {
                score += 4;
            }
        }
        if flags & APDRV_MATCH_DEVICE != 0 {
            if entry.device != dev.device {
                matched = false;
            } else {
                score += 4;
            }
        }
        if flags & APDRV_MATCH_CLASS != 0 {
            if entry.class != dev.class {
                matched = false;
            } else {
                score += 2;
            }
        }
        if flags & APDRV_MATCH_SUBCLASS != 0 {
            if entry.subclass != dev.subclass {
                matched = false;
            } else {
                score += 2;
            }
        }
        if flags & APDRV_MATCH_PROG_IF != 0 {
            if entry.prog_if != dev.prog_if {
                matched = false;
            } else {
                score += 2;
            }
        }
        if flags & APDRV_MATCH_ACPI_HID != 0 {
            // ACPI matching is not applicable to PCI devices.
            matched = false;
        }
        if matched && score > best {
            best = score;
        }
    }
    if best > 0 {
        Some(best)
    } else {
        None
    }
}

/// Compute the match specificity of a v3 module against a device record.
/// Returns `None` when no match-table entry matches. Higher is more
/// specific; an exact vendor+device match beats class matches, which beat
/// wildcard (`any`) entries.
fn v3_match_score(slot: &LoadedModule, dev: &crate::kernel::driver_model::DeviceRecord) -> Option<u8> {
    if slot.meta_addr == 0 || slot.match_count == 0 {
        return None;
    }
    let meta = unsafe { core::ptr::read_unaligned(slot.meta_addr as *const ApdrvMetaV3) };
    let match_off = meta.match_off as usize;
    let match_count = slot.match_count as usize;
    let rodata_len = match_off.checked_add(match_count.checked_mul(APDRV_MATCH_SIZE)?)?;
    // SAFETY: `slot.meta_addr` points to the mapped `.rodata` section whose
    // match table bounds were validated when the module was loaded.
    let rodata = unsafe { core::slice::from_raw_parts(slot.meta_addr as *const u8, rodata_len) };
    v3_match_score_from_rodata(rodata, match_off, match_count, dev)
}

fn header_vendor_device_matches(
    vendor: u16,
    device: u16,
    dev: &crate::kernel::driver_model::DeviceRecord,
) -> bool {
    if dev.bus != crate::kernel::driver_model::BUS_PCI {
        return false;
    }
    let v_ok = vendor == 0xFFFF || vendor == dev.vendor;
    let d_ok = device == 0xFFFF || device == dev.device;
    v_ok && d_ok
}

/// Legacy ABI (<3) matching by vendor/device header fields.
fn legacy_match_score(slot: &LoadedModule, vendor: u16, device: u16) -> Option<u8> {
    let v_exact = slot.target_vendor == vendor;
    let d_exact = slot.target_device == device;
    let v_wild = slot.target_vendor == 0xFFFF;
    let d_wild = slot.target_device == 0xFFFF;
    if !(v_exact || v_wild) || !(d_exact || d_wild) {
        return None;
    }
    Some((v_exact as u8) * 2 + (d_exact as u8))
}

/// Probe one unbound device against all running modules.
/// Returns true when a module bound (or took over) the device.
pub fn probe_device(handle: u32, dev: &crate::kernel::driver_model::DeviceRecord) -> bool {
    use crate::kernel::driver_model::BUS_PCI;

    // Gather candidates (score, slot index) without holding the module
    // registry across module probe callbacks.
    let mut candidates: alloc::vec::Vec<(u8, usize)> = alloc::vec::Vec::new();
    {
        let mods = MODULE_REGISTRY.lock();
        for (idx, slot) in mods.iter().enumerate() {
            if slot.state != ModuleState::Running {
                continue;
            }
            let score = if slot.abi_major >= 3 {
                if dev.bus == BUS_PCI {
                    v3_match_score(slot, dev)
                } else {
                    None
                }
            } else if dev.bus == BUS_PCI {
                legacy_match_score(slot, dev.vendor, dev.device)
            } else {
                None
            };
            if let Some(score) = score {
                candidates.push((score, idx));
            }
        }
    }
    if candidates.is_empty() {
        return false;
    }
    // Highest specificity first; stable by registry order.
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));

    for (_, idx) in candidates {
        // Pin the slot before copying its entry points: without this a
        // concurrent unload could free the module text while probe or
        // handoff runs outside the registry lock.
        if !module_pin(idx) {
            continue;
        }
        let (abi_major, fn_probe, probe_v3_raw, meta_flags, fn_handoff) = {
            let mods = MODULE_REGISTRY.lock();
            let slot = &mods[idx];
            (
                slot.abi_major,
                slot.fn_probe,
                slot.fn_probe.map(|f| f as usize),
                slot.meta_flags,
                slot.fn_handoff,
            )
        };
        let Some(probe_fn) = fn_probe else {
            module_unpin(idx);
            continue;
        };
        let result: i32 = if abi_major >= 3 {
            match probe_v3_raw {
                Some(addr) => {
                    let f: extern "C" fn(u32) -> i32 =
                        unsafe { core::mem::transmute::<usize, extern "C" fn(u32) -> i32>(addr) };
                    f(handle)
                }
                None => {
                    module_unpin(idx);
                    continue;
                }
            }
        } else {
            probe_fn(dev.vendor as u32, dev.device as u32)
        };
        let takeover_eligible = result == APDRV_PROBE_TAKEOVER
            && abi_major >= 3
            && (meta_flags & APDRV_META_FLAG_TAKEOVER) != 0
            && dev.boot_core;
        let handoff_ok = if takeover_eligible {
            match fn_handoff {
                Some(f) => f(handle) == 0,
                None => true,
            }
        } else {
            false
        };
        module_unpin(idx);

        if result == APDRV_PROBE_OK {
            if crate::kernel::driver_model::bind_device(handle, idx as u32) {
                let mut mods = MODULE_REGISTRY.lock();
                if mods[idx].state == ModuleState::Running {
                    mods[idx].bound_devices += 1;
                }
                crate::drivers::serial::print("APDRV: device handle ");
                crate::drivers::serial::print_u64(handle as u64);
                crate::drivers::serial::println(" bound");
                return true;
            }
        } else if takeover_eligible
            && handoff_ok
            && crate::kernel::driver_model::takeover_device(handle, idx as u32)
        {
            let mut mods = MODULE_REGISTRY.lock();
            if mods[idx].state == ModuleState::Running {
                mods[idx].bound_devices += 1;
            }
            crate::drivers::serial::print("APDRV: device handle ");
            crate::drivers::serial::print_u64(handle as u64);
            crate::drivers::serial::println(" taken over from boot core");
            return true;
        }
    }
    false
}

/// Probe every unbound device in the device model. Called after boot
/// driver loading and can be re-run after `insmod`.
pub fn probe_all_devices() -> usize {
    let mut snapshot: alloc::vec::Vec<(u32, crate::kernel::driver_model::DeviceRecord)> =
        alloc::vec::Vec::new();
    crate::kernel::driver_model::for_each_unbound(|handle, rec| {
        snapshot.push((handle, rec));
    });
    let mut bound = 0usize;
    for (handle, rec) in snapshot {
        if probe_device(handle, &rec) {
            bound += 1;
        }
    }
    bound
}

pub fn insmod(name: &str) {
    // K-04 defense in depth: driver loading is a privileged ring-0
    // operation; user tasks need SYS_ADMIN (serial shell is uid 0).
    if crate::kernel::posix::current_task_is_user()
        && !crate::kernel::purple_abi::task_has_cap(crate::kernel::purple_abi::PURPLE_CAP_SYS_ADMIN)
    {
        crate::drivers::serial::println("APDRV: insmod permission denied");
        return;
    }
    crate::drivers::serial::print("APDRV: Loading module '");
    crate::drivers::serial::print(name);
    crate::drivers::serial::println("' via dynamic APDRV v3 loader");

    let clean = name.trim_start_matches('/');
    if clean.is_empty()
        || clean.as_bytes().contains(&0)
        || clean
            .split('/')
            .any(|component| component.is_empty() || component == "." || component == "..")
    {
        crate::drivers::serial::println("APDRV: Invalid module path");
        return;
    }
    if clean.ends_with(".apdrvb") {
        let resolved = if crate::fs::vfs::file_size(clean).is_ok() {
            alloc::string::String::from(clean)
        } else {
            alloc::format!("System/Drivers/{}", clean)
        };
        match load_bundle_streaming(&resolved) {
            Ok(n) if n > 0 => {
                probe_all_devices();
                crate::kprintln!("APDRV: Successfully streamed {} module(s) from '{}'", n, resolved);
            }
            Ok(_) => {
                crate::kprintln!("APDRV: No matching hardware members in '{}'", resolved);
            }
            Err(reason) => {
                crate::kprintln!("APDRV: Failed to stream bundle '{}': {}", resolved, reason);
            }
        }
        return;
    }
    let mut result: Result<(), &'static str> = Err("Module not found");

    crate::kernel::storage::with_fs(|fs| {
        let mut target_ino = fs.lookup(clean);

        if target_ino.is_none() {
            let prefix = b"System/Drivers/";
            let clean_bytes = clean.as_bytes();
            if prefix.len() + clean_bytes.len() <= 64 {
                let mut path = [0u8; 64];
                path[..prefix.len()].copy_from_slice(prefix);
                path[prefix.len()..prefix.len() + clean_bytes.len()].copy_from_slice(clean_bytes);
                if let Ok(path_str) =
                    core::str::from_utf8(&path[..prefix.len() + clean_bytes.len()])
                {
                    target_ino = fs.lookup(path_str);
                }
            }
        }

        if target_ino.is_none() && !clean.ends_with(".apdrv") {
            let prefix = b"System/Drivers/";
            let clean_bytes = clean.as_bytes();
            if prefix.len() + clean_bytes.len() + 6 <= 64 {
                let mut path = [0u8; 64];
                path[..prefix.len()].copy_from_slice(prefix);
                path[prefix.len()..prefix.len() + clean_bytes.len()].copy_from_slice(clean_bytes);
                let suffix_start = prefix.len() + clean_bytes.len();
                path[suffix_start..suffix_start + 6].copy_from_slice(b".apdrv");
                if let Ok(path_str) = core::str::from_utf8(&path[..suffix_start + 6]) {
                    target_ino = fs.lookup(path_str);
                }
            }
        }

        if let Some(ino) = target_ino {
            let file_size = fs.get_file_size(ino).unwrap_or(0);
            let cap = if clean.ends_with(".apdrvb") {
                APDRVB_MAX_BUNDLE_SIZE
            } else {
                APDRVB_MAX_MEMBER_SIZE
            };
            if file_size == 0 || file_size > cap {
                result = Err("Module file is empty or exceeds size limit");
            } else {
                let mut buf = alloc::vec![0u8; file_size];
                let len = fs.read_file(ino, &mut buf);
                if len == 0 {
                    result = Err("Module file could not be read");
                } else {
                    result = match load_driver_image(&buf[..len], None) {
                        Ok(n) if n > 0 => Ok(()),
                        Ok(_) => Err("No members loaded from driver file"),
                        Err(reason) => Err(reason),
                    };
                }
            }
        }
    });

    match result {
        Ok(()) => {
            crate::drivers::serial::print("APDRV: Module '");
            crate::drivers::serial::print(name);
            crate::drivers::serial::println("' loaded successfully");
            probe_all_devices();
        }
        Err(reason) => {
            crate::drivers::serial::print("APDRV: Module '");
            crate::drivers::serial::print(name);
            crate::drivers::serial::print("' was not loaded: ");
            crate::drivers::serial::println(reason);
        }
    }
}

pub fn list_modules() {
    let mask_base = crate::kernel::posix::current_task_is_user();
    let mods = MODULE_REGISTRY.lock();
    crate::drivers::serial::println("=== APDRV v3 Loaded Native Modules ===");
    crate::drivers::serial::println(
        "NAME                             STATE    BASE ADDR          PAGES   PCI VENDOR:DEVICE",
    );
    let mut count = 0;
    for slot in mods.iter() {
        if slot.state != ModuleState::Unloaded {
            count += 1;
            let name_len = slot
                .name
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(slot.name.len());
            let name_str = core::str::from_utf8(&slot.name[0..name_len]).unwrap_or("unknown");
            crate::drivers::serial::print(name_str);
            for _ in name_str.len()..32 {
                crate::drivers::serial::print(" ");
            }
            match slot.state {
                ModuleState::Running => crate::drivers::serial::print("RUNNING  "),
                ModuleState::Loaded => crate::drivers::serial::print("LOADED   "),
                ModuleState::Error => crate::drivers::serial::print("ERROR    "),
                _ => crate::drivers::serial::print("UNKNOWN  "),
            }
            // K-04: module base addresses only for kernel (serial)
            // callers; user-shell `modules` output masks them.
            crate::drivers::serial::print("0x");
            let shown_base = if mask_base { 0 } else { slot.base_addr as u64 };
            crate::drivers::serial::print_hex(shown_base);
            crate::drivers::serial::print("  ");
            crate::drivers::serial::print_u64(slot.total_pages as u64);
            crate::drivers::serial::print("       ");
            crate::drivers::serial::print_hex(slot.target_vendor as u64);
            crate::drivers::serial::print(":");
            crate::drivers::serial::print_hex(slot.target_device as u64);
            crate::drivers::serial::println("");
        }
    }
    if count == 0 {
        crate::drivers::serial::println("No external dynamic modules currently loaded.");
    }
}

pub fn unload_module(name: &str) -> Result<(), &'static str> {
    if crate::kernel::posix::current_task_is_user()
        && !crate::kernel::purple_abi::task_has_cap(crate::kernel::purple_abi::PURPLE_CAP_SYS_ADMIN)
    {
        return Err("unload requires SYS_ADMIN");
    }
    let clean = name.trim().trim_end_matches(".apdrv");
    let (slot_idx, fn_fini, base_addr, total_pages) = {
        let mut mods = MODULE_REGISTRY.lock();
        let mut found = None;
        for (idx, slot) in mods.iter_mut().enumerate() {
            if slot.state == ModuleState::Unloaded {
                continue;
            }
            let nlen = slot.name.iter().position(|&c| c == 0).unwrap_or(slot.name.len());
            if core::str::from_utf8(&slot.name[..nlen]).ok() == Some(clean) {
                // Bound modules may still be reachable through cached
                // export pointers (e.g. NetOps copies): refuse unload
                // rather than freeing pages other code can call into.
                if slot.bound_devices > 0 {
                    return Err("Module has bound devices; unload refused");
                }
                // A probe/handoff/ioctl call may be executing module
                // text outside the registry lock. Never free it under
                // such a call.
                if slot.callers > 0 {
                    return Err("Module has active callers; unload refused");
                }
                let fini = slot.fn_fini;
                let base = slot.base_addr;
                let pages = slot.total_pages;
                // Teardown pin: a second unload cannot enter the same slot.
                slot.callers = 1;
                slot.state = ModuleState::Loaded;
                found = Some((idx, fini, base, pages));
                break;
            }
        }
        found.ok_or("Module not loaded")?
    };

    if let Some(fini) = fn_fini {
        let rc = fini();
        if rc != 0 {
            let mut mods = MODULE_REGISTRY.lock();
            mods[slot_idx].state = ModuleState::Error;
            mods[slot_idx].callers = 0;
            return Err("Module fini() refused unload");
        }
    }

    let k_pml4 = crate::mm::vmm::get_kernel_pml4();
    if base_addr != 0 && total_pages > 0 {
        restore_default_perms(k_pml4, base_addr as u64, total_pages);
        let _ = crate::mm::pmm::free_frames(base_addr, total_pages);
    }

    let mut reg = MODULE_REGISTRY.lock();
    reg[slot_idx] = LoadedModule::empty();
    crate::kprintln!("APDRV: unloaded module {}", clean);
    Ok(())
}
